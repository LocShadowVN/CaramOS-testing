//! Backend thuần Rust cho Trình cài đặt gói `.deb` (nhấp đúp tệp `.deb`) và
//! Trình quản lý gói APT/Flatpak tích hợp trong App Center CaramOS.
//!
//! - Đọc siêu dữ liệu `.deb` (`dpkg-deb --field`, `--contents`), kiểm tra chữ ký `!<arch>\n`,
//!   so sánh phiên bản đang cài, kiểm tra kiến trúc CPU & mô phỏng phụ thuộc (`apt-get --simulate`).
//! - Sao chép tạm tệp `.deb` vào `/tmp/caramos-local-deb-*.deb` (0644) với RAII Drop để `_apt`
//!   đọc sạch trên cả thư mục FUSE/USB/tên có dấu tiếng Việt mà không nới lỏng bảo mật `validate_apt_target`.
//! - Liệt kê gói APT cài thủ công + Flatpak, tìm kiếm kho Debian (`apt-cache search`),
//!   xem trước gói thừa (`autoremove`) và khóa bảo vệ các gói hệ thống thiết yếu.

use crate::matches_vietnamese_query;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::Builder;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const SYS_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const MAX_DEB_FILE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const MAX_PREVIEW_FILES: usize = 400;

/// Các gói hệ thống lõi tuyệt đối không cho phép gỡ nhầm qua giao diện đồ họa.
const PROTECTED_EXACT_PACKAGES: &[&str] = &[
    "apt",
    "base-files",
    "base-passwd",
    "bash",
    "ca-certificates",
    "coreutils",
    "dash",
    "dbus",
    "dbus-broker",
    "dbus-daemon",
    "dbus-user-session",
    "debian-archive-keyring",
    "dpkg",
    "earlyoom",
    "fcitx5",
    "fcitx5-bamboo",
    "fcitx5-lotus",
    "gdm3",
    "gnome-control-center",
    "gnome-session",
    "gnome-settings-daemon",
    "gnome-shell",
    "grub-common",
    "grub-efi-amd64",
    "grub-efi-amd64-bin",
    "grub-efi-amd64-signed",
    "grub-pc",
    "grub-pc-bin",
    "grub2-common",
    "gvfs",
    "gvfs-backends",
    "init",
    "initramfs-tools",
    "libc6",
    "libgtk-4-1",
    "libadwaita-1-0",
    "lightdm",
    "live-boot",
    "live-config",
    "login",
    "mount",
    "nautilus",
    "nemo",
    "network-manager",
    "openssh-server",
    "passwd",
    "pipewire",
    "pipewire-audio",
    "pkexec",
    "plymouth",
    "polkitd",
    "shim-signed",
    "slick-greeter",
    "sudo",
    "systemd",
    "systemd-sysv",
    "systemd-zram-generator",
    "udev",
    "util-linux",
    "wireplumber",
    "wpasupplicant",
    "xdg-desktop-portal",
    "xdg-desktop-portal-gnome",
    "xdg-desktop-portal-gtk",
    "xfce4-panel",
    "xfce4-session",
    "xfce4-settings",
    "xfdesktop4",
    "xfwm4",
    "xorg",
    "xwayland",
];

const PROTECTED_PREFIXES: &[&str] = &[
    "caramos-",
    "firmware-",
    "gnome-shell-extension-",
    "libapt-",
    "libdpkg-",
    "libpam-",
    "libsystemd",
    "linux-image-",
    "linux-headers-",
    "xserver-xorg",
];

