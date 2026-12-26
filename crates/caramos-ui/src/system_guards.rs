use crate::control::{cmd_stdout, gset, run_quiet, user_home, SYS_PATH};
use crate::{atomic_write_bytes, atomic_write_bytes_with_mode, CaramUiError};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use walkdir::WalkDir;

const MIN_BOOT_SUCCESS_SECONDS: f64 = 60.0;
const BOOT_SUCCESS_FLAG: &str = "/run/caramos-boot-success";
const GRUBENV_PATH: &str = "/boot/grub/grubenv";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LoginSessionInfo {
    pub class: String,
    pub session_type: String,
    pub remote: bool,
    pub started_secs: f64,
}

impl LoginSessionInfo {
    pub(crate) fn parse_show_session(raw: &str) -> Self {
        let mut class = String::new();
        let mut session_type = String::new();
        let mut remote = false;
        let mut started_secs = 0.0_f64;

        for line in raw.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let val = v.trim();
            match k.trim() {
                "Class" => class = val.to_string(),
                "Type" => session_type = val.to_string(),
                "Remote" => remote = val.eq_ignore_ascii_case("yes"),
                "TimestampMonotonic" => {
                    if let Ok(us) = val.parse::<u64>() {
                        started_secs = (us as f64) / 1_000_000.0;
                    }
                }
                _ => {}
            }
        }
        Self {
            class,
            session_type,
            remote,
            started_secs,
        }
    }
}

pub(crate) fn desktop_session_reached(uptime_secs: f64, sessions: &[LoginSessionInfo]) -> bool {
    sessions.iter().any(|s| {
        s.class == "user"
            && !s.remote
            && matches!(s.session_type.as_str(), "x11" | "wayland" | "mir")
            && s.started_secs > 0.0
            && (uptime_secs - s.started_secs) >= MIN_BOOT_SUCCESS_SECONDS
    })
}

pub(crate) fn parse_proc_uptime(raw: &str) -> Option<f64> {
    raw.split_whitespace().next()?.parse::<f64>().ok()
}

fn read_current_edition() -> String {
    fs::read_to_string("/etc/caramos-edition")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "desktop".to_string())
}

/// Đánh dấu phiên khởi động thành công (xóa `recordfail` của GRUB) chỉ sau khi
/// người dùng đã vào desktop ≥ 60s (hoặc server chạy ổn định ≥ 60s).
/// Nếu máy treo màn hình đen trước mốc này, lần bật sau GRUB tự hiện menu cứu hộ 30s.
pub fn run_boot_success() -> Result<(), CaramUiError> {
    // Đồng bộ cấu hình hệ thống OTA (staging trong /usr/share/caramos/ota-sys) cho mọi bản (gồm cả Server)
    sync_ota_sys_best_effort();
    if Path::new(BOOT_SUCCESS_FLAG).exists() {
        return Ok(());
    }
    let uptime_raw = fs::read_to_string("/proc/uptime").map_err(|e| CaramUiError::Io {
        context: "Đọc /proc/uptime".to_string(),
        source: e,
    })?;
    let Some(uptime) = parse_proc_uptime(&uptime_raw) else {
        return Ok(());
    };

    let edition = read_current_edition();
    let ready = if edition == "server" {
        let multi_active = cmd_stdout("systemctl", &["is-active", "multi-user.target"])
            .map(|s| s == "active")
            .unwrap_or(false);
        multi_active && uptime >= MIN_BOOT_SUCCESS_SECONDS
    } else {
        let mut sessions = Vec::new();
        if let Some(listed) =
            cmd_stdout("loginctl", &["list-sessions", "--no-legend", "--no-pager"])
        {
            for line in listed.lines() {
                if let Some(id) = line.split_whitespace().next() {
                    if let Some(shown) = cmd_stdout(
                        "loginctl",
                        &[
                            "show-session",
                            id,
                            "--no-pager",
                            "-p",
                            "Class",
                            "-p",
                            "Type",
                            "-p",
                            "Remote",
                            "-p",
                            "TimestampMonotonic",
                        ],
                    ) {
                        sessions.push(LoginSessionInfo::parse_show_session(&shown));
                    }
                }
            }
        }
        desktop_session_reached(uptime, &sessions)
    };

    if !ready {
        return Ok(());
    }

    let grubenv = Path::new(GRUBENV_PATH);
    if grubenv.parent().is_some_and(Path::is_dir) {
        let need_create = fs::metadata(grubenv).map(|m| m.len() == 0).unwrap_or(true);
        if need_create {
            let _ = fs::remove_file(grubenv);
            let _ = run_quiet("grub-editenv", &[GRUBENV_PATH, "create"]);
        }
        if !run_quiet("grub-editenv", &[GRUBENV_PATH, "unset", "recordfail"]) {
            return Err(CaramUiError::SystemCommand(
                "grub-editenv unset recordfail thất bại".to_string(),
            ));
        }
    }

    let _ = atomic_write_bytes(Path::new(BOOT_SUCCESS_FLAG), b"1\n");
    let _ = run_quiet(
        "systemctl",
        &["--no-block", "stop", "caramos-boot-success.timer"],
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// PipeWire HDMI / USB Sound Level Guard (sửa lỗi nổ 100% âm lượng lúc khởi động)
// ---------------------------------------------------------------------------

pub(crate) fn parse_alsa_sink_ids(sinks_short: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in sinks_short.lines() {
        let mut cols = line.split('\t');
        let Some(id) = cols.next().map(str::trim) else {
            continue;
        };
        let Some(name) = cols.next().map(str::trim) else {
            continue;
        };
        if !id.is_empty()
            && id.chars().all(|c| c.is_ascii_digit())
            && name.starts_with("alsa_output.")
        {
            out.push(id.to_string());
        }
    }
    out
}

pub(crate) fn parse_sink_channel_volumes(raw: &str) -> Vec<String> {
    let mut levels = Vec::new();
    let Some(first_line) = raw.lines().next() else {
        return levels;
    };
    let body = first_line
        .strip_prefix("Volume:")
        .unwrap_or(first_line)
        .trim();
    for part in body.split(',') {
        let after_colon = part
            .split_once(':')
            .map(|(_, rhs)| rhs)
            .unwrap_or(part)
            .trim();
        if let Some(raw_val) = after_colon.split('/').next().map(str::trim) {
            if !raw_val.is_empty() && raw_val.chars().all(|c| c.is_ascii_digit()) {
                levels.push(raw_val.to_string());
            }
        }
    }
    levels
}

pub(crate) fn parse_new_sink_event_id(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let id = trimmed.strip_prefix("Event 'new' on sink #")?;
    let digits: String = id.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        None
    } else {
        Some(digits)
    }
}

fn pactl_c_output(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl")
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        None
    }
}

fn nudge_alsa_sink(sink_id: &str) {
    let Some(vol_out) = pactl_c_output(&["get-sink-volume", sink_id]) else {
        return;
    };
    let exact = parse_sink_channel_volumes(&vol_out);
    if exact.is_empty() {
        return;
    }
    let _ = Command::new("pactl")
        .args(["set-sink-volume", sink_id, "+1%"])
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let mut restore_args: Vec<&str> = Vec::with_capacity(2 + exact.len());
    restore_args.push("set-sink-volume");
    restore_args.push(sink_id);
    for ch in &exact {
        restore_args.push(ch.as_str());
    }
    let _ = Command::new("pactl")
        .args(&restore_args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Giữ loa HDMI / USB phát đúng mức thanh trượt âm lượng ngay sau khi boot hoặc cắm thiết bị mới.
pub fn run_sound_level_guard() -> Result<(), CaramUiError> {
    let has_pactl = Command::new("pactl")
        .arg("--version")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !has_pactl {
        return Ok(());
    }

    if let Some(sinks) = pactl_c_output(&["list", "sinks", "short"]) {
        for sink_id in parse_alsa_sink_ids(&sinks) {
            nudge_alsa_sink(&sink_id);
        }
    }

    let mut child = Command::new("pactl")
        .arg("subscribe")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| CaramUiError::Io {
            context: "Chạy pactl subscribe".to_string(),
            source: e,
        })?;

    if let Some(stdout) = child.stdout.take() {
        let reader = BufReader::new(stdout);
        for line in reader.lines().map_while(Result::ok) {
            if let Some(sink_id) = parse_new_sink_event_id(&line) {
                thread::sleep(Duration::from_millis(150));
                if let Some(sinks) = pactl_c_output(&["list", "sinks", "short"]) {
                    if parse_alsa_sink_ids(&sinks).iter().any(|s| s == &sink_id) {
                        nudge_alsa_sink(&sink_id);
                    }
                }
            }
        }
    }

    let _ = child.wait();
    Err(CaramUiError::SystemCommand(
        "Kết nối pactl subscribe đã đóng (PipeWire khởi động lại)".to_string(),
    ))
}

// ---------------------------------------------------------------------------
// Limine Bootloader Sync & Installer (thử nghiệm qua --bootloader limine)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KernelPair {
    pub version: String,
    pub vmlinuz: String,
    pub initrd: String,
}

