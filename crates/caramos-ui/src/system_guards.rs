use crate::control::{cmd_stdout, gset, run_quiet, user_home, SYS_PATH};
use crate::{atomic_write_bytes, CaramUiError};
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

pub(crate) fn render_installed_limine_conf(
    version: &str,
    edition: &str,
    kernels: &[KernelPair],
    root_arg: &str,
    has_windows_efi: bool,
) -> String {
    let graphical = edition != "server";
    let mut out = format!(
        "timeout: 5\n\
         graphics: yes\n\
         interface_branding: CaramOS {v} ({ed})\n\
         interface_branding_colour: 3\n\
         wallpaper: boot():/boot/limine/background.png\n\
         wallpaper_style: stretched\n\
         term_background: 0b0d12\n\
         term_foreground: e8e2d8\n\
         term_palette_bright: 5c5955;e06c75;56b6c2;f6a623;61afef;c678dd;56b6c2;ffffff\n\n",
        v = version,
        ed = edition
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
                 kernel_path: boot():/boot/{vmlinuz}\n\
                 module_path: boot():/boot/{initrd}\n\
                 cmdline: {root} {extra}\n\n",
            title = title,
            vmlinuz = k.vmlinuz,
            initrd = k.initrd,
            root = root_arg,
            extra = extra_args,
        ));
        if idx == 0 {
            out.push_str(&format!(
                "/CaramOS {v} (Chế độ cứu hộ — Recovery Linux {kv})\n\
                     protocol: linux\n\
                     kernel_path: boot():/boot/{vmlinuz}\n\
                     module_path: boot():/boot/{initrd}\n\
                     cmdline: {root} ro single nomodeset\n\n",
                v = version,
                kv = k.version,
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
    let conf =
        render_installed_limine_conf(&version, &edition, &kernels, &root_arg, has_windows_efi);

    atomic_write_bytes(Path::new("/boot/limine/limine.conf"), conf.as_bytes())?;
    if Path::new("/boot/efi/EFI/BOOT").is_dir() {
        let _ = atomic_write_bytes(Path::new("/boot/efi/EFI/BOOT/limine.conf"), conf.as_bytes());
    }
    if Path::new("/boot/efi/EFI/caramos").is_dir() {
        let _ = atomic_write_bytes(
            Path::new("/boot/efi/EFI/caramos/limine.conf"),
            conf.as_bytes(),
        );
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
        if let Some(src) = efi_src {
            if let Ok(bytes) = fs::read(&src) {
                let _ = atomic_write_bytes(Path::new("/boot/efi/EFI/BOOT/BOOTX64.EFI"), &bytes);
                let _ = atomic_write_bytes(Path::new("/boot/efi/EFI/caramos/BOOTX64.EFI"), &bytes);
            }
        }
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
        let bios_sys = limine_share.join("limine-bios.sys");
        if bios_sys.is_file() {
            if let Ok(bytes) = fs::read(&bios_sys) {
                let _ = atomic_write_bytes(Path::new("/boot/limine/limine-bios.sys"), &bytes);
            }
        }
        let _ = run_quiet("limine", &["bios-install", disk]);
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
    url: "https://upload.wikimedia.org/wikipedia/commons/thumb/3/3c/Hoang_Su_Phi_terraces.jpg/1920px-Hoang_Su_Phi_terraces.jpg",
};

const VIETNAM_PHOTOS: &[VietnamPhoto] = &[
    DEFAULT_VIETNAM_PHOTO,
    VietnamPhoto {
        slug: "ban-gioc-waterfall",
        title: "Thác Bản Giốc, Cao Bằng",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://upload.wikimedia.org/wikipedia/commons/thumb/b/b7/Ban_Gioc_-_Detian_Falls.jpg/1920px-Ban_Gioc_-_Detian_Falls.jpg",
    },
    VietnamPhoto {
        slug: "ha-long-bay",
        title: "Vịnh Hạ Long, Quảng Ninh",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://upload.wikimedia.org/wikipedia/commons/thumb/d/d3/Ha_Long_Bay_in_Vietnam.jpg/1920px-Ha_Long_Bay_in_Vietnam.jpg",
    },
    VietnamPhoto {
        slug: "trang-an-ninh-binh",
        title: "Quần thể danh thắng Tràng An, Ninh Bình",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://upload.wikimedia.org/wikipedia/commons/thumb/9/9f/Trang_An_Ninh_Binh.jpg/1920px-Trang_An_Ninh_Binh.jpg",
    },
    VietnamPhoto {
        slug: "hoi-an-ancient-town",
        title: "Phố cổ Hội An, Quảng Nam",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://upload.wikimedia.org/wikipedia/commons/thumb/e/e5/Hoi_An_Lanterns.jpg/1920px-Hoi_An_Lanterns.jpg",
    },
    VietnamPhoto {
        slug: "son-doong-cave",
        title: "Hang Sơn Đoòng, Quảng Bình",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://upload.wikimedia.org/wikipedia/commons/thumb/1/1c/Son_Doong_Cave.jpg/1920px-Son_Doong_Cave.jpg",
    },
    VietnamPhoto {
        slug: "mu-cang-chai-autumn",
        title: "Mù Cang Chải mùa lúa chín, Yên Bái",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://upload.wikimedia.org/wikipedia/commons/thumb/8/86/Mu_Cang_Chai_terraces.jpg/1920px-Mu_Cang_Chai_terraces.jpg",
    },
    VietnamPhoto {
        slug: "da-lat-pine-hills",
        title: "Đồi thông bình minh Đà Lạt, Lâm Đồng",
        author: "Wikimedia Commons Contributors",
        license: "CC BY-SA 4.0",
        url: "https://upload.wikimedia.org/wikipedia/commons/thumb/5/55/Dalat_morning_mist.jpg/1920px-Dalat_morning_mist.jpg",
    },
];

pub(crate) fn select_photo_for_day(day_index: u64) -> &'static VietnamPhoto {
    let idx = (day_index as usize) % VIETNAM_PHOTOS.len();
    VIETNAM_PHOTOS.get(idx).unwrap_or(&DEFAULT_VIETNAM_PHOTO)
}

pub(crate) fn render_gnome_background_xml(photo_path: &Path, title: &str) -> String {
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
        title = title,
        path = photo_path.display()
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

    if !img_path.is_file() {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(20))
            .build();
        if let Ok(resp) = agent
            .get(photo.url)
            .set("User-Agent", "CaramOS-DailyWallpaper/0.1")
            .call()
        {
            let mut bytes = Vec::new();
            if resp.into_reader().read_to_end(&mut bytes).is_ok() && bytes.len() > 8_192 {
                let _ = atomic_write_bytes(&img_path, &bytes);
            }
        }
    }

    let chosen = if img_path.is_file() {
        img_path
    } else {
        PathBuf::from("/usr/share/backgrounds/caramos/03-sage-mist-2k.jpg")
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
            let uri = format!("file://{}", chosen.display());
            gset("org.gnome.desktop.background", "picture-uri", &uri);
            gset("org.gnome.desktop.background", "picture-uri-dark", &uri);
            gset("org.gnome.desktop.background", "picture-options", "zoom");
            apply_xfce_wallpaper_all_monitors(&chosen);
        }
    }
    Ok(())
}