pub fn is_protected_system_package(pkg: &str) -> bool {
    let low = pkg.trim().to_ascii_lowercase();
    if low.is_empty() {
        return true;
    }
    PROTECTED_EXACT_PACKAGES.contains(&low.as_str())
        || PROTECTED_PREFIXES.iter().any(|p| low.starts_with(p))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DebInstallRelation {
    NotInstalled,
    SameVersion,
    Upgrade { installed_version: String },
    Downgrade { installed_version: String },
}

#[derive(Debug, Clone)]
pub struct DebPackageInfo {
    pub source_path: PathBuf,
    pub file_size_bytes: u64,
    pub package: String,
    pub version: String,
    pub architecture: String,
    pub host_architecture: String,
    pub arch_compatible: bool,
    pub installed_size_kib: u64,
    pub maintainer: String,
    pub homepage: Option<String>,
    pub section: String,
    pub depends: Vec<String>,
    pub summary: String,
    pub long_description: String,
    pub relation: DebInstallRelation,
    pub files: Vec<String>,
    pub total_files: usize,
    pub desktop_ids: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedDebControl {
    pub package: String,
    pub version: String,
    pub architecture: String,
    pub installed_size_kib: u64,
    pub maintainer: String,
    pub homepage: Option<String>,
    pub section: String,
    pub depends: Vec<String>,
    pub summary: String,
    pub long_description: String,
}

#[derive(Debug, Clone)]
pub struct DebSimulationResult {
    pub ok: bool,
    pub extra_install_packages: Vec<String>,
    pub upgraded_packages: Vec<String>,
    pub removed_packages: Vec<String>,
    pub error_detail: Option<String>,
}

#[derive(Debug)]
pub struct StagedDebFile {
    path: PathBuf,
}

impl StagedDebFile {
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for StagedDebFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PkgSource {
    AptManual,
    Flatpak,
}

#[derive(Debug, Clone)]
pub struct InstalledPkgInfo {
    pub id: String,
    pub display_name: String,
    pub version: String,
    pub size_kib: u64,
    pub summary: String,
    pub source: PkgSource,
    pub protected: bool,
}

#[derive(Debug, Clone)]
pub struct AptSearchResult {
    pub package: String,
    pub summary: String,
    pub installed: bool,
    pub protected: bool,
}

#[derive(Debug, Clone, Default)]
pub struct AutoremovePreview {
    pub packages: Vec<String>,
    pub summary_line: String,
}

pub fn verify_deb_ar_magic(path: &Path) -> Result<u64, String> {
    let meta = fs::metadata(path).map_err(|e| format!("Không thể đọc tệp .deb: {}", e))?;
    if !meta.is_file() {
        return Err("Đường dẫn được chọn không phải là một tệp tin hợp lệ.".to_string());
    }
    let size = meta.len();
    if size < 16 {
        return Err("Tệp .deb bị rỗng hoặc tải về chưa hoàn chỉnh.".to_string());
    }
    if size > MAX_DEB_FILE_BYTES {
        return Err("Tệp .deb vượt quá giới hạn kích thước an toàn (2 GiB).".to_string());
    }
    let mut f = File::open(path).map_err(|e| format!("Không thể mở tệp .deb: {}", e))?;
    let mut magic = [0u8; 8];
    f.read_exact(&mut magic)
        .map_err(|e| format!("Không đọc được phần đầu gói .deb: {}", e))?;
    if &magic != b"!<arch>\n" {
        return Err(
            "Tệp này không đúng định dạng gói Debian (.deb) hợp lệ (có thể tải bị lỗi HTML/đứt quãng)."
                .to_string(),
        );
    }
    Ok(size)
}

pub fn parse_deb_control_fields(raw: &str) -> ParsedDebControl {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let mut current_key: Option<String> = None;

    for line in raw.lines() {
        if let Some(cont) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if let Some(ref k) = current_key {
                if let Some(val) = fields.get_mut(k) {
                    val.push('\n');
                    if cont.trim() != "." {
                        val.push_str(cont.trim_end());
                    }
                }
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let value = v.trim().to_string();
            if !key.is_empty() {
                fields.insert(key.clone(), value);
                current_key = Some(key);
            }
        }
    }

    let description_full = fields.get("description").cloned().unwrap_or_default();
    let mut desc_lines = description_full.lines();
    let summary = desc_lines.next().unwrap_or("").trim().to_string();
    let long_description = desc_lines.collect::<Vec<_>>().join("\n").trim().to_string();

    let depends = fields
        .get("depends")
        .map(|s| {
            s.split(',')
                .map(|part| part.trim().to_string())
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();

    let installed_size_kib = fields
        .get("installed-size")
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0);

    let homepage = fields
        .get("homepage")
        .map(|s| s.trim().to_string())
        .filter(|s| s.starts_with("https://") || s.starts_with("http://"));

    ParsedDebControl {
        package: fields.get("package").cloned().unwrap_or_default(),
        version: fields.get("version").cloned().unwrap_or_default(),
        architecture: fields
            .get("architecture")
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "all".to_string()),
        installed_size_kib,
        maintainer: fields.get("maintainer").cloned().unwrap_or_default(),
        homepage,
        section: fields.get("section").cloned().unwrap_or_default(),
        depends,
        summary,
        long_description,
    }
}

pub fn parse_dpkg_deb_contents(raw: &str) -> (Vec<String>, usize, Vec<String>) {
    let mut preview = Vec::new();
    let mut desktop_ids = Vec::new();
    let mut total = 0usize;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Dòng `dpkg-deb --contents`: "drwxr-xr-x root/root 0 2026-01-01 00:00 ./usr/bin/foo"
        let cols: Vec<&str> = trimmed.split_whitespace().collect();
        if cols.len() < 6 {
            continue;
        }
        let path_part = cols.get(5..).map(|rest| rest.join(" ")).unwrap_or_default();
        let clean = path_part
            .split(" -> ")
            .next()
            .unwrap_or(&path_part)
            .trim()
            .trim_start_matches('.');
        if clean.is_empty() || clean == "/" || clean.ends_with('/') {
            continue;
        }
        total = total.saturating_add(1);
        if preview.len() < MAX_PREVIEW_FILES {
            preview.push(clean.to_string());
        }
        if let Some(desktop_name) = clean.strip_prefix("/usr/share/applications/") {
            if !desktop_name.contains('/')
                && desktop_name.ends_with(".desktop")
                && !desktop_ids.iter().any(|d| d == desktop_name)
            {
                desktop_ids.push(desktop_name.to_string());
            }
        }
    }

    (preview, total, desktop_ids)
}

pub fn is_arch_compatible(pkg_arch: &str, host_arch: &str, foreign_arches: &[String]) -> bool {
    let a = pkg_arch.trim();
    a.eq_ignore_ascii_case("all")
        || a.eq_ignore_ascii_case(host_arch.trim())
        || foreign_arches.iter().any(|f| f.eq_ignore_ascii_case(a))
}

fn detect_host_arches() -> (String, Vec<String>) {
    let native = Command::new("dpkg")
        .env("PATH", SYS_PATH)
        .arg("--print-architecture")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "amd64".to_string());

    let foreign = Command::new("dpkg")
        .env("PATH", SYS_PATH)
        .arg("--print-foreign-architectures")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default();

    (native, foreign)
}

fn query_installed_deb_version(pkg: &str, arch: &str) -> Option<String> {
    let target = if !arch.is_empty() && arch != "all" {
        format!("{}:{}", pkg, arch)
    } else {
        pkg.to_string()
    };
    let run_query = |spec: &str| -> Option<String> {
        let out = Command::new("dpkg-query")
            .env("PATH", SYS_PATH)
            .args(["-W", "-f=${Status}\t${Version}\n", spec])
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        for raw_line in stdout.lines() {
            let Some((status, ver)) = raw_line.trim().split_once('\t') else {
                continue;
            };
            if status.contains("install ok installed") && !ver.trim().is_empty() {
                return Some(ver.trim().to_string());
            }
        }
        None
    };
    run_query(&target).or_else(|| if target != pkg { run_query(pkg) } else { None })
}

pub fn compare_deb_versions(candidate: &str, installed: Option<&str>) -> DebInstallRelation {
    let Some(cur) = installed.map(str::trim).filter(|s| !s.is_empty()) else {
        return DebInstallRelation::NotInstalled;
    };
    let cand = candidate.trim();
    if cand == cur {
        return DebInstallRelation::SameVersion;
    }
    if let Ok(st) = Command::new("dpkg")
        .env("PATH", SYS_PATH)
        .args(["--compare-versions", cand, "gt", cur])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        if st.success() {
            return DebInstallRelation::Upgrade {
                installed_version: cur.to_string(),
            };
        }
    }
    if let Ok(st) = Command::new("dpkg")
        .env("PATH", SYS_PATH)
        .args(["--compare-versions", cand, "eq", cur])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        if st.success() {
            return DebInstallRelation::SameVersion;
        }
    }
    DebInstallRelation::Downgrade {
        installed_version: cur.to_string(),
    }
}