fn version_sort_key(ver: &str) -> Vec<(u64, String)> {
    ver.split(['.', '-', '_', '+'])
        .map(|part| {
            let num = part.parse::<u64>().unwrap_or(0);
            (num, part.to_string())
        })
        .collect()
}

pub(crate) fn discover_boot_kernels(boot_dir: &Path) -> Vec<KernelPair> {
    let mut pairs = Vec::new();
    let Ok(rd) = fs::read_dir(boot_dir) else {
        return pairs;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(ver) = name.strip_prefix("vmlinuz-") else {
            continue;
        };
        let initrd_name = format!("initrd.img-{}", ver);
        if boot_dir.join(&initrd_name).is_file() {
            pairs.push(KernelPair {
                version: ver.to_string(),
                vmlinuz: name,
                initrd: initrd_name,
            });
        }
    }
    pairs.sort_by_key(|b| std::cmp::Reverse(version_sort_key(&b.version)));
    pairs
}

pub(crate) fn extract_root_arg_from_fstab(fstab: &str) -> Option<String> {
    for line in fstab.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut cols = trimmed.split_whitespace();
        let Some(spec) = cols.next() else {
            continue;
        };
        let Some(mountpoint) = cols.next() else {
            continue;
        };
        if mountpoint == "/" {
            return Some(format!("root={}", spec));
        }
    }
    None
}

pub(crate) fn render_installed_limine_conf_with_prefix(
    version: &str,
    edition: &str,
    kernels: &[KernelPair],
    root_arg: &str,
    has_windows_efi: bool,
    boot_prefix: &str,
) -> String {
    let prefix = boot_prefix.trim_end_matches('/');
    let graphical = edition != "server";
    let mut out = format!(
        "timeout: 5\n\
         graphics: yes\n\
         interface_branding: CaramOS {v} ({ed})\n\
         interface_branding_colour: 3\n\
         wallpaper: boot():{pfx}/limine/background.png\n\
         wallpaper_style: stretched\n\
         term_background: 0b0d12\n\
         term_foreground: e8e2d8\n\
         term_palette_bright: 5c5955;e06c75;56b6c2;f6a623;61afef;c678dd;56b6c2;ffffff\n\n",
        v = version,
        ed = edition,
        pfx = prefix,
    );

    let extra_args = if graphical { "ro quiet splash" } else { "ro" };
    for (idx, k) in kernels.iter().enumerate() {
        let title = if idx == 0 {
            format!("CaramOS {} (Linux {})", version, k.version)
        } else {
            format!("CaramOS {} — Linux {}", version, k.version)
        };
        out.push_str(&format!(
            "/{title}\n\
                 protocol: linux\n\
                 kernel_path: boot():{pfx}/{vmlinuz}\n\
                 module_path: boot():{pfx}/{initrd}\n\
                 cmdline: {root} {extra}\n\n",
            title = title,
            pfx = prefix,
            vmlinuz = k.vmlinuz,
            initrd = k.initrd,
            root = root_arg,
            extra = extra_args,
        ));
        if idx == 0 {
            out.push_str(&format!(
                "/CaramOS {v} (Chế độ cứu hộ — Recovery Linux {kv})\n\
                     protocol: linux\n\
                     kernel_path: boot():{pfx}/{vmlinuz}\n\
                     module_path: boot():{pfx}/{initrd}\n\
                     cmdline: {root} ro single nomodeset\n\n",
                v = version,
                kv = k.version,
                pfx = prefix,
                vmlinuz = k.vmlinuz,
                initrd = k.initrd,
                root = root_arg,
            ));
        }
    }

    if has_windows_efi {
        out.push_str(
            "/Windows Boot Manager\n\
                 protocol: efi_chainload\n\
                 image_path: boot():/EFI/Microsoft/Boot/bootmgfw.efi\n\n",
        );
    }
    out
}

#[cfg(test)]
pub(crate) fn render_installed_limine_conf(
    version: &str,
    edition: &str,
    kernels: &[KernelPair],
    root_arg: &str,
    has_windows_efi: bool,
) -> String {
    render_installed_limine_conf_with_prefix(
        version,
        edition,
        kernels,
        root_arg,
        has_windows_efi,
        "/boot",
    )
}

