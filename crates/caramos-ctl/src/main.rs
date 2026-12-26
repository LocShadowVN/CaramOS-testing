#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing,
    unreachable_patterns,
    unused_must_use
)]

mod caramos_assets;

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};
use tempfile::NamedTempFile;
use thiserror::Error;
use walkdir::WalkDir;

#[cfg(unix)]
use std::os::unix::fs::{symlink, PermissionsExt};

#[derive(Debug, Error)]
pub enum CaramCtlError {
    #[error("Lỗi I/O ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    #[error("Lệnh '{cmd}' thất bại (mã thoát {code:?}): {detail}")]
    CommandFailed {
        cmd: String,
        code: Option<i32>,
        detail: String,
    },
    #[error("Cấu hình không hợp lệ: {0}")]
    InvalidConfig(String),
}

#[derive(Debug, Parser)]
#[command(
    name = "caramos-ctl",
    version,
    about = "CaramOS Debian 13 Hybrid ISO Orchestrator, Chroot RAII & Legacy Pruner"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Edition {
    Desktop,
    Education,
    Server,
}

impl Edition {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Desktop => "desktop",
            Self::Education => "education",
            Self::Server => "server",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop GNOME",
            Self::Education => "Education XFCE",
            Self::Server => "Server",
        }
    }

    pub fn variant_label(self) -> &'static str {
        match self {
            Self::Desktop => "Desktop (GNOME Wayland)",
            Self::Education => "Education (XFCE)",
            Self::Server => "Server",
        }
    }

    pub fn is_graphical(self) -> bool {
        !matches!(self, Self::Server)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Bootloader {
    Grub,
    Limine,
}

impl Bootloader {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Grub => "grub",
            Self::Limine => "limine",
        }
    }
}

#[derive(Debug, Args)]
struct BuildConfig {
    #[arg(long, value_enum, default_value_t = Edition::Desktop)]
    edition: Edition,
    #[arg(long, value_enum, default_value_t = Bootloader::Grub)]
    bootloader: Bootloader,
    #[arg(long)]
    limine_dir: Option<PathBuf>,
    #[arg(long, default_value = "amd64")]
    arch: String,
    #[arg(long, default_value = "trixie")]
    suite: String,
    #[arg(long, default_value = "http://deb.debian.org/debian")]
    mirror: String,
    #[arg(long)]
    version_str: Option<String>,
    #[arg(long)]
    channel: Option<String>,
    #[arg(long)]
    keyring: Option<PathBuf>,
    #[arg(long, default_value = "./build")]
    work_dir: PathBuf,
    #[arg(long)]
    includes_dir: Option<PathBuf>,
    #[arg(long)]
    edition_includes_dir: Option<PathBuf>,
    #[arg(long = "extra-overlay")]
    extra_overlays: Vec<PathBuf>,
    #[arg(long = "extra-deb")]
    extra_debs: Vec<PathBuf>,
    #[arg(long = "stage-bin")]
    stage_bins: Vec<PathBuf>,
    #[arg(long)]
    packages_file: Option<PathBuf>,
    #[arg(long)]
    output_iso: Option<PathBuf>,
    #[arg(long)]
    release: bool,
    #[arg(long)]
    dry_run: bool,
}

impl BuildConfig {
    fn effective_version(&self) -> String {
        if let Some(ref v) = self.version_str {
            let trimmed = v.trim().trim_start_matches(['v', 'V']);
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        if let Ok(env_v) = env::var("CARAMOS_VERSION") {
            let trimmed = env_v.trim().trim_start_matches(['v', 'V']);
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        env!("CARGO_PKG_VERSION").to_string()
    }

    fn effective_channel(&self) -> String {
        if let Some(ref ch) = self.channel {
            let low = ch.trim().to_ascii_lowercase();
            if matches!(low.as_str(), "stable" | "testing") {
                return low;
            }
        }
        if self.effective_version().contains('-') {
            "testing".to_string()
        } else {
            "stable".to_string()
        }
    }

    fn effective_includes_dir(&self) -> Option<PathBuf> {
        if let Some(ref inc) = self.includes_dir {
            return Some(inc.clone());
        }
        let default_inc = PathBuf::from("config/includes.chroot");
        default_inc.is_dir().then_some(default_inc)
    }

    fn effective_edition_includes_dir(&self) -> Option<PathBuf> {
        if let Some(ref inc) = self.edition_includes_dir {
            return Some(inc.clone());
        }
        let default_inc = PathBuf::from("config/includes.edition").join(self.edition.as_str());
        default_inc.is_dir().then_some(default_inc)
    }

    fn effective_packages_files(&self) -> Vec<PathBuf> {
        if let Some(ref pf) = self.packages_file {
            return vec![pf.clone()];
        }
        let base = PathBuf::from("config/packages/base.txt");
        let ed = PathBuf::from(format!("config/packages/{}.txt", self.edition.as_str()));
        if base.is_file() && ed.is_file() {
            return vec![base, ed];
        }
        vec![PathBuf::from("config/packages.txt")]
    }

    fn effective_output_iso(&self) -> PathBuf {
        if let Some(ref out) = self.output_iso {
            return out.clone();
        }
        let ver = self.effective_version();
        self.work_dir.join(format!(
            "CaramOS-{}-{}-debian-{}-{}.iso",
            ver,
            self.edition.as_str(),
            self.suite,
            self.arch
        ))
    }
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Quét và dọn dẹp các tệp di sản Mint / Ubiquity / Python / Plymouth bị xóa sót
    Prune {
        #[arg(long, default_value = ".")]
        repo_root: PathBuf,
        #[arg(long)]
        execute: bool,
    },
    /// Dựng ISO CaramOS trên nền Debian 13 (Trixie) boot hybrid BIOS + UEFI
    Build(Box<BuildConfig>),
}

pub fn atomic_write_file(dest: &Path, data: &[u8]) -> Result<(), CaramCtlError> {
    atomic_write_file_mode(dest, data, 0o644)
}

pub(crate) fn atomic_write_file_mode(
    dest: &Path,
    data: &[u8],
    mode: u32,
) -> Result<(), CaramCtlError> {
    let parent = dest.parent().ok_or_else(|| {
        CaramCtlError::InvalidConfig(format!("Thiếu thư mục cha cho '{}'", dest.display()))
    })?;
    fs::create_dir_all(parent).map_err(|e| CaramCtlError::Io {
        context: format!("Tạo thư mục '{}'", parent.display()),
        source: e,
    })?;
    // Nếu đích đang là symlink (ví dụ /etc/os-release), xóa symlink trước để persist không lỗi
    if dest
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        let _ = fs::remove_file(dest);
    }
    let mut tmp = NamedTempFile::new_in(parent).map_err(|e| CaramCtlError::Io {
        context: format!("Tạo tệp tạm trong '{}'", parent.display()),
        source: e,
    })?;
    tmp.write_all(data).map_err(|e| CaramCtlError::Io {
        context: format!("Ghi '{}'", dest.display()),
        source: e,
    })?;
    tmp.as_file().sync_all().map_err(|e| CaramCtlError::Io {
        context: format!("fsync '{}'", dest.display()),
        source: e,
    })?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    let _ = mode;
    tmp.persist(dest).map_err(|e| CaramCtlError::Io {
        context: format!("Lưu '{}'", dest.display()),
        source: e.error,
    })?;
    Ok(())
}

pub fn copy_directory_tree_overlay(src: &Path, dst: &Path) -> Result<usize, CaramCtlError> {
    if !src.exists() {
        return Ok(0);
    }
    let mut copied = 0usize;
    for entry in WalkDir::new(src).into_iter().filter_map(Result::ok) {
        let rel = entry
            .path()
            .strip_prefix(src)
            .map_err(|e| CaramCtlError::InvalidConfig(format!("Lỗi đường dẫn tương đối: {}", e)))?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = dst.join(rel);
        if entry.path_is_symlink() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| CaramCtlError::Io {
                    context: format!("Tạo '{}'", parent.display()),
                    source: e,
                })?;
            }
            let _ = fs::remove_file(&target);
            #[cfg(unix)]
            {
                let link_target = fs::read_link(entry.path()).map_err(|e| CaramCtlError::Io {
                    context: format!("Đọc symlink '{}'", entry.path().display()),
                    source: e,
                })?;
                symlink(&link_target, &target).map_err(|e| CaramCtlError::Io {
                    context: format!("Tạo symlink '{}'", target.display()),
                    source: e,
                })?;
            }
            copied += 1;
        } else if entry.file_type().is_dir() {
            fs::create_dir_all(&target).map_err(|e| CaramCtlError::Io {
                context: format!("Tạo '{}'", target.display()),
                source: e,
            })?;
        } else if entry.file_type().is_file() {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| CaramCtlError::Io {
                    context: format!("Tạo '{}'", parent.display()),
                    source: e,
                })?;
            }
            if target
                .symlink_metadata()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
            {
                let _ = fs::remove_file(&target);
            }
            fs::copy(entry.path(), &target).map_err(|e| CaramCtlError::Io {
                context: format!(
                    "Chép '{}' -> '{}'",
                    entry.path().display(),
                    target.display()
                ),
                source: e,
            })?;
            if let Ok(meta) = fs::metadata(entry.path()) {
                let _ = fs::set_permissions(&target, meta.permissions());
            }
            copied += 1;
        }
    }
    Ok(copied)
}

fn parse_packages_file(path: &Path) -> Result<Vec<String>, CaramCtlError> {
    let content = fs::read_to_string(path).map_err(|e| CaramCtlError::Io {
        context: format!("Đọc '{}'", path.display()),
        source: e,
    })?;
    let mut pkgs = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        let valid = trimmed
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.' | '+'));
        if !valid {
            return Err(CaramCtlError::InvalidConfig(format!(
                "Tên gói Debian không hợp lệ ở dòng {}: '{}'",
                idx + 1,
                trimmed
            )));
        }
        pkgs.push(trimmed.to_string());
    }
    if pkgs.is_empty() {
        return Err(CaramCtlError::InvalidConfig(
            "Danh mục packages.txt rỗng".to_string(),
        ));
    }
    Ok(pkgs)
}

fn parse_packages_files(paths: &[PathBuf]) -> Result<Vec<String>, CaramCtlError> {
    let mut seen = HashSet::new();
    let mut merged = Vec::new();
    for path in paths {
        for pkg in parse_packages_file(path)? {
            if seen.insert(pkg.clone()) {
                merged.push(pkg);
            }
        }
    }
    if merged.is_empty() {
        return Err(CaramCtlError::InvalidConfig(
            "Danh mục gói Debian rỗng".to_string(),
        ));
    }
    Ok(merged)
}

const KNOWN_LEGACY_RELPATHS: &[&str] = &[
    ".gitmodules",
    "caramos_vietnam_banner.png",
    "packages/caramos-app-center",
    "packages/caram-os-demo",
    "packages/printer-driver-captdriver/tests/match-device-id.py",
    "packages/printer-driver-captdriver/tests/vlbp2900.py",
    "packages/printer-driver-captdriver/tools/upstream.py",
    "config/archives",
    "config/package-lists",
    "config/includes.chroot/etc/skel/.linuxmint",
    "config/includes.chroot/etc/skel/Desktop/nemo.desktop",
    "config/includes.chroot/etc/skel/.config/cinnamon/spices/sound@cinnamon.org",
    "config/includes.chroot/usr/share/applications/ubiquity.desktop",
    "config/includes.chroot/usr/share/ubiquity-slideshow",
    "config/includes.chroot/usr/share/themes/CaramOS-Light",
    "config/includes.chroot/usr/share/pixmaps/mintubiquity.png",
    "config/includes.chroot/usr/share/pixmaps/linuxmint-logo-ring-symbolic.png",
    "config/includes.chroot/etc/os-release",
    "config/includes.chroot/etc/lsb-release",
    "config/includes.chroot/etc/hostname",
    "config/includes.chroot/etc/issue",
    "config/includes.chroot/etc/issue.net",
];

fn is_plymouth_bg_junk(name: &str) -> bool {
    name.starts_with("animation-")
        || name.starts_with("throbber-")
        || matches!(
            name,
            "plymouth-logo.png" | "bullet.png" | "entry.png" | "lock.png" | "splash.png"
        )
}

fn collect_legacy_paths(repo_root: &Path) -> Vec<PathBuf> {
    let mut targets = Vec::new();
    for rel in KNOWN_LEGACY_RELPATHS {
        let full = repo_root.join(rel);
        if full.exists() {
            targets.push(full);
        }
    }
    let bg_dir = repo_root.join("config/includes.chroot/usr/share/backgrounds/caramos");
    if let Ok(rd) = fs::read_dir(&bg_dir) {
        for entry in rd.flatten() {
            if entry
                .file_name()
                .to_str()
                .map(is_plymouth_bg_junk)
                .unwrap_or(false)
            {
                targets.push(entry.path());
            }
        }
    }
    targets.sort();
    targets
}

fn run_prune(repo_root: &Path, execute: bool) -> Result<(), CaramCtlError> {
    let targets = collect_legacy_paths(repo_root);
    if targets.is_empty() {
        println!(
            "✔ Không phát hiện tệp di sản nào trong '{}'.",
            repo_root.display()
        );
        return Ok(());
    }
    println!(
        "▶ Phát hiện {} mục di sản ({}):",
        targets.len(),
        if execute {
            "ĐANG XÓA"
        } else {
            "CHẾ ĐỘ XEM TRƯỚC"
        }
    );
    for path in targets {
        println!("  - {}", path.display());
        if execute {
            if path.is_dir() {
                fs::remove_dir_all(&path).map_err(|e| CaramCtlError::Io {
                    context: format!("Xóa '{}'", path.display()),
                    source: e,
                })?;
            } else if path.exists() {
                fs::remove_file(&path).map_err(|e| CaramCtlError::Io {
                    context: format!("Xóa '{}'", path.display()),
                    source: e,
                })?;
            }
        }
    }
    Ok(())
}

/// RAII Guard chặn tự khởi chạy daemon bên trong chroot khi cài đặt gói (`exit 101`).
struct ChrootPolicyRcGuard {
    path: PathBuf,
    previous: Option<Vec<u8>>,
}

impl ChrootPolicyRcGuard {
    fn activate(rootfs: &Path) -> Self {
        let path = rootfs.join("usr/sbin/policy-rc.d");
        let previous = fs::read(&path).ok();
        let _ = atomic_write_file_mode(&path, b"#!/bin/sh\nexit 101\n", 0o755);
        Self { path, previous }
    }
}