pub fn inspect_deb_file(path: &Path) -> Result<DebPackageInfo, String> {
    let file_size_bytes = verify_deb_ar_magic(path)?;

    let field_out = Command::new("dpkg-deb")
        .env("PATH", SYS_PATH)
        .arg("--field")
        .arg("--")
        .arg(path)
        .output()
        .map_err(|e| format!("Không chạy được dpkg-deb: {}", e))?;
    if !field_out.status.success() {
        let err = String::from_utf8_lossy(&field_out.stderr)
            .trim()
            .to_string();
        return Err(if err.is_empty() {
            "Không đọc được siêu dữ liệu control trong tệp .deb.".to_string()
        } else {
            format!("Tệp .deb không hợp lệ: {}", err)
        });
    }
    let parsed = parse_deb_control_fields(&String::from_utf8_lossy(&field_out.stdout));
    if parsed.package.is_empty() || parsed.version.is_empty() {
        return Err("Tệp .deb thiếu trường Package hoặc Version hợp lệ.".to_string());
    }

    let contents_out = Command::new("dpkg-deb")
        .env("PATH", SYS_PATH)
        .arg("--contents")
        .arg("--")
        .arg(path)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let (files, total_files, desktop_ids) = parse_dpkg_deb_contents(&contents_out);

    let (host_architecture, foreign_arches) = detect_host_arches();
    let arch_compatible =
        is_arch_compatible(&parsed.architecture, &host_architecture, &foreign_arches);
    let installed_ver = query_installed_deb_version(&parsed.package, &parsed.architecture);
    let relation = compare_deb_versions(&parsed.version, installed_ver.as_deref());

    Ok(DebPackageInfo {
        source_path: path.to_path_buf(),
        file_size_bytes,
        package: parsed.package,
        version: parsed.version,
        architecture: parsed.architecture,
        host_architecture,
        arch_compatible,
        installed_size_kib: parsed.installed_size_kib,
        maintainer: parsed.maintainer,
        homepage: parsed.homepage,
        section: parsed.section,
        depends: parsed.depends,
        summary: parsed.summary,
        long_description: parsed.long_description,
        relation,
        files,
        total_files,
        desktop_ids,
    })
}