fn sync_kernels_to_esp(
    boot_dir: &Path,
    esp_root: &Path,
    kernels: &[KernelPair],
) -> Result<(), CaramUiError> {
    let esp_boot = esp_root.join("caramos-boot");
    let esp_limine = esp_boot.join("limine");
    fs::create_dir_all(&esp_limine).map_err(|e| CaramUiError::Io {
        context: format!("Tạo thư mục '{}'", esp_limine.display()),
        source: e,
    })?;

    // Chỉ giữ tối đa 2 kernel mới nhất trên phân vùng ESP (FAT32 thường 300-512 MiB)
    let keep: Vec<&KernelPair> = kernels.iter().take(2).collect();
    let keep_names: std::collections::HashSet<&str> = keep
        .iter()
        .flat_map(|k| [k.vmlinuz.as_str(), k.initrd.as_str()])
        .collect();
    if let Ok(rd) = fs::read_dir(&esp_boot) {
        for entry in rd.flatten() {
            let fname = entry.file_name().to_string_lossy().to_string();
            if (fname.starts_with("vmlinuz-") || fname.starts_with("initrd.img-"))
                && !keep_names.contains(fname.as_str())
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    for k in &keep {
        for fname in [&k.vmlinuz, &k.initrd] {
            let src = boot_dir.join(fname);
            let dst = esp_boot.join(fname);
            let bytes = fs::read(&src).map_err(|e| CaramUiError::Io {
                context: format!("Đọc '{}'", src.display()),
                source: e,
            })?;
            atomic_write_bytes(&dst, &bytes)?;
        }
    }
    for bg_src in [
        boot_dir.join("limine/background.png"),
        boot_dir.join("grub/themes/caramos/background.png"),
    ] {
        if bg_src.is_file() {
            if let Ok(bytes) = fs::read(&bg_src) {
                let _ = atomic_write_bytes(&esp_limine.join("background.png"), &bytes);
            }
            break;
        }
    }
    Ok(())
}

pub fn run_sync_limine() -> Result<(), CaramUiError> {
    let boot_dir = Path::new("/boot");
    let kernels = discover_boot_kernels(boot_dir);
    if kernels.is_empty() {
        return Ok(());
    }
    let version = fs::read_to_string("/etc/caramos-version")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let edition = read_current_edition();
    let root_arg = fs::read_to_string("/etc/fstab")
        .ok()
        .and_then(|raw| extract_root_arg_from_fstab(&raw))
        .unwrap_or_else(|| "root=LABEL=caramos".to_string());
    let has_windows_efi = Path::new("/boot/efi/EFI/Microsoft/Boot/bootmgfw.efi").is_file();

    let bios_conf = render_installed_limine_conf_with_prefix(
        &version,
        &edition,
        &kernels,
        &root_arg,
        has_windows_efi,
        "/boot",
    );
    atomic_write_bytes(Path::new("/boot/limine/limine.conf"), bios_conf.as_bytes())?;

    let esp_root = Path::new("/boot/efi");
    if esp_root.is_dir()
        && (esp_root.join("EFI/BOOT").is_dir() || esp_root.join("EFI/caramos").is_dir())
    {
        let esp_kernels: Vec<KernelPair> = kernels.into_iter().take(2).collect();
        sync_kernels_to_esp(boot_dir, esp_root, &esp_kernels)?;
        let efi_conf = render_installed_limine_conf_with_prefix(
            &version,
            &edition,
            &esp_kernels,
            &root_arg,
            has_windows_efi,
            "/caramos-boot",
        );
        if esp_root.join("EFI/BOOT").is_dir() {
            atomic_write_bytes(&esp_root.join("EFI/BOOT/limine.conf"), efi_conf.as_bytes())?;
        }
        if esp_root.join("EFI/caramos").is_dir() {
            atomic_write_bytes(
                &esp_root.join("EFI/caramos/limine.conf"),
                efi_conf.as_bytes(),
            )?;
        }
    }
    Ok(())
}

pub fn install_limine_bootloader(target_disk: Option<&str>) -> Result<(), CaramUiError> {
    let limine_share = Path::new("/usr/share/limine");
    let efi_src = [
        limine_share.join("BOOTX64.EFI"),
        PathBuf::from("/boot/limine/BOOTX64.EFI"),
    ]
    .into_iter()
    .find(|p| p.is_file());

    if Path::new("/sys/firmware/efi").is_dir() && Path::new("/boot/efi").is_dir() {
        let src = efi_src.ok_or_else(|| {
            CaramUiError::SystemCommand(
                "Thiếu /usr/share/limine/BOOTX64.EFI để cài Limine UEFI".to_string(),
            )
        })?;
        let bytes = fs::read(&src).map_err(|e| CaramUiError::Io {
            context: format!("Đọc '{}'", src.display()),
            source: e,
        })?;
        atomic_write_bytes(Path::new("/boot/efi/EFI/BOOT/BOOTX64.EFI"), &bytes)?;
        atomic_write_bytes(Path::new("/boot/efi/EFI/caramos/BOOTX64.EFI"), &bytes)?;
        if let Some(disk) = target_disk {
            let _ = run_quiet(
                "efibootmgr",
                &[
                    "--create",
                    "--disk",
                    disk,
                    "--part",
                    "1",
                    "--label",
                    "CaramOS (Limine)",
                    "--loader",
                    "\\EFI\\caramos\\BOOTX64.EFI",
                ],
            );
        }
    } else if let Some(disk) = target_disk {
        let bios_sys = [
            limine_share.join("limine-bios.sys"),
            PathBuf::from("/boot/limine/limine-bios.sys"),
        ]
        .into_iter()
        .find(|p| p.is_file())
        .ok_or_else(|| {
            CaramUiError::SystemCommand(
                "Thiếu /usr/share/limine/limine-bios.sys để cài Limine BIOS".to_string(),
            )
        })?;
        let bytes = fs::read(&bios_sys).map_err(|e| CaramUiError::Io {
            context: format!("Đọc '{}'", bios_sys.display()),
            source: e,
        })?;
        atomic_write_bytes(Path::new("/boot/limine/limine-bios.sys"), &bytes)?;
        let limine_bin = [
            "/usr/local/bin/limine",
            "/usr/bin/limine",
            "/usr/share/limine/limine",
        ]
        .into_iter()
        .find(|p| Path::new(p).is_file())
        .unwrap_or("limine");
        if !run_quiet(limine_bin, &["bios-install", disk]) {
            return Err(CaramUiError::SystemCommand(format!(
                "limine bios-install thất bại trên '{}'",
                disk
            )));
        }
    } else {
        return Err(CaramUiError::SystemCommand(
            "Không xác định được đĩa đích hoặc phân vùng EFI cho Limine".to_string(),
        ));
    }

    run_sync_limine()
}

// ---------------------------------------------------------------------------
// "Việt Nam mỗi ngày" — Hình nền phong cảnh Việt Nam tự động đổi hằng ngày
// ---------------------------------------------------------------------------

pub(crate) struct VietnamPhoto {
    pub slug: &'static str,
    pub title: &'static str,
    pub author: &'static str,
    pub license: &'static str,
    pub url: &'static str,
}

const DEFAULT_VIETNAM_PHOTO: VietnamPhoto = VietnamPhoto {
    slug: "ha-giang-terraces",
    title: "Ruộng bậc thang Hoàng Su Phì, Hà Giang",
    author: "Wikimedia Commons Contributors",
    license: "CC BY-SA 4.0",
    url: "https://commons.wikimedia.org/wiki/Special:FilePath/Hoang_Su_Phi_terraces.jpg?width=1920",
};

const VIETNAM_PHOTOS: &[VietnamPhoto] = &[
    DEFAULT_VIETNAM_PHOTO,
    VietnamPhoto {
        slug: "ban-gioc-waterfall",
        title: "Thác Bản Giốc, Cao Bằng",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://commons.wikimedia.org/wiki/Special:FilePath/Ban_Gioc_-_Detian_Falls.jpg?width=1920",
    },
    VietnamPhoto {
        slug: "ha-long-bay",
        title: "Vịnh Hạ Long, Quảng Ninh",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://commons.wikimedia.org/wiki/Special:FilePath/Ha_Long_Bay_in_Vietnam.jpg?width=1920",
    },
    VietnamPhoto {
        slug: "trang-an-ninh-binh",
        title: "Quần thể danh thắng Tràng An, Ninh Bình",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://commons.wikimedia.org/wiki/Special:FilePath/Trang_An_Ninh_Binh.jpg?width=1920",
    },
    VietnamPhoto {
        slug: "hoi-an-ancient-town",
        title: "Phố cổ Hội An, Quảng Nam",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://commons.wikimedia.org/wiki/Special:FilePath/Hoi_An_Lanterns.jpg?width=1920",
    },
    VietnamPhoto {
        slug: "son-doong-cave",
        title: "Hang Sơn Đoòng, Quảng Bình",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://commons.wikimedia.org/wiki/Special:FilePath/Son_Doong_Cave.jpg?width=1920",
    },
    VietnamPhoto {
        slug: "mu-cang-chai-autumn",
        title: "Mù Cang Chải mùa lúa chín, Yên Bái",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://commons.wikimedia.org/wiki/Special:FilePath/Mu_Cang_Chai_terraces.jpg?width=1920",
    },
    VietnamPhoto {
        slug: "da-lat-pine-hills",
        title: "Đồi thông bình minh Đà Lạt, Lâm Đồng",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://commons.wikimedia.org/wiki/Special:FilePath/Dalat_morning_mist.jpg?width=1920",
    },
];

const MAX_DAILY_WALLPAPER_BYTES: u64 = 15 * 1024 * 1024;

pub(crate) fn select_photo_for_day(day_index: u64) -> &'static VietnamPhoto {
    let idx = (day_index as usize) % VIETNAM_PHOTOS.len();
    VIETNAM_PHOTOS.get(idx).unwrap_or(&DEFAULT_VIETNAM_PHOTO)
}

pub(crate) fn escape_xml_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn percent_encode_file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for byte in path.to_string_lossy().as_bytes() {
        let b = *byte;
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn has_supported_image_magic(bytes: &[u8]) -> bool {
    let is_jpeg = bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    let is_png =
        bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let is_webp =
        bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP");
    is_jpeg || is_png || is_webp
}

pub(crate) fn is_valid_wallpaper_image_bytes(bytes: &[u8]) -> bool {
    if !has_supported_image_magic(bytes) {
        return false;
    }
    match image::load_from_memory(bytes) {
        Ok(img) => img.width() >= 640 && img.height() >= 360,
        Err(_) => false,
    }
}

pub(crate) fn parse_xrandr_monitor_names(xrandr_out: &str) -> Vec<String> {
    let mut monitors = Vec::new();
    for line in xrandr_out.lines() {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(status)) = (parts.next(), parts.next()) else {
            continue;
        };
        if status == "connected"
            && !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            && !monitors.iter().any(|m: &String| m == name)
        {
            monitors.push(name.to_string());
        }
    }
    monitors
}

pub(crate) fn collect_xfce_wallpaper_targets(
    xfconf_props: &str,
    xrandr_monitors: &[String],
) -> Vec<String> {
    let mut prefixes = Vec::new();
    for line in xfconf_props.lines() {
        let trimmed = line.trim();
        if let Some(prefix) = trimmed.strip_suffix("/last-image") {
            if !prefix.is_empty() && !prefixes.iter().any(|p: &String| p == prefix) {
                prefixes.push(prefix.to_string());
            }
        }
    }
    for mon in xrandr_monitors {
        let prefix = format!("/backdrop/screen0/monitor{}/workspace0", mon);
        if !prefixes.iter().any(|p: &String| p == &prefix) {
            prefixes.push(prefix);
        }
    }
    prefixes
}

pub(crate) fn read_xfce_current_wallpaper() -> String {
    let xrandr_monitors = cmd_stdout("xrandr", &["--query"])
        .map(|out| parse_xrandr_monitor_names(&out))
        .unwrap_or_default();
    let props = cmd_stdout("xfconf-query", &["-c", "xfce4-desktop", "-l"]).unwrap_or_default();
    for mon in &xrandr_monitors {
        let prop = format!("/backdrop/screen0/monitor{}/workspace0/last-image", mon);
        if let Some(val) = cmd_stdout("xfconf-query", &["-c", "xfce4-desktop", "-p", &prop]) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    for line in props.lines() {
        let prop = line.trim();
        if prop.ends_with("/last-image") {
            if let Some(val) = cmd_stdout("xfconf-query", &["-c", "xfce4-desktop", "-p", prop]) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
    }
    String::new()
}

pub(crate) fn render_gnome_background_xml(photo_path: &Path, title: &str) -> String {
    let esc_title = escape_xml_text(title);
    let esc_path = escape_xml_text(&photo_path.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE wallpapers SYSTEM \"gnome-wp-list.dtd\">\n\
         <wallpapers>\n\
           <wallpaper deleted=\"false\">\n\
             <name>Việt Nam mỗi ngày — {title}</name>\n\
             <filename>{path}</filename>\n\
             <options>zoom</options>\n\
             <pcolor>#0b0d12</pcolor>\n\
             <scolor>#1f4f32</scolor>\n\
           </wallpaper>\n\
         </wallpapers>\n",
        title = esc_title,
        path = esc_path
    )
}

pub fn run_daily_wallpaper(enable: bool, disable: bool, dry_run: bool) -> Result<(), CaramUiError> {
    let home = user_home();
    let cfg_flag = home.join(".config/caramos/vietnam-everyday.enabled");
    if disable {
        let _ = fs::remove_file(&cfg_flag);
        return Ok(());
    }
    if enable {
        atomic_write_bytes(&cfg_flag, b"1\n")?;
    }

    let enabled = enable || cfg_flag.is_file();
    if !enabled && !dry_run {
        return Ok(());
    }
    let day_num = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() / 86_400)
        .unwrap_or(0);
    let photo = select_photo_for_day(day_num);

    let cache_dir = home.join(".local/share/backgrounds/caramos-vietnam-everyday");
    let img_path = cache_dir.join(format!("{}.jpg", photo.slug));
    let meta_path = cache_dir.join("current-attribution.txt");
    let xml_path =
        home.join(".local/share/gnome-background-properties/caramos-vietnam-everyday.xml");

    if dry_run {
        println!(
            "Việt Nam mỗi ngày: {} ({}, {}) -> {}",
            photo.title,
            photo.author,
            photo.license,
            img_path.display()
        );
        return Ok(());
    }

    if img_path.is_file() {
        let mut cached = Vec::new();
        let valid_cache = fs::File::open(&img_path)
            .ok()
            .and_then(|f| {
                f.take(MAX_DAILY_WALLPAPER_BYTES + 1)
                    .read_to_end(&mut cached)
                    .ok()
            })
            .is_some_and(|n| {
                n > 8_192
                    && (n as u64) <= MAX_DAILY_WALLPAPER_BYTES
                    && is_valid_wallpaper_image_bytes(&cached)
            });
        if !valid_cache {
            let _ = fs::remove_file(&img_path);
        }
    }

    if !img_path.is_file() {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(20))
            .build();
        if let Ok(resp) = agent
            .get(photo.url)
            .set(
                "User-Agent",
                "CaramOS-DailyWallpaper/0.1 (https://github.com/LocShadowVN/CaramOS-debian)",
            )
            .call()
        {
            let is_image_ct = resp
                .content_type()
                .to_ascii_lowercase()
                .starts_with("image/");
            if is_image_ct {
                let mut bytes = Vec::new();
                if resp
                    .into_reader()
                    .take(MAX_DAILY_WALLPAPER_BYTES + 1)
                    .read_to_end(&mut bytes)
                    .is_ok()
                    && bytes.len() > 8_192
                    && (bytes.len() as u64) <= MAX_DAILY_WALLPAPER_BYTES
                    && is_valid_wallpaper_image_bytes(&bytes)
                {
                    let _ = atomic_write_bytes(&img_path, &bytes);
                }
            }
        }
    }

    let chosen = if img_path.is_file() {
        img_path
    } else {
        // Dự phòng ngoại tuyến xoay vòng toàn bộ ảnh nền chất lượng cao đóng gói sẵn trong CaramOS
        let local_pool = [
            "/usr/share/backgrounds/caramos/03-sage-mist-2k.jpg",
            "/usr/share/backgrounds/caramos/01-paper-dawn-2k.jpg",
            "/usr/share/backgrounds/caramos/04-terracotta-cutout-2k.jpg",
            "/usr/share/backgrounds/caramos/05-glass-aurora-2k.jpg",
            "/usr/share/backgrounds/caramos/02-indigo-night-2k.jpg",
        ];
        let existing: Vec<&str> = local_pool
            .into_iter()
            .filter(|p| Path::new(p).is_file())
            .collect();
        let fallback_str = existing
            .get((day_num as usize) % existing.len().max(1))
            .copied()
            .unwrap_or("/usr/share/backgrounds/caramos/03-sage-mist-2k.jpg");
        PathBuf::from(fallback_str)
    };

    if chosen.is_file() {
        let attribution = format!(
            "{}\nTác giả: {} ({})\n",
            photo.title, photo.author, photo.license
        );
        let _ = atomic_write_bytes(&meta_path, attribution.as_bytes());
        let xml = render_gnome_background_xml(&chosen, photo.title);
        let _ = atomic_write_bytes(&xml_path, xml.as_bytes());

        if enabled {
            let uri = percent_encode_file_uri(&chosen);
            gset("org.gnome.desktop.background", "picture-uri", &uri);
            gset("org.gnome.desktop.background", "picture-uri-dark", &uri);
            gset("org.gnome.desktop.background", "picture-options", "zoom");
            apply_xfce_wallpaper_all_monitors(&chosen);
        }
    }
    Ok(())
}

pub(crate) fn apply_xfce_wallpaper_all_monitors(path: &Path) {
    let props = cmd_stdout("xfconf-query", &["-c", "xfce4-desktop", "-l"]).unwrap_or_default();
    let xrandr_monitors = cmd_stdout("xrandr", &["--query"])
        .map(|out| parse_xrandr_monitor_names(&out))
        .unwrap_or_default();
    let targets = collect_xfce_wallpaper_targets(&props, &xrandr_monitors);
    let path_s = path.to_string_lossy().to_string();
    for prefix in targets {
        let img_prop = format!("{}/last-image", prefix);
        let style_prop = format!("{}/image-style", prefix);
        let cycle_prop = format!("{}/backdrop-cycle-enable", prefix);
        let _ = run_quiet(
            "xfconf-query",
            &[
                "-c",
                "xfce4-desktop",
                "-p",
                &img_prop,
                "--create",
                "-t",
                "string",
                "-s",
                &path_s,
            ],
        );
        let _ = run_quiet(
            "xfconf-query",
            &[
                "-c",
                "xfce4-desktop",
                "-p",
                &style_prop,
                "--create",
                "-t",
                "int",
                "-s",
                "5",
            ],
        );
        let _ = run_quiet(
            "xfconf-query",
            &[
                "-c",
                "xfce4-desktop",
                "-p",
                &cycle_prop,
                "--create",
                "-t",
                "bool",
                "-s",
                "false",
            ],
        );
    }
    if run_quiet("pgrep", &["-x", "xfdesktop"]) {
        let _ = run_quiet("xfdesktop", &["--reload"]);
    }
}

// ---------------------------------------------------------------------------
// Restore CaramOS Look (XFCE Education & GNOME Desktop)
// ---------------------------------------------------------------------------

pub(crate) fn restore_xfce_configs_from(
    src_root: &Path,
    user_home_dir: &Path,
) -> Result<usize, CaramUiError> {
    let mut restored = 0usize;
    let dst_root = user_home_dir.join(".config/xfce4");
    for sub in ["xfconf/xfce-perchannel-xml", "panel"] {
        let src_dir = src_root.join(sub);
        if !src_dir.is_dir() {
            continue;
        }
        let dst_dir = dst_root.join(sub);
        fs::create_dir_all(&dst_dir).map_err(|e| CaramUiError::Io {
            context: format!("Tạo '{}'", dst_dir.display()),
            source: e,
        })?;
        for entry in WalkDir::new(&src_dir).into_iter().filter_map(Result::ok) {
            if !entry.file_type().is_file() {
                continue;
            }
            let Ok(rel) = entry.path().strip_prefix(&src_dir) else {
                continue;
            };
            let dst = dst_dir.join(rel);
            let bytes = fs::read(entry.path()).map_err(|e| CaramUiError::Io {
                context: format!("Đọc '{}'", entry.path().display()),
                source: e,
            })?;
            atomic_write_bytes(&dst, &bytes)?;
            restored += 1;
        }
    }
    Ok(restored)
}

pub fn run_restore_look() -> Result<(), CaramUiError> {
    let home = user_home();
    let xfce_defaults = Path::new("/etc/xdg/caramos-xfce/xfce4");
    if xfce_defaults.is_dir() {
        // Dừng xfconfd tạm thời trước khi ghi đè XML để tránh tiến trình đang chạy ghi đè ngược cấu hình cũ
        let _ = run_quiet("pkill", &["-x", "xfconfd"]);
        std::thread::sleep(Duration::from_millis(150));
        let _ = restore_xfce_configs_from(xfce_defaults, &home)?;
        let _ = run_quiet("xfce4-panel", &["--restart"]);
    }
    let _ = fs::remove_file(home.join(".config/caramos/panel-align"));
    let _ = fs::remove_file(home.join(".config/caramos/accent.hex"));
    let _ = fs::remove_file(home.join(".config/caramos/looks-undo.json"));
    let _ = fs::remove_file(home.join(".config/caramos/active-look.json"));
    let _ = fs::remove_file(home.join(".config/gtk-4.0/gtk.css"));
    let _ = fs::remove_file(home.join(".config/gtk-3.0/gtk.css"));
    let _ = run_quiet("dconf", &["reset", "/org/gnome/shell/enabled-extensions"]);
    for dconf_path in [
        "/org/gnome/shell/extensions/dash-to-panel/",
        "/org/gnome/shell/extensions/arcmenu/",
        "/org/gnome/shell/extensions/ding/",
    ] {
        let _ = run_quiet("dconf", &["reset", "-f", dconf_path]);
    }
    gset("org.gnome.desktop.interface", "color-scheme", "default");
    gset("org.gnome.desktop.interface", "accent-color", "green");
    gset(
        "org.gnome.desktop.wm.preferences",
        "button-layout",
        ":minimize,maximize,close",
    );
    gset("org.gnome.desktop.interface", "enable-hot-corners", "false");
    crate::theme_apply::run_apply_theme(true)
}

// ---------------------------------------------------------------------------
// Education School-Lab Language Toggle (VN <-> English SGK Tin học, giữ Lotus)
// ---------------------------------------------------------------------------

pub(crate) fn render_education_locale(mode: &str) -> Result<String, CaramUiError> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "en" | "english" => {
            Ok("LANG=en_US.UTF-8\nLANGUAGE=en_US:en\nLC_PAPER=vi_VN.UTF-8\n".to_string())
        }
        "vi" | "vietnamese" => Ok("LANG=vi_VN.UTF-8\nLANGUAGE=vi_VN:vi\n".to_string()),
        other => Err(CaramUiError::InvalidArgs(format!(
            "Chế độ ngôn ngữ không hợp lệ '{}'. Dùng 'vi', 'en' hoặc 'toggle'.",
            other
        ))),
    }
}