impl Drop for ChrootPolicyRcGuard {
    fn drop(&mut self) {
        if let Some(ref prev) = self.previous {
            let _ = atomic_write_file_mode(&self.path, prev, 0o755);
        } else {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// RAII Guard gắn `/dev`, `/dev/pts`, `/proc`, `/sys` vào chroot và tự động gỡ theo thứ tự ngược.
struct ChrootMountGuard {
    mounted: Vec<PathBuf>,
}

impl ChrootMountGuard {
    fn activate(rootfs: &Path) -> Self {
        let mut mounted = Vec::new();
        let specs: &[(&[&str], &str, bool)] = &[
            (&["--bind", "/dev"], "dev", true),
            (
                &[
                    "-t",
                    "devpts",
                    "devpts",
                    "-o",
                    "gid=5,mode=620,ptmxmode=0666",
                ],
                "dev/pts",
                false,
            ),
            (&["-t", "proc", "proc"], "proc", false),
            (&["-t", "sysfs", "sysfs"], "sys", false),
        ];

        for (mount_args, rel_target, make_private) in specs {
            let target = rootfs.join(rel_target);
            let _ = fs::create_dir_all(&target);
            let target_str = target.to_string_lossy().to_string();
            let mut cmd = Command::new("mount");
            for &a in *mount_args {
                cmd.arg(a);
            }
            cmd.arg(&target_str);
            let ok = cmd
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if ok {
                if *make_private {
                    // Tách lan truyền mount (MS_PRIVATE) để gắn/gỡ devpts trong chroot KHÔNG làm hỏng /dev/pts của máy chủ
                    let _ = Command::new("mount")
                        .args(["--make-private", &target_str])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
                mounted.push(target);
            } else {
                eprintln!("[WARN] Không thể gắn kết chroot '{}'", target.display());
            }
        }
        Self { mounted }
    }
}

impl Drop for ChrootMountGuard {
    fn drop(&mut self) {
        for target in self.mounted.iter().rev() {
            let target_s = target.to_string_lossy();
            let unmounted = Command::new("umount")
                .arg(target_s.as_ref())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !unmounted {
                let _ = Command::new("umount")
                    .args(["-lf", target_s.as_ref()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
        }
    }
}

struct ResolvConfGuard {
    target: PathBuf,
    backup: Option<Vec<u8>>,
}

impl ResolvConfGuard {
    fn activate(rootfs: &Path) -> Self {
        let target = rootfs.join("etc/resolv.conf");
        let backup = fs::read(&target).ok();
        if let Ok(host_dns) = fs::read("/etc/resolv.conf") {
            let _ = atomic_write_file(&target, &host_dns);
        }
        Self { target, backup }
    }
}

impl Drop for ResolvConfGuard {
    fn drop(&mut self) {
        if let Some(ref prev) = self.backup {
            let _ = atomic_write_file(&self.target, prev);
        } else {
            let _ = fs::remove_file(&self.target);
        }
    }
}

struct IsoBuildPipeline {
    config: BuildConfig,
    rootfs_dir: PathBuf,
    iso_staging_dir: PathBuf,
}

fn run_cmd_checked(bin: &str, args: &[&str], label: &str) -> Result<(), CaramCtlError> {
    let out = Command::new(bin)
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(args)
        .output()
        .map_err(|e| CaramCtlError::Io {
            context: format!("Chạy '{}'", label),
            source: e,
        })?;
    if out.status.success() {
        Ok(())
    } else {
        Err(CaramCtlError::CommandFailed {
            cmd: label.to_string(),
            code: out.status.code(),
            detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

fn run_chroot_if_present(
    rootfs: &Path,
    guest_bin: &str,
    args: &[&str],
    label: &str,
) -> Result<(), CaramCtlError> {
    if !rootfs.join(guest_bin.trim_start_matches('/')).exists() {
        return Ok(());
    }
    let rootfs_str = rootfs.to_string_lossy();
    let mut full_args: Vec<&str> = vec![rootfs_str.as_ref(), guest_bin];
    full_args.extend_from_slice(args);
    run_cmd_checked("chroot", &full_args, label)
}

fn verify_staged_binaries_in_chroot(
    rootfs: &Path,
    stage_bins: &[PathBuf],
) -> Result<(), CaramCtlError> {
    let rootfs_s = rootfs.to_string_lossy().to_string();
    for bin in stage_bins {
        let Some(name) = bin.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let guest_bin = format!("/usr/local/bin/{}", name);
        if !rootfs.join("usr/local/bin").join(name).is_file() {
            continue;
        }
        // Kiểm tra liên kết động (ABI glibc / GTK4 / libadwaita) ngay trong chroot Debian 13
        if rootfs.join("usr/bin/ldd").is_file() {
            let ldd_out = Command::new("chroot")
                .args([rootfs_s.as_str(), "/usr/bin/ldd", &guest_bin])
                .env("LC_ALL", "C")
                .env(
                    "PATH",
                    "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
                )
                .output()
                .map_err(|e| CaramCtlError::Io {
                    context: format!("Chạy ldd kiểm tra '{}'", guest_bin),
                    source: e,
                })?;
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&ldd_out.stdout),
                String::from_utf8_lossy(&ldd_out.stderr)
            );
            let is_static = combined.contains("not a dynamic executable")
                || combined.contains("statically linked");
            if !is_static && (!ldd_out.status.success() || combined.contains("not found")) {
                return Err(CaramCtlError::CommandFailed {
                    cmd: format!("ldd {}", guest_bin),
                    code: ldd_out.status.code(),
                    detail: combined.trim().to_string(),
                });
            }
        }
        run_chroot_if_present(
            rootfs,
            &guest_bin,
            &["--help"],
            &format!("xác thực thực thi {} trong chroot Debian 13", guest_bin),
        )?;
    }
    Ok(())
}

/// Kiểm tra cấu trúc YAML của `branding.desc`: mọi khối map (`strings:`, `images:`, `style:`)
/// bắt buộc phải có phần tử con thụt lề (ngăn lỗi `yaml-cpp: Branding configuration is not a map`).
fn validate_calamares_branding_desc(raw: &str) -> Result<(), String> {
    let lines: Vec<&str> = raw.lines().collect();
    if !lines.iter().any(|l| l.trim() == "componentName: caramos") {
        return Err("Thiếu 'componentName: caramos' trong branding.desc".to_string());
    }

    for (section, required_keys) in [
        (
            "strings:",
            &[
                "productName:",
                "shortProductName:",
                "version:",
                "shortVersion:",
                "versionedName:",
                "shortVersionedName:",
                "bootloaderEntryName:",
            ][..],
        ),
        (
            "images:",
            &["productLogo:", "productIcon:", "productWelcome:"][..],
        ),
        ("style:", &["sidebarBackground:", "sidebarText:"][..]),
    ] {
        let Some(idx) = lines.iter().position(|l| l.trim() == section) else {
            return Err(format!("Thiếu khối '{}' trong branding.desc", section));
        };
        let section_indent = lines
            .get(idx)
            .map(|l| l.chars().take_while(|c| c.is_whitespace()).count())
            .unwrap_or(0);
        let mut child_lines: Vec<&str> = Vec::new();
        for &sub in lines.iter().skip(idx + 1) {
            let trimmed = sub.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = sub.chars().take_while(|c| c.is_whitespace()).count();
            if indent <= section_indent {
                break;
            }
            child_lines.push(trimmed);
        }
        if child_lines.is_empty() {
            return Err(format!(
                "Khối '{}' trong branding.desc không có phần tử con thụt lề (không phải YAML map)",
                section
            ));
        }
        for &req_key in required_keys {
            if !child_lines.iter().any(|l| l.starts_with(req_key)) {
                return Err(format!(
                    "Khối '{}' trong branding.desc thiếu khóa bắt buộc '{}'",
                    section, req_key
                ));
            }
        }
    }
    Ok(())
}

fn verify_calamares_in_chroot(rootfs: &Path) -> Result<(), CaramCtlError> {
    let calamares = rootfs.join("usr/bin/calamares");
    if !calamares.is_file() {
        return Err(CaramCtlError::InvalidConfig(
            "Thiếu /usr/bin/calamares trong rootfs sau Stage 1".to_string(),
        ));
    }
    let rootfs_s = rootfs.to_string_lossy().to_string();
    if rootfs.join("usr/bin/ldd").is_file() {
        let ldd_out = Command::new("chroot")
            .args([rootfs_s.as_str(), "/usr/bin/ldd", "/usr/bin/calamares"])
            .env("LC_ALL", "C")
            .env(
                "PATH",
                "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
            )
            .output()
            .map_err(|e| CaramCtlError::Io {
                context: "Chạy ldd kiểm tra /usr/bin/calamares".to_string(),
                source: e,
            })?;
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&ldd_out.stdout),
            String::from_utf8_lossy(&ldd_out.stderr)
        );
        if !ldd_out.status.success() || combined.contains("not found") {
            return Err(CaramCtlError::CommandFailed {
                cmd: "ldd /usr/bin/calamares".to_string(),
                code: ldd_out.status.code(),
                detail: combined.trim().to_string(),
            });
        }
    }

    let offscreen = Command::new("chroot")
        .args([rootfs_s.as_str(), "/usr/bin/calamares", "--help"])
        .env("QT_QPA_PLATFORM", "offscreen")
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .output()
        .map_err(|e| CaramCtlError::Io {
            context: "Xác thực khởi chạy /usr/bin/calamares trong chroot".to_string(),
            source: e,
        })?;
    if !offscreen.status.success() {
        return Err(CaramCtlError::CommandFailed {
            cmd: "QT_QPA_PLATFORM=offscreen calamares --help".to_string(),
            code: offscreen.status.code(),
            detail: String::from_utf8_lossy(&offscreen.stderr)
                .trim()
                .to_string(),
        });
    }

    for req in [
        "etc/calamares/settings.conf",
        "etc/calamares/branding/caramos/branding.desc",
        "etc/calamares/branding/caramos/show.qml",
        "etc/calamares/branding/caramos/logo.png",
        "etc/calamares/branding/caramos/welcome.png",
        "etc/calamares/modules/shellprocess-caramos.conf",
        "usr/share/applications/install-caramos.desktop",
    ] {
        if !rootfs.join(req).is_file() {
            return Err(CaramCtlError::InvalidConfig(format!(
                "Thiếu tệp cấu hình Calamares bắt buộc: '{}'",
                req
            )));
        }
    }

    let branding_raw = fs::read_to_string(
        rootfs.join("etc/calamares/branding/caramos/branding.desc"),
    )
    .map_err(|e| CaramCtlError::Io {
        context: "Đọc etc/calamares/branding/caramos/branding.desc".to_string(),
        source: e,
    })?;
    if let Err(msg) = validate_calamares_branding_desc(&branding_raw) {
        return Err(CaramCtlError::InvalidConfig(msg));
    }

    let settings_raw =
        fs::read_to_string(rootfs.join("etc/calamares/settings.conf")).map_err(|e| {
            CaramCtlError::Io {
                context: "Đọc etc/calamares/settings.conf".to_string(),
                source: e,
            }
        })?;
    for needle in [
        "branding: caramos",
        "shellprocess@caramos",
        "shellprocess-caramos.conf",
    ] {
        if !settings_raw.contains(needle) {
            return Err(CaramCtlError::InvalidConfig(format!(
                "etc/calamares/settings.conf thiếu cấu hình bắt buộc '{}'",
                needle
            )));
        }
    }

    // Kiểm tra khởi động thực tế của Calamares dưới chế độ offscreen (4 giây) để bắt ngay mọi lỗi YAML/branding FATAL
    let log_tmp = NamedTempFile::new().map_err(|e| CaramCtlError::Io {
        context: "Tạo tệp nhật ký tạm cho kiểm thử Calamares".to_string(),
        source: e,
    })?;
    let stdout_f = log_tmp
        .as_file()
        .try_clone()
        .map_err(|e| CaramCtlError::Io {
            context: "Nhân bản tệp nhật ký stdout cho Calamares".to_string(),
            source: e,
        })?;
    let stderr_f = stdout_f.try_clone().map_err(|e| CaramCtlError::Io {
        context: "Nhân bản tệp nhật ký stderr cho Calamares".to_string(),
        source: e,
    })?;
    let mut child = Command::new("chroot")
        .args([rootfs_s.as_str(), "/usr/bin/calamares", "-d"])
        .env("QT_QPA_PLATFORM", "offscreen")
        .env("HOME", "/root")
        .env("XDG_RUNTIME_DIR", "/tmp")
        .env("NO_AT_BRIDGE", "1")
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_f))
        .stderr(Stdio::from(stderr_f))
        .spawn()
        .map_err(|e| CaramCtlError::Io {
            context: "Khởi chạy kiểm thử Calamares offscreen trong chroot".to_string(),
            source: e,
        })?;

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut early_exit = None;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(st)) => {
                early_exit = Some(st);
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => break,
        }
    }
    if early_exit.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }

    let smoke_log = fs::read_to_string(log_tmp.path()).unwrap_or_default();
    if smoke_log.contains("ERROR: FATAL") {
        let fatal_tail: Vec<&str> = smoke_log
            .lines()
            .filter(|l| {
                let t = l.trim();
                t.contains("FATAL") || t.contains("yaml-cpp") || t.contains("ERROR:")
            })
            .take(8)
            .collect();
        return Err(CaramCtlError::CommandFailed {
            cmd: "QT_QPA_PLATFORM=offscreen calamares -d".to_string(),
            code: early_exit.and_then(|s| s.code()),
            detail: fatal_tail.join(" | "),
        });
    }
    if let Some(st) = early_exit {
        if !st.success() {
            let tail: Vec<&str> = smoke_log.lines().rev().take(8).collect();
            let ordered: Vec<&str> = tail.into_iter().rev().collect();
            return Err(CaramCtlError::CommandFailed {
                cmd: "QT_QPA_PLATFORM=offscreen calamares -d".to_string(),
                code: st.code(),
                detail: ordered.join(" | "),
            });
        }
    }
    Ok(())
}

fn is_pkg_installed_in_chroot(rootfs: &Path, pkg: &str) -> bool {
    let rootfs_s = rootfs.to_string_lossy();
    Command::new("chroot")
        .args([
            rootfs_s.as_ref(),
            "/usr/bin/dpkg-query",
            "-W",
            "-f=${Status}",
            pkg,
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout).contains("install ok installed")
        })
        .unwrap_or(false)
}

#[derive(Debug, Deserialize)]
struct LotusRelease {
    assets: Vec<LotusAsset>,
}

#[derive(Debug, Deserialize)]
struct LotusAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

fn sha256_bytes(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

fn write_file_sha256_sidecar(file_path: &Path) -> Result<(), CaramCtlError> {
    let mut f = fs::File::open(file_path).map_err(|e| CaramCtlError::Io {
        context: format!("Mở '{}' để băm SHA-256", file_path.display()),
        source: e,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = f.read(&mut buf).map_err(|e| CaramCtlError::Io {
            context: format!("Đọc '{}'", file_path.display()),
            source: e,
        })?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
        }
    }
    let digest = hex::encode(hasher.finalize());
    let file_name = file_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "CaramOS.iso".to_string());
    let sidecar = PathBuf::from(format!("{}.sha256", file_path.display()));
    let line = format!("{}  {}\n", digest, file_name);
    atomic_write_file(&sidecar, line.as_bytes())
}

fn install_fcitx5_lotus_in_chroot<W: Write>(rootfs: &Path, suite: &str, writer: &mut W) -> bool {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(180))
        .build();
    let rootfs_s = rootfs.to_string_lossy().to_string();

    if let Ok(key_resp) = agent
        .get("https://fcitx5-lotus.pages.dev/pubkey.gpg")
        .set("User-Agent", "caramos-ctl/0.1")
        .call()
    {
        let mut key_bytes = Vec::new();
        if key_resp.into_reader().read_to_end(&mut key_bytes).is_ok() {
            let tmp_asc = rootfs.join("tmp/fcitx5-lotus.asc");
            let list_path = rootfs.join("etc/apt/sources.list.d/fcitx5-lotus.list");
            let _ = fs::create_dir_all(rootfs.join("etc/apt/keyrings"));
            if atomic_write_file(&tmp_asc, &key_bytes).is_ok() {
                let dearmored = Command::new("chroot")
                    .args([
                        rootfs_s.as_str(),
                        "/usr/bin/gpg",
                        "--batch",
                        "--yes",
                        "--dearmor",
                        "-o",
                        "/etc/apt/keyrings/fcitx5-lotus.gpg",
                        "/tmp/fcitx5-lotus.asc",
                    ])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                let _ = fs::remove_file(&tmp_asc);
                if dearmored {
                    let repo_line = format!(
                        "deb [arch=amd64 signed-by=/etc/apt/keyrings/fcitx5-lotus.gpg] https://fcitx5-lotus.pages.dev/apt/{s} {s} main\n",
                        s = suite
                    );
                    if atomic_write_file(&list_path, repo_line.as_bytes()).is_ok() {
                        let upd_ok = Command::new("chroot")
                            .args([rootfs_s.as_str(), "/usr/bin/apt-get", "update"])
                            .env("DEBIAN_FRONTEND", "noninteractive")
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .map(|s| s.success())
                            .unwrap_or(false);
                        if upd_ok {
                            let _ = Command::new("chroot")
                                .args([
                                    rootfs_s.as_str(),
                                    "/usr/bin/apt-get",
                                    "install",
                                    "-y",
                                    "--no-install-recommends",
                                    "fcitx5-lotus",
                                ])
                                .env("DEBIAN_FRONTEND", "noninteractive")
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .status();
                        }
                        if is_pkg_installed_in_chroot(rootfs, "fcitx5-lotus") {
                            let _ = writeln!(
                                writer,
                                "  ✔ Đã cài Fcitx5 Lotus từ kho APT chính thức ({}).",
                                suite
                            );
                            return true;
                        }
                        let _ = fs::remove_file(&list_path);
                    }
                }
            }
        }
    }