/// Sao chép tệp `.deb` của người dùng vào tệp đệm tạm an toàn `/tmp/caramos-local-deb-XXXXXX.deb`
/// (tạo nguyên tử `O_CREAT|O_EXCL` chống CWE-377 symlink/TOCTOU, đặt quyền `0644` qua file descriptor
/// để `_apt` đọc sạch trên cả thư mục FUSE/USB/tên có dấu tiếng Việt mà không nới lỏng `validate_apt_target`).
pub fn stage_deb_for_pkexec(src: &Path) -> Result<StagedDebFile, String> {
    let src_meta = fs::symlink_metadata(src)
        .map_err(|e| format!("Không kiểm tra được tệp nguồn '{}': {}", src.display(), e))?;
    if !src_meta.file_type().is_file() {
        return Err("Tệp .deb nguồn phải là tệp thường (không phải symlink/thư mục).".to_string());
    }
    verify_deb_ar_magic(src)?;
    let mut tmp = Builder::new()
        .prefix("caramos-local-deb-")
        .suffix(".deb")
        .tempfile_in("/tmp")
        .map_err(|e| format!("Không tạo được tệp đệm an toàn trong /tmp: {}", e))?;
    let mut reader = File::open(src).map_err(|e| format!("Không mở được tệp nguồn: {}", e))?;
    io::copy(&mut reader, tmp.as_file_mut())
        .map_err(|e| format!("Lỗi sao chép gói .deb vào vùng đệm: {}", e))?;
    #[cfg(unix)]
    {
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))
            .map_err(|e| format!("Không đặt được quyền 0644 cho tệp đệm .deb: {}", e))?;
    }
    let (_file, dst) = tmp
        .keep()
        .map_err(|e| format!("Không giữ được tệp đệm .deb: {}", e))?;
    Ok(StagedDebFile { path: dst })
}

