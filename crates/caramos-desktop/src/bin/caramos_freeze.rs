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

//! CaramOS Disk Freeze (`caramos-freeze`) — 100% Rust CLI + GTK4/libadwaita GUI.
//!
//! Đóng băng phân vùng gốc (`/`) bằng Linux kernel `overlayfs` ngay từ tầng `initramfs`
//! dành cho phòng máy trường học CaramOS Education:
//! - Tắt mặc định sau cài đặt (`thawed`) để giáo viên cài đủ phần mềm phòng máy trước.
//! - Chế độ `frozen`: mọi thay đổi trong phiên học sinh nằm trong RAM (`tmpfs`), tự khôi phục
//!   trạng thái sạch sau mỗi lần khởi động lại; bảo vệ mật khẩu qua Polkit `auth_admin`.
//! - Chế độ `thaw-once`: mở băng đúng 1 phiên để cập nhật/cài phần mềm, sau đó tự đóng băng lại.

use caramos_desktop::{
    apply_gtk_renderer_guard, build_caramos_logo_image, install_caramos_css, invoke_self_pkexec,
    is_live_environment, CaramDesktopError,
};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde::Serialize;
use std::cell::{Cell, RefCell};
use std::env;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::thread;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const APP_ID: &str = "org.caramos.Freeze";
const FREEZE_CONF_PATH: &str = "/etc/caramos-freeze.conf";
const LOWER_MOUNT_PATH: &str = "/run/caramos-freeze-lower";
const LOWER_CONF_PATH: &str = "/run/caramos-freeze-lower/etc/caramos-freeze.conf";
const UPPER_BACKEND_PATH: &str = "/run/caramos-freeze-upper/.caramos-freeze-backend";
const SCRATCH_IMG_PATH: &str = "/var/lib/caramos-freeze/scratch.img";
const LOWER_SCRATCH_IMG_PATH: &str = "/run/caramos-freeze-lower/var/lib/caramos-freeze/scratch.img";
const INITRD_READY_MARKER: &str = "/var/lib/caramos-freeze.initrd-v2-ready";
const DEFAULT_SCRATCH_LABEL: &str = "CARAMOS_SCRATCH";
const SAFE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const BYTES_PER_GIB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FreezeBackend {
    Disk,
    Tmpfs,
}

impl FreezeBackend {
    fn as_str(self) -> &'static str {
        match self {
            Self::Disk => "disk",
            Self::Tmpfs => "tmpfs",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "disk" | "hdd" | "ssd" | "storage" => Some(Self::Disk),
            "tmpfs" | "ram" | "memory" => Some(Self::Tmpfs),
            _ => None,
        }
    }

    fn label_vi(self) -> &'static str {
        match self {
            Self::Disk => "Ổ cứng (tiết kiệm RAM)",
            Self::Tmpfs => "RAM tạm (tmpfs)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FreezeMode {
    Frozen,
    ThawOnce,
    Thawed,
}

impl FreezeMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Frozen => "frozen",
            Self::ThawOnce => "thaw-once",
            Self::Thawed => "thawed",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "frozen" | "on" | "enable" => Some(Self::Frozen),
            "thaw-once" | "maintenance" | "once" => Some(Self::ThawOnce),
            "thawed" | "off" | "disable" => Some(Self::Thawed),
            _ => None,
        }
    }

    fn label_vi(self) -> &'static str {
        match self {
            Self::Frozen => "Đóng băng hệ thống",
            Self::ThawOnce => "Mở băng 1 lần để cập nhật",
            Self::Thawed => "Tắt đóng băng (lưu bình thường)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FreezeConfig {
    pub mode: FreezeMode,
    pub backend: FreezeBackend,
    pub tmpfs_size: String,
    pub disk_image_gb: u16,
    pub scratch_label: String,
}