pub(crate) fn render_xsessionrc_locale_snippet(mode: &str) -> Result<String, CaramUiError> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "en" | "english" => Ok(
            "# CaramOS Education locale override\nexport LANG=en_US.UTF-8\nexport LANGUAGE=en_US:en\nexport LC_PAPER=vi_VN.UTF-8\n"
                .to_string(),
        ),
        "vi" | "vietnamese" => Ok(
            "# CaramOS Education locale override\nexport LANG=vi_VN.UTF-8\nexport LANGUAGE=vi_VN:vi\n"
                .to_string(),
        ),
        other => Err(CaramUiError::InvalidArgs(format!(
            "Chế độ ngôn ngữ không hợp lệ '{}'.",
            other
        ))),
    }
}

fn detect_current_education_lang(home: &Path) -> &'static str {
    for path in [
        home.join(".config/locale.conf"),
        home.join(".xsessionrc"),
        PathBuf::from("/etc/default/locale"),
    ] {
        if let Ok(raw) = fs::read_to_string(&path) {
            if raw.contains("LANG=en_US") {
                return "en";
            }
            if raw.contains("LANG=vi_VN") {
                return "vi";
            }
        }
    }
    "vi"
}

pub fn run_education_lang(mode: &str) -> Result<(), CaramUiError> {
    let home = user_home();
    let resolved = if mode.trim().eq_ignore_ascii_case("toggle") {
        if detect_current_education_lang(&home) == "en" {
            "vi"
        } else {
            "en"
        }
    } else {
        mode.trim()
    };

    let content = render_education_locale(resolved)?;
    let xsession = render_xsessionrc_locale_snippet(resolved)?;
    let user_locale = home.join(".config/locale.conf");
    atomic_write_bytes(&user_locale, content.as_bytes())?;
    atomic_write_bytes(&home.join(".xsessionrc"), xsession.as_bytes())?;

    if env::var("EUID").ok().as_deref() == Some("0")
        || Command::new("id")
            .arg("-u")
            .env("PATH", SYS_PATH)
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim() == "0")
            .unwrap_or(false)
    {
        let _ = atomic_write_bytes(Path::new("/etc/default/locale"), content.as_bytes());
        let _ = atomic_write_bytes(Path::new("/etc/locale.conf"), content.as_bytes());
    }

    let (title, body) = if resolved.eq_ignore_ascii_case("en")
        || resolved.eq_ignore_ascii_case("english")
    {
        (
            "Đã chuyển giao diện sang Tiếng Anh (SGK Tin học)",
            "Bộ gõ tiếng Việt Lotus vẫn được giữ nguyên. Đăng xuất và đăng nhập lại để áp dụng toàn bộ menu.",
        )
    } else {
        (
            "Đã chuyển giao diện về Tiếng Việt",
            "Đăng xuất và đăng nhập lại để toàn bộ giao diện trở về Tiếng Việt.",
        )
    };
    let _ = run_quiet("notify-send", &["-i", "caramos-logo", title, body]);
    Ok(())
}