pub fn parse_apt_simulation_output(
    stdout: &str,
    stderr: &str,
    success: bool,
    target_pkg: &str,
) -> DebSimulationResult {
    let mut extra_install = Vec::new();
    let mut upgraded = Vec::new();
    let mut removed = Vec::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Inst ") {
            let mut toks = rest.split_whitespace();
            if let Some(pkg) = toks.next() {
                let second = toks.next().unwrap_or("");
                if pkg != target_pkg {
                    if second.starts_with('[') {
                        upgraded.push(pkg.to_string());
                    } else {
                        extra_install.push(pkg.to_string());
                    }
                }
            }
        } else if let Some(rest) = trimmed.strip_prefix("Remv ") {
            if let Some(pkg) = rest.split_whitespace().next() {
                removed.push(pkg.to_string());
            }
        }
    }

    let error_detail = if success {
        None
    } else {
        let combined = format!("{}\n{}", stderr, stdout);
        let err_lines: Vec<&str> = combined
            .lines()
            .map(str::trim)
            .filter(|l| {
                l.starts_with("E:")
                    || l.contains("Depends:")
                    || l.contains("Conflicts:")
                    || l.contains("Breaks:")
                    || l.contains("unmet dependencies")
            })
            .take(5)
            .collect();
        Some(if err_lines.is_empty() {
            "Không thỏa mãn gói phụ thuộc khi mô phỏng cài đặt.".to_string()
        } else {
            err_lines.join("\n")
        })
    };

    DebSimulationResult {
        ok: success,
        extra_install_packages: extra_install,
        upgraded_packages: upgraded,
        removed_packages: removed,
        error_detail,
    }
}

pub fn simulate_deb_install(path: &Path, target_pkg: &str) -> DebSimulationResult {
    simulate_deb_install_with_relation(path, target_pkg, &DebInstallRelation::NotInstalled)
}

pub fn simulate_deb_install_with_relation(
    path: &Path,
    target_pkg: &str,
    relation: &DebInstallRelation,
) -> DebSimulationResult {
    let staged = match stage_deb_for_pkexec(path) {
        Ok(s) => s,
        Err(e) => {
            return DebSimulationResult {
                ok: false,
                extra_install_packages: Vec::new(),
                upgraded_packages: Vec::new(),
                removed_packages: Vec::new(),
                error_detail: Some(e),
            };
        }
    };

    let staged_s = staged.path().to_string_lossy().to_string();
    let mut args = vec!["-s", "--no-install-recommends"];
    match relation {
        DebInstallRelation::SameVersion => args.push("--reinstall"),
        DebInstallRelation::Downgrade { .. } => args.push("--allow-downgrades"),
        _ => {}
    }
    args.push("install");
    args.push(&staged_s);

    let out = Command::new("apt-get")
        .env("PATH", SYS_PATH)
        .env("LC_ALL", "C")
        .args(&args)
        .output();

    match out {
        Ok(o) => parse_apt_simulation_output(
            &String::from_utf8_lossy(&o.stdout),
            &String::from_utf8_lossy(&o.stderr),
            o.status.success(),
            target_pkg,
        ),
        Err(e) => DebSimulationResult {
            ok: false,
            extra_install_packages: Vec::new(),
            upgraded_packages: Vec::new(),
            removed_packages: Vec::new(),
            error_detail: Some(format!("Không chạy được apt-get --simulate: {}", e)),
        },
    }
}