    let api = "https://api.github.com/repos/LotusInputMethod/fcitx5-lotus/releases/latest";
    if let Ok(resp) = agent
        .get(api)
        .set("User-Agent", "caramos-ctl/0.1")
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        if let Ok(rel) = resp.into_json::<LotusRelease>() {
            let picked = rel
                .assets
                .iter()
                .find(|a| {
                    let l = a.name.to_ascii_lowercase();
                    l.ends_with(".deb")
                        && l.contains("amd64")
                        && l.contains(suite)
                        && !l.contains("dbgsym")
                })
                .or_else(|| {
                    rel.assets.iter().find(|a| {
                        let l = a.name.to_ascii_lowercase();
                        l.ends_with(".deb")
                            && l.contains("amd64")
                            && l.contains("debian")
                            && !l.contains("dbgsym")
                    })
                });
            if let Some(asset) = picked {
                let tmp_deb = rootfs.join("tmp/fcitx5-lotus.deb");
                if let Ok(dl) = agent
                    .get(&asset.browser_download_url)
                    .set("User-Agent", "caramos-ctl/0.1")
                    .call()
                {
                    let mut data = Vec::new();
                    if dl.into_reader().read_to_end(&mut data).is_ok() {
                        let digest_ok = asset
                            .digest
                            .as_deref()
                            .and_then(|d| d.trim().strip_prefix("sha256:"))
                            .map(|exp| sha256_bytes(&data) == exp.to_ascii_lowercase())
                            .unwrap_or(true);
                        if digest_ok && atomic_write_file(&tmp_deb, &data).is_ok() {
                            let _ = Command::new("chroot")
                                .args([rootfs_s.as_str(), "/usr/bin/apt-get", "update"])
                                .env("DEBIAN_FRONTEND", "noninteractive")
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .status();
                            let _ = Command::new("chroot")
                                .args([
                                    rootfs_s.as_str(),
                                    "/usr/bin/apt-get",
                                    "install",
                                    "-y",
                                    "--no-install-recommends",
                                    "/tmp/fcitx5-lotus.deb",
                                ])
                                .env("DEBIAN_FRONTEND", "noninteractive")
                                .stdout(Stdio::null())
                                .stderr(Stdio::null())
                                .status();
                            let _ = fs::remove_file(&tmp_deb);
                            if is_pkg_installed_in_chroot(rootfs, "fcitx5-lotus") {
                                let _ =
                                    writeln!(writer, "  ✔ Đã cài Fcitx5 Lotus ({}).", asset.name);
                                return true;
                            }
                        }
                    }
                }
            }
        }
    }

    let _ = writeln!(
        writer,
        "  [WARN] Không cài được fcitx5-lotus cho {}; dùng fcitx5-bamboo mặc định.",
        suite
    );
    false
}

fn pick_ghostty_deb_asset<'a>(
    assets: &'a [LotusAsset],
    suite: &str,
    arch: &str,
) -> Option<&'a LotusAsset> {
    let suite_l = suite.to_ascii_lowercase();
    let arch_l = arch.to_ascii_lowercase();
    assets
        .iter()
        .find(|a| {
            let l = a.name.to_ascii_lowercase();
            l.ends_with(".deb")
                && !l.contains("dbgsym")
                && l.contains(&arch_l)
                && l.contains(&suite_l)
        })
        .or_else(|| {
            assets.iter().find(|a| {
                let l = a.name.to_ascii_lowercase();
                l.ends_with(".deb")
                    && !l.contains("dbgsym")
                    && l.contains(&arch_l)
                    && l.contains("debian")
            })
        })
}

fn install_ghostty_in_chroot<W: Write>(
    rootfs: &Path,
    suite: &str,
    arch: &str,
    writer: &mut W,
) -> Result<(), CaramCtlError> {
    let rootfs_s = rootfs.to_string_lossy().to_string();
    if !is_pkg_installed_in_chroot(rootfs, "ghostty") {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(20))
            .timeout_read(Duration::from_secs(240))
            .build();
        let gh_token = env::var("GITHUB_TOKEN")
            .ok()
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty());

        let sources = [
            "https://api.github.com/repos/mkasberg/ghostty-ubuntu/releases/latest",
            "https://api.github.com/repos/dariogriffo/ghostty-debian/releases/latest",
        ];

        'repo_loop: for api in sources {
            let mut req = agent
                .get(api)
                .set("User-Agent", "caramos-ctl/0.1")
                .set("Accept", "application/vnd.github+json");
            if let Some(ref tok) = gh_token {
                req = req.set("Authorization", &format!("Bearer {}", tok));
            }
            let Ok(resp) = req.call() else {
                continue;
            };
            let Ok(rel) = resp.into_json::<LotusRelease>() else {
                continue;
            };
            let Some(asset) = pick_ghostty_deb_asset(&rel.assets, suite, arch) else {
                continue;
            };
            let mut dl_req = agent
                .get(&asset.browser_download_url)
                .set("User-Agent", "caramos-ctl/0.1");
            if let Some(ref tok) = gh_token {
                dl_req = dl_req.set("Authorization", &format!("Bearer {}", tok));
            }
            let Ok(dl) = dl_req.call() else {
                continue;
            };
            let mut data = Vec::new();
            if dl.into_reader().read_to_end(&mut data).is_err() || data.is_empty() {
                continue;
            }
            let digest_ok = asset
                .digest
                .as_deref()
                .and_then(|d| d.trim().strip_prefix("sha256:"))
                .map(|exp| sha256_bytes(&data) == exp.to_ascii_lowercase())
                .unwrap_or(true);
            if !digest_ok {
                let _ = writeln!(
                    writer,
                    "  [WARN] Sai chữ ký SHA-256 khi tải {}, thử nguồn dự phòng...",
                    asset.name
                );
                continue;
            }
            let tmp_deb = rootfs.join("tmp/ghostty.deb");
            if atomic_write_file(&tmp_deb, &data).is_err() {
                continue;
            }
            let _ = Command::new("chroot")
                .args([
                    rootfs_s.as_str(),
                    "/usr/bin/apt-get",
                    "install",
                    "-y",
                    "--no-install-recommends",
                    "/tmp/ghostty.deb",
                ])
                .env("DEBIAN_FRONTEND", "noninteractive")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = fs::remove_file(&tmp_deb);
            if is_pkg_installed_in_chroot(rootfs, "ghostty") {
                let _ = writeln!(
                    writer,
                    "  ✔ Đã cài đặt Ghostty Terminal ({}) thay thế hoàn toàn GNOME Terminal.",
                    asset.name
                );
                break 'repo_loop;
            }
        }
    }

    if !rootfs.join("usr/bin/ghostty").is_file() {
        if rootfs.join("usr/bin/kgx").is_file() || rootfs.join("usr/bin/xfce4-terminal").is_file() {
            let _ = writeln!(
                writer,
                "  [WARN] Không tải được Ghostty .deb cho Debian {} ({}); giữ Terminal hệ thống (kgx/xfce4-terminal) ổn định.",
                suite, arch
            );
            return Ok(());
        }
        return Err(CaramCtlError::CommandFailed {
            cmd: "install ghostty".to_string(),
            code: Some(1),
            detail: format!(
                "Không cài được gói Ghostty .deb cho Debian {} ({}) từ GitHub Releases",
                suite, arch
            ),
        });
    }

    let ldd_out = Command::new("chroot")
        .args([rootfs_s.as_str(), "/usr/bin/ldd", "/usr/bin/ghostty"])
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| CaramCtlError::Io {
            context: "Kiểm tra ldd cho /usr/bin/ghostty".to_string(),
            source: e,
        })?;
    let ldd_txt = String::from_utf8_lossy(&ldd_out.stdout);
    if !ldd_out.status.success() || ldd_txt.contains("not found") {
        let missing: Vec<&str> = ldd_txt
            .lines()
            .filter(|l| l.contains("not found"))
            .collect();
        return Err(CaramCtlError::CommandFailed {
            cmd: "ldd /usr/bin/ghostty".to_string(),
            code: ldd_out.status.code(),
            detail: format!("Thiếu thư viện chạy cho Ghostty: {}", missing.join(" | ")),
        });
    }
    Ok(())
}