impl Default for FreezeConfig {
    fn default() -> Self {
        Self {
            mode: FreezeMode::Thawed,
            backend: FreezeBackend::Disk,
            tmpfs_size: "50%".to_string(),
            disk_image_gb: 4,
            scratch_label: DEFAULT_SCRATCH_LABEL.to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FreezeStatus {
    pub overlay_active: bool,
    pub is_live: bool,
    pub initramfs_hook_ready: bool,
    pub active_backend: Option<String>,
    pub scratch_partition_present: bool,
    pub next_boot: FreezeConfig,
}

fn validate_tmpfs_size(raw: &str) -> Result<String, CaramDesktopError> {
    let trimmed = raw.trim();
    if let Some(pct_str) = trimmed.strip_suffix('%') {
        if let Ok(pct) = pct_str.parse::<u8>() {
            if (20..=80).contains(&pct) {
                return Ok(format!("{}%", pct));
            }
        }
    }
    Err(CaramDesktopError::InvalidTarget {
        arg: raw.to_string(),
        reason: "Dung lượng RAM tạm phải trong khoảng 20% đến 80% (ví dụ: 50%)",
    })
}

fn validate_disk_image_gb(raw: &str) -> Result<u16, CaramDesktopError> {
    let trimmed = raw.trim();
    if let Ok(gb) = trimmed.parse::<u16>() {
        if (1..=32).contains(&gb) {
            return Ok(gb);
        }
    }
    Err(CaramDesktopError::InvalidTarget {
        arg: raw.to_string(),
        reason: "Dung lượng tệp đệm ổ cứng phải trong khoảng 1 đến 32 GB (ví dụ: 4)",
    })
}

fn validate_scratch_label(raw: &str) -> Result<String, CaramDesktopError> {
    let trimmed = raw.trim();
    let valid_chars = !trimmed.is_empty()
        && trimmed.len() <= 16
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
    if valid_chars {
        return Ok(trimmed.to_string());
    }
    Err(CaramDesktopError::InvalidTarget {
        arg: raw.to_string(),
        reason: "Nhãn phân vùng đệm chỉ được dài 1–16 ký tự ASCII [A-Za-z0-9_-]",
    })
}

fn parse_freeze_conf(raw: &str) -> FreezeConfig {
    let mut cfg = FreezeConfig::default();
    let mut saw_backend = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            match k.trim() {
                "MODE" => {
                    if let Some(m) = FreezeMode::parse(v) {
                        cfg.mode = m;
                    }
                }
                "BACKEND" => {
                    if let Some(b) = FreezeBackend::parse(v) {
                        cfg.backend = b;
                        saw_backend = true;
                    }
                }
                "TMPFS_SIZE" => {
                    if let Ok(valid) = validate_tmpfs_size(v) {
                        cfg.tmpfs_size = valid;
                    }
                }
                "DISK_IMAGE_GB" => {
                    if let Ok(gb) = validate_disk_image_gb(v) {
                        cfg.disk_image_gb = gb;
                    }
                }
                "SCRATCH_LABEL" => {
                    if let Ok(label) = validate_scratch_label(v) {
                        cfg.scratch_label = label;
                    }
                }
                _ => {}
            }
        }
    }
    // Tương thích ngược với tệp cấu hình cũ 2 dòng không có BACKEND=
    if !saw_backend {
        cfg.backend = FreezeBackend::Tmpfs;
    }
    cfg
}

fn render_freeze_conf(cfg: &FreezeConfig) -> String {
    format!(
        "MODE={}\nBACKEND={}\nTMPFS_SIZE={}\nDISK_IMAGE_GB={}\nSCRATCH_LABEL={}\n",
        cfg.mode.as_str(),
        cfg.backend.as_str(),
        cfg.tmpfs_size,
        cfg.disk_image_gb,
        cfg.scratch_label
    )
}

fn is_root_overlay_mounted(proc_mounts: &str) -> bool {
    for line in proc_mounts.lines() {
        let mut cols = line.split_whitespace();
        let Some(_src) = cols.next() else { continue };
        let Some(target) = cols.next() else { continue };
        let Some(fstype) = cols.next() else { continue };
        let Some(opts) = cols.next() else { continue };
        if target == "/" && fstype == "overlay" && opts.contains("caramos-freeze") {
            return true;
        }
    }
    false
}

fn detect_scratch_partition(label: &str) -> bool {
    if validate_scratch_label(label).is_err() {
        return false;
    }
    let by_label = Path::new("/dev/disk/by-label").join(label);
    if by_label.exists() {
        return true;
    }
    Command::new("blkid")
        .env("PATH", SAFE_PATH)
        .args(["-L", label])
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
}

fn detect_active_backend(overlay_active: bool, proc_mounts: &str) -> Option<String> {
    if !overlay_active {
        return None;
    }
    if let Ok(raw) = fs::read_to_string(UPPER_BACKEND_PATH) {
        let trimmed = raw.trim();
        if matches!(trimmed, "disk-partition" | "disk-image" | "tmpfs") {
            return Some(trimmed.to_string());
        }
    }
    if proc_mounts.contains("caramos-freeze-tmpfs") {
        Some("tmpfs".to_string())
    } else {
        Some("disk".to_string())
    }
}

fn active_backend_label_vi(backend: Option<&str>) -> &'static str {
    match backend {
        Some("disk-partition") => "Ổ cứng (phân vùng CARAMOS_SCRATCH)",
        Some("disk-image") => "Ổ cứng (tệp scratch.img)",
        Some("disk") => "Ổ cứng",
        Some("tmpfs") => "RAM tạm (tmpfs)",
        _ => "Không rõ",
    }
}

fn detect_freeze_status() -> FreezeStatus {
    let mounts = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let overlay_active = is_root_overlay_mounted(&mounts);
    let lower_ready = Path::new(LOWER_MOUNT_PATH).is_dir();

    // Đọc cấu hình từ phân vùng gốc thực (nếu đang đóng băng) để phản ánh đúng lần boot kế tiếp
    let conf_path = if overlay_active && lower_ready && Path::new(LOWER_CONF_PATH).is_file() {
        Path::new(LOWER_CONF_PATH)
    } else {
        Path::new(FREEZE_CONF_PATH)
    };
    let next_boot = fs::read_to_string(conf_path)
        .map(|raw| parse_freeze_conf(&raw))
        .unwrap_or_default();

    let initramfs_hook_ready = Path::new("/etc/initramfs-tools/hooks/caramos-freeze").is_file()
        && Path::new("/etc/initramfs-tools/scripts/init-bottom/caramos-freeze").is_file();

    let active_backend = detect_active_backend(overlay_active, &mounts);
    let scratch_partition_present = detect_scratch_partition(&next_boot.scratch_label);

    FreezeStatus {
        overlay_active,
        is_live: is_live_environment(),
        initramfs_hook_ready,
        active_backend,
        scratch_partition_present,
        next_boot,
    }
}