pub fn list_installed_packages() -> Vec<InstalledPkgInfo> {
    let mut results = Vec::new();

    // 1. Gói APT được cài thủ công (`apt-mark showmanual`) + siêu dữ liệu từ 1 lệnh `dpkg-query`
    let manual_set: HashSet<String> = Command::new("apt-mark")
        .env("PATH", SYS_PATH)
        .arg("showmanual")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default();

    if let Ok(out) = Command::new("dpkg-query")
        .env("PATH", SYS_PATH)
        .args([
            "-W",
            "-f=${binary:Package}\t${Status}\t${Version}\t${Installed-Size}\t${binary:Summary}\n",
        ])
        .output()
    {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let mut cols = line.splitn(5, '\t');
                let Some(pkg) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let status = cols.next().unwrap_or("");
                if !status.contains("install ok installed") {
                    continue;
                }
                if !manual_set.is_empty() && !manual_set.contains(pkg) {
                    continue;
                }
                let version = cols.next().unwrap_or("").trim().to_string();
                let size_kib = cols
                    .next()
                    .and_then(|s| s.trim().parse::<u64>().ok())
                    .unwrap_or(0);
                let summary = cols.next().unwrap_or("").trim().to_string();
                results.push(InstalledPkgInfo {
                    id: pkg.to_string(),
                    display_name: pkg.to_string(),
                    version,
                    size_kib,
                    summary,
                    source: PkgSource::AptManual,
                    protected: is_protected_system_package(pkg),
                });
            }
        }
    }

    // 2. Ứng dụng Flatpak đã cài
    if let Ok(out) = Command::new("flatpak")
        .env("PATH", SYS_PATH)
        .args(["list", "--app", "--columns=application,name,version,size"])
        .output()
    {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let cols: Vec<&str> = line.split('\t').collect();
                let Some(app_id) = cols.first().map(|s| s.trim()).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let name = cols
                    .get(1)
                    .map(|s| s.trim())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(app_id);
                let version = cols.get(2).map(|s| s.trim()).unwrap_or("").to_string();
                let size_str = cols.get(3).map(|s| s.trim()).unwrap_or("");
                results.push(InstalledPkgInfo {
                    id: app_id.to_string(),
                    display_name: name.to_string(),
                    version,
                    size_kib: parse_human_size_kib(size_str),
                    summary: format!("Ứng dụng Flatpak ({})", app_id),
                    source: PkgSource::Flatpak,
                    protected: false,
                });
            }
        }
    }

    // Ưu tiên hiển thị gói người dùng trước, gói hệ thống bảo vệ ở sau, sắp theo tên
    results.sort_by(|a, b| {
        a.protected
            .cmp(&b.protected)
            .then_with(|| a.source_order().cmp(&b.source_order()))
            .then_with(|| {
                a.display_name
                    .to_ascii_lowercase()
                    .cmp(&b.display_name.to_ascii_lowercase())
            })
    });
    results
}

impl InstalledPkgInfo {
    fn source_order(&self) -> u8 {
        match self.source {
            PkgSource::Flatpak => 0,
            PkgSource::AptManual => 1,
        }
    }
}

pub fn parse_human_size_kib(raw: &str) -> u64 {
    let cleaned = raw.trim().replace(',', ".");
    let mut num_part = String::new();
    let mut unit_part = String::new();
    for ch in cleaned.chars() {
        if ch.is_ascii_digit() || ch == '.' {
            if unit_part.is_empty() {
                num_part.push(ch);
            }
        } else if !ch.is_whitespace() {
            unit_part.push(ch.to_ascii_lowercase());
        }
    }
    let val = num_part.parse::<f64>().unwrap_or(0.0);
    if unit_part.starts_with('g') {
        (val * 1024.0 * 1024.0) as u64
    } else if unit_part.starts_with('m') {
        (val * 1024.0) as u64
    } else if unit_part.starts_with('k') {
        val as u64
    } else {
        (val / 1024.0) as u64
    }
}

pub fn format_kib_human(kib: u64) -> String {
    if kib == 0 {
        return "—".to_string();
    }
    if kib >= 1024 * 1024 {
        format!("{:.2} GiB", kib as f64 / (1024.0 * 1024.0))
    } else if kib >= 1024 {
        format!("{:.1} MiB", kib as f64 / 1024.0)
    } else {
        format!("{} KiB", kib)
    }
}