pub(crate) fn apply_xfce_wallpaper_all_monitors(path: &Path) {
    let Some(props) = cmd_stdout("xfconf-query", &["-c", "xfce4-desktop", "-l"]) else {
        return;
    };
    let path_s = path.to_string_lossy().to_string();
    for line in props.lines() {
        let trimmed = line.trim();
        if trimmed.ends_with("/last-image") {
            let _ = run_quiet(
                "xfconf-query",
                &[
                    "-c",
                    "xfce4-desktop",
                    "-p",
                    trimmed,
                    "--create",
                    "-t",
                    "string",
                    "-s",
                    &path_s,
                ],
            );
        }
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
        let _ = restore_xfce_configs_from(xfce_defaults, &home)?;
        let _ = run_quiet("xfce4-panel", &["--restart"]);
    }
    let _ = run_quiet(
        "dconf",
        &["reset", "-f", "/org/gnome/shell/extensions/dash-to-panel/"],
    );
    crate::theme_apply::run_apply_theme(true)
}

// ---------------------------------------------------------------------------
// Education School-Lab Language Toggle (VN <-> English SGK Tin học, giữ Lotus)
// ---------------------------------------------------------------------------

pub(crate) fn render_education_locale(mode: &str) -> Result<String, CaramUiError> {
    match mode.trim().to_ascii_lowercase().as_str() {
        "en" | "english" => Ok("LANG=en_US.UTF-8\nLC_PAPER=vi_VN.UTF-8\n".to_string()),
        "vi" | "vietnamese" => Ok("LANG=vi_VN.UTF-8\nLANGUAGE=vi_VN:vi\n".to_string()),
        other => Err(CaramUiError::InvalidArgs(format!(
            "Chế độ ngôn ngữ không hợp lệ '{}'. Dùng 'vi' hoặc 'en'.",
            other
        ))),
    }
}

pub fn run_education_lang(mode: &str) -> Result<(), CaramUiError> {
    let content = render_education_locale(mode)?;
    let home = user_home();
    let user_locale = home.join(".config/locale.conf");
    atomic_write_bytes(&user_locale, content.as_bytes())?;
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
    Ok(())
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

        let conf = render_installed_limine_conf("0.1.0-rc.2", "desktop", &kernels, &root_arg, true);
        assert!(conf.contains("protocol: linux"));
        assert!(conf.contains("vmlinuz-6.12.22-amd64"));
        assert!(conf.contains("Chế độ cứu hộ"));
        assert!(conf.contains("Windows Boot Manager"));
        assert!(conf.contains("efi_chainload"));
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

        assert!(render_education_locale("en")
            .unwrap()
            .contains("LANG=en_US.UTF-8"));
        assert!(render_education_locale("vi")
            .unwrap()
            .contains("LANGUAGE=vi_VN:vi"));
        assert!(render_education_locale("fr").is_err());
    }
}