fn write_atomic_file(dest: &Path, content: &[u8]) -> Result<(), CaramDesktopError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| CaramDesktopError::Io {
            context: format!("Tạo thư mục '{}'", parent.display()),
            source: e,
        })?;
    }
    let tmp = dest.with_extension("conf.tmp");
    fs::write(&tmp, content).map_err(|e| CaramDesktopError::Io {
        context: format!("Ghi tạm '{}'", tmp.display()),
        source: e,
    })?;
    fs::rename(&tmp, dest).map_err(|e| CaramDesktopError::Io {
        context: format!("Đổi tên '{}' -> '{}'", tmp.display(), dest.display()),
        source: e,
    })?;
    Ok(())
}

fn available_bytes_for(target: &Path) -> Option<u64> {
    let mut probe: PathBuf = target.to_path_buf();
    while !probe.exists() {
        let parent = probe.parent()?;
        probe = parent.to_path_buf();
    }
    let out = Command::new("df")
        .env("PATH", SAFE_PATH)
        .args(["-PB1", &probe.to_string_lossy()])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let data_line = text.lines().nth(1)?;
    data_line.split_whitespace().nth(3)?.parse::<u64>().ok()
}

fn ensure_scratch_image(img_path: &Path, disk_image_gb: u16) -> Result<(), CaramDesktopError> {
    let target_bytes = u64::from(disk_image_gb) * BYTES_PER_GIB;
    if let Ok(meta) = fs::symlink_metadata(img_path) {
        if meta.file_type().is_symlink() {
            return Err(CaramDesktopError::CommandFailed {
                action: "Kiểm tra tệp đệm ổ cứng".to_string(),
                detail: "Từ chối dùng symlink cho scratch.img".to_string(),
            });
        }
        if meta.file_type().is_file() && meta.len() == target_bytes {
            return Ok(());
        }
    }
    let required_free = u64::from(disk_image_gb.saturating_add(1)) * BYTES_PER_GIB;
    if let Some(avail) = available_bytes_for(img_path) {
        let existing_len = fs::metadata(img_path).map(|m| m.len()).unwrap_or(0);
        if avail.saturating_add(existing_len) < required_free {
            return Err(CaramDesktopError::CommandFailed {
                action: "Tạo tệp đệm ổ cứng cho Đóng băng".to_string(),
                detail: format!(
                    "Không đủ dung lượng trống (cần tối thiểu {} GB trống để tạo scratch.img {} GB).",
                    disk_image_gb.saturating_add(1),
                    disk_image_gb
                ),
            });
        }
    }
    if let Some(parent) = img_path.parent() {
        fs::create_dir_all(parent).map_err(|e| CaramDesktopError::Io {
            context: format!("Tạo thư mục '{}'", parent.display()),
            source: e,
        })?;
        #[cfg(unix)]
        {
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    if img_path.exists() {
        let _ = fs::remove_file(img_path);
    }
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(img_path)
        .map_err(|e| CaramDesktopError::Io {
            context: format!("Tạo tệp đệm '{}'", img_path.display()),
            source: e,
        })?;
    file.set_len(target_bytes)
        .map_err(|e| CaramDesktopError::Io {
            context: format!("Cấp phát {} GB cho '{}'", disk_image_gb, img_path.display()),
            source: e,
        })?;
    #[cfg(unix)]
    {
        let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
    }
    drop(file);

    let mkfs = Command::new("mkfs.ext4")
        .env("PATH", SAFE_PATH)
        .args([
            "-F",
            "-q",
            "-L",
            "CARAMOS_LOOP",
            &img_path.to_string_lossy(),
        ])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "mkfs.ext4".to_string(),
            source: e,
        })?;
    if !mkfs.status.success() {
        let _ = fs::remove_file(img_path);
        return Err(CaramDesktopError::CommandFailed {
            action: "Định dạng ext4 cho scratch.img".to_string(),
            detail: String::from_utf8_lossy(&mkfs.stderr).trim().to_string(),
        });
    }
    Ok(())
}