pub(crate) fn patch_ghostty_desktop_entry(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().saturating_add(64));
    let mut saw_dbus = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("DBusActivatable=") {
            out.push_str("DBusActivatable=false\n");
            saw_dbus = true;
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Exec=") {
            let trimmed_rest = rest.trim();
            if trimmed_rest == "ghostty" || trimmed_rest == "/usr/bin/ghostty" {
                out.push_str("Exec=/usr/local/bin/caramos-terminal\n");
                continue;
            }
            if let Some(args) = trimmed_rest
                .strip_prefix("/usr/bin/ghostty ")
                .or_else(|| trimmed_rest.strip_prefix("ghostty "))
            {
                out.push_str("Exec=/usr/local/bin/caramos-terminal ");
                out.push_str(args.trim());
                out.push('\n');
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    if !saw_dbus && out.contains("[Desktop Entry]") {
        out = out.replacen(
            "[Desktop Entry]\n",
            "[Desktop Entry]\nDBusActivatable=false\n",
            1,
        );
    }
    out
}

fn configure_ghostty_terminal(rootfs: &Path) -> Result<(), CaramCtlError> {
    let ghostty_cfg = r##"# CaramOS — Cấu hình mặc định cho Ghostty Terminal (Debian 13)
window-width = 110
window-height = 28
window-padding-x = 12
window-padding-y = 10
font-family = DejaVu Sans Mono
font-size = 11
background = #1e2124
foreground = #f2efe9
cursor-color = #f59f22
selection-background = #2f7048
selection-foreground = #ffffff
gtk-titlebar = true
gtk-single-instance = false
confirm-close-surface = false
mouse-hide-while-typing = true
"##;
    for rel in ["etc/skel/.config/ghostty/config", "etc/xdg/ghostty/config"] {
        atomic_write_file(&rootfs.join(rel), ghostty_cfg.as_bytes())?;
    }

    // Cấu hình xfce4-terminal đồng bộ màu sắc CaramOS cho máy CPU/iGPU đời cũ (không cần OpenGL 4.3)
    let xfce_term_cfg = r##"[Configuration]
FontName=DejaVu Sans Mono 11
FontUseSystem=FALSE
MiscDefaultGeometry=110x28
MiscMenubarDefault=FALSE
MiscBordersDefault=TRUE
MiscCursorBlinks=FALSE
MiscConfirmClose=FALSE
ScrollingOnOutput=FALSE
ColorForeground=#f2efe9
ColorBackground=#1e2124
ColorCursor=#f59f22
ColorSelection=#ffffff
ColorSelectionBackground=#2f7048
ColorSelectionUseDefault=FALSE
ColorUseTheme=FALSE
"##;
    for rel in [
        "etc/skel/.config/xfce4/terminal/terminalrc",
        "etc/xdg/xfce4/terminal/terminalrc",
    ] {
        atomic_write_file(&rootfs.join(rel), xfce_term_cfg.as_bytes())?;
    }

    // Thay wrapper shell cũ bằng symlink đa-lệnh thuần Rust (`caramos-terminal -> caramos-ui`)
    let term_link = rootfs.join("usr/local/bin/caramos-terminal");
    if let Some(parent) = term_link.parent() {
        fs::create_dir_all(parent).map_err(|e| CaramCtlError::Io {
            context: format!("Tạo '{}'", parent.display()),
            source: e,
        })?;
    }
    let _ = fs::remove_file(&term_link);
    #[cfg(unix)]
    symlink("caramos-ui", &term_link).map_err(|e| CaramCtlError::Io {
        context: format!("Tạo liên kết thuần Rust '{}'", term_link.display()),
        source: e,
    })?;
    #[cfg(not(unix))]
    atomic_write_file_mode(
        &term_link,
        b"#!/bin/sh\nexec /usr/local/bin/caramos-ui launch-terminal \"$@\"\n",
        0o755,
    )?;

    let _ = fs::remove_file(rootfs.join("usr/share/applications/org.gnome.Terminal.desktop"));
    let ghostty_desktop = rootfs.join("usr/share/applications/com.mitchellh.ghostty.desktop");
    let has_ghostty_desktop = if let Ok(raw) = fs::read_to_string(&ghostty_desktop) {
        let patched = patch_ghostty_desktop_entry(&raw);
        atomic_write_file_mode(&ghostty_desktop, patched.as_bytes(), 0o644)?;
        true
    } else {
        false
    };

    // Tránh trùng 2 biểu tượng Terminal trong menu ứng dụng: nếu đã có Ghostty desktop entry trỏ qua
    // caramos-terminal (tự fallback xfce4-terminal khi iGPU cũ), ẩn xfce4-terminal.desktop khỏi menu.
    let xfce_desktop = rootfs.join("usr/share/applications/xfce4-terminal.desktop");
    if let Ok(raw) = fs::read_to_string(&xfce_desktop) {
        if has_ghostty_desktop {
            let mut updated = String::with_capacity(raw.len().saturating_add(32));
            let mut saw_nodisplay = false;
            for line in raw.lines() {
                if line.trim().starts_with("NoDisplay=") {
                    updated.push_str("NoDisplay=true\n");
                    saw_nodisplay = true;
                } else {
                    updated.push_str(line);
                    updated.push('\n');
                }
            }
            if !saw_nodisplay && updated.contains("[Desktop Entry]") {
                updated =
                    updated.replacen("[Desktop Entry]\n", "[Desktop Entry]\nNoDisplay=true\n", 1);
            }
            atomic_write_file_mode(&xfce_desktop, updated.as_bytes(), 0o644)?;
        } else {
            let updated = raw.replace(
                "Exec=xfce4-terminal",
                "Exec=/usr/local/bin/caramos-terminal",
            );
            atomic_write_file_mode(&xfce_desktop, updated.as_bytes(), 0o644)?;
        }
    }

    // Bảo đảm mọi người dùng mới tạo qua Calamares đều tự nạp script tắt Telex cho terminal & sudo
    let skel_bashrc = rootfs.join("etc/skel/.bashrc");
    let guard_snippet = "\n# CaramOS: tắt Telex trong terminal khi gõ mật khẩu sudo\nif [ -f /etc/profile.d/caramos-terminal-sudo.sh ]; then\n    . /etc/profile.d/caramos-terminal-sudo.sh\nfi\n";
    let cur_bashrc = fs::read_to_string(&skel_bashrc).unwrap_or_default();
    if !cur_bashrc.contains("caramos-terminal-sudo.sh") {
        let mut next = cur_bashrc;
        next.push_str(guard_snippet);
        atomic_write_file(&skel_bashrc, next.as_bytes())?;
    }
    Ok(())
}

fn stage_and_collect_extra_debs(
    rootfs: &Path,
    explicit_debs: &[PathBuf],
    edition: Edition,
) -> Result<Vec<PathBuf>, CaramCtlError> {
    let cache_dir = rootfs.join("var/cache/caramos-debs");
    if !explicit_debs.is_empty() || edition.is_graphical() {
        fs::create_dir_all(&cache_dir).map_err(|e| CaramCtlError::Io {
            context: format!("Tạo '{}'", cache_dir.display()),
            source: e,
        })?;
    }

    let mut seen_names = std::collections::HashSet::new();
    let mut staged = Vec::new();

    for deb in explicit_debs {
        if !deb.is_file() {
            return Err(CaramCtlError::InvalidConfig(format!(
                "Gói --extra-deb không tồn tại: '{}'",
                deb.display()
            )));
        }
        if let Some(name) = deb.file_name() {
            let key = name.to_string_lossy().to_string();
            if seen_names.insert(key) {
                let cached = cache_dir.join(name);
                fs::copy(deb, &cached).map_err(|e| CaramCtlError::Io {
                    context: format!("Sao chép gói '{}' vào cache", deb.display()),
                    source: e,
                })?;
                staged.push(cached);
            }
        }
    }

    if !edition.is_graphical() {
        return Ok(staged);
    }

    let capt_dir = Path::new("packages/printer-driver-captdriver");
    if capt_dir.is_dir() {
        for entry in WalkDir::new(capt_dir)
            .max_depth(3)
            .into_iter()
            .filter_map(Result::ok)
        {
            if entry.file_type().is_file()
                && entry.path().extension().and_then(|e| e.to_str()) == Some("deb")
                && !entry.file_name().to_string_lossy().contains("dbgsym")
            {
                if let Some(name) = entry.path().file_name() {
                    let key = name.to_string_lossy().to_string();
                    if seen_names.insert(key) {
                        let cached = cache_dir.join(name);
                        if fs::copy(entry.path(), &cached).is_ok() {
                            staged.push(cached);
                        }
                    }
                }
            }
        }
    }

    Ok(staged)
}

fn install_staged_extra_debs<W: Write>(
    rootfs: &Path,
    staged_debs: &[PathBuf],
    writer: &mut W,
) -> Result<(), CaramCtlError> {
    if staged_debs.is_empty() {
        return Ok(());
    }
    let rootfs_s = rootfs.to_string_lossy().to_string();
    for cached in staged_debs {
        let Some(name) = cached.file_name() else {
            continue;
        };
        let dst = rootfs.join("tmp").join(name);
        fs::copy(cached, &dst).map_err(|e| CaramCtlError::Io {
            context: format!("Chép '{}' vào /tmp chroot", cached.display()),
            source: e,
        })?;
        let guest_deb = format!("/tmp/{}", name.to_string_lossy());
        let out = Command::new("chroot")
            .args([
                rootfs_s.as_str(),
                "/usr/bin/apt-get",
                "-o",
                "DPkg::Lock::Timeout=120",
                "install",
                "-y",
                "--no-install-recommends",
                &guest_deb,
            ])
            .env("DEBIAN_FRONTEND", "noninteractive")
            .output()
            .map_err(|e| CaramCtlError::Io {
                context: format!("Chạy chroot apt-get install {}", guest_deb),
                source: e,
            })?;
        let _ = fs::remove_file(&dst);
        if !out.status.success() {
            return Err(CaramCtlError::CommandFailed {
                cmd: format!("apt-get install {}", name.to_string_lossy()),
                code: out.status.code(),
                detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
            });
        }
        let _ = writeln!(
            writer,
            "  ✔ Đã cài đặt gói bổ sung ({}).",
            name.to_string_lossy()
        );
    }
    Ok(())
}

fn write_fcitx5_profile_and_config(
    rootfs: &Path,
    lotus_installed: bool,
) -> Result<(), CaramCtlError> {
    let im_name = if lotus_installed { "lotus" } else { "bamboo" };
    let skel_fcitx = rootfs.join("etc/skel/.config/fcitx5");
    // Bố cục bàn phím đứng trước Lotus để phiên đăng nhập mới gõ tiếng Việt ngay ("V" trên khay)
    let profile = format!(
        "[Groups/0]\nName=Default\nDefault Layout=us\nDefaultIM={im}\n\n\
         [Groups/0/Items/0]\nName=keyboard-us\nLayout=\n\n\
         [Groups/0/Items/1]\nName={im}\nLayout=\n\n\
         [GroupOrder]\n0=Default\n",
        im = im_name
    );
    atomic_write_file(&skel_fcitx.join("profile"), profile.as_bytes())?;

    let config = r##"[Hotkey]
EnumerateWithTriggerKeys=True
EnumerateForwardKeys=
EnumerateBackwardKeys=
EnumerateSkipFirst=False

[Hotkey/TriggerKeys]
0=Control+Shift_L
1=Control+Shift_R

[Behavior]
ActiveByDefault=True
ShareInputState=Program
PreeditEnabledByDefault=True
ShowInputMethodInformation=True
ShowInputMethodInformationWhenFocusIn=False
CompactInputMethodInformation=True
ShowFirstInputMethodInformation=True
DefaultPageSize=5
"##;
    atomic_write_file(&skel_fcitx.join("config"), config.as_bytes())?;

    // Bảo toàn cấu hình Lotus chuẩn CaramOS (Telex + phím ` dưới Esc mở menu chế độ)
    let lotus_conf_path = skel_fcitx.join("conf/lotus.conf");
    if !lotus_conf_path.is_file() {
        let lotus_conf = r##"# CaramOS defaults for Lotus.
InputMethod="Telex"
Mode="Preedit"
OutputCharset="Unicode"
ModeMenuKey="grave"
ShowModePreedit=True
"##;
        atomic_write_file(&lotus_conf_path, lotus_conf.as_bytes())?;
    }

    let uinput_rule =
        "KERNEL==\"uinput\", MODE=\"0660\", GROUP=\"input\", OPTIONS+=\"static_node=uinput\"\n";
    atomic_write_file(
        &rootfs.join("etc/udev/rules.d/99-caramos-uinput.rules"),
        uinput_rule.as_bytes(),
    )?;
    atomic_write_file(&rootfs.join("etc/modules-load.d/uinput.conf"), b"uinput\n")?;

    let lotus_dropin = r##"[Unit]
After=live-config.service systemd-sysusers.service systemd-udevd.service
StartLimitIntervalSec=0

[Service]
Restart=on-failure
RestartSec=2
TimeoutStartSec=90
"##;
    atomic_write_file(
        &rootfs
            .join("etc/systemd/system/fcitx5-lotus-server@.service.d/10-caramos-boot-order.conf"),
        lotus_dropin.as_bytes(),
    )?;

    // Xóa bản sao autostart trùng lặp nếu đã có org.fcitx.Fcitx5.desktop chuẩn
    if rootfs
        .join("etc/xdg/autostart/org.fcitx.Fcitx5.desktop")
        .is_file()
    {
        let _ = fs::remove_file(rootfs.join("etc/xdg/autostart/caramos-fcitx5.desktop"));
    } else {
        let autostart = r##"[Desktop Entry]
Type=Application
Name=Fcitx 5
Exec=/usr/bin/fcitx5 -d --replace
X-GNOME-Autostart-enabled=true
NoDisplay=true
OnlyShowIn=GNOME;XFCE;X-Cinnamon;
"##;
        atomic_write_file(
            &rootfs.join("etc/xdg/autostart/org.fcitx.Fcitx5.desktop"),
            autostart.as_bytes(),
        )?;
    }

    Ok(())
}

fn render_caramos_fastfetch_logo(version: &str) -> String {
    const W: usize = 30;
    const H: usize = 30;
    const GOLD: (u8, u8, u8) = (245, 166, 35);
    const WHITE: (u8, u8, u8) = (255, 255, 255);

    let sample = |px: usize, py: usize| -> Option<(u8, u8, u8)> {
        let u = ((px as f32 + 0.5) / (W as f32)) * 2.0 - 1.0;
        let v = ((py as f32 + 0.5) / (H as f32)) * 2.0 - 1.0;
        let r = u.hypot(v);
        if r > 0.94 {
            return None;
        }
        let theta = v.atan2(u) + std::f32::consts::FRAC_PI_2;
        let petal = ((5.0 * theta).cos() * 0.5 + 0.5).powf(1.35);
        let star_r = 0.25 + 0.50 * petal;
        if r <= star_r && r >= 0.08 {
            Some(WHITE)
        } else {
            Some(GOLD)
        }
    };

    let mut out = String::new();
    for row in 0..(H / 2) {
        for col in 0..W {
            match (sample(col, row * 2), sample(col, row * 2 + 1)) {
                (None, None) => out.push_str("\x1b[0m "),
                (Some((r, g, b)), None) => {
                    out.push_str(&format!("\x1b[0;38;2;{};{};{}m▀", r, g, b))
                }
                (None, Some((r, g, b))) => {
                    out.push_str(&format!("\x1b[0;38;2;{};{};{}m▄", r, g, b))
                }
                (Some(t), Some(b)) if t == b => {
                    out.push_str(&format!("\x1b[0;38;2;{};{};{}m█", t.0, t.1, t.2))
                }
                (Some(t), Some(b)) => out.push_str(&format!(
                    "\x1b[38;2;{};{};{};48;2;{};{};{}m▀",
                    t.0, t.1, t.2, b.0, b.1, b.2
                )),
            }
        }
        out.push_str("\x1b[0m\n");
    }
    out.push_str(&format!(
        "\x1b[1;38;2;245;166;35m        CaramOS {}\x1b[0m\n",
        version
    ));
    out
}

fn configure_fastfetch_caramos_logo(rootfs: &Path, version: &str) -> Result<(), CaramCtlError> {
    let official_ansi = rootfs.join("usr/share/caramos/ascii-logo-color.ansi");
    let logo_ansi = if let Ok(raw) = fs::read_to_string(&official_ansi) {
        if raw.trim().is_empty() {
            render_caramos_fastfetch_logo(version)
        } else {
            raw
        }
    } else {
        render_caramos_fastfetch_logo(version)
    };

    let fastfetch_cfg = r##"{
  "$schema": "https://github.com/fastfetch-cli/fastfetch/raw/dev/doc/json_schema.json",
  "logo": {
    "type": "file-raw",
    "source": "/usr/share/fastfetch/logos/caramos.txt",
    "padding": { "top": 1, "left": 1, "right": 2 }
  },
  "display": {
    "disableLinewrap": true,
    "separator": ": ",
    "color": { "keys": "yellow", "title": "green" }
  },
  "modules": [
    "title",
    "separator",
    "os",
    "host",
    "kernel",
    "uptime",
    "packages",
    "shell",
    "display",
    "de",
    "wm",
    "theme",
    "icons",
    "font",
    "terminal",
    "cpu",
    "gpu",
    "memory",
    "swap",
    "disk",
    "localip",
    "battery",
    "locale",
    "break",
    "colors"
  ]
}
"##;
    atomic_write_file(
        &rootfs.join("usr/share/fastfetch/logos/caramos.txt"),
        logo_ansi.as_bytes(),
    )?;
    for rel in [
        "etc/fastfetch/config.jsonc",
        "etc/xdg/fastfetch/config.jsonc",
        "etc/skel/.config/fastfetch/config.jsonc",
    ] {
        atomic_write_file(&rootfs.join(rel), fastfetch_cfg.as_bytes())?;
    }

    // Tạo symlink `neofetch -> /usr/bin/fastfetch` (không qua /bin/sh) để người dùng quen lệnh cũ vẫn thấy logo khế vàng
    let neofetch_link = rootfs.join("usr/local/bin/neofetch");
    if let Some(parent) = neofetch_link.parent() {
        fs::create_dir_all(parent).map_err(|e| CaramCtlError::Io {
            context: format!("Tạo thư mục '{}'", parent.display()),
            source: e,
        })?;
    }
    let _ = fs::remove_file(&neofetch_link);
    #[cfg(unix)]
    std::os::unix::fs::symlink("/usr/bin/fastfetch", &neofetch_link).map_err(|e| {
        CaramCtlError::Io {
            context: format!("Tạo liên kết neofetch '{}'", neofetch_link.display()),
            source: e,
        }
    })?;
    Ok(())
}

fn configure_calamares_post_install(rootfs: &Path, version: &str) -> Result<(), CaramCtlError> {
    let install_desktop = format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\n\
         Name=Cài đặt CaramOS {v}\n\
         Comment=Cài đặt CaramOS {v} (Debian 13) lên ổ cứng\n\
         Exec=/usr/local/bin/caramos-ui launch-installer\n\
         Icon=calamares\n\
         Terminal=false\nCategories=System;\nStartupNotify=true\nStartupWMClass=calamares\n",
        v = version
    );
    atomic_write_file_mode(
        &rootfs.join("usr/share/applications/install-caramos.desktop"),
        install_desktop.as_bytes(),
        0o644,
    )?;
    for rel_dir in ["etc/skel/Desktop", "etc/skel/Màn hình nền"] {
        atomic_write_file_mode(
            &rootfs.join(rel_dir).join("install-caramos.desktop"),
            install_desktop.as_bytes(),
            0o755,
        )?;
    }

    let shellprocess = r##"---
dontChroot: false
timeout: 180
script:
  - "-/usr/local/bin/caramos-ui post-install"
"##;
    atomic_write_file(
        &rootfs.join("etc/calamares/modules/shellprocess-caramos.conf"),
        shellprocess.as_bytes(),
    )?;
    Ok(())
}

fn enable_locales_in_locale_gen(existing: &str, required: &[&str]) -> String {
    let mut satisfied: Vec<bool> = vec![false; required.len()];
    let mut out = String::with_capacity(existing.len().saturating_add(128));
    for line in existing.lines() {
        let trimmed = line.trim();
        let (is_commented, body) = if let Some(rest) = trimmed.strip_prefix('#') {
            (true, rest.trim())
        } else {
            (false, trimmed)
        };
        if let Some(idx) = required.iter().position(|&req| req == body) {
            if let Some(flag) = satisfied.get_mut(idx) {
                *flag = true;
            }
            if is_commented {
                out.push_str(body);
                out.push('\n');
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    for (idx, &req) in required.iter().enumerate() {
        if !satisfied.get(idx).copied().unwrap_or(false) {
            out.push_str(req);
            out.push('\n');
        }
    }
    out
}

fn pick_existing_theme(base: &Path, candidates: &[&str], marker: &str) -> String {
    for &name in candidates {
        if base.join(name).join(marker).exists() {
            return name.to_string();
        }
    }
    candidates.last().copied().unwrap_or("Arc").to_string()
}

fn boot_version_sort_key(path: &Path, prefix: &str) -> Vec<(u64, String)> {
    let fname = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    let ver = fname.strip_prefix(prefix).unwrap_or(fname);
    ver.split(['.', '-', '_', '+'])
        .map(|part| (part.parse::<u64>().unwrap_or(0), part.to_string()))
        .collect()
}

fn find_latest_boot_file(boot_dir: &Path, prefix: &str) -> Result<PathBuf, CaramCtlError> {
    let mut matches: Vec<PathBuf> = fs::read_dir(boot_dir)
        .map_err(|e| CaramCtlError::Io {
            context: format!("Đọc '{}'", boot_dir.display()),
            source: e,
        })?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| n.starts_with(prefix))
                    .unwrap_or(false)
        })
        .collect();
    matches.sort_by_key(|p| boot_version_sort_key(p, prefix));
    matches.pop().ok_or_else(|| {
        CaramCtlError::InvalidConfig(format!(
            "Không tìm thấy '{}' trong '{}'",
            prefix,
            boot_dir.display()
        ))
    })
}

impl IsoBuildPipeline {
    fn new(config: BuildConfig) -> Self {
        let rootfs_dir = config.work_dir.join("rootfs");
        let iso_staging_dir = config.work_dir.join("iso");
        Self {
            config,
            rootfs_dir,
            iso_staging_dir,
        }
    }

    fn run<W: Write>(&self, writer: &mut W) -> Result<(), CaramCtlError> {
        let pkg_files = self.config.effective_packages_files();
        let packages = parse_packages_files(&pkg_files)?;
        fs::create_dir_all(&self.rootfs_dir).map_err(|e| CaramCtlError::Io {
            context: format!("Tạo '{}'", self.rootfs_dir.display()),
            source: e,
        })?;
        fs::create_dir_all(&self.iso_staging_dir).map_err(|e| CaramCtlError::Io {
            context: format!("Tạo '{}'", self.iso_staging_dir.display()),
            source: e,
        })?;

        let version = self.config.effective_version();
        let _ = writeln!(
            writer,
            "▶ [STAGE 1] Bootstrap CaramOS {} [{} / {}] — Debian {} ({}) với {} gói (dry_run={})",
            version,
            self.config.edition.display_name(),
            self.config.bootloader.as_str(),
            self.config.suite,
            self.config.arch,
            packages.len(),
            self.config.dry_run
        );

        if !self.config.dry_run {
            let keyring = self.config.keyring.clone().or_else(|| {
                let p = PathBuf::from("/usr/share/keyrings/debian-archive-keyring.gpg");
                p.is_file().then_some(p)
            });
            let mut mm_args = vec![
                "--variant=minbase".to_string(),
                format!("--arch={}", self.config.arch),
                "--components=main,contrib,non-free,non-free-firmware".to_string(),
                format!("--include={}", packages.join(",")),
            ];
            if let Some(kr) = keyring {
                mm_args.push(format!("--keyring={}", kr.display()));
            }
            mm_args.push(self.config.suite.clone());
            mm_args.push(self.rootfs_dir.to_string_lossy().to_string());
            mm_args.push(self.config.mirror.clone());
            let arg_refs: Vec<&str> = mm_args.iter().map(String::as_str).collect();
            run_cmd_checked("mmdebstrap", &arg_refs, "mmdebstrap")?;
        }

        self.configure_chroot_and_apply_overlay(writer)?;
        self.build_squashfs_and_iso(writer)?;
        Ok(())
    }