// ---------------------------------------------------------------------------
// Đồng bộ cấu hình hệ thống OTA tương thích ngược (v0.1.0 / v0.1.2-testing.2 → mới hơn)
// ---------------------------------------------------------------------------

/// Danh sách vùng cho phép gốc từ `v0.1.0` của `caramos-update-center`.
/// Mọi gói `caramos-ota-bundle-*.tar.gz` phát hành từ CI phải nằm gọn trong tập tiền tố này
/// để các máy đang chạy `v0.1.0`, `v0.1.1`, `v0.1.2-testing.1`, `v0.1.2-testing.2` cập nhật OTA
/// thành công mà không bị lỗi "Gói OTA chứa mục ngoài vùng cho phép của CaramOS".
pub const LEGACY_V010_OTA_ALLOWED_PREFIXES: &[&str] = &[
    "usr/local/bin/caramos-",
    "usr/share/backgrounds/caramos/",
    "usr/share/backgrounds/caramos-login.png",
    "usr/share/cinnamon-background-properties/caramos.xml",
    "usr/share/gnome-background-properties/caramos.xml",
    "usr/share/pixmaps/caramos-",
    "usr/share/icons/hicolor/",
    "usr/share/applications/caramos-",
    "usr/share/cinnamon/applets/caramos-",
    "usr/share/cinnamon/styles.d/",
    "usr/share/gnome-shell/extensions/caramos-shell@caramos/",
    "usr/share/themes/CaramOS-",
    "usr/share/themes/Cinnamon-Delight",
    "usr/share/glib-2.0/schemas/",
    "usr/share/locale/vi/LC_MESSAGES/caramos-",
    "usr/share/caramos/",
    "usr/share/caramos-app-center/",
    "usr/share/plymouth/themes/caramos/",
    "usr/share/polkit-1/actions/org.caramos.policy",
    "usr/share/cups/usb/caramos-",
    "usr/lib/udev/rules.d/",
    "usr/lib/systemd/system/caramos-",
    "usr/lib/systemd/system/grub-common.service.d/caramos-",
    "usr/lib/systemd/user/caramos-",
    "etc/dconf/db/local.d/",
    "etc/fastfetch/",
    "etc/xdg/fastfetch/",
    "etc/xdg/xfce4/",
    "etc/xdg/caramos-xfce/",
    "etc/xdg/autostart/caramos-",
    "etc/calamares/branding/caramos/",
    "etc/lightdm/",
    "etc/gdm3/",
    "etc/environment.d/60-caramos-",
    "etc/X11/Xsession.d/61caramos-",
    "etc/ssh/sshd_config.d/60-caramos-",
    "etc/default/grub.d/",
    "etc/kernel/postinst.d/99-caramos-limine",
    "etc/kernel/postrm.d/99-caramos-limine",
    "etc/systemd/zram-generator.conf",
    "etc/profile.d/caramos-",
    "boot/grub/themes/caramos/",
    "boot/limine/",
    "etc/caramos-version",
    "etc/caramos-release",
    "etc/caramos-edition",
    "etc/caramos-bootloader",
    "etc/caramos-report-url",
    "etc/caramos-freeze.conf",
    "etc/initramfs-tools/hooks/caramos-freeze",
    "etc/initramfs-tools/scripts/init-bottom/caramos-freeze",
    "usr/share/xfce4/helpers/caramos-terminal.desktop",
];