fn apply_freeze_mode_privileged(
    mode: FreezeMode,
    backend: FreezeBackend,
    tmpfs_size: &str,
    disk_image_gb: u16,
    rebuild_initrd: bool,
) -> Result<(), CaramDesktopError> {
    if is_live_environment() {
        return Err(CaramDesktopError::CommandFailed {
            action: "Đóng băng ổ đĩa".to_string(),
            detail:
                "Không áp dụng khi đang chạy từ USB Live. Hãy cài đặt CaramOS lên ổ cứng trước."
                    .to_string(),
        });
    }
    let valid_size = validate_tmpfs_size(tmpfs_size)?;
    let valid_disk_gb = validate_disk_image_gb(&disk_image_gb.to_string())?;
    let status = detect_freeze_status();
    let scratch_label = validate_scratch_label(&status.next_boot.scratch_label)
        .unwrap_or_else(|_| DEFAULT_SCRATCH_LABEL.to_string());
    let cfg = FreezeConfig {
        mode,
        backend,
        tmpfs_size: valid_size,
        disk_image_gb: valid_disk_gb,
        scratch_label,
    };
    let rendered = render_freeze_conf(&cfg);
    let need_scratch_img = mode != FreezeMode::Thawed
        && backend == FreezeBackend::Disk
        && !status.scratch_partition_present;

    if status.overlay_active {
        if !Path::new(LOWER_MOUNT_PATH).is_dir() {
            return Err(CaramDesktopError::CommandFailed {
                action: "Lưu cấu hình Đóng băng lên phân vùng gốc thực".to_string(),
                detail: format!(
                    "Hệ thống đang chạy trên overlayfs nhưng thiếu điểm gắn {}. \
                     Hãy khởi động lại và thêm tham số nhân `caramos.freeze=off` để mở băng an toàn, \
                     sau đó chạy `sudo update-initramfs -u -k all`.",
                    LOWER_MOUNT_PATH
                ),
            });
        }
        let lower_is_disk_image = status.active_backend.as_deref() == Some("disk-image");
        if !lower_is_disk_image {
            let remount_rw = Command::new("mount")
                .env("PATH", SAFE_PATH)
                .args(["-o", "remount,rw", LOWER_MOUNT_PATH])
                .output()
                .map_err(|e| CaramDesktopError::SpawnFailed {
                    binary: "mount".to_string(),
                    source: e,
                })?;
            if !remount_rw.status.success() {
                return Err(CaramDesktopError::CommandFailed {
                    action: "Mở ghi tạm phân vùng gốc để lưu cấu hình đóng băng".to_string(),
                    detail: String::from_utf8_lossy(&remount_rw.stderr)
                        .trim()
                        .to_string(),
                });
            }
        }
        let img_res = if need_scratch_img && !lower_is_disk_image {
            ensure_scratch_image(Path::new(LOWER_SCRATCH_IMG_PATH), valid_disk_gb)
        } else {
            Ok(())
        };
        let write_res = img_res
            .and_then(|()| write_atomic_file(Path::new(LOWER_CONF_PATH), rendered.as_bytes()));
        let _ = Command::new("sync").env("PATH", SAFE_PATH).status();
        // Nếu đang dùng scratch.img dạng loopback trên LOWER_MOUNT_PATH, TUYỆT ĐỐI không remount ro
        if !lower_is_disk_image {
            let _ = Command::new("mount")
                .env("PATH", SAFE_PATH)
                .args(["-o", "remount,ro", LOWER_MOUNT_PATH])
                .status();
        }
        write_res?;
        // Cập nhật luôn bản sao trên overlay hiện tại để giao diện phản ánh tức thì
        let _ = write_atomic_file(Path::new(FREEZE_CONF_PATH), rendered.as_bytes());
        return Ok(());
    }

    if need_scratch_img {
        ensure_scratch_image(Path::new(SCRATCH_IMG_PATH), valid_disk_gb)?;
    } else if mode == FreezeMode::Thawed && Path::new(SCRATCH_IMG_PATH).is_file() {
        let _ = fs::remove_file(SCRATCH_IMG_PATH);
    }

    write_atomic_file(Path::new(FREEZE_CONF_PATH), rendered.as_bytes())?;

    if rebuild_initrd
        && mode != FreezeMode::Thawed
        && Path::new("/usr/sbin/update-initramfs").is_file()
    {
        let marker = Path::new(INITRD_READY_MARKER);
        if !marker.is_file() {
            let out = Command::new("/usr/sbin/update-initramfs")
                .env("PATH", SAFE_PATH)
                .args(["-u", "-k", "all"])
                .output()
                .map_err(|e| CaramDesktopError::SpawnFailed {
                    binary: "update-initramfs".to_string(),
                    source: e,
                })?;
            if !out.status.success() {
                return Err(CaramDesktopError::CommandFailed {
                    action: "Cập nhật initramfs hỗ trợ overlayfs".to_string(),
                    detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
                });
            }
            let _ = fs::create_dir_all("/var/lib");
            let _ = fs::write(marker, b"1\n");
        }
    }
    let _ = Command::new("sync").env("PATH", SAFE_PATH).status();
    Ok(())
}

fn text_label(text: &str, classes: &[&str]) -> gtk4::Label {
    let lbl = gtk4::Label::new(Some(text));
    lbl.set_xalign(0.0);
    lbl.set_wrap(true);
    lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    for c in classes {
        lbl.add_css_class(c);
    }
    lbl
}

fn build_mode_card(
    group: Option<&gtk4::ToggleButton>,
    icon_name: &str,
    title: &str,
    desc: &str,
    active: bool,
) -> gtk4::ToggleButton {
    let btn = gtk4::ToggleButton::new();
    btn.add_css_class("kind-card");
    if let Some(g) = group {
        btn.set_group(Some(g));
    }
    btn.set_active(active);

    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 14);
    let icon = gtk4::Image::from_icon_name(icon_name);
    icon.set_pixel_size(28);
    icon.set_valign(gtk4::Align::Start);
    row.append(&icon);

    let col = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    col.set_hexpand(true);
    col.append(&text_label(title, &["card-title"]));
    col.append(&text_label(desc, &["secondary"]));
    row.append(&col);

    btn.set_child(Some(&row));
    btn
}