    fn configure_chroot_and_apply_overlay<W: Write>(
        &self,
        writer: &mut W,
    ) -> Result<(), CaramCtlError> {
        let version = self.config.effective_version();
        let channel = self.config.effective_channel();
        let _ = writeln!(
            writer,
            "▶ [STAGE 2] Áp overlay, nhị phân Rust, Fcitx5 Lotus & tài nguyên CaramOS {} ({})...",
            version, channel
        );

        if let Some(inc) = self.config.effective_includes_dir() {
            let count = copy_directory_tree_overlay(&inc, &self.rootfs_dir)?;
            let _ = writeln!(
                writer,
                "  ✔ Đã sao chép {} tệp nền tảng từ '{}'.",
                count,
                inc.display()
            );
        }
        if let Some(ed_inc) = self.config.effective_edition_includes_dir() {
            let count = copy_directory_tree_overlay(&ed_inc, &self.rootfs_dir)?;
            let _ = writeln!(
                writer,
                "  ✔ Đã sao chép {} tệp phiên bản '{}' từ '{}'.",
                count,
                self.config.edition.as_str(),
                ed_inc.display()
            );
        }
        for overlay in &self.config.extra_overlays {
            let count = copy_directory_tree_overlay(overlay, &self.rootfs_dir)?;
            let _ = writeln!(
                writer,
                "  ✔ Đã sao chép {} tệp từ overlay '{}'.",
                count,
                overlay.display()
            );
        }

        self.prune_mismatched_edition_overlay();

        let bin_dir = self.rootfs_dir.join("usr/local/bin");
        fs::create_dir_all(&bin_dir).map_err(|e| CaramCtlError::Io {
            context: format!("Tạo '{}'", bin_dir.display()),
            source: e,
        })?;
        for bin in &self.config.stage_bins {
            let Some(name) = bin.file_name() else {
                continue;
            };
            let dst = bin_dir.join(name);
            fs::copy(bin, &dst).map_err(|e| CaramCtlError::Io {
                context: format!("Chép '{}'", bin.display()),
                source: e,
            })?;
            #[cfg(unix)]
            {
                let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o755));
            }
        }

        self.write_os_release_and_identity(&version, &channel)?;
        self.configure_vietnamese_caramos_defaults()?;
        configure_fastfetch_caramos_logo(&self.rootfs_dir, &version)?;
        if self.config.edition.is_graphical() {
            configure_calamares_post_install(&self.rootfs_dir, &version)?;
        }
        let staged_debs = stage_and_collect_extra_debs(
            &self.rootfs_dir,
            &self.config.extra_debs,
            self.config.edition,
        )?;

        let lotus_installed = if !self.config.dry_run {
            let _mount_guard = ChrootMountGuard::activate(&self.rootfs_dir);
            let _policy_guard = ChrootPolicyRcGuard::activate(&self.rootfs_dir);
            let _dns_guard = ResolvConfGuard::activate(&self.rootfs_dir);

            verify_staged_binaries_in_chroot(&self.rootfs_dir, &self.config.stage_bins)?;
            let _ = writeln!(
                writer,
                "  ✔ Đã xác thực ABI & thực thi toàn bộ nhị phân Rust bên trong chroot Debian 13."
            );

            let _ = run_chroot_if_present(
                &self.rootfs_dir,
                "/usr/bin/apt-get",
                &["-o", "DPkg::Lock::Timeout=120", "update"],
                "apt-get update",
            );
            install_staged_extra_debs(&self.rootfs_dir, &staged_debs, writer)?;

            let ok = if self.config.edition.is_graphical() {
                let lotus_ok =
                    install_fcitx5_lotus_in_chroot(&self.rootfs_dir, &self.config.suite, writer);
                install_ghostty_in_chroot(
                    &self.rootfs_dir,
                    &self.config.suite,
                    &self.config.arch,
                    writer,
                )?;
                caramos_assets::install_caramos_desktop_assets(
                    &self.rootfs_dir,
                    self.config.edition,
                    &version,
                    writer,
                )?;
                let _ = run_chroot_if_present(
                    &self.rootfs_dir,
                    "/usr/bin/update-alternatives",
                    &[
                        "--install",
                        "/usr/bin/x-terminal-emulator",
                        "x-terminal-emulator",
                        "/usr/local/bin/caramos-terminal",
                        "70",
                    ],
                    "update-alternatives install caramos-terminal",
                );
                let _ = run_chroot_if_present(
                    &self.rootfs_dir,
                    "/usr/bin/update-alternatives",
                    &[
                        "--set",
                        "x-terminal-emulator",
                        "/usr/local/bin/caramos-terminal",
                    ],
                    "update-alternatives set caramos-terminal",
                );
                verify_calamares_in_chroot(&self.rootfs_dir)?;
                let _ = writeln!(
                    writer,
                    "  ✔ Đã xác thực Calamares (ldd, Qt6 offscreen, settings.conf & branding) trong chroot."
                );
                let _ = run_chroot_if_present(
                    &self.rootfs_dir,
                    "/usr/bin/flatpak",
                    &[
                        "remote-add",
                        "--if-not-exists",
                        "--system",
                        "flathub",
                        "https://dl.flathub.org/repo/flathub.flatpakrepo",
                    ],
                    "flatpak remote-add flathub",
                );
                run_chroot_if_present(&self.rootfs_dir, "/usr/bin/fc-cache", &["-f"], "fc-cache")?;
                lotus_ok
            } else {
                false
            };

            run_chroot_if_present(&self.rootfs_dir, "/usr/sbin/locale-gen", &[], "locale-gen")?;

            // Đảm bảo hook Đóng băng ổ đĩa Education có quyền thực thi trước khi đóng initramfs
            if self.config.edition == Edition::Education {
                for hook_rel in [
                    "etc/initramfs-tools/hooks/caramos-freeze",
                    "etc/initramfs-tools/scripts/init-bottom/caramos-freeze",
                ] {
                    let hp = self.rootfs_dir.join(hook_rel);
                    if hp.is_file() {
                        #[cfg(unix)]
                        {
                            let _ = fs::set_permissions(&hp, fs::Permissions::from_mode(0o755));
                        }
                    }
                }
            }

            // Cài đặt mặc định Plymouth CaramOS (chỉ trên các bản có đồ họa) và đóng vào initrd
            if self.config.edition.is_graphical() {
                let ply_default = self
                    .rootfs_dir
                    .join("usr/share/plymouth/themes/default.plymouth");
                if self
                    .rootfs_dir
                    .join("usr/share/plymouth/themes/caramos/caramos.plymouth")
                    .is_file()
                {
                    let _ = fs::remove_file(&ply_default);
                    #[cfg(unix)]
                    {
                        let _ = symlink(
                            "/usr/share/plymouth/themes/caramos/caramos.plymouth",
                            &ply_default,
                        );
                    }
                    let _ = run_chroot_if_present(
                        &self.rootfs_dir,
                        "/usr/sbin/plymouth-set-default-theme",
                        &["-R", "caramos"],
                        "plymouth-set-default-theme",
                    );
                }
            }
            ok
        } else {
            self.config.edition.is_graphical()
        };

        if self.config.edition.is_graphical() {
            write_fcitx5_profile_and_config(&self.rootfs_dir, lotus_installed)?;
            configure_ghostty_terminal(&self.rootfs_dir)?;
        }
        self.configure_edition_desktop()?;

        if !self.config.dry_run {
            let _mount_guard = ChrootMountGuard::activate(&self.rootfs_dir);
            let _policy_guard = ChrootPolicyRcGuard::activate(&self.rootfs_dir);

            if self.config.edition.is_graphical() {
                run_chroot_if_present(
                    &self.rootfs_dir,
                    "/usr/bin/dconf",
                    &["update"],
                    "dconf update",
                )?;
                // Gói gnome-shell-extension-arc-menu 65-2 trên Debian 13 đặt nhầm schema vào /usr/share/glib-2/schemas;
                // sao chép sang thư mục chuẩn để `gsettings` CLI và extension khác luôn nạp được.
                let arc_schema_src = self.rootfs_dir.join(
                    "usr/share/gnome-shell/extensions/arcmenu@arcmenu.com/schemas/org.gnome.shell.extensions.arcmenu.gschema.xml",
                );
                let arc_schema_dst = self.rootfs_dir.join(
                    "usr/share/glib-2.0/schemas/org.gnome.shell.extensions.arcmenu.gschema.xml",
                );
                if arc_schema_src.is_file() && !arc_schema_dst.exists() {
                    if let Some(parent) = arc_schema_dst.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::copy(&arc_schema_src, &arc_schema_dst);
                }
                run_chroot_if_present(
                    &self.rootfs_dir,
                    "/usr/bin/glib-compile-schemas",
                    &["/usr/share/glib-2.0/schemas"],
                    "glib-compile-schemas",
                )?;
                run_chroot_if_present(
                    &self.rootfs_dir,
                    "/usr/bin/update-desktop-database",
                    &["/usr/share/applications"],
                    "update-desktop-database",
                )?;
                for icon_dir in [
                    "/usr/share/icons/hicolor",
                    "/usr/share/icons/Tela-circle",
                    "/usr/share/icons/Tela-circle-light",
                    "/usr/share/icons/Tela-circle-dark",
                ] {
                    if self
                        .rootfs_dir
                        .join(icon_dir.trim_start_matches('/'))
                        .is_dir()
                    {
                        let _ = run_chroot_if_present(
                            &self.rootfs_dir,
                            "/usr/bin/gtk-update-icon-cache",
                            &["-f", "-t", icon_dir],
                            "gtk-update-icon-cache",
                        );
                    }
                }
                if lotus_installed {
                    let _ = run_chroot_if_present(
                        &self.rootfs_dir,
                        "/usr/bin/systemd-sysusers",
                        &[],
                        "systemd-sysusers",
                    );
                    let _ = run_chroot_if_present(
                        &self.rootfs_dir,
                        "/usr/sbin/groupadd",
                        &["-f", "lotus"],
                        "groupadd lotus",
                    );
                    let _ = run_chroot_if_present(
                        &self.rootfs_dir,
                        "/usr/bin/systemctl",
                        &["enable", "fcitx5-lotus-server@user.service"],
                        "enable fcitx5-lotus-server@user",
                    );
                }
            }

            let common_units: &[&str] = &[
                "live-config.service",
                "caramos-live-setup.service",
                "caramos-boot-success.timer",
                "NetworkManager.service",
                "systemd-timesyncd.service",
                "earlyoom.service",
                "caramos-apt-refresh.timer",
            ];
            let edition_units: &[&str] = match self.config.edition {
                Edition::Desktop => &[
                    "gdm3.service",
                    "upower.service",
                    "power-profiles-daemon.service",
                    "cups.service",
                    "avahi-daemon.service",
                    "bluetooth.service",
                    "spice-vdagentd.service",
                    "caramos-lotus-users.service",
                ],
                Edition::Education => &[
                    "lightdm.service",
                    "upower.service",
                    "power-profiles-daemon.service",
                    "cups.service",
                    "avahi-daemon.service",
                    "bluetooth.service",
                    "spice-vdagentd.service",
                    "caramos-lotus-users.service",
                ],
                Edition::Server => &[
                    "ssh.service",
                    "ufw.service",
                    "fail2ban.service",
                    "cockpit.socket",
                    "caramos-server-firstboot.service",
                ],
            };
            for unit in common_units.iter().chain(edition_units.iter()) {
                let _ = run_chroot_if_present(
                    &self.rootfs_dir,
                    "/usr/bin/systemctl",
                    &["enable", unit],
                    "systemctl enable",
                );
            }
            let _ = run_chroot_if_present(
                &self.rootfs_dir,
                "/usr/bin/apt-get",
                &["clean"],
                "apt-get clean",
            );
        }
        Ok(())
    }

    fn prune_mismatched_edition_overlay(&self) {
        // Loại bỏ tệp di sản Cinnamon không còn dùng trên 3 bản mới (GNOME / XFCE / Server)
        for rel in [
            "etc/dconf/db/local.d/00-caramos-theme",
            "etc/dconf/db/local.d/01-caramos-task17-panel",
            "etc/dconf/db/local.d/02-caramos-screenshot-keys",
            "etc/skel/.config/autostart/flameshot.desktop",
            "etc/xdg/xdg-cinnamon",
            "usr/share/cinnamon",
            "usr/share/cinnamon-background-properties",
            "usr/share/glib-2.0/schemas/99_caramos.gschema.override",
        ] {
            let p = self.rootfs_dir.join(rel);
            if p.is_dir() {
                let _ = fs::remove_dir_all(&p);
            } else if p.exists() {
                let _ = fs::remove_file(&p);
            }
        }
        match self.config.edition {
            Edition::Desktop => {
                for rel in [
                    "etc/lightdm",
                    "etc/profile.d/caramos-fcitx5.sh",
                    "usr/share/themes/Cinnamon-Delight",
                    "usr/share/themes/Cinnamon-Delight-Dark",
                ] {
                    let p = self.rootfs_dir.join(rel);
                    if p.is_dir() {
                        let _ = fs::remove_dir_all(&p);
                    } else if p.exists() {
                        let _ = fs::remove_file(&p);
                    }
                }
            }
            Edition::Education => {}
            Edition::Server => {
                for rel in [
                    "etc/lightdm",
                    "etc/gdm3",
                    "etc/dconf",
                    "etc/calamares",
                    "etc/skel/.face",
                    "etc/modules-load.d/i2c-dev.conf",
                    "etc/xdg/autostart",
                    "etc/xdg/fcitx5",
                    "etc/xdg/mimeapps.list",
                    "etc/profile.d/caramos-fcitx5.sh",
                    "usr/share/applications",
                    "usr/share/backgrounds",
                    "usr/share/caramos/templates",
                    "usr/share/cups",
                    "usr/share/glib-2.0",
                    "usr/share/gnome-background-properties",
                    "usr/share/gnome-shell",
                    "usr/share/icons/Tela-circle",
                    "usr/share/icons/hicolor",
                    "usr/share/pixmaps",
                    "usr/share/plymouth",
                    "usr/share/polkit-1",
                    "usr/share/themes",
                    "usr/lib/systemd/system/caramos-canon-capt-setup.service",
                    "usr/lib/systemd/system/caramos-lotus-users.service",
                    "usr/lib/systemd/user",
                    "usr/lib/udev/rules.d/71-caramos-capt-printers.rules",
                    "usr/lib/udev/rules.d/72-caramos-canon-capt.rules",
                    "usr/lib/udev/rules.d/90-caramos-backlight.rules",
                ] {
                    let p = self.rootfs_dir.join(rel);
                    if p.is_dir() {
                        let _ = fs::remove_dir_all(&p);
                    } else if p.exists() {
                        let _ = fs::remove_file(&p);
                    }
                }
            }
        }
    }

    fn write_os_release_and_identity(
        &self,
        version: &str,
        channel: &str,
    ) -> Result<(), CaramCtlError> {
        let edition_id = self.config.edition.as_str();
        let variant_label = self.config.edition.variant_label();
        let os_release = format!(
            "PRETTY_NAME=\"CaramOS {v} {var} (Debian 13 Trixie)\"\n\
             NAME=\"CaramOS\"\n\
             VERSION_ID=\"{v}\"\n\
             VERSION=\"{v} (Trixie)\"\n\
             VERSION_CODENAME={s}\n\
             VARIANT=\"{var}\"\n\
             VARIANT_ID={eid}\n\
             ID=caramos\n\
             ID_LIKE=debian\n\
             LOGO=caramos-logo\n\
             HOME_URL=\"https://caramos-debian.pages.dev\"\n\
             SUPPORT_URL=\"https://caramos-report.pages.dev\"\n\
             BUG_REPORT_URL=\"https://caramos-report.pages.dev\"\n",
            v = version,
            s = self.config.suite,
            var = variant_label,
            eid = edition_id,
        );
        // Chuẩn Debian 13: ghi tệp thật tại /usr/lib/os-release và trỏ symlink /etc/os-release -> ../usr/lib/os-release
        atomic_write_file(
            &self.rootfs_dir.join("usr/lib/os-release"),
            os_release.as_bytes(),
        )?;
        let etc_os = self.rootfs_dir.join("etc/os-release");
        let _ = fs::remove_file(&etc_os);
        #[cfg(unix)]
        {
            if let Some(parent) = etc_os.parent() {
                let _ = fs::create_dir_all(parent);
            }
            symlink("../usr/lib/os-release", &etc_os).map_err(|e| CaramCtlError::Io {
                context: "Tạo symlink /etc/os-release".to_string(),
                source: e,
            })?;
        }
        #[cfg(not(unix))]
        atomic_write_file(&etc_os, os_release.as_bytes())?;

        let lsb = format!(
            "DISTRIB_ID=CaramOS\nDISTRIB_RELEASE={v}\nDISTRIB_CODENAME={s}\n\
             DISTRIB_DESCRIPTION=\"CaramOS {v} {var} (Debian 13)\"\n",
            v = version,
            s = self.config.suite,
            var = variant_label,
        );
        atomic_write_file(&self.rootfs_dir.join("etc/lsb-release"), lsb.as_bytes())?;
        atomic_write_file(
            &self.rootfs_dir.join("etc/issue"),
            format!("CaramOS {} {} \\n \\l\n\n", version, variant_label).as_bytes(),
        )?;
        atomic_write_file(
            &self.rootfs_dir.join("etc/issue.net"),
            format!("CaramOS {} {}\n", version, variant_label).as_bytes(),
        )?;

        let ver_file = self.rootfs_dir.join("etc/caramos-version");
        atomic_write_file(&ver_file, format!("{}\n", version).as_bytes())?;
        let rel_file = self.rootfs_dir.join("etc/caramos-release");
        atomic_write_file(
            &rel_file,
            format!(
                "VERSION=\"{}\"\nCODENAME=\"{}\"\nEDITION=\"{}\"\nBOOTLOADER=\"{}\"\n",
                version,
                self.config.suite,
                edition_id,
                self.config.bootloader.as_str(),
            )
            .as_bytes(),
        )?;
        atomic_write_file(
            &self.rootfs_dir.join("etc/caramos-edition"),
            format!("{}\n", edition_id).as_bytes(),
        )?;
        atomic_write_file(
            &self.rootfs_dir.join("etc/caramos-bootloader"),
            format!("{}\n", self.config.bootloader.as_str()).as_bytes(),
        )?;
        let ch_file = self.rootfs_dir.join("etc/caramos-channel");
        atomic_write_file(&ch_file, format!("{}\n", channel).as_bytes())?;
        Ok(())
    }

    fn configure_vietnamese_caramos_defaults(&self) -> Result<(), CaramCtlError> {
        let etc = self.rootfs_dir.join("etc");
        let apt_sources = format!(
            "deb {mirror} {suite} main contrib non-free non-free-firmware\n\
             deb {mirror} {suite}-updates main contrib non-free non-free-firmware\n\
             deb http://security.debian.org/debian-security {suite}-security main contrib non-free non-free-firmware\n",
            mirror = self.config.mirror.trim_end_matches('/'),
            suite = self.config.suite,
        );
        atomic_write_file(&etc.join("apt/sources.list"), apt_sources.as_bytes())?;
        atomic_write_file(&etc.join("hostname"), b"caramos\n")?;
        atomic_write_file(
            &etc.join("hosts"),
            b"127.0.0.1 localhost\n127.0.1.1 caramos\n::1 localhost ip6-localhost ip6-loopback\n",
        )?;
        let live_conf = r##"LIVE_HOSTNAME="caramos"
LIVE_USERNAME="user"
LIVE_USER_FULLNAME="CaramOS Live"
LIVE_USER_DEFAULT_GROUPS="audio cdrom dip floppy video plugdev netdev bluetooth input lp sudo"
"##;
        atomic_write_file(&etc.join("live/config.conf"), live_conf.as_bytes())?;
        atomic_write_file(
            &etc.join("live/config.conf.d/10-caramos.conf"),
            live_conf.as_bytes(),
        )?;

        // LƯU Ý QUAN TRỌNG: `/bin/live-config` dùng dấu chấm (`. ${_SCRIPT}`) để source từng script!
        // Tuyệt đối KHÔNG dùng `exec` hay `exit` ở đây vì sẽ kết thúc sớm tiến trình `/bin/live-config`.
        let live_user_hook = br##"#!/bin/sh
Caramos_Live_User ()
{
    PATH="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin"
    export PATH
    /usr/local/bin/caramos-ui live-setup >>/run/caramos-live-setup.log 2>&1 || true
}
Caramos_Live_User
"##;
        atomic_write_file_mode(
            &self
                .rootfs_dir
                .join("usr/lib/live/config/0035-caramos-live-user"),
            live_user_hook,
            0o755,
        )?;

        // Dịch vụ systemd chặn trước AccountsService & Display Manager đảm bảo tài khoản `user` & autologin luôn sẵn sàng
        let live_setup_unit = r##"[Unit]
Description=CaramOS Live User & Autologin Setup
ConditionKernelCommandLine=boot=live
DefaultDependencies=no
After=local-fs.target systemd-remount-fs.service systemd-sysusers.service live-config.service
Before=accounts-daemon.service systemd-user-sessions.service display-manager.service gdm3.service lightdm.service getty@tty1.service
Wants=local-fs.target

[Service]
Type=oneshot
RemainAfterExit=yes
TimeoutStartSec=45
Environment=PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
ExecStart=/usr/local/bin/caramos-ui live-setup

[Install]
WantedBy=multi-user.target graphical.target
"##;
        atomic_write_file(
            &self
                .rootfs_dir
                .join("usr/lib/systemd/system/caramos-live-setup.service"),
            live_setup_unit.as_bytes(),
        )?;

        let dm_order = r##"[Unit]
After=live-config.service caramos-live-setup.service systemd-user-sessions.service plymouth-quit.service
"##;
        match self.config.edition {
            Edition::Desktop => {
                atomic_write_file(
                    &etc.join("systemd/system/gdm3.service.d/10-caramos-live-order.conf"),
                    dm_order.as_bytes(),
                )?;
                atomic_write_file(
                    &etc.join("X11/default-display-manager"),
                    b"/usr/sbin/gdm3\n",
                )?;
                #[cfg(unix)]
                {
                    let dm_link = etc.join("systemd/system/display-manager.service");
                    let _ = fs::remove_file(&dm_link);
                    if let Some(p) = dm_link.parent() {
                        let _ = fs::create_dir_all(p);
                    }
                    let _ = symlink("/lib/systemd/system/gdm3.service", &dm_link);
                }
            }
            Edition::Education => {
                atomic_write_file(
                    &etc.join("systemd/system/lightdm.service.d/10-caramos-live-order.conf"),
                    dm_order.as_bytes(),
                )?;
                atomic_write_file(
                    &etc.join("X11/default-display-manager"),
                    b"/usr/sbin/lightdm\n",
                )?;
                #[cfg(unix)]
                {
                    let dm_link = etc.join("systemd/system/display-manager.service");
                    let _ = fs::remove_file(&dm_link);
                    if let Some(p) = dm_link.parent() {
                        let _ = fs::create_dir_all(p);
                    }
                    let _ = symlink("/lib/systemd/system/lightdm.service", &dm_link);
                }
            }
            Edition::Server => {
                let _ = fs::remove_file(etc.join("X11/default-display-manager"));
                let _ = fs::remove_file(etc.join("systemd/system/display-manager.service"));
                #[cfg(unix)]
                {
                    let default_target = etc.join("systemd/system/default.target");
                    if let Some(p) = default_target.parent() {
                        let _ = fs::create_dir_all(p);
                    }
                    let _ = fs::remove_file(&default_target);
                    let _ = symlink("/lib/systemd/system/multi-user.target", &default_target);
                }
            }
        }
        #[cfg(unix)]
        {
            for target_wants in [
                "systemd/system/multi-user.target.wants",
                "systemd/system/graphical.target.wants",
            ] {
                let wants_dir = etc.join(target_wants);
                let _ = fs::create_dir_all(&wants_dir);
                let link_path = wants_dir.join("caramos-live-setup.service");
                let _ = fs::remove_file(&link_path);
                let _ = symlink(
                    "/usr/lib/systemd/system/caramos-live-setup.service",
                    &link_path,
                );
            }
        }

        // Giữ nguyên toàn bộ các dòng `# <locale>` của gói `locales` Debian để Calamares có thể mở bất kỳ ngôn ngữ nào,
        // đồng thời bật sẵn cả `vi_VN UTF-8` (tên chuẩn trong `/usr/share/i18n/SUPPORTED`), `vi_VN.UTF-8`, `en_US.UTF-8` và `C.UTF-8`.
        let locale_gen_path = etc.join("locale.gen");
        let existing_lg = fs::read_to_string(&locale_gen_path).unwrap_or_default();
        let updated_lg = enable_locales_in_locale_gen(
            &existing_lg,
            &[
                "vi_VN UTF-8",
                "vi_VN.UTF-8 UTF-8",
                "en_US.UTF-8 UTF-8",
                "C.UTF-8 UTF-8",
            ],
        );
        atomic_write_file(&locale_gen_path, updated_lg.as_bytes())?;
        atomic_write_file(
            &etc.join("default/locale"),
            b"LANG=vi_VN.UTF-8\nLANGUAGE=vi_VN:vi\n",
        )?;
        // Khóa bố cục bàn phím mặc định về `us` (gõ tiếng Việt luôn đi qua Fcitx5 Lotus Telex)
        atomic_write_file(
            &etc.join("default/keyboard"),
            b"XKBMODEL=\"pc105\"\nXKBLAYOUT=\"us\"\nXKBVARIANT=\"\"\nXKBOPTIONS=\"\"\nBACKSPACE=\"guess\"\n",
        )?;
        atomic_write_file(&etc.join("timezone"), b"Asia/Ho_Chi_Minh\n")?;
        if self.config.edition.is_graphical() {
            atomic_write_file(&etc.join("skel/.xinputrc"), b"run_im fcitx5\n")?;
            let im_env: &[u8] = if self.config.edition == Edition::Desktop {
                b"QT_IM_MODULE=fcitx\nXMODIFIERS=@im=fcitx\nCLUTTER_IM_MODULE=fcitx\nSDL_IM_MODULE=fcitx\nGLFW_IM_MODULE=ibus\n"
            } else {
                b"GTK_IM_MODULE=fcitx\nQT_IM_MODULE=fcitx\nXMODIFIERS=@im=fcitx\nCLUTTER_IM_MODULE=fcitx\nSDL_IM_MODULE=fcitx\nGLFW_IM_MODULE=ibus\n"
            };
            atomic_write_file(&etc.join("environment.d/60-fcitx5.conf"), im_env)?;
        }
        Ok(())
    }

    fn configure_edition_desktop(&self) -> Result<(), CaramCtlError> {
        let icons = self.rootfs_dir.join("usr/share/icons");
        let icon_theme = pick_existing_theme(
            &icons,
            &["Tela-circle-light", "Tela-circle", "Papirus"],
            "index.theme",
        );
        let cursor_theme = pick_existing_theme(
            &icons,
            &["Bibata-Modern-Classic", "breeze_cursors"],
            "cursors",
        );
        let (ui_font, title_font) = if self
            .rootfs_dir
            .join("usr/share/fonts/truetype/be-vietnam-pro")
            .is_dir()
        {
            ("Be Vietnam Pro 10", "Be Vietnam Pro Semi-Bold 10")
        } else {
            ("Noto Sans 10", "Noto Sans Semi-Bold 10")
        };

        let light_wp = if self
            .rootfs_dir
            .join("usr/share/backgrounds/caramos/03-sage-mist-2k.jpg")
            .is_file()
        {
            "file:///usr/share/backgrounds/caramos/03-sage-mist-2k.jpg"
        } else {
            "file:///usr/share/backgrounds/caramos/sage-mist.png"
        };
        let dark_wp = if self
            .rootfs_dir
            .join("usr/share/backgrounds/caramos/02-indigo-night-2k.jpg")
            .is_file()
        {
            "file:///usr/share/backgrounds/caramos/02-indigo-night-2k.jpg"
        } else {
            "file:///usr/share/backgrounds/caramos/indigo-night.png"
        };

        let _ = fs::remove_file(
            self.rootfs_dir
                .join("usr/share/glib-2.0/schemas/99-caramos-island.gschema.override"),
        );

        match self.config.edition {
            Edition::Desktop => {
                let dconf_gnome = format!(
                    "[org/gnome/desktop/interface]\n\
                     icon-theme='{icon}'\n\
                     cursor-theme='{cursor}'\n\
                     font-name='{font}'\n\
                     document-font-name='{font}'\n\
                     font-hinting='slight'\n\
                     font-antialiasing='grayscale'\n\
                     color-scheme='default'\n\
                     accent-color='green'\n\
                     clock-show-date=true\n\
                     clock-show-weekday=true\n\
                     clock-show-seconds=false\n\
                     clock-format='24h'\n\
                     enable-hot-corners=false\n\n\
                     [org/gnome/desktop/background]\n\
                     picture-uri='{lwp}'\n\
                     picture-uri-dark='{dwp}'\n\
                     picture-options='zoom'\n\n\
                     [org/gnome/desktop/screensaver]\n\
                     picture-uri='{dwp}'\n\
                     picture-options='zoom'\n\n\
                     [org/gnome/desktop/wm/preferences]\n\
                     titlebar-font='{title_font}'\n\
                     button-layout=':minimize,maximize,close'\n",
                    icon = icon_theme,
                    cursor = cursor_theme,
                    font = ui_font,
                    title_font = title_font,
                    lwp = light_wp,
                    dwp = dark_wp,
                );
                atomic_write_file(
                    &self
                        .rootfs_dir
                        .join("etc/dconf/db/local.d/99-caramos-gnome-defaults"),
                    dconf_gnome.as_bytes(),
                )?;
                // Tắt các dịch vụ lập chỉ mục tệp & tài khoản trực tuyến chạy nền tốn RAM trên GNOME Desktop
                // (Nautilus vẫn tìm tệp trực tiếp bình thường, Online Accounts vẫn hoạt động khi người dùng mở).
                let user_systemd_dir = self.rootfs_dir.join("etc/systemd/user");
                fs::create_dir_all(&user_systemd_dir).map_err(|e| CaramCtlError::Io {
                    context: format!("Tạo '{}'", user_systemd_dir.display()),
                    source: e,
                })?;
                for masked_unit in [
                    "localsearch-3.service",
                    "localsearch-control-3.service",
                    "localsearch-extract-3.service",
                    "localsearch-writeback-3.service",
                    "tracker-miner-fs-3.service",
                    "tracker-extract-3.service",
                    "gvfs-goa-volume-monitor.service",
                ] {
                    let link_path = user_systemd_dir.join(masked_unit);
                    let _ = fs::remove_file(&link_path);
                    #[cfg(unix)]
                    symlink("/dev/null", &link_path).map_err(|e| CaramCtlError::Io {
                        context: format!("Che dịch vụ nền '{}'", link_path.display()),
                        source: e,
                    })?;
                }
            }
            Edition::Education => {
                // Tắt các dịch vụ lập chỉ mục & volume monitor chạy nền tốn RAM trên Education (XFCE)
                let user_systemd_dir = self.rootfs_dir.join("etc/systemd/user");
                fs::create_dir_all(&user_systemd_dir).map_err(|e| CaramCtlError::Io {
                    context: format!("Tạo '{}'", user_systemd_dir.display()),
                    source: e,
                })?;
                for masked_unit in [
                    "localsearch-3.service",
                    "localsearch-control-3.service",
                    "localsearch-extract-3.service",
                    "localsearch-writeback-3.service",
                    "tracker-miner-fs-3.service",
                    "tracker-extract-3.service",
                    "gvfs-goa-volume-monitor.service",
                    "gvfs-afc-volume-monitor.service",
                    "gvfs-gphoto2-volume-monitor.service",
                ] {
                    let link_path = user_systemd_dir.join(masked_unit);
                    let _ = fs::remove_file(&link_path);
                    #[cfg(unix)]
                    symlink("/dev/null", &link_path).map_err(|e| CaramCtlError::Io {
                        context: format!("Che dịch vụ nền '{}'", link_path.display()),
                        source: e,
                    })?;
                }
                // Cấy sẵn cấu hình panel (docklike-2.rc, whiskermenu-1.rc) vào /etc/skel để Live user & user mới có icon dock ngay
                let panel_src = self.rootfs_dir.join("etc/xdg/caramos-xfce/xfce4/panel");
                let panel_skel = self.rootfs_dir.join("etc/skel/.config/xfce4/panel");
                if panel_src.is_dir() {
                    let _ = fs::create_dir_all(&panel_skel);
                    if let Ok(rd) = fs::read_dir(&panel_src) {
                        for entry in rd.flatten() {
                            let p = entry.path();
                            if p.is_file() {
                                if let Some(name) = p.file_name() {
                                    let _ = fs::copy(&p, panel_skel.join(name));
                                }
                            }
                        }
                    }
                }
                // Nhúng trực tiếp nội dung CSS 3 cụm đảo nổi vào cuối gtk-3.0/gtk.css (GTK3 bỏ qua @import sau ruleset)
                let marker = "/* CARAMOS-XFCE-ISLANDS */";
                for (theme_name, css_file) in [
                    ("Cinnamon-Delight", "panel-islands.css"),
                    ("Cinnamon-Delight-Dark", "panel-islands-dark.css"),
                ] {
                    let gtk_css = self
                        .rootfs_dir
                        .join("usr/share/themes")
                        .join(theme_name)
                        .join("gtk-3.0/gtk.css");
                    let island_css_path = self
                        .rootfs_dir
                        .join("usr/share/caramos/xfce")
                        .join(css_file);
                    if let (Ok(mut existing), Ok(island_body)) = (
                        fs::read_to_string(&gtk_css),
                        fs::read_to_string(&island_css_path),
                    ) {
                        if !existing.contains(marker) {
                            existing.push('\n');
                            existing.push_str(marker);
                            existing.push('\n');
                            existing.push_str(&island_body);
                            existing.push('\n');
                            let _ = atomic_write_file(&gtk_css, existing.as_bytes());
                        }
                    }
                }
            }
            Edition::Server => {}
        }

        #[cfg(unix)]
        if self.config.edition.is_graphical() {
            let etc = self.rootfs_dir.join("etc");
            for (wants_rel, unit_path, unit_name) in [
                (
                    "systemd/user/pipewire-pulse.service.wants",
                    "/usr/lib/systemd/user/caramos-sound-level.service",
                    "caramos-sound-level.service",
                ),
                (
                    "systemd/user/timers.target.wants",
                    "/usr/lib/systemd/user/caramos-daily-wallpaper.timer",
                    "caramos-daily-wallpaper.timer",
                ),
                (
                    "systemd/user/timers.target.wants",
                    "/usr/lib/systemd/user/caramos-help-refresh.timer",
                    "caramos-help-refresh.timer",
                ),
            ] {
                let wants_dir = etc.join(wants_rel);
                let _ = fs::create_dir_all(&wants_dir);
                let dst = wants_dir.join(unit_name);
                let _ = fs::remove_file(&dst);
                let _ = symlink(unit_path, &dst);
            }

            // Cài bộ sinh biến môi trường đồ họa thuần Rust cho `systemd --user`
            // (chạy trước dbus/gnome-shell/nautilus để đặt GSK_RENDERER=cairo + GDK_DISABLE=vulkan trên BIOS/iGPU cũ/≤8.5GB RAM)
            let env_gen_dir = self
                .rootfs_dir
                .join("usr/lib/systemd/user-environment-generators");
            let _ = fs::create_dir_all(&env_gen_dir);
            let env_gen_link = env_gen_dir.join("60-caramos-graphics");
            let _ = fs::remove_file(&env_gen_link);
            let _ = symlink("/usr/local/bin/caramos-ui", &env_gen_link);
        }
        Ok(())
    }

    fn build_squashfs_and_iso<W: Write>(&self, writer: &mut W) -> Result<(), CaramCtlError> {
        let live_dir = self.iso_staging_dir.join("live");
        fs::create_dir_all(&live_dir).map_err(|e| CaramCtlError::Io {
            context: format!("Tạo '{}'", live_dir.display()),
            source: e,
        })?;

        let version = self.config.effective_version();
        let ed_label = self.config.edition.display_name();
        let output_iso = self.config.effective_output_iso();
        let squashfs_path = live_dir.join("filesystem.squashfs");
        let base_cmdline = if self.config.edition.is_graphical() {
            "boot=live components username=user hostname=caramos locales=vi_VN.UTF-8 timezone=Asia/Ho_Chi_Minh keyboard-layouts=us quiet splash"
        } else {
            "boot=live components username=user hostname=caramos-server locales=vi_VN.UTF-8 timezone=Asia/Ho_Chi_Minh keyboard-layouts=us"
        };
        let compat_cmdline = "boot=live components username=user hostname=caramos locales=vi_VN.UTF-8 timezone=Asia/Ho_Chi_Minh keyboard-layouts=us nomodeset";

        match self.config.bootloader {
            Bootloader::Grub => {
                let grub_dir = self.iso_staging_dir.join("boot/grub");
                let grub_fonts = grub_dir.join("fonts");
                fs::create_dir_all(&grub_fonts).map_err(|e| CaramCtlError::Io {
                    context: format!("Tạo '{}'", grub_fonts.display()),
                    source: e,
                })?;

                for font_src in [
                    self.rootfs_dir.join("usr/share/grub/unicode.pf2"),
                    PathBuf::from("/usr/share/grub/unicode.pf2"),
                ] {
                    if font_src.is_file() {
                        let _ = fs::copy(&font_src, grub_fonts.join("unicode.pf2"));
                        break;
                    }
                }
                for pf2 in [
                    "dejavu-sans-18.pf2",
                    "dejavu-sans-bold-24.pf2",
                    "dejavu-sans-mono-20.pf2",
                ] {
                    for candidate in [
                        self.rootfs_dir.join("boot/grub/themes/caramos").join(pf2),
                        PathBuf::from("assets/grub").join(pf2),
                    ] {
                        if candidate.is_file() {
                            let _ = fs::copy(&candidate, grub_fonts.join(pf2));
                            break;
                        }
                    }
                }

                let grub_cfg = format!(
                    "set default=0\n\
                     set timeout_style=menu\n\
                     set timeout=10\n\
                     insmod font\n\
                     insmod all_video\n\
                     insmod gfxterm\n\
                     insmod gfxmenu\n\
                     insmod png\n\
                     insmod jpeg\n\
                     if loadfont /boot/grub/fonts/unicode.pf2 ; then\n\
                         loadfont /boot/grub/fonts/dejavu-sans-18.pf2\n\
                         loadfont /boot/grub/fonts/dejavu-sans-bold-24.pf2\n\
                         loadfont /boot/grub/fonts/dejavu-sans-mono-20.pf2\n\
                         set gfxmode=auto\n\
                         terminal_output gfxterm\n\
                     fi\n\
                     if [ -f /boot/grub/themes/caramos/theme.txt ]; then\n\
                         set theme=/boot/grub/themes/caramos/theme.txt\n\
                         export theme\n\
                     fi\n\n\
                     menuentry \"Bắt đầu CaramOS {v} ({ed})\" {{\n\
                         echo -e '\\n  Đang nạp CaramOS {v} ({ed}), có thể mất chừng nửa phút...'\n\
                         linux /live/vmlinuz {cmd}\n\
                         initrd /live/initrd.img\n\
                     }}\n\n\
                     menuentry \"CaramOS {v} ({ed}) — Đồ họa tương thích (nomodeset)\" {{\n\
                         echo -e '\\n  Đang nạp CaramOS {v} (chế độ tương thích)...'\n\
                         linux /live/vmlinuz {compat}\n\
                         initrd /live/initrd.img\n\
                     }}\n\n\
                     if [ \"${{grub_platform}}\" = \"efi\" ]; then\n\
                         menuentry \"Cài đặt UEFI Firmware\" {{\n\
                             fwsetup\n\
                         }}\n\
                     fi\n",
                    v = version,
                    ed = ed_label,
                    cmd = base_cmdline,
                    compat = compat_cmdline,
                );
                atomic_write_file(&grub_dir.join("grub.cfg"), grub_cfg.as_bytes())?;
            }
            Bootloader::Limine => {
                let limine_stage = self.iso_staging_dir.join("boot/limine");
                fs::create_dir_all(&limine_stage).map_err(|e| CaramCtlError::Io {
                    context: format!("Tạo '{}'", limine_stage.display()),
                    source: e,
                })?;
                for bg_candidate in [
                    self.rootfs_dir.join("boot/limine/background.png"),
                    self.rootfs_dir
                        .join("boot/grub/themes/caramos/background.png"),
                    PathBuf::from("assets/grub/background.png"),
                ] {
                    if bg_candidate.is_file() {
                        let _ = fs::copy(&bg_candidate, limine_stage.join("background.png"));
                        break;
                    }
                }
                let limine_conf = format!(
                    "timeout: 10\n\
                     graphics: yes\n\
                     interface_branding: CaramOS {v} ({ed})\n\
                     interface_branding_colour: 3\n\
                     wallpaper: boot():/boot/limine/background.png\n\
                     wallpaper_style: stretched\n\
                     term_background: 0b0d12\n\
                     term_foreground: e8e2d8\n\
                     term_palette_bright: 5c5955;e06c75;56b6c2;f6a623;61afef;c678dd;56b6c2;ffffff\n\n\
                     /CaramOS {v} {ed} 64-bit (Live & Install)\n\
                         protocol: linux\n\
                         kernel_path: boot():/live/vmlinuz\n\
                         module_path: boot():/live/initrd.img\n\
                         cmdline: {cmd}\n\n\
                     /CaramOS {v} {ed} (Compatibility Mode - nomodeset)\n\
                         protocol: linux\n\
                         kernel_path: boot():/live/vmlinuz\n\
                         module_path: boot():/live/initrd.img\n\
                         cmdline: {compat}\n",
                    v = version,
                    ed = ed_label,
                    cmd = base_cmdline,
                    compat = compat_cmdline,
                );
                atomic_write_file(&limine_stage.join("limine.conf"), limine_conf.as_bytes())?;
            }
        }

        let _ = writeln!(
            writer,
            "▶ [STAGE 3 & 4] Đóng gói '{}' -> '{}' (edition={}, bootloader={}, release={})",
            squashfs_path.display(),
            output_iso.display(),
            self.config.edition.as_str(),
            self.config.bootloader.as_str(),
            self.config.release
        );
        if self.config.dry_run {
            let _ = writeln!(
                writer,
                "✔ Hoàn tất chế độ kiểm thử --dry-run (không tạo ảnh ISO)."
            );
            return Ok(());
        }

        let boot_dir = self.rootfs_dir.join("boot");
        let vmlinuz = find_latest_boot_file(&boot_dir, "vmlinuz-")?;
        let initrd = find_latest_boot_file(&boot_dir, "initrd.img-")?;
        fs::copy(&vmlinuz, live_dir.join("vmlinuz")).map_err(|e| CaramCtlError::Io {
            context: format!("Chép kernel '{}'", vmlinuz.display()),
            source: e,
        })?;
        fs::copy(&initrd, live_dir.join("initrd.img")).map_err(|e| CaramCtlError::Io {
            context: format!("Chép initrd '{}'", initrd.display()),
            source: e,
        })?;

        if self.config.bootloader == Bootloader::Grub {
            let grub_dir = self.iso_staging_dir.join("boot/grub");
            let theme_src = self.rootfs_dir.join("boot/grub/themes/caramos");
            if theme_src.is_dir() {
                let _ = copy_directory_tree_overlay(&theme_src, &grub_dir.join("themes/caramos"))?;
            }
        } else if self.config.bootloader == Bootloader::Limine {
            let limine_src = self
                .config
                .limine_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from("/usr/share/limine"));
            let rootfs_limine = self.rootfs_dir.join("usr/share/limine");
            let _ = fs::create_dir_all(&rootfs_limine);
            for fname in ["BOOTX64.EFI", "limine-bios.sys"] {
                let src = limine_src.join(fname);
                if src.is_file() {
                    let _ = fs::copy(&src, rootfs_limine.join(fname));
                }
            }
            let limine_bin_src = limine_src.join("limine");
            if limine_bin_src.is_file() {
                let dst = self.rootfs_dir.join("usr/local/bin/limine");
                if fs::copy(&limine_bin_src, &dst).is_ok() {
                    #[cfg(unix)]
                    {
                        let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o755));
                    }
                }
            }
        }

        // Bảo mật: xóa khóa SSH host key & machine-id sinh ra lúc build để mỗi máy cài đặt có khóa & ID riêng
        let ssh_dir = self.rootfs_dir.join("etc/ssh");
        if let Ok(rd) = fs::read_dir(&ssh_dir) {
            for entry in rd.flatten() {
                let fname = entry.file_name().to_string_lossy().to_string();
                if fname.starts_with("ssh_host_")
                    && (fname.ends_with("_key") || fname.ends_with("_key.pub"))
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
        let _ = atomic_write_file(&self.rootfs_dir.join("etc/machine-id"), b"");
        let _ = fs::remove_file(self.rootfs_dir.join("var/lib/dbus/machine-id"));

        let rootfs_s = self.rootfs_dir.to_string_lossy().to_string();
        let sq_s = squashfs_path.to_string_lossy().to_string();
        if self.config.release {
            run_cmd_checked(
                "mksquashfs",
                &[
                    &rootfs_s,
                    &sq_s,
                    "-comp",
                    "xz",
                    "-b",
                    "1M",
                    "-Xbcj",
                    "x86",
                    "-noappend",
                ],
                "mksquashfs (xz release)",
            )?;
        } else {
            run_cmd_checked(
                "mksquashfs",
                &[&rootfs_s, &sq_s, "-comp", "zstd", "-noappend"],
                "mksquashfs (zstd dev)",
            )?;
        }

        if let Some(parent) = output_iso.parent() {
            fs::create_dir_all(parent).map_err(|e| CaramCtlError::Io {
                context: format!("Tạo '{}'", parent.display()),
                source: e,
            })?;
        }

        let volid_raw: String = format!("CARAMOS_{}_{}", self.config.edition.as_str(), version)
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .take(30)
            .collect();
        let iso_out = output_iso.to_string_lossy().to_string();
        let stage_s = self.iso_staging_dir.to_string_lossy().to_string();
        match self.config.bootloader {
            Bootloader::Grub => {
                run_cmd_checked(
                    "grub-mkrescue",
                    &[
                        "-o", &iso_out, &stage_s, "--", "-volid", &volid_raw, "-joliet", "on",
                    ],
                    "grub-mkrescue",
                )?;
            }
            Bootloader::Limine => {
                let limine_src = self
                    .config
                    .limine_dir
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("/usr/share/limine"));
                let limine_stage = self.iso_staging_dir.join("boot/limine");
                let efi_boot = self.iso_staging_dir.join("EFI/BOOT");
                fs::create_dir_all(&efi_boot).map_err(|e| CaramCtlError::Io {
                    context: format!("Tạo '{}'", efi_boot.display()),
                    source: e,
                })?;
                for fname in [
                    "limine-bios.sys",
                    "limine-bios-cd.bin",
                    "limine-uefi-cd.bin",
                ] {
                    let src = limine_src.join(fname);
                    if !src.is_file() {
                        return Err(CaramCtlError::InvalidConfig(format!(
                            "Thiếu tệp Limine '{}' (truyền --limine-dir <thư-mục> chứa bản phát hành Limine).",
                            src.display()
                        )));
                    }
                    fs::copy(&src, limine_stage.join(fname)).map_err(|e| CaramCtlError::Io {
                        context: format!("Chép '{}'", src.display()),
                        source: e,
                    })?;
                }
                let efi_src = limine_src.join("BOOTX64.EFI");
                if !efi_src.is_file() {
                    return Err(CaramCtlError::InvalidConfig(format!(
                        "Thiếu tệp Limine UEFI '{}'.",
                        efi_src.display()
                    )));
                }
                fs::copy(&efi_src, efi_boot.join("BOOTX64.EFI")).map_err(|e| {
                    CaramCtlError::Io {
                        context: format!("Chép '{}'", efi_src.display()),
                        source: e,
                    }
                })?;
                run_cmd_checked(
                    "xorriso",
                    &[
                        "-as",
                        "mkisofs",
                        "-R",
                        "-r",
                        "-J",
                        "-V",
                        &volid_raw,
                        "-b",
                        "boot/limine/limine-bios-cd.bin",
                        "-no-emul-boot",
                        "-boot-load-size",
                        "4",
                        "-boot-info-table",
                        "--efi-boot",
                        "boot/limine/limine-uefi-cd.bin",
                        "-efi-boot-part",
                        "--efi-boot-image",
                        "--protective-msdos-label",
                        &stage_s,
                        "-o",
                        &iso_out,
                    ],
                    "xorriso (limine hybrid)",
                )?;
                let limine_bin = limine_src.join("limine");
                let limine_cmd = if limine_bin.is_file() {
                    limine_bin.to_string_lossy().to_string()
                } else {
                    "limine".to_string()
                };
                run_cmd_checked(
                    &limine_cmd,
                    &["bios-install", &iso_out],
                    "limine bios-install",
                )?;
            }
        }
        write_file_sha256_sidecar(&output_iso)?;
        let _ = writeln!(
            writer,
            "✔ Đã xuất ảnh ISO Hybrid ({}) + SHA-256 tại '{}'.",
            self.config.bootloader.as_str(),
            output_iso.display()
        );
        Ok(())
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Prune { repo_root, execute } => run_prune(&repo_root, execute),
        Commands::Build(config) => IsoBuildPipeline::new(*config).run(&mut io::stdout()),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[caramos-ctl] Lỗi: {}", e);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn parse_packages_filters_comments_and_rejects_injection() {
        let dir = tempdir().unwrap();
        let ok_file = dir.path().join("packages.txt");
        fs::write(
            &ok_file,
            "# comment\ncinnamon-core\nfirefox-esr # browser\n",
        )
        .unwrap();
        assert_eq!(
            parse_packages_file(&ok_file).unwrap(),
            vec!["cinnamon-core", "firefox-esr"]
        );
        let bad_file = dir.path().join("bad.txt");
        fs::write(&bad_file, "vlc;rm -rf /\n").unwrap();
        assert!(parse_packages_file(&bad_file).is_err());
    }

    #[test]
    fn dry_run_build_writes_os_release_symlink_lotus_conf_and_grub() {
        let dir = tempdir().unwrap();
        let pkg = dir.path().join("packages.txt");
        fs::write(&pkg, "gnome-core\n").unwrap();
        let work = dir.path().join("work");
        let dummy_deb = dir.path().join("dummy-capt_0.1_amd64.deb");
        fs::write(&dummy_deb, b"placeholder").unwrap();
        let pipeline = IsoBuildPipeline::new(BuildConfig {
            edition: Edition::Desktop,
            bootloader: Bootloader::Grub,
            limine_dir: None,
            arch: "amd64".to_string(),
            suite: "trixie".to_string(),
            mirror: "http://deb.debian.org/debian".to_string(),
            version_str: Some("0.1.0".to_string()),
            channel: None,
            keyring: None,
            work_dir: work.clone(),
            includes_dir: Some(dir.path().join("empty_inc")),
            edition_includes_dir: Some(dir.path().join("empty_ed")),
            extra_overlays: Vec::new(),
            extra_debs: vec![dummy_deb],
            stage_bins: Vec::new(),
            packages_file: Some(pkg),
            output_iso: Some(work.join("out.iso")),
            release: false,
            dry_run: true,
        });
        let mut log = Vec::new();
        pipeline.run(&mut log).unwrap();
        assert!(work
            .join("rootfs/var/cache/caramos-debs/dummy-capt_0.1_amd64.deb")
            .is_file());

        let os_rel = fs::read_to_string(work.join("rootfs/etc/os-release")).unwrap();
        assert!(os_rel.contains("VERSION_ID=\"0.1.0\""));
        assert!(os_rel.contains("VARIANT_ID=desktop"));
        assert_eq!(
            fs::read_to_string(work.join("rootfs/etc/caramos-edition"))
                .unwrap()
                .trim(),
            "desktop"
        );
        assert_eq!(
            fs::read_to_string(work.join("rootfs/etc/caramos-bootloader"))
                .unwrap()
                .trim(),
            "grub"
        );
        assert_eq!(
            fs::read_to_string(work.join("rootfs/etc/caramos-channel"))
                .unwrap()
                .trim(),
            "stable"
        );
        let live_hook =
            fs::read_to_string(work.join("rootfs/usr/lib/live/config/0035-caramos-live-user"))
                .unwrap();
        assert!(!live_hook.contains("\nexec "));
        assert!(live_hook.contains("/usr/local/bin/caramos-ui live-setup"));
        assert!(work
            .join("rootfs/usr/lib/systemd/system/caramos-live-setup.service")
            .is_file());
        assert!(work
            .join("rootfs/etc/systemd/system/gdm3.service.d/10-caramos-live-order.conf")
            .is_file());
        assert_eq!(
            fs::read_to_string(work.join("rootfs/etc/X11/default-display-manager"))
                .unwrap()
                .trim(),
            "/usr/sbin/gdm3"
        );
        assert!(work
            .join("rootfs/etc/skel/.config/fcitx5/conf/lotus.conf")
            .is_file());
        assert_eq!(
            fs::read_link(work.join("rootfs/etc/systemd/user/localsearch-3.service")).unwrap(),
            PathBuf::from("/dev/null")
        );
        assert_eq!(
            fs::read_link(work.join("rootfs/etc/systemd/user/gvfs-goa-volume-monitor.service"))
                .unwrap(),
            PathBuf::from("/dev/null")
        );
        let ff_cfg = fs::read_to_string(work.join("rootfs/etc/fastfetch/config.jsonc")).unwrap();
        assert!(ff_cfg.contains("\"disableLinewrap\": true"));
        assert!(ff_cfg.contains("\"modules\""));
        assert!(ff_cfg.contains("\"os\""));
        assert_eq!(
            fs::read_link(work.join("rootfs/usr/local/bin/neofetch")).unwrap(),
            PathBuf::from("/usr/bin/fastfetch")
        );
        let install_entry =
            fs::read_to_string(work.join("rootfs/usr/share/applications/install-caramos.desktop"))
                .unwrap();
        assert!(install_entry.contains("Exec=/usr/local/bin/caramos-ui launch-installer"));
        let lg = fs::read_to_string(work.join("rootfs/etc/locale.gen")).unwrap();
        assert!(lg.contains("vi_VN UTF-8"));
        assert!(lg.contains("vi_VN.UTF-8 UTF-8"));
        assert!(lg.contains("en_US.UTF-8 UTF-8"));
        assert!(lg.contains("C.UTF-8 UTF-8"));
        let fcitx_cfg =
            fs::read_to_string(work.join("rootfs/etc/skel/.config/fcitx5/config")).unwrap();
        assert!(fcitx_cfg.contains("ShareInputState=Program"));
        assert_eq!(
            fs::read_link(work.join("rootfs/usr/local/bin/caramos-terminal")).unwrap(),
            PathBuf::from("caramos-ui")
        );
        assert_eq!(
            fs::read_link(
                work.join("rootfs/usr/lib/systemd/user-environment-generators/60-caramos-graphics")
            )
            .unwrap(),
            PathBuf::from("/usr/local/bin/caramos-ui")
        );
        assert_eq!(
            fs::read_link(work.join("rootfs/etc/systemd/user/tracker-miner-fs-3.service")).unwrap(),
            PathBuf::from("/dev/null")
        );
        let ghostty_cfg =
            fs::read_to_string(work.join("rootfs/etc/skel/.config/ghostty/config")).unwrap();
        assert!(ghostty_cfg.contains("window-width = 110"));
        assert!(ghostty_cfg.contains("gtk-single-instance = false"));
        let xfce_cfg =
            fs::read_to_string(work.join("rootfs/etc/skel/.config/xfce4/terminal/terminalrc"))
                .unwrap();
        assert!(xfce_cfg.contains("ColorBackground=#1e2124"));
        let skel_bashrc = fs::read_to_string(work.join("rootfs/etc/skel/.bashrc")).unwrap();
        assert!(skel_bashrc.contains("caramos-terminal-sudo.sh"));
        let kbd_default = fs::read_to_string(work.join("rootfs/etc/default/keyboard")).unwrap();
        assert!(kbd_default.contains("XKBLAYOUT=\"us\""));
        let grub_cfg = fs::read_to_string(work.join("iso/boot/grub/grub.cfg")).unwrap();
        assert!(grub_cfg.contains("insmod gfxmenu"));
        assert!(grub_cfg.contains("Desktop GNOME"));
        assert!(grub_cfg.contains("Đang nạp CaramOS"));
        assert!(grub_cfg.contains("keyboard-layouts=us"));
    }

    #[test]
    fn dry_run_supports_education_server_and_limine() {
        let dir = tempdir().unwrap();
        let pkg = dir.path().join("packages.txt");
        fs::write(&pkg, "openssh-server\n").unwrap();

        let work_edu = dir.path().join("work_edu");
        let pipe_edu = IsoBuildPipeline::new(BuildConfig {
            edition: Edition::Education,
            bootloader: Bootloader::Grub,
            limine_dir: None,
            arch: "amd64".to_string(),
            suite: "trixie".to_string(),
            mirror: "http://deb.debian.org/debian".to_string(),
            version_str: Some("0.1.0".to_string()),
            channel: None,
            keyring: None,
            work_dir: work_edu.clone(),
            includes_dir: Some(dir.path().join("empty_inc")),
            edition_includes_dir: Some(dir.path().join("empty_ed")),
            extra_overlays: Vec::new(),
            extra_debs: Vec::new(),
            stage_bins: Vec::new(),
            packages_file: Some(pkg.clone()),
            output_iso: None,
            release: false,
            dry_run: true,
        });
        let mut log = Vec::new();
        pipe_edu.run(&mut log).unwrap();
        assert_eq!(
            fs::read_to_string(work_edu.join("rootfs/etc/X11/default-display-manager"))
                .unwrap()
                .trim(),
            "/usr/sbin/lightdm"
        );
        assert_eq!(
            fs::read_to_string(work_edu.join("rootfs/etc/caramos-edition"))
                .unwrap()
                .trim(),
            "education"
        );

        let work_srv = dir.path().join("work_srv");
        let pipe_srv = IsoBuildPipeline::new(BuildConfig {
            edition: Edition::Server,
            bootloader: Bootloader::Limine,
            limine_dir: None,
            arch: "amd64".to_string(),
            suite: "trixie".to_string(),
            mirror: "http://deb.debian.org/debian".to_string(),
            version_str: Some("0.1.0".to_string()),
            channel: None,
            keyring: None,
            work_dir: work_srv.clone(),
            includes_dir: Some(dir.path().join("empty_inc")),
            edition_includes_dir: Some(dir.path().join("empty_ed")),
            extra_overlays: Vec::new(),
            extra_debs: Vec::new(),
            stage_bins: Vec::new(),
            packages_file: Some(pkg),
            output_iso: None,
            release: false,
            dry_run: true,
        });
        pipe_srv.run(&mut log).unwrap();
        assert!(!work_srv
            .join("rootfs/etc/X11/default-display-manager")
            .exists());
        assert_eq!(
            fs::read_to_string(work_srv.join("rootfs/etc/caramos-edition"))
                .unwrap()
                .trim(),
            "server"
        );
        assert_eq!(
            fs::read_to_string(work_srv.join("rootfs/etc/caramos-bootloader"))
                .unwrap()
                .trim(),
            "limine"
        );
        let limine_conf = fs::read_to_string(work_srv.join("iso/boot/limine/limine.conf")).unwrap();
        assert!(limine_conf.contains("protocol: linux"));
        assert!(limine_conf.contains("CaramOS 0.1.0 Server"));
        assert!(!limine_conf.contains("quiet splash"));
    }

    #[test]
    fn ghostty_asset_picker_and_desktop_patcher_work() {
        let assets = vec![
            LotusAsset {
                name: "ghostty-dbgsym_1.4.0_amd64_trixie.deb".to_string(),
                browser_download_url: "https://example.invalid/dbg.deb".to_string(),
                digest: None,
            },
            LotusAsset {
                name: "ghostty_1.4.0-0~ppa2_arm64_trixie.deb".to_string(),
                browser_download_url: "https://example.invalid/arm.deb".to_string(),
                digest: None,
            },
            LotusAsset {
                name: "ghostty_1.4.0-0~ppa2_amd64_trixie.deb".to_string(),
                browser_download_url: "https://example.invalid/amd64.deb".to_string(),
                digest: None,
            },
        ];
        let picked = pick_ghostty_deb_asset(&assets, "trixie", "amd64").unwrap();
        assert_eq!(picked.name, "ghostty_1.4.0-0~ppa2_amd64_trixie.deb");

        let desktop = "[Desktop Entry]\nName=Ghostty\nExec=/usr/bin/ghostty --gtk-single-instance=true\nDBusActivatable=true\n";
        let patched = patch_ghostty_desktop_entry(desktop);
        assert!(patched.contains("Exec=/usr/local/bin/caramos-terminal --gtk-single-instance=true"));
        assert!(patched.contains("DBusActivatable=false"));
    }

    #[test]
    fn locale_gen_helper_preserves_other_debian_locales() {
        let orig = "# C.UTF-8 UTF-8\n# en_GB.UTF-8 UTF-8\n# en_US.UTF-8 UTF-8\n# vi_VN UTF-8\n";
        let updated = enable_locales_in_locale_gen(
            orig,
            &[
                "vi_VN UTF-8",
                "vi_VN.UTF-8 UTF-8",
                "en_US.UTF-8 UTF-8",
                "C.UTF-8 UTF-8",
            ],
        );
        assert!(updated.contains("# en_GB.UTF-8 UTF-8\n"));
        assert!(updated.contains("vi_VN UTF-8\n"));
        assert!(updated.contains("vi_VN.UTF-8 UTF-8\n"));
        assert!(updated.contains("en_US.UTF-8 UTF-8\n"));
        assert!(updated.contains("C.UTF-8 UTF-8\n"));
    }

    #[test]
    fn calamares_branding_desc_validator_catches_flattened_yaml() {
        let broken = "---\ncomponentName: caramos\nstrings:\nproductName: \"CaramOS\"\nimages:\nproductLogo: \"logo.png\"\nstyle:\nsidebarBackground: \"#1f4f32\"\n";
        assert!(validate_calamares_branding_desc(broken).is_err());

        let valid = r##"---
componentName: caramos
strings:
    productName: "CaramOS"
    shortProductName: "CaramOS"
    version: "0.1.0"
    shortVersion: "0.1.0"
    versionedName: "CaramOS 0.1.0"
    shortVersionedName: "CaramOS 0.1.0"
    bootloaderEntryName: "CaramOS"
images:
    productLogo: "logo.png"
    productIcon: "logo.png"
    productWelcome: "welcome.png"
style:
    sidebarBackground: "#1f4f32"
    sidebarText: "#fffaf0"
"##;
        assert!(validate_calamares_branding_desc(valid).is_ok());
    }
}