/// Danh sách trắng các tệp cấu hình hệ thống được đóng gói trong `/usr/share/caramos/ota-sys/`
/// để tương thích ngược tuyệt đối với `caramos-update-center` phiên bản cũ, sau đó được
/// `caramos-ui sync-ota-sys` cài đặt nguyên tử vào đúng đích hệ thống.
const OTA_SYS_SYNC_MAP: &[(&str, u32)] = &[
    ("etc/default/earlyoom", 0o644),
    ("etc/modprobe.d/60-caramos-legacy-bios.conf", 0o644),
    ("etc/sysctl.d/60-caramos-memory.conf", 0o644),
    ("etc/systemd/journald.conf.d/60-caramos-ram.conf", 0o644),
    ("etc/xdg/mimeapps.list", 0o644),
    ("etc/skel/.face", 0o644),
    (
        "usr/share/icons/Tela-circle/scalable/apps/caramos-logo.svg",
        0o644,
    ),
    (
        "usr/share/icons/Tela-circle/scalable/apps/distributor-logo.svg",
        0o644,
    ),
    (
        "usr/share/icons/Tela-circle/scalable/places/start-here.svg",
        0o644,
    ),
];

fn normalize_ota_path(raw: &str) -> Option<&str> {
    let trimmed = raw.trim_end_matches(['\n', '\r']);
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\\') {
        return None;
    }
    let rel = trimmed.strip_prefix("./").unwrap_or(trimmed);
    if rel.starts_with('/') || rel.split('/').any(|seg| seg == "..") {
        return None;
    }
    Some(rel)
}

pub(crate) fn validate_legacy_ota_path(raw: &str) -> bool {
    let Some(rel) = normalize_ota_path(raw) else {
        return false;
    };
    if rel.is_empty() || rel == "." {
        return true;
    }
    if let Some(dir) = rel.strip_suffix('/') {
        let with_slash = format!("{}/", dir);
        return LEGACY_V010_OTA_ALLOWED_PREFIXES
            .iter()
            .any(|p| p.starts_with(&with_slash) || with_slash.starts_with(p));
    }
    LEGACY_V010_OTA_ALLOWED_PREFIXES
        .iter()
        .any(|p| rel.starts_with(p))
}

pub(crate) fn validate_legacy_ota_tar_entry(name: &str, verbose_line: &str) -> bool {
    let kind = verbose_line.chars().next().unwrap_or('?');
    if !validate_legacy_ota_path(name) {
        return false;
    }
    match kind {
        '-' | 'd' => true,
        'l' => {
            let Some((_, raw_target)) = verbose_line.rsplit_once(" -> ") else {
                return false;
            };
            let target = raw_target.trim();
            if target.is_empty()
                || target.starts_with('/')
                || target.contains('\\')
                || target.contains('\0')
                || target.split('/').any(|seg| seg == "..")
            {
                return false;
            }
            let Some(rel_name) = normalize_ota_path(name) else {
                return false;
            };
            let resolved = match rel_name.rsplit_once('/') {
                Some((parent, _)) => format!("{}/{}", parent, target),
                None => target.to_string(),
            };
            validate_legacy_ota_path(&resolved)
        }
        _ => false,
    }
}