pub fn sanitize_apt_search_query(raw: &str) -> Option<String> {
    let cleaned: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '+' | ' '))
        .take(80)
        .collect();
    let trimmed = cleaned.trim().to_string();
    if trimmed.len() < 2 {
        None
    } else {
        Some(trimmed)
    }
}

pub fn search_apt_repository(
    query: &str,
    installed_debs: &HashSet<String>,
) -> Vec<AptSearchResult> {
    let Some(clean_q) = sanitize_apt_search_query(query) else {
        return Vec::new();
    };
    let mut cmd = Command::new("apt-cache");
    cmd.env("PATH", SYS_PATH)
        .env("LC_ALL", "C")
        .arg("search")
        .arg("--");
    for tok in clean_q.split_whitespace() {
        cmd.arg(tok);
    }
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }

    let low_q = clean_q.to_ascii_lowercase();
    let mut items: Vec<(u8, AptSearchResult)> = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Some((pkg_raw, desc_raw)) = line.split_once(" - ") else {
            continue;
        };
        let pkg = pkg_raw.trim();
        let desc = desc_raw.trim();
        if pkg.is_empty() {
            continue;
        }
        // Ẩn bớt gói thư viện debug/dev trừ khi người dùng chủ động gõ `-dev` hoặc `lib`
        if (pkg.ends_with("-dbgsym") || pkg.ends_with("-dbg")) && !low_q.contains("dbg") {
            continue;
        }
        let rank = if pkg == low_q {
            0
        } else if pkg.starts_with(&low_q) {
            1
        } else if pkg.contains(&low_q) {
            2
        } else if matches_vietnamese_query(desc, &clean_q) {
            3
        } else {
            4
        };
        items.push((
            rank,
            AptSearchResult {
                package: pkg.to_string(),
                summary: desc.to_string(),
                installed: installed_debs.contains(pkg),
                protected: is_protected_system_package(pkg),
            },
        ));
    }
    items.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.package.cmp(&b.1.package)));
    items.into_iter().take(60).map(|(_, r)| r).collect()
}

pub fn parse_autoremove_simulation(stdout: &str) -> AutoremovePreview {
    let mut packages = Vec::new();
    let mut summary_line = String::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Remv ") {
            if let Some(pkg) = rest.split_whitespace().next() {
                packages.push(pkg.to_string());
            }
        } else if trimmed.contains("disk space will be freed") {
            summary_line = trimmed.to_string();
        }
    }
    AutoremovePreview {
        packages,
        summary_line,
    }
}