fn build_gui(app: &adw::Application) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Đóng băng ổ đĩa CaramOS")
        .default_width(720)
        .default_height(640)
        .icon_name("caramos-logo")
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "Đóng băng ổ đĩa",
        "CaramOS Education · Bảo vệ phòng máy",
    )));
    header.pack_start(&build_caramos_logo_image(22));
    root.append(&header);

    let status = detect_freeze_status();
    let selected_mode = Rc::new(Cell::new(status.next_boot.mode));
    let selected_backend = Rc::new(Cell::new(status.next_boot.backend));
    let selected_ram = Rc::new(RefCell::new(status.next_boot.tmpfs_size.clone()));
    let selected_disk_gb = Rc::new(Cell::new(status.next_boot.disk_image_gb));

    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(680)
        .margin_start(24)
        .margin_end(24)
        .margin_top(20)
        .margin_bottom(24)
        .build();
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 16);

    // Hero status card
    let hero = gtk4::Box::new(gtk4::Orientation::Horizontal, 16);
    hero.add_css_class("hero-card");
    let bubble = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    bubble.add_css_class("status-bubble");
    bubble.set_halign(gtk4::Align::Center);
    bubble.set_valign(gtk4::Align::Center);
    let (bubble_cls, status_icon, status_title, status_desc) = if status.is_live {
        (
            "bubble-warn",
            "drive-removable-media-symbolic",
            "Đang chạy từ USB Live",
            "Hãy cài CaramOS Education lên ổ cứng trước, sau đó cài đủ phần mềm học tập rồi bật Đóng băng ổ đĩa.",
        )
    } else if status.overlay_active {
        (
            "bubble-ok",
            "security-high-symbolic",
            "Ổ đĩa đang ĐÓNG BĂNG bảo vệ",
            if status.active_backend.as_deref() == Some("tmpfs") {
                "Mọi thao tác của học sinh chỉ lưu tạm trong RAM. Khi khởi động lại, hệ thống tự quay về trạng thái chuẩn sạch."
            } else {
                "Mọi thao tác của học sinh lưu tạm trên vùng đệm ổ cứng (không tốn RAM). Khi khởi động lại, initramfs tự xóa sạch để về trạng thái gốc."
            },
        )
    } else {
        (
            "bubble-warn",
            "changes-allow-symbolic",
            "Ổ đĩa đang MỞ BĂNG (Mặc định sau cài đặt)",
            "Giáo viên có thể cài ứng dụng, thiết lập Veyon, cấu hình máy in rồi bật Đóng băng bên dưới để khóa cố định phòng máy.",
        )
    };
    bubble.add_css_class(bubble_cls);
    let s_img = gtk4::Image::from_icon_name(status_icon);
    s_img.set_pixel_size(28);
    s_img.set_halign(gtk4::Align::Center);
    s_img.set_valign(gtk4::Align::Center);
    s_img.set_vexpand(true);
    bubble.append(&s_img);
    hero.append(&bubble);

    let hero_txt = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    hero_txt.set_hexpand(true);
    hero_txt.append(&text_label(status_title, &["hero-title"]));
    hero_txt.append(&text_label(status_desc, &["secondary"]));
    let next_badge = gtk4::Label::new(Some(&format!(
        "Lần boot tới: {} · {} {}",
        status.next_boot.mode.label_vi(),
        status.next_boot.backend.label_vi(),
        if status.next_boot.backend == FreezeBackend::Disk {
            if status.scratch_partition_present {
                "(phân vùng riêng)".to_string()
            } else {
                format!("({} GB)", status.next_boot.disk_image_gb)
            }
        } else {
            status.next_boot.tmpfs_size.clone()
        }
    )));
    next_badge.add_css_class("badge");
    next_badge.add_css_class(if status.next_boot.mode == FreezeMode::Frozen {
        "badge-ok"
    } else {
        "badge-rec"
    });
    next_badge.set_halign(gtk4::Align::Start);
    next_badge.set_margin_top(6);
    hero_txt.append(&next_badge);
    hero.append(&hero_txt);
    body.append(&hero);

    // Section 1: Chọn chế độ
    let sec1 = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let num1 = gtk4::Label::new(Some("1"));
    num1.add_css_class("section-number");
    sec1.append(&num1);
    sec1.append(&text_label(
        "Chọn chế độ cho lần khởi động tiếp theo",
        &["section-title"],
    ));
    body.append(&sec1);

    let btn_frozen = build_mode_card(
        None,
        "security-high-symbolic",
        "Đóng băng toàn bộ hệ thống (Khuyên dùng cho phòng máy)",
        "Tất cả thay đổi, tệp tải về, phần mềm cài thêm hay xóa nhầm sẽ tự biến mất sau khi khởi động lại. Cần mật khẩu giáo viên mới tắt được.",
        status.next_boot.mode == FreezeMode::Frozen,
    );
    let btn_thaw_once = build_mode_card(
        Some(&btn_frozen),
        "view-refresh-symbolic",
        "Mở băng 1 lần để cập nhật / bảo trì",
        "Lần khởi động kế tiếp sẽ cho phép lưu thay đổi để giáo viên cập nhật OTA hoặc cài thêm phần mềm, sau đó TỰ ĐỘNG đóng băng lại ở lần boot sau.",
        status.next_boot.mode == FreezeMode::ThawOnce,
    );
    let btn_thawed = build_mode_card(
        Some(&btn_frozen),
        "changes-allow-symbolic",
        "Tắt đóng băng hoàn toàn",
        "Máy hoạt động như máy tính cá nhân thông thường và lưu mọi thay đổi lâu dài lên ổ cứng.",
        status.next_boot.mode == FreezeMode::Thawed,
    );

    {
        let sm = Rc::clone(&selected_mode);
        btn_frozen.connect_toggled(move |b| {
            if b.is_active() {
                sm.set(FreezeMode::Frozen);
            }
        });
    }
    {
        let sm = Rc::clone(&selected_mode);
        btn_thaw_once.connect_toggled(move |b| {
            if b.is_active() {
                sm.set(FreezeMode::ThawOnce);
            }
        });
    }
    {
        let sm = Rc::clone(&selected_mode);
        btn_thawed.connect_toggled(move |b| {
            if b.is_active() {
                sm.set(FreezeMode::Thawed);
            }
        });
    }

    body.append(&btn_frozen);
    body.append(&btn_thaw_once);
    body.append(&btn_thawed);

    // Section 2: Nơi lưu thay đổi tạm (Ổ cứng tiết kiệm RAM hoặc RAM tmpfs)
    let sec2 = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let num2 = gtk4::Label::new(Some("2"));
    num2.add_css_class("section-number");
    sec2.append(&num2);
    sec2.append(&text_label(
        "Vùng đệm tạm thời (OverlayFS upperdir)",
        &["section-title"],
    ));
    body.append(&sec2);

    let backend_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    backend_card.add_css_class("hw-card");
    backend_card.append(&text_label(
        "Chọn Ổ cứng cho máy RAM 2–4 GB để không chiếm bộ nhớ khi học sinh cài app/tải tệp. Mỗi lần khởi động lại, initramfs tự xóa sạch vùng đệm.",
        &["secondary"],
    ));

    let backend_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let btn_disk = gtk4::ToggleButton::with_label("Ổ cứng (Khuyên dùng · tiết kiệm RAM)");
    btn_disk.add_css_class("pill-outline");
    btn_disk.set_active(status.next_boot.backend == FreezeBackend::Disk);
    let btn_tmpfs = gtk4::ToggleButton::with_label("RAM tạm (tmpfs)");
    btn_tmpfs.add_css_class("pill-outline");
    btn_tmpfs.set_group(Some(&btn_disk));
    btn_tmpfs.set_active(status.next_boot.backend == FreezeBackend::Tmpfs);
    backend_row.append(&btn_disk);
    backend_row.append(&btn_tmpfs);
    backend_card.append(&backend_row);

    let disk_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    if status.scratch_partition_present {
        disk_box.append(&text_label(
            &format!(
                "Đã phát hiện phân vùng đệm riêng ({}): vùng gốc giữ chỉ-đọc hoàn toàn.",
                status.next_boot.scratch_label
            ),
            &["secondary"],
        ));
    } else {
        disk_box.append(&text_label(
            "Dung lượng tệp ảnh đệm /var/lib/caramos-freeze/scratch.img (tự tạo ext4 khi bật đóng băng):",
            &["secondary"],
        ));
        let disk_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let mut disk_group: Option<gtk4::ToggleButton> = None;
        for gb in [2u16, 4u16, 8u16] {
            let db = gtk4::ToggleButton::with_label(&format!("{} GB", gb));
            db.add_css_class("pill-outline");
            if let Some(ref g) = disk_group {
                db.set_group(Some(g));
            } else {
                disk_group = Some(db.clone());
            }
            if status.next_boot.disk_image_gb == gb {
                db.set_active(true);
            }
            let sd = Rc::clone(&selected_disk_gb);
            db.connect_toggled(move |b| {
                if b.is_active() {
                    sd.set(gb);
                }
            });
            disk_row.append(&db);
        }
        disk_box.append(&disk_row);
    }
    disk_box.set_visible(status.next_boot.backend == FreezeBackend::Disk);
    backend_card.append(&disk_box);

    let ram_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    ram_box.append(&text_label(
        "Giới hạn RAM tối đa dành cho các thay đổi tạm thời (dùng khi không muốn ghi scratch xuống ổ cứng):",
        &["secondary"],
    ));
    let ram_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let mut ram_group: Option<gtk4::ToggleButton> = None;
    for pct in ["35%", "50%", "65%"] {
        let rb = gtk4::ToggleButton::with_label(pct);
        rb.add_css_class("pill-outline");
        if let Some(ref g) = ram_group {
            rb.set_group(Some(g));
        } else {
            ram_group = Some(rb.clone());
        }
        if status.next_boot.tmpfs_size == pct {
            rb.set_active(true);
        }
        let sr = Rc::clone(&selected_ram);
        let pct_owned = pct.to_string();
        rb.connect_toggled(move |b| {
            if b.is_active() {
                *sr.borrow_mut() = pct_owned.clone();
            }
        });
        ram_row.append(&rb);
    }
    ram_box.append(&ram_row);
    ram_box.set_visible(status.next_boot.backend == FreezeBackend::Tmpfs);
    backend_card.append(&ram_box);

    {
        let sb = Rc::clone(&selected_backend);
        let db = disk_box.clone();
        let rb = ram_box.clone();
        btn_disk.connect_toggled(move |b| {
            if b.is_active() {
                sb.set(FreezeBackend::Disk);
                db.set_visible(true);
                rb.set_visible(false);
            }
        });
    }
    {
        let sb = Rc::clone(&selected_backend);
        let db = disk_box.clone();
        let rb = ram_box.clone();
        btn_tmpfs.connect_toggled(move |b| {
            if b.is_active() {
                sb.set(FreezeBackend::Tmpfs);
                db.set_visible(false);
                rb.set_visible(true);
            }
        });
    }

    backend_card.append(&text_label(
        "Mẹo bảo trì: Nếu muốn lưu bài tập học sinh lâu dài, hãy tạo phân vùng dữ liệu riêng gắn tại /data (không bị đóng băng). Trong trường hợp khẩn cấp, thêm `caramos.freeze=off` ở menu GRUB/Limine.",
        &["secondary"],
    ));
    body.append(&backend_card);

    clamp.set_child(Some(&body));
    scroll.set_child(Some(&clamp));
    root.append(&scroll);

    // Sticky Footer
    let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    footer.add_css_class("install-bar");
    let foot_hint = text_label(
        "Cần mật khẩu quản trị (giáo viên) mỗi khi thay đổi trạng thái.",
        &["secondary"],
    );
    foot_hint.set_hexpand(true);
    footer.append(&foot_hint);

    let close_btn = gtk4::Button::with_label("Đóng");
    close_btn.add_css_class("pill-outline");
    {
        let w = window.clone();
        close_btn.connect_clicked(move |_| w.close());
    }
    footer.append(&close_btn);

    let apply_btn = gtk4::Button::with_label("Áp dụng thay đổi");
    apply_btn.add_css_class("pill");
    apply_btn.add_css_class("suggested-action");
    apply_btn.set_sensitive(!status.is_live);
    {
        let sm = Rc::clone(&selected_mode);
        let sb = Rc::clone(&selected_backend);
        let sr = Rc::clone(&selected_ram);
        let sd = Rc::clone(&selected_disk_gb);
        let has_part = status.scratch_partition_present;
        let toast = toast_overlay.clone();
        let badge_ref = next_badge.clone();
        let parent_win = window.clone();
        apply_btn.connect_clicked(move |btn| {
            let mode = sm.get();
            let backend = sb.get();
            let ram = sr.borrow().clone();
            let disk_gb = sd.get();
            btn.set_sensitive(false);
            btn.set_label("Đang lưu cấu hình...");
            let args = vec![
                mode.as_str().to_string(),
                "--backend".to_string(),
                backend.as_str().to_string(),
                "--tmpfs-size".to_string(),
                ram.clone(),
                "--disk-size-gb".to_string(),
                disk_gb.to_string(),
            ];
            let (tx, rx) = async_channel::bounded::<Result<(), CaramDesktopError>>(1);
            thread::spawn(move || {
                let res = invoke_self_pkexec("--pkexec-set-mode", &args);
                let _ = tx.send_blocking(res);
            });
            let btn_async = btn.clone();
            let toast_async = toast.clone();
            let badge_async = badge_ref.clone();
            let parent_async = parent_win.clone();
            glib::spawn_future_local(async move {
                match rx.recv().await {
                    Ok(Ok(())) => {
                        let detail = if backend == FreezeBackend::Disk {
                            if has_part {
                                "(phân vùng riêng)".to_string()
                            } else {
                                format!("({} GB)", disk_gb)
                            }
                        } else {
                            ram
                        };
                        badge_async.set_text(&format!(
                            "Lần boot tới: {} · {} {}",
                            mode.label_vi(),
                            backend.label_vi(),
                            detail
                        ));
                        toast_async.add_toast(adw::Toast::new(
                            "Đã lưu chế độ Đóng băng. Hãy khởi động lại máy để áp dụng!",
                        ));
                        let dlg = adw::MessageDialog::new(
                            Some(&parent_async),
                            Some("Đã lưu cấu hình Đóng băng ổ đĩa"),
                            Some(&format!(
                                "Chế độ \"{}\" sẽ có hiệu lực ngay sau khi khởi động lại máy. Bạn có muốn khởi động lại ngay không?",
                                mode.label_vi()
                            )),
                        );
                        dlg.add_response("later", "Để sau");
                        dlg.add_response("reboot", "Khởi động lại ngay");
                        dlg.set_response_appearance("reboot", adw::ResponseAppearance::Suggested);
                        dlg.connect_response(None, |_, resp| {
                            if resp == "reboot" {
                                let _ = Command::new("systemctl")
                                    .arg("reboot")
                                    .stdin(Stdio::null())
                                    .stdout(Stdio::null())
                                    .stderr(Stdio::null())
                                    .spawn();
                            }
                        });
                        dlg.present();
                    }
                    Ok(Err(CaramDesktopError::AuthCancelled)) => {
                        toast_async.add_toast(adw::Toast::new("Đã hủy nhập mật khẩu quản trị."));
                    }
                    Ok(Err(e)) => {
                        toast_async.add_toast(adw::Toast::new(&format!("Lỗi: {}", e)));
                    }
                    Err(_) => {
                        toast_async.add_toast(adw::Toast::new("Tác vụ nền bị gián đoạn."));
                    }
                }
                btn_async.set_label("Áp dụng thay đổi");
                btn_async.set_sensitive(true);
            });
        });
    }
    footer.append(&apply_btn);
    root.append(&footer);

    toast_overlay.set_child(Some(&root));
    window.set_content(Some(&toast_overlay));
    window.present();
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "caramos-freeze {} — Đóng băng ổ đĩa phòng máy CaramOS Education (overlayfs)\n\n\
             Cách dùng:\n\
               caramos-freeze                                                                 Mở giao diện GTK4\n\
               caramos-freeze --status [--json]                                               Xem trạng thái đóng băng\n\
               caramos-freeze --pkexec-set-mode <frozen|thaw-once|thawed> [--backend disk|tmpfs] [--disk-size-gb 4] [--tmpfs-size 50%]",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("caramos-freeze {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--status" || a == "--json") {
        let st = detect_freeze_status();
        if args.iter().any(|a| a == "--json") {
            if let Ok(json) = serde_json::to_string_pretty(&st) {
                println!("{}", json);
            }
        } else {
            println!(
                "Đang đóng băng: {} ({}) | Lần boot tới: {} | Vùng đệm: {} ({} GB / RAM {}) | Hook initrd: {}",
                if st.overlay_active { "CÓ" } else { "KHÔNG" },
                active_backend_label_vi(st.active_backend.as_deref()),
                st.next_boot.mode.as_str(),
                st.next_boot.backend.as_str(),
                st.next_boot.disk_image_gb,
                st.next_boot.tmpfs_size,
                if st.initramfs_hook_ready {
                    "Sẵn sàng"
                } else {
                    "Chưa cài"
                }
            );
        }
        return ExitCode::SUCCESS;
    }

    if let Some(pos) = args.iter().position(|a| a == "--pkexec-set-mode") {
        let mode_raw = args
            .get(pos.saturating_add(1))
            .map(String::as_str)
            .unwrap_or("");
        let Some(mode) = FreezeMode::parse(mode_raw) else {
            eprintln!("[caramos-freeze] Chế độ không hợp lệ: '{}'", mode_raw);
            return ExitCode::FAILURE;
        };
        let backend_raw = args
            .iter()
            .position(|a| a == "--backend")
            .and_then(|p| args.get(p.saturating_add(1)))
            .map(String::as_str)
            .unwrap_or("disk");
        let Some(backend) = FreezeBackend::parse(backend_raw) else {
            eprintln!(
                "[caramos-freeze] Backend không hợp lệ: '{}' (dùng disk hoặc tmpfs)",
                backend_raw
            );
            return ExitCode::FAILURE;
        };
        let tmpfs_size = args
            .iter()
            .position(|a| a == "--tmpfs-size")
            .and_then(|p| args.get(p.saturating_add(1)))
            .map(String::as_str)
            .unwrap_or("50%");
        let disk_gb_raw = args
            .iter()
            .position(|a| a == "--disk-size-gb")
            .and_then(|p| args.get(p.saturating_add(1)))
            .map(String::as_str)
            .unwrap_or("4");
        let disk_gb = match validate_disk_image_gb(disk_gb_raw) {
            Ok(gb) => gb,
            Err(e) => {
                eprintln!("[caramos-freeze] Lỗi: {}", e);
                return ExitCode::FAILURE;
            }
        };
        return match apply_freeze_mode_privileged(mode, backend, tmpfs_size, disk_gb, true) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("[caramos-freeze] Lỗi: {}", e);
                ExitCode::FAILURE
            }
        };
    }

    apply_gtk_renderer_guard();
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(|application| {
        if let Some(win) = application.active_window() {
            win.present();
            return;
        }
        install_caramos_css();
        build_gui(application);
    });
    if app.run_with_args(&["caramos-freeze"]) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn freeze_config_parser_and_validator_work() {
        assert_eq!(validate_tmpfs_size("50%").unwrap(), "50%");
        assert!(validate_tmpfs_size("10%").is_err());
        assert!(validate_tmpfs_size("95%").is_err());
        assert!(validate_tmpfs_size("50%;rm -rf /").is_err());

        assert_eq!(validate_disk_image_gb("4").unwrap(), 4);
        assert!(validate_disk_image_gb("0").is_err());
        assert!(validate_disk_image_gb("64").is_err());
        assert!(validate_disk_image_gb("4;id").is_err());

        assert_eq!(
            validate_scratch_label("CARAMOS_SCRATCH").unwrap(),
            "CARAMOS_SCRATCH"
        );
        assert!(validate_scratch_label("").is_err());
        assert!(validate_scratch_label("BAD LABEL;rm").is_err());
        assert!(validate_scratch_label("LABEL_LONGER_THAN_16").is_err());

        // Legacy 2-line conf defaults backend to tmpfs for backward compatibility
        let legacy = parse_freeze_conf("# comment\nMODE=thaw-once\nTMPFS_SIZE=35%\n");
        assert_eq!(legacy.mode, FreezeMode::ThawOnce);
        assert_eq!(legacy.backend, FreezeBackend::Tmpfs);
        assert_eq!(legacy.tmpfs_size, "35%");

        let full = parse_freeze_conf(
            "MODE=frozen\nBACKEND=disk\nTMPFS_SIZE=50%\nDISK_IMAGE_GB=8\nSCRATCH_LABEL=MY_SCRATCH\n",
        );
        assert_eq!(full.mode, FreezeMode::Frozen);
        assert_eq!(full.backend, FreezeBackend::Disk);
        assert_eq!(full.disk_image_gb, 8);
        assert_eq!(full.scratch_label, "MY_SCRATCH");

        let rendered = render_freeze_conf(&full);
        assert_eq!(
            rendered,
            "MODE=frozen\nBACKEND=disk\nTMPFS_SIZE=50%\nDISK_IMAGE_GB=8\nSCRATCH_LABEL=MY_SCRATCH\n"
        );
    }

    #[test]
    fn proc_mounts_detects_caramos_freeze_overlay_only() {
        let normal = "/dev/sda2 / ext4 rw,relatime 0 0\n";
        assert!(!is_root_overlay_mounted(normal));

        let frozen = "overlay / overlay rw,lowerdir=/run/caramos-freeze/lower,upperdir=/run/caramos-freeze/upper_fs/upper 0 0\n";
        assert!(is_root_overlay_mounted(frozen));
    }
}