fn tar_list_entries(args: &[&str], bundle: &Path) -> Result<Vec<String>, CaramUiError> {
    let out = Command::new("tar")
        .arg("--quoting-style=literal")
        .args(args)
        .arg(bundle)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .map_err(|e| CaramUiError::Io {
            context: format!("Chạy tar kiểm tra '{}'", bundle.display()),
            source: e,
        })?;
    if !out.status.success() {
        return Err(CaramUiError::SystemCommand(format!(
            "tar thất bại với '{}': {}",
            bundle.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(ToString::to_string)
        .collect())
}

/// Kiểm định một gói `caramos-ota-bundle-*.tar.gz` thực tế xem 100% mục bên trong có tương thích
/// ngược với trình cập nhật `v0.1.0`..`v0.1.2-testing.2` hay không.
pub fn run_verify_ota_bundle(bundle: &Path) -> Result<(), CaramUiError> {
    if !bundle.is_file() {
        return Err(CaramUiError::InvalidArgs(format!(
            "Không tìm thấy tệp gói OTA '{}'",
            bundle.display()
        )));
    }
    let names = tar_list_entries(&["-tzf"], bundle)?;
    let verbose = tar_list_entries(&["-tvzf"], bundle)?;
    if names.len() != verbose.len() {
        return Err(CaramUiError::SystemCommand(
            "Danh sách tệp trong gói OTA không nhất quán giữa -tzf và -tvzf".to_string(),
        ));
    }
    let mut bad: Vec<String> = Vec::new();
    for (name, line) in names.iter().zip(verbose.iter()) {
        if !validate_legacy_ota_tar_entry(name, line) {
            bad.push(format!("{} ({})", name, line));
        }
    }
    if !bad.is_empty() {
        return Err(CaramUiError::InvalidArgs(format!(
            "Gói OTA '{}' chứa {} mục nằm ngoài danh sách cho phép v0.1.0..v0.1.2-testing.2 (hãy chuyển vào usr/share/caramos/ota-sys/): {}",
            bundle.display(),
            bad.len(),
            bad.join("; ")
        )));
    }
    println!(
        "[OK] Gói OTA '{}' ({} mục) tương thích ngược 100% với CaramOS v0.1.0+",
        bundle.display(),
        names.len()
    );
    Ok(())
}

/// Đồng bộ nguyên tử các tệp trong `<root>/usr/share/caramos/ota-sys/` ra đúng đích hệ thống
/// và đảm bảo liên kết bộ sinh môi trường đồ họa `60-caramos-graphics`.
pub(crate) fn sync_ota_sys_in(root: &Path) -> Result<usize, CaramUiError> {
    let stage_dir = root.join("usr/share/caramos/ota-sys");
    let mut updated = 0usize;

    if stage_dir.is_dir() {
        for &(rel, mode) in OTA_SYS_SYNC_MAP {
            let src = stage_dir.join(rel);
            let Ok(meta) = fs::symlink_metadata(&src) else {
                continue;
            };
            if !meta.file_type().is_file() {
                continue;
            }
            let bytes = fs::read(&src).map_err(|e| CaramUiError::Io {
                context: format!("Đọc tệp staging OTA '{}'", src.display()),
                source: e,
            })?;
            let dst = root.join(rel);
            let same = fs::read(&dst).map(|cur| cur == bytes).unwrap_or(false);
            if !same {
                atomic_write_bytes_with_mode(&dst, &bytes, mode)?;
                updated += 1;
            }
        }
    }

    #[cfg(unix)]
    {
        let edition = fs::read_to_string(root.join("etc/caramos-edition"))
            .ok()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "desktop".to_string());
        if edition != "server" && root.join("usr/local/bin/caramos-ui").is_file() {
            let gen_dir = root.join("usr/lib/systemd/user-environment-generators");
            let gen_link = gen_dir.join("60-caramos-graphics");
            let desired = Path::new("/usr/local/bin/caramos-ui");
            let already_ok = fs::read_link(&gen_link)
                .map(|cur| cur == desired)
                .unwrap_or(false);
            if !already_ok {
                fs::create_dir_all(&gen_dir).map_err(|e| CaramUiError::Io {
                    context: format!("Tạo thư mục '{}'", gen_dir.display()),
                    source: e,
                })?;
                let _ = fs::remove_file(&gen_link);
                std::os::unix::fs::symlink(desired, &gen_link).map_err(|e| CaramUiError::Io {
                    context: format!("Tạo liên kết '{}'", gen_link.display()),
                    source: e,
                })?;
                updated += 1;
            }
        }
    }

    Ok(updated)
}

pub fn run_sync_ota_sys() -> Result<(), CaramUiError> {
    let changed = sync_ota_sys_in(Path::new("/"))?;
    if changed > 0 {
        let _ = run_quiet("sysctl", &["--system"]);
        let _ = run_quiet("systemctl", &["daemon-reload"]);
        if Path::new("/usr/share/icons/Tela-circle").is_dir() {
            let _ = run_quiet(
                "gtk-update-icon-cache",
                &["-f", "-q", "/usr/share/icons/Tela-circle"],
            );
        }
        let _ = run_quiet("update-desktop-database", &["/usr/share/applications"]);
    }
    Ok(())
}

pub fn sync_ota_sys_best_effort() {
    let _ = run_sync_ota_sys();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn boot_success_requires_60s_local_graphical_session() {
        let s = LoginSessionInfo::parse_show_session(
            "Class=user\nType=wayland\nRemote=no\nTimestampMonotonic=10000000\n",
        );
        assert!(!desktop_session_reached(55.0, std::slice::from_ref(&s)));
        assert!(desktop_session_reached(75.0, std::slice::from_ref(&s)));

        let remote_s = LoginSessionInfo::parse_show_session(
            "Class=user\nType=wayland\nRemote=yes\nTimestampMonotonic=10000000\n",
        );
        assert!(!desktop_session_reached(500.0, &[remote_s]));

        let tty_s = LoginSessionInfo::parse_show_session(
            "Class=user\nType=tty\nRemote=no\nTimestampMonotonic=10000000\n",
        );
        assert!(!desktop_session_reached(500.0, &[tty_s]));
        assert_eq!(parse_proc_uptime("123.45 456.78\n"), Some(123.45));
    }

    #[test]
    fn sound_level_guard_parses_alsa_sinks_channel_levels_and_events() {
        let sinks = "46\talsa_output.pci-0000_00_1f.3.hdmi-stereo\tPipeWire\ts32le\tIDLE\n\
                     52\tbluez_output.00_11_22.1\tPipeWire\ts16le\tIDLE\n\
                     57\talsa_output.usb-Audio-00.analog-stereo\tPipeWire\ts16le\tIDLE\n";
        assert_eq!(parse_alsa_sink_ids(sinks), vec!["46", "57"]);

        let vol = "Volume: front-left: 30000 /  46% / -20.33 dB,   front-right: 34000 /  52% / -17.05 dB\n        balance 0.12\n";
        assert_eq!(parse_sink_channel_volumes(vol), vec!["30000", "34000"]);

        assert_eq!(
            parse_new_sink_event_id("Event 'new' on sink #57"),
            Some("57".to_string())
        );
        assert_eq!(parse_new_sink_event_id("Event 'change' on sink #46"), None);
        assert_eq!(parse_new_sink_event_id("Event 'new' on source #60"), None);
    }

    #[test]
    fn limine_conf_renderer_orders_kernels_and_adds_windows_chainload() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("vmlinuz-6.12.10-amd64"), b"k1").unwrap();
        fs::write(dir.path().join("initrd.img-6.12.10-amd64"), b"i1").unwrap();
        fs::write(dir.path().join("vmlinuz-6.12.22-amd64"), b"k2").unwrap();
        fs::write(dir.path().join("initrd.img-6.12.22-amd64"), b"i2").unwrap();

        let kernels = discover_boot_kernels(dir.path());
        assert_eq!(kernels.len(), 2);
        assert_eq!(kernels[0].version, "6.12.22-amd64");
        assert_eq!(kernels[1].version, "6.12.10-amd64");

        let root_arg =
            extract_root_arg_from_fstab("# comment\nUUID=abc-123 / ext4 defaults 0 1\n").unwrap();
        assert_eq!(root_arg, "root=UUID=abc-123");

        let conf = render_installed_limine_conf("0.1.0", "desktop", &kernels, &root_arg, true);
        assert!(conf.contains("protocol: linux"));
        assert!(conf.contains("vmlinuz-6.12.22-amd64"));
        assert!(conf.contains("Chế độ cứu hộ"));
        assert!(conf.contains("Windows Boot Manager"));
        assert!(conf.contains("efi_chainload"));

        let efi_conf = render_installed_limine_conf_with_prefix(
            "0.1.0",
            "desktop",
            &kernels,
            &root_arg,
            true,
            "/caramos-boot",
        );
        assert!(efi_conf.contains("boot():/caramos-boot/vmlinuz-6.12.22-amd64"));
        assert!(efi_conf.contains("boot():/caramos-boot/limine/background.png"));
    }

    #[test]
    fn restore_look_and_daily_wallpaper_and_education_lang_work() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("xdg/xfce4");
        fs::create_dir_all(src.join("xfconf/xfce-perchannel-xml")).unwrap();
        fs::create_dir_all(src.join("panel")).unwrap();
        fs::write(
            src.join("xfconf/xfce-perchannel-xml/xfce4-panel.xml"),
            b"<channel/>",
        )
        .unwrap();
        fs::write(src.join("panel/docklike.rc"), b"[user]\n").unwrap();

        let home = dir.path().join("home");
        let n = restore_xfce_configs_from(&src, &home).unwrap();
        assert_eq!(n, 2);
        assert!(home
            .join(".config/xfce4/xfconf/xfce-perchannel-xml/xfce4-panel.xml")
            .is_file());
        assert!(home.join(".config/xfce4/panel/docklike.rc").is_file());

        let photo = select_photo_for_day(42);
        let xml = render_gnome_background_xml(Path::new("/tmp/a.jpg"), photo.title);
        assert!(xml.contains("Việt Nam mỗi ngày"));
        assert!(xml.contains("/tmp/a.jpg"));

        let en_loc = render_education_locale("en").unwrap();
        assert!(en_loc.contains("LANG=en_US.UTF-8"));
        assert!(en_loc.contains("LANGUAGE=en_US:en"));
        assert!(render_education_locale("vi")
            .unwrap()
            .contains("LANGUAGE=vi_VN:vi"));
        assert!(render_xsessionrc_locale_snippet("en")
            .unwrap()
            .contains("export LANGUAGE=en_US:en"));
        assert!(render_education_locale("fr").is_err());
    }

    #[test]
    fn sync_ota_sys_copies_whitelisted_files_and_installs_graphics_generator_link() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("usr/local/bin")).unwrap();
        fs::write(root.join("usr/local/bin/caramos-ui"), b"bin").unwrap();
        fs::create_dir_all(root.join("etc")).unwrap();
        fs::write(root.join("etc/caramos-edition"), b"desktop\n").unwrap();

        let stage = root.join("usr/share/caramos/ota-sys");
        fs::create_dir_all(stage.join("etc/default")).unwrap();
        fs::create_dir_all(stage.join("etc/xdg")).unwrap();
        fs::create_dir_all(stage.join("etc/modprobe.d")).unwrap();
        fs::write(
            stage.join("etc/default/earlyoom"),
            b"EARLYOOM_ARGS=\"-r 0\"\n",
        )
        .unwrap();
        fs::write(
            stage.join("etc/xdg/mimeapps.list"),
            b"[Default Applications]\napplication/x-deb=caramos-deb-installer.desktop;\n",
        )
        .unwrap();
        fs::write(
            stage.join("etc/modprobe.d/60-caramos-legacy-bios.conf"),
            b"blacklist floppy\n",
        )
        .unwrap();
        // Tệp ngoài danh sách trắng tuyệt đối không được sao chép ra hệ thống
        fs::write(stage.join("etc/shadow"), b"nope").unwrap();

        let first = sync_ota_sys_in(root).unwrap();
        assert_eq!(first, 4); // 3 tệp + 1 symlink 60-caramos-graphics
        assert!(root.join("etc/default/earlyoom").is_file());
        assert!(root.join("etc/xdg/mimeapps.list").is_file());
        assert!(root
            .join("etc/modprobe.d/60-caramos-legacy-bios.conf")
            .is_file());
        assert!(!root.join("etc/shadow").exists());
        assert_eq!(
            fs::read_link(
                root.join("usr/lib/systemd/user-environment-generators/60-caramos-graphics")
            )
            .unwrap(),
            PathBuf::from("/usr/local/bin/caramos-ui")
        );

        // Chạy lần 2 phải idempotent (0 thay đổi)
        let second = sync_ota_sys_in(root).unwrap();
        assert_eq!(second, 0);
    }

    #[test]
    fn verify_ota_bundle_accepts_staged_ota_sys_and_rejects_legacy_disallowed_paths() {
        let dir = tempdir().unwrap();
        let good_stage = dir.path().join("good");
        fs::create_dir_all(good_stage.join("usr/local/bin")).unwrap();
        fs::create_dir_all(good_stage.join("usr/share/caramos/ota-sys/etc/default")).unwrap();
        fs::write(good_stage.join("usr/local/bin/caramos-ui"), b"ui").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            "caramos-ui",
            good_stage.join("usr/local/bin/caramos-terminal"),
        )
        .unwrap();
        fs::write(
            good_stage.join("usr/share/caramos/ota-sys/etc/default/earlyoom"),
            b"ok\n",
        )
        .unwrap();
        let good_tar = dir.path().join("good.tar.gz");
        let st = Command::new("tar")
            .args([
                "--hard-dereference",
                "-czf",
                &good_tar.to_string_lossy(),
                "-C",
                &good_stage.to_string_lossy(),
                ".",
            ])
            .status()
            .unwrap();
        assert!(st.success());
        run_verify_ota_bundle(&good_tar).unwrap();

        let bad_stage = dir.path().join("bad");
        fs::create_dir_all(bad_stage.join("etc/default")).unwrap();
        fs::write(bad_stage.join("etc/default/earlyoom"), b"bad-at-root\n").unwrap();
        let bad_tar = dir.path().join("bad.tar.gz");
        let st2 = Command::new("tar")
            .args([
                "--hard-dereference",
                "-czf",
                &bad_tar.to_string_lossy(),
                "-C",
                &bad_stage.to_string_lossy(),
                ".",
            ])
            .status()
            .unwrap();
        assert!(st2.success());
        assert!(run_verify_ota_bundle(&bad_tar).is_err());
    }

    #[test]
    fn xfce_monitor_targets_and_wallpaper_validation_work() {
        let xrandr = "\
Screen 0: minimum 320 x 200, current 1920 x 1080, maximum 8192 x 8192
Virtual-1 connected primary 1920x1080+0+0 (normal left) 0mm x 0mm
HDMI-1 disconnected (normal left)
eDP-1 connected 1366x768+0+0 (normal left) 0mm x 0mm
Virtual-1 connected 1920x1080+0+0
";
        let monitors = parse_xrandr_monitor_names(xrandr);
        assert_eq!(monitors, vec!["Virtual-1", "eDP-1"]);

        let props = "/backdrop/screen0/monitor0/workspace0/last-image\n\
                     /backdrop/screen0/monitorVirtual-1/workspace0/last-image\n\
                     /backdrop/screen0/monitor0/workspace0/image-style\n";
        let targets = collect_xfce_wallpaper_targets(props, &monitors);
        assert_eq!(
            targets,
            vec![
                "/backdrop/screen0/monitor0/workspace0",
                "/backdrop/screen0/monitorVirtual-1/workspace0",
                "/backdrop/screen0/monitoreDP-1/workspace0",
            ]
        );

        let fake_html = format!("<html><body>{}</body></html>", "error ".repeat(2200));
        assert!(fake_html.len() > 8_192);
        assert!(!is_valid_wallpaper_image_bytes(fake_html.as_bytes()));
        assert!(!is_valid_wallpaper_image_bytes(&[0xFF, 0xD8, 0xFF]));

        let mut tiny_png = Vec::new();
        image::RgbImage::new(64, 64)
            .write_to(
                &mut std::io::Cursor::new(&mut tiny_png),
                image::ImageFormat::Png,
            )
            .unwrap();
        assert!(!is_valid_wallpaper_image_bytes(&tiny_png));

        let mut ok_png = Vec::new();
        image::RgbImage::new(640, 360)
            .write_to(
                &mut std::io::Cursor::new(&mut ok_png),
                image::ImageFormat::Png,
            )
            .unwrap();
        assert!(is_valid_wallpaper_image_bytes(&ok_png));

        let xml = render_gnome_background_xml(
            Path::new("/tmp/a & b's <wall>.jpg"),
            "Vịnh Hạ Long & \"Bình minh\"",
        );
        assert!(xml.contains("Vịnh Hạ Long &amp; &quot;Bình minh&quot;"));
        assert!(xml.contains("/tmp/a &amp; b&apos;s &lt;wall&gt;.jpg"));
        assert_eq!(
            percent_encode_file_uri(Path::new("/tmp/ảnh nền 1.jpg")),
            "file:///tmp/%E1%BA%A3nh%20n%E1%BB%81n%201.jpg"
        );
    }
}