pub fn preview_apt_autoremove() -> AutoremovePreview {
    Command::new("apt-get")
        .env("PATH", SYS_PATH)
        .env("LC_ALL", "C")
        .args(["-s", "autoremove"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| parse_autoremove_simulation(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[test]
    fn parses_deb_control_and_multiline_description() {
        let raw = "\
Package: visual-studio-code
Version: 1.98.2-1741788907
Architecture: amd64
Installed-Size: 384512
Maintainer: Microsoft Corporation <vscode@microsoft.com>
Homepage: https://code.visualstudio.com/
Section: devel
Depends: libgtk-3-0, libnss3 (>= 3.26), xdg-utils
Description: Code editing. Redefined.
 Visual Studio Code is a lightweight source code editor.
 .
 Includes built-in Git, debugging and extensions.
";
        let parsed = parse_deb_control_fields(raw);
        assert_eq!(parsed.package, "visual-studio-code");
        assert_eq!(parsed.version, "1.98.2-1741788907");
        assert_eq!(parsed.architecture, "amd64");
        assert_eq!(parsed.installed_size_kib, 384512);
        assert_eq!(
            parsed.homepage.as_deref(),
            Some("https://code.visualstudio.com/")
        );
        assert_eq!(parsed.depends.len(), 3);
        assert_eq!(parsed.summary, "Code editing. Redefined.");
        assert!(parsed
            .long_description
            .contains("lightweight source code editor"));
        assert!(parsed.long_description.contains("built-in Git"));
    }

    #[test]
    fn parses_dpkg_deb_contents_and_extracts_desktop_files() {
        let raw = "\
drwxr-xr-x root/root         0 2026-01-01 00:00 ./
drwxr-xr-x root/root         0 2026-01-01 00:00 ./usr/
-rwxr-xr-x root/root   1234567 2026-01-01 00:00 ./usr/bin/mytool
-rw-r--r-- root/root       420 2026-01-01 00:00 ./usr/share/applications/mytool.desktop
lrwxrwxrwx root/root         0 2026-01-01 00:00 ./usr/bin/mytool-cli -> mytool
";
        let (files, total, desktops) = parse_dpkg_deb_contents(raw);
        assert_eq!(total, 3);
        assert!(files.contains(&"/usr/bin/mytool".to_string()));
        assert_eq!(desktops, vec!["mytool.desktop".to_string()]);
    }

    #[test]
    fn validates_ar_magic_and_stages_deb_with_cleanup() {
        let mut fake = NamedTempFile::new().unwrap();
        fake.write_all(b"<html>404 Not Found</html>").unwrap();
        assert!(verify_deb_ar_magic(fake.path()).is_err());

        let mut ok_deb = NamedTempFile::new().unwrap();
        ok_deb.write_all(b"!<arch>\ndebian-binary   0\n").unwrap();
        let staged = stage_deb_for_pkexec(ok_deb.path()).unwrap();
        let staged_path = staged.path().to_path_buf();
        assert!(staged_path
            .to_string_lossy()
            .starts_with("/tmp/caramos-local-deb-"));
        assert!(staged_path.is_file());
        drop(staged);
        assert!(!staged_path.exists());
    }

    #[test]
    fn parses_apt_simulation_and_autoremove() {
        let sim_stdout = "\
Reading package lists...
Inst libfoo1 (1.2-1 Debian:13/stable [amd64])
Inst libbar2 [1.0-1] (1.1-1 Debian:13/stable [amd64])
Inst demo-app (2.0.0 local-deb [amd64])
Conf demo-app (2.0.0 local-deb [amd64])
";
        let res = parse_apt_simulation_output(sim_stdout, "", true, "demo-app");
        assert!(res.ok);
        assert_eq!(res.extra_install_packages, vec!["libfoo1".to_string()]);
        assert_eq!(res.upgraded_packages, vec!["libbar2".to_string()]);
        assert!(res.removed_packages.is_empty());

        let rem_stdout = "\
Remv old-unused-lib [1.0-1]
Remv old-helper [2.3-4]
After this operation, 42.5 MB disk space will be freed.
";
        let auto = parse_autoremove_simulation(rem_stdout);
        assert_eq!(auto.packages.len(), 2);
        assert!(auto.summary_line.contains("42.5 MB"));
    }

    #[test]
    fn protects_critical_system_packages() {
        assert!(is_protected_system_package("systemd"));
        assert!(is_protected_system_package("gnome-shell"));
        assert!(is_protected_system_package("nautilus"));
        assert!(is_protected_system_package("linux-image-6.12.0-amd64"));
        assert!(is_protected_system_package("caramos-desktop"));
        assert!(!is_protected_system_package("vlc"));
        assert!(!is_protected_system_package("htop"));
    }

    #[test]
    fn checks_architecture_and_size_parsing() {
        assert!(is_arch_compatible("all", "amd64", &[]));
        assert!(is_arch_compatible("amd64", "amd64", &[]));
        assert!(!is_arch_compatible("arm64", "amd64", &[]));
        assert!(is_arch_compatible("i386", "amd64", &["i386".to_string()]));
        assert_eq!(parse_human_size_kib("125.0 MB"), 128000);
        assert_eq!(
            sanitize_apt_search_query("  vlc; rm -rf / "),
            Some("vlc rm -rf".to_string())
        );
        assert_eq!(sanitize_apt_search_query("a"), None);
    }
}
