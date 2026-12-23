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

mod control;
mod graphics_env;
mod memory;
mod system_guards;
mod theme_apply;

use clap::{Parser, Subcommand};
use image::{ImageFormat, Rgba, RgbaImage};
use serde::Deserialize;
use std::env;
use std::fs;
use std::io::{self, BufRead, Cursor, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;
use tempfile::NamedTempFile;
use thiserror::Error;
use walkdir::WalkDir;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

#[derive(Debug, Error)]
pub enum CaramUiError {
    #[error("Lỗi I/O ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    #[error("Lỗi xử lý ảnh ({context}): {detail}")]
    Image { context: String, detail: String },
    #[error("Tham số không hợp lệ: {0}")]
    InvalidArgs(String),
    #[error("Lệnh hệ thống thất bại: {0}")]
    SystemCommand(String),
}

#[derive(Debug, Parser)]
#[command(
    name = "caramos-ui",
    version,
    about = "CaramOS Branding, Control Backend, Theme Applier, Calamares Lifecycle & OTA"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Dựng cây overlay GRUB2, Plymouth, Slick Greeter, Calamares Slideshow & các tệp .desktop
    #[command(visible_alias = "bootloader")]
    Branding {
        #[arg(long)]
        output_root: PathBuf,
        #[arg(long, visible_alias = "wallpaper-search-dir")]
        wallpaper_dir: Option<PathBuf>,
        #[arg(long)]
        assets_dir: Option<PathBuf>,
        #[arg(long)]
        version_str: Option<String>,
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
    },
    /// Áp giao diện CaramOS, đồng bộ ~/Màn hình nền & ~/Mẫu ở lần đăng nhập đầu tiên
    ApplyTheme {
        #[arg(long)]
        force: bool,
    },
    /// Backend Rust điều khiển hệ thống từ dòng lệnh & trợ giúp giao diện
    Control {
        #[command(subcommand)]
        action: control::ControlAction,
    },
    /// Thiết lập người dùng `user` và tự động đăng nhập cho phiên Live USB
    LiveSetup,
    /// Cấp nhóm `input,lotus` và bật `fcitx5-lotus-server@<user>.service` cho mọi tài khoản người dùng thật
    EnsureLotusUsers,
    /// Khởi chạy trình cài đặt Calamares từ giao diện người dùng (cấp quyền X11 + sudo/pkexec an toàn)
    LaunchInstaller,
    /// Khởi chạy Terminal mặc định Ghostty kèm tự động dự phòng OpenGL phần mềm (Mesa llvmpipe)
    LaunchTerminal {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Nội bộ (chạy dưới quyền root): nạp biến môi trường X11/Qt6 đầy đủ rồi chạy `/usr/bin/calamares`
    RunCalamares {
        #[arg(long)]
        display: Option<String>,
        #[arg(long)]
        xauthority: Option<String>,
        #[arg(long)]
        lang: Option<String>,
    },
    /// Cài đặt Bootloader ngoại tuyến (GRUB2 BIOS/UEFI Secure Boot hoặc Limine)
    InstallBootloader,
    /// Hoàn tất cấu hình người dùng mới và dọn tệp Live sau khi cài đặt
    PostInstall,
    /// Đánh dấu phiên khởi động ổn định ≥ 60s để xóa cờ cứu hộ GRUB recordfail
    BootSuccess,
    /// Giữ đúng mức âm lượng loa HDMI/USB trên PipeWire khi boot hoặc cắm thiết bị mới
    SoundLevelGuard,
    /// Đồng bộ limine.conf từ danh sách kernel /boot và nhận diện Windows EFI
    SyncLimine,
    /// Hình nền "Việt Nam mỗi ngày" tự đổi hằng ngày từ Wikimedia Commons
    DailyWallpaper {
        #[arg(long)]
        enable: bool,
        #[arg(long)]
        disable: bool,
        #[arg(long)]
        dry_run: bool,
    },
    /// Khôi phục giao diện thanh tác vụ & chủ đề CaramOS mặc định (XFCE & GNOME)
    RestoreLook,
    /// Đổi ngôn ngữ giao diện Education (vi ↔ en SGK Tin học) mà vẫn giữ bộ gõ tiếng Việt Lotus
    EducationLang {
        #[arg(long, default_value = "vi")]
        mode: String,
    },
    /// Phân tích RAM, Live tmpfs, ZRAM và top tiến trình (thuần Rust, không tốn RAM nền)
    Memory {
        #[arg(long)]
        json: bool,
        #[arg(long, default_value_t = 10)]
        top: usize,
        #[arg(long)]
        compact: bool,
    },
    /// Tính biến môi trường đồ họa GTK4/Wayland (GSK_RENDERER / GDK_DISABLE) theo phần cứng thực tế
    GraphicsEnv {
        #[arg(long)]
        json: bool,
    },
    /// Đồng bộ nguyên tử các tệp cấu hình hệ thống OTA từ `/usr/share/caramos/ota-sys/` ra đúng đích
    SyncOtaSys,
    /// Kiểm định một gói `.tar.gz` OTA có tương thích ngược với trình cập nhật CaramOS v0.1.0+
    VerifyOtaBundle { bundle: PathBuf },
    /// Điều phối khởi động tự động không nạp GTK4 (thoát ngay trên Live ISO & giữ độ trễ trên XFCE)
    AutostartDispatch {
        /// Mục tiêu: `driver-check`, `first-boot-guide`, hoặc `update-notifier`
        target: String,
        /// Độ trễ (giây) trước khi chạy trên máy đã cài đặt
        #[arg(long, default_value_t = 0)]
        delay: u64,
    },
    /// Hành động chuột phải thuần Rust cho trình quản lý tệp Nemo (`copy-path` | `create-shortcut`)
    NemoAction {
        /// Loại hành động (`copy-path` hoặc `create-shortcut`)
        kind: String,
        /// Danh sách đường dẫn tệp/thư mục được chọn
        paths: Vec<PathBuf>,
    },
    /// Kiểm tra nhanh bản phát hành OTA dạng ANSI trên terminal
    #[command(visible_alias = "updater")]
    Ota {
        #[arg(
            long,
            default_value = "https://api.github.com/repos/LocShadowVN/CaramOS-debian/releases?per_page=10"
        )]
        endpoint: String,
        #[arg(long)]
        dry_run: bool,
    },
}

fn resolve_version(explicit: Option<&str>) -> String {
    if let Some(v) = explicit {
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
    if let Ok(disk_v) = fs::read_to_string("/etc/caramos-version") {
        let trimmed = disk_v.trim().trim_start_matches(['v', 'V']);
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

pub(crate) fn atomic_write_bytes(dest: &Path, data: &[u8]) -> Result<(), CaramUiError> {
    atomic_write_bytes_with_mode(dest, data, 0o644)
}

pub(crate) fn atomic_write_bytes_with_mode(
    dest: &Path,
    data: &[u8],
    mode: u32,
) -> Result<(), CaramUiError> {
    let parent = dest.parent().ok_or_else(|| {
        CaramUiError::InvalidArgs(format!(
            "Đường dẫn không có thư mục cha: {}",
            dest.display()
        ))
    })?;
    fs::create_dir_all(parent).map_err(|e| CaramUiError::Io {
        context: format!("Tạo thư mục '{}'", parent.display()),
        source: e,
    })?;
    if dest
        .symlink_metadata()
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
    {
        let _ = fs::remove_file(dest);
    }
    let mut tmp = NamedTempFile::new_in(parent).map_err(|e| CaramUiError::Io {
        context: format!("Tạo tệp tạm trong '{}'", parent.display()),
        source: e,
    })?;
    tmp.write_all(data).map_err(|e| CaramUiError::Io {
        context: format!("Ghi '{}'", dest.display()),
        source: e,
    })?;
    tmp.as_file().sync_all().map_err(|e| CaramUiError::Io {
        context: format!("fsync '{}'", dest.display()),
        source: e,
    })?;
    #[cfg(unix)]
    {
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode)).map_err(|e| {
            CaramUiError::Io {
                context: format!("Đặt quyền {:o} cho '{}'", mode, dest.display()),
                source: e,
            }
        })?;
    }
    #[cfg(not(unix))]
    let _ = mode;

    tmp.persist(dest).map_err(|e| CaramUiError::Io {
        context: format!("Lưu '{}'", dest.display()),
        source: e.error,
    })?;
    Ok(())
}

fn encode_png(img: &RgbaImage, label: &str) -> Result<Vec<u8>, CaramUiError> {
    let mut bytes = Vec::new();
    let mut cursor = Cursor::new(&mut bytes);
    img.write_to(&mut cursor, ImageFormat::Png)
        .map_err(|e| CaramUiError::Image {
            context: label.to_string(),
            detail: e.to_string(),
        })?;
    Ok(bytes)
}

fn save_png_atomically(dest: &Path, img: &RgbaImage) -> Result<(), CaramUiError> {
    let bytes = encode_png(img, &dest.display().to_string())?;
    atomic_write_bytes(dest, &bytes)
}

/// Tìm biểu tượng khế vàng CaramOS chính chủ (ưu tiên bản tròn không kèm chữ đen để nổi bật trên cả nền sáng & tối).
fn discover_existing_logo(assets_dir: &Path) -> Option<PathBuf> {
    let candidates = [
        assets_dir.join("Logo/CaramOS_only_icon.png"),
        assets_dir.join("CaramOS_only_icon.png"),
        assets_dir.join("caramos-logo.png"),
        assets_dir.join("CaramOS_logo.png"),
        assets_dir.join("logo.png"),
        assets_dir.join("icon.png"),
        PathBuf::from("config/includes.chroot/usr/share/pixmaps/caramos-logo.png"),
    ];
    candidates.into_iter().find(|p| p.is_file())
}

fn discover_existing_wallpaper(wallpaper_dir: Option<&Path>, dark: bool) -> Option<PathBuf> {
    let base = wallpaper_dir?;
    let search_dirs = [base.join("caramos"), base.to_path_buf()];
    let names: &[&str] = if dark {
        &[
            "02-indigo-night-2k.jpg",
            "indigo-night.jpg",
            "indigo-night.png",
        ]
    } else {
        &[
            "03-sage-mist-2k.jpg",
            "sage-mist.jpg",
            "sage-mist.png",
            "default.png",
        ]
    };
    for dir in &search_dirs {
        for &name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Dựng hình nền sáng dự phòng khi chạy unit test cô lập không truyền `--wallpaper-dir`.
fn render_sage_mist_wallpaper(width: u32, height: u32) -> RgbaImage {
    let w = width.max(640);
    let h = height.max(480);
    let mut img = RgbaImage::new(w, h);
    let dx = (w.saturating_sub(1)).max(1) as f32;
    let dy = (h.saturating_sub(1)).max(1) as f32;

    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let u = x as f32 / dx;
        let v = y as f32 / dy;
        let wave1 = (u * 3.8 + v * 1.4).sin() * 0.5 + 0.5;
        let wave2 = (u * 2.1 - v * 2.7 + 1.2).cos() * 0.5 + 0.5;
        let r = 242.0 - 24.0 * v + 6.0 * wave1;
        let g = 239.0 - 18.0 * v + 7.0 * wave2;
        let b = 229.0 - 20.0 * v + 5.0 * wave1;
        *pixel = Rgba([
            r.clamp(0.0, 255.0) as u8,
            g.clamp(0.0, 255.0) as u8,
            b.clamp(0.0, 255.0) as u8,
            255,
        ]);
    }
    img
}

/// Dựng hình nền tối dự phòng khi chạy unit test cô lập không truyền `--wallpaper-dir`.
fn render_indigo_night_wallpaper(width: u32, height: u32) -> RgbaImage {
    let w = width.max(640);
    let h = height.max(480);
    let mut img = RgbaImage::new(w, h);
    let dx = (w.saturating_sub(1)).max(1) as f32;
    let dy = (h.saturating_sub(1)).max(1) as f32;

    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let u = x as f32 / dx;
        let v = y as f32 / dy;
        let aurora = ((u * 4.0 + (v * 3.0).sin() * 0.6).sin() * 0.5 + 0.5)
            * (1.0 - (v - 0.42).abs() * 2.1).clamp(0.0, 1.0);
        let r = 17.0 + 18.0 * (1.0 - v) + 20.0 * aurora;
        let g = 25.0 + 22.0 * (1.0 - v) + 46.0 * aurora;
        let b = 46.0 + 36.0 * (1.0 - v) + 52.0 * aurora;
        *pixel = Rgba([
            r.clamp(0.0, 255.0) as u8,
            g.clamp(0.0, 255.0) as u8,
            b.clamp(0.0, 255.0) as u8,
            255,
        ]);
    }
    img
}

/// Dựng biểu tượng khế vàng 5 cánh chuẩn màu thương hiệu CaramOS (`#f5a623`) khi chạy unit test không có `assets/`.
fn render_fallback_starfruit_logo(size: u32) -> RgbaImage {
    let s = size.max(64);
    let mut img = RgbaImage::new(s, s);
    let half = (s as f32) / 2.0;
    for (x, y, pixel) in img.enumerate_pixels_mut() {
        let u = (x as f32 + 0.5 - half) / half;
        let v = (y as f32 + 0.5 - half) / half;
        let r = u.hypot(v);
        if r > 0.94 {
            *pixel = Rgba([0, 0, 0, 0]);
        } else {
            let theta = v.atan2(u) + std::f32::consts::FRAC_PI_2;
            let petal = ((5.0 * theta).cos() * 0.5 + 0.5).powf(1.35);
            let star_r = 0.25 + 0.50 * petal;
            if r <= star_r && r >= 0.08 {
                *pixel = Rgba([255, 255, 255, 255]);
            } else {
                *pixel = Rgba([245, 166, 35, 255]);
            }
        }
    }
    img
}

fn copy_tree_into(src_dir: &Path, dst_dir: &Path) -> Result<(), CaramUiError> {
    if !src_dir.is_dir() {
        return Ok(());
    }
    for entry in WalkDir::new(src_dir).into_iter().filter_map(Result::ok) {
        let Ok(rel) = entry.path().strip_prefix(src_dir) else {
            continue;
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let dst = dst_dir.join(rel);
        if entry.file_type().is_dir() {
            fs::create_dir_all(&dst).map_err(|e| CaramUiError::Io {
                context: format!("Tạo '{}'", dst.display()),
                source: e,
            })?;
        } else if entry.file_type().is_file() {
            let data = fs::read(entry.path()).map_err(|e| CaramUiError::Io {
                context: format!("Đọc '{}'", entry.path().display()),
                source: e,
            })?;
            atomic_write_bytes(&dst, &data)?;
        }
    }
    Ok(())
}

fn resolve_includes_chroot_dir(wallpaper_dir: Option<&Path>) -> Option<PathBuf> {
    if let Some(wp) = wallpaper_dir {
        // Thường `--wallpaper-dir` là `<includes>/usr/share/backgrounds`
        if let Some(candidate) = wp
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .filter(|p| p.join("usr/share").is_dir())
        {
            return Some(candidate.to_path_buf());
        }
    }
    let cwd_rel = PathBuf::from("config/includes.chroot");
    if cwd_rel.join("usr/share").is_dir() {
        return Some(cwd_rel);
    }
    let manifest_rel = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/includes.chroot");
    if manifest_rel.join("usr/share").is_dir() {
        return Some(manifest_rel);
    }
    None
}

/// Đóng gói bản dịch tiếng Việt từ cây cấu hình gốc vào `output_root`
/// (phục vụ cả gói OTA bundle lẫn kiểm thử độc lập).
fn stage_locale_assets(
    output_root: &Path,
    includes_dir: Option<&Path>,
) -> Result<(), CaramUiError> {
    let Some(includes_root) = includes_dir else {
        return Ok(());
    };
    let repo_locale = includes_root.join("usr/share/locale/vi/LC_MESSAGES");
    if repo_locale.is_dir() {
        copy_tree_into(
            &repo_locale,
            &output_root.join("usr/share/locale/vi/LC_MESSAGES"),
        )?;
    }
    Ok(())
}

fn build_caramos_branding_overlay(
    output_root: &Path,
    wallpaper_dir: Option<&Path>,
    assets_dir: Option<&Path>,
    version: &str,
    width: u32,
    height: u32,
) -> Result<(), CaramUiError> {
    if width < 640 || height < 480 {
        return Err(CaramUiError::InvalidArgs(
            "Độ phân giải tối thiểu là 640x480".to_string(),
        ));
    }

    let bg_dir = output_root.join("usr/share/backgrounds/caramos");
    let grub_dir = output_root.join("boot/grub/themes/caramos");
    let calamares_dir = output_root.join("etc/calamares/branding/caramos");
    let plymouth_dir = output_root.join("usr/share/plymouth/themes/caramos");

    // 1. Tái sử dụng trực tiếp hình nền thật từ `wallpaper_dir` (chỉ vẽ ảnh dự phòng khi không tìm thấy tệp thật)
    let light_bytes = if let Some(src_light) = discover_existing_wallpaper(wallpaper_dir, false) {
        let raw = fs::read(&src_light).map_err(|e| CaramUiError::Io {
            context: format!("Đọc hình nền sáng '{}'", src_light.display()),
            source: e,
        })?;
        if let Some(name) = src_light.file_name() {
            atomic_write_bytes(&bg_dir.join(name), &raw)?;
        }
        image::load_from_memory(&raw)
            .ok()
            .and_then(|img| encode_png(&img.to_rgba8(), "sage-mist.png").ok())
            .unwrap_or(raw)
    } else {
        encode_png(&render_sage_mist_wallpaper(width, height), "sage-mist.png")?
    };

    let dark_bytes = if let Some(src_dark) = discover_existing_wallpaper(wallpaper_dir, true) {
        let raw = fs::read(&src_dark).map_err(|e| CaramUiError::Io {
            context: format!("Đọc hình nền tối '{}'", src_dark.display()),
            source: e,
        })?;
        if let Some(name) = src_dark.file_name() {
            atomic_write_bytes(&bg_dir.join(name), &raw)?;
        }
        image::load_from_memory(&raw)
            .ok()
            .and_then(|img| encode_png(&img.to_rgba8(), "indigo-night.png").ok())
            .unwrap_or(raw)
    } else {
        encode_png(
            &render_indigo_night_wallpaper(width, height),
            "indigo-night.png",
        )?
    };

    atomic_write_bytes(&bg_dir.join("sage-mist.png"), &light_bytes)?;
    atomic_write_bytes(&bg_dir.join("indigo-night.png"), &dark_bytes)?;
    atomic_write_bytes(
        &output_root.join("usr/share/backgrounds/caramos-login.png"),
        &dark_bytes,
    )?;
    atomic_write_bytes(&calamares_dir.join("welcome.png"), &dark_bytes)?;

    // 2. Biểu tượng khế vàng CaramOS chính chủ (dùng pure emblem cho icon/dock, lockup tối cho Plymouth splash)
    let icon_only_img = assets_dir
        .map(|ad| ad.join("Logo/CaramOS_only_icon.png"))
        .filter(|p| p.is_file())
        .and_then(|p| image::open(p).ok().map(|i| i.to_rgba8()))
        .or_else(|| {
            assets_dir
                .and_then(discover_existing_logo)
                .and_then(|p| image::open(p).ok().map(|i| i.to_rgba8()))
        })
        .unwrap_or_else(|| render_fallback_starfruit_logo(256));

    let plymouth_logo_img = assets_dir
        .map(|ad| ad.join("Logo + Name/CaramOS_logo_dark.png"))
        .filter(|p| p.is_file())
        .and_then(|p| image::open(p).ok().map(|i| i.to_rgba8()))
        .unwrap_or_else(|| icon_only_img.clone());

    save_png_atomically(
        &output_root.join("usr/share/pixmaps/caramos-logo.png"),
        &icon_only_img,
    )?;
    save_png_atomically(&output_root.join("etc/skel/.face"), &icon_only_img)?;
    save_png_atomically(
        &output_root.join("usr/share/icons/hicolor/256x256/apps/caramos-logo.png"),
        &icon_only_img,
    )?;
    save_png_atomically(
        &output_root.join("usr/share/icons/hicolor/256x256/apps/distributor-logo.png"),
        &icon_only_img,
    )?;
    save_png_atomically(
        &output_root.join("usr/share/icons/hicolor/256x256/places/start-here.png"),
        &icon_only_img,
    )?;
    save_png_atomically(&calamares_dir.join("logo.png"), &icon_only_img)?;
    save_png_atomically(&plymouth_dir.join("logo.png"), &plymouth_logo_img)?;

    if let Some(ad) = assets_dir {
        let svg_icon = ad.join("Logo/CaramOS_only_icon.svg");
        if svg_icon.is_file() {
            if let Ok(svg_bytes) = fs::read(&svg_icon) {
                for rel in [
                    "usr/share/icons/hicolor/scalable/apps/caramos-logo.svg",
                    "usr/share/icons/hicolor/scalable/apps/distributor-logo.svg",
                    "usr/share/icons/hicolor/scalable/places/start-here.svg",
                    "usr/share/icons/Tela-circle/scalable/apps/caramos-logo.svg",
                    "usr/share/icons/Tela-circle/scalable/apps/distributor-logo.svg",
                    "usr/share/icons/Tela-circle/scalable/places/start-here.svg",
                ] {
                    atomic_write_bytes(&output_root.join(rel), &svg_bytes)?;
                }
            }
        }
    }

    // 3. Giao diện GRUB2 hoa sen 1920x1080 chuẩn CaramOS 1.5.4+ (`background.png` + `select_*.png` + font tiếng Việt)
    let limine_dir = output_root.join("boot/limine");
    let bg_bytes = assets_dir
        .map(|ad| ad.join("grub/background.png"))
        .filter(|p| p.is_file())
        .and_then(|p| fs::read(p).ok())
        .or_else(|| {
            assets_dir
                .map(|ad| ad.join("splash.png"))
                .filter(|p| p.is_file())
                .and_then(|p| fs::read(p).ok())
        })
        .unwrap_or_else(|| dark_bytes.clone());
    let splash_bytes = assets_dir
        .map(|ad| ad.join("splash.png"))
        .filter(|p| p.is_file())
        .and_then(|p| fs::read(p).ok())
        .unwrap_or_else(|| bg_bytes.clone());
    atomic_write_bytes(&grub_dir.join("background.png"), &bg_bytes)?;
    atomic_write_bytes(&grub_dir.join("splash.png"), &splash_bytes)?;
    atomic_write_bytes(&limine_dir.join("background.png"), &bg_bytes)?;

    let mut has_dejavu_pf2 = false;
    let mut has_select_pixmaps = false;
    let mut has_mono_pf2 = false;
    if let Some(ad) = assets_dir {
        for pf2 in [
            "dejavu-sans-18.pf2",
            "dejavu-sans-bold-24.pf2",
            "dejavu-sans-mono-20.pf2",
        ] {
            let src = ad.join("grub").join(pf2);
            if src.is_file() {
                if let Ok(raw) = fs::read(&src) {
                    atomic_write_bytes(&grub_dir.join(pf2), &raw)?;
                    if pf2 == "dejavu-sans-mono-20.pf2" {
                        has_mono_pf2 = true;
                    } else {
                        has_dejavu_pf2 = true;
                    }
                }
            }
        }
        let mut copied_sel = 0usize;
        for sel in ["select_c.png", "select_w.png"] {
            let src = ad.join("grub").join(sel);
            if src.is_file() {
                if let Ok(raw) = fs::read(&src) {
                    atomic_write_bytes(&grub_dir.join(sel), &raw)?;
                    copied_sel += 1;
                }
            }
        }
        has_select_pixmaps = copied_sel == 2;
    }

    let (menu_font, msg_font) = if has_dejavu_pf2 {
        ("DejaVu Sans Bold 24", "DejaVu Sans Regular 18")
    } else {
        ("Unifont Regular 16", "Unifont Regular 16")
    };
    let term_font = if has_mono_pf2 {
        "DejaVu Sans Mono Regular 20"
    } else {
        "Unifont Regular 16"
    };
    let select_line = if has_select_pixmaps {
        "    selected_item_pixmap_style = \"select_*.png\"\n"
    } else {
        ""
    };
    let grub_theme = format!(
        r##"desktop-image: "background.png"
desktop-image-scale-method: "crop"
desktop-image-h-align: "center"
desktop-image-v-align: "center"
desktop-color: "#0b0d12"
title-text: ""
message-font: "{msg}"
message-color: "#d9d4cc"
terminal-font: "{term}"
terminal-left: "0"
terminal-top: "0"
terminal-width: "100%"
terminal-height: "100%"
terminal-border: "0"

+ boot_menu {{
    left = 7%
    width = 860
    top = 34%
    height = 66%-110
    item_font = "{item}"
    selected_item_font = "{item}"
    item_color = "#cfc9c0"
    selected_item_color = "#f6a623"
{sel}    item_height = 40
    item_padding = 8
    item_spacing = 4
    icon_width = 0
    icon_height = 0
    item_icon_space = 0
    scrollbar = false
}}

+ label {{
    id = "__timeout__"
    left = 7%
    width = 860
    top = 100%-104
    height = 28
    font = "{msg}"
    color = "#e8e2d8"
    text = "CaramOS tự khởi động sau %d giây"
}}

+ label {{
    left = 7%
    width = 860
    top = 100%-66
    height = 26
    font = "{msg}"
    color = "#99938a"
    text = "Enter: khởi động · e: sửa lệnh khởi động · c: dòng lệnh (Esc để quay lại)"
}}
"##,
        item = menu_font,
        msg = msg_font,
        term = term_font,
        sel = select_line,
    );
    atomic_write_bytes(&grub_dir.join("theme.txt"), grub_theme.as_bytes())?;

    // 4. Plymouth: giữ nguyên cấu hình `two-step` 36 khung hình của CaramOS gốc nếu đã có trong includes.chroot
    let includes_dir = resolve_includes_chroot_dir(wallpaper_dir);
    let has_two_step_plymouth = includes_dir.as_ref().is_some_and(|inc| {
        inc.join("usr/share/plymouth/themes/caramos/caramos.plymouth")
            .is_file()
    });
    if !has_two_step_plymouth {
        let plymouth_desc = r##"[Plymouth Theme]
Name=CaramOS
Description=CaramOS Boot Splash
ModuleName=script

[script]
ImageDir=/usr/share/plymouth/themes/caramos
ScriptFile=/usr/share/plymouth/themes/caramos/caramos.script
"##;
        let plymouth_script = r##"Window.SetBackgroundTopColor(0.0, 0.0, 0.0);
Window.SetBackgroundBottomColor(0.0, 0.0, 0.0);
logo.image = Image("logo.png");
logo.sprite = Sprite(logo.image);
logo.sprite.SetX(Window.GetWidth() / 2 - logo.image.GetWidth() / 2);
logo.sprite.SetY(Window.GetHeight() / 2 - logo.image.GetHeight() / 2);
"##;
        atomic_write_bytes(
            &plymouth_dir.join("caramos.plymouth"),
            plymouth_desc.as_bytes(),
        )?;
        atomic_write_bytes(
            &plymouth_dir.join("caramos.script"),
            plymouth_script.as_bytes(),
        )?;
    }

    // 5. Calamares Branding + Slideshow QtQuick (tương thích cả QtQuick 2 / Qt6; dùng raw string giữ nguyên thụt lề YAML)
    let calamares_desc = format!(
        r##"---
componentName: caramos
welcomeStyleCalamares: true
welcomeExpandingLogo: true
windowExpanding: normal
windowSize: 920px,580px
windowPlacement: center
sidebar: widget
navigation: widget

strings:
    productName:         "CaramOS"
    shortProductName:    "CaramOS"
    version:             "{v}"
    shortVersion:        "{v}"
    versionedName:       "CaramOS {v} (Debian 13)"
    shortVersionedName:  "CaramOS {v}"
    bootloaderEntryName: "CaramOS"
    productUrl:          "https://github.com/LocShadowVN/CaramOS-debian"
    supportUrl:          "https://caramos-report.pages.dev"

images:
    productLogo:         "logo.png"
    productIcon:         "logo.png"
    productWelcome:      "welcome.png"

slideshow:               "show.qml"
slideshowAPI:            2

style:
    sidebarBackground:        "#1f4f32"
    sidebarText:              "#fffaf0"
    sidebarTextCurrent:       "#ffffff"
    sidebarTextHighlight:     "#ffffff"
    sidebarBackgroundCurrent: "#f59f22"
"##,
        v = version
    );

    let calamares_qml = format!(
        r##"import QtQuick 2.0;

Item {{
    id: root
    property int currentSlide: 0
    function onActivate() {{
        root.currentSlide = 0;
        slideTimer.restart();
    }}
    function onLeave() {{
        slideTimer.stop();
    }}
    property var slides: [
        {{
            tag: "01 / 04 — CHÀO MỪNG ĐẾN VỚI CARAMOS {v}",
            title: "Hệ điều hành Linux thuần Việt trên nền Debian 13",
            body: "Gọn nhẹ, ổn định, khởi tạo trực tiếp từ kho thượng nguồn Debian 13 (Trixie) với toàn bộ công cụ hệ thống viết bằng Rust an toàn bộ nhớ."
        }},
        {{
            tag: "02 / 04 — TIẾNG VIỆT TỪ ĐẦU",
            title: "Bộ gõ Fcitx5 Lotus & Phông chữ Be Vietnam Pro",
            body: "Gõ tiếng Việt Telex mượt mà ngay từ lần đăng nhập đầu tiên. Chuyển nhanh Việt/Anh bằng Ctrl + Shift, bấm phím ` dưới Esc để mở bảng chế độ Lotus."
        }},
        {{
            tag: "03 / 04 — ĐỦ ỨNG DỤNG & MÁY IN QUEN THUỘC",
            title: "Trung tâm Ứng dụng & Kiểm tra Driver một chạm",
            body: "Chọn cài ONLYOFFICE, WPS, Google Chrome, Zalo, bộ phần mềm Giáo dục cùng trình điều khiển Wi-Fi, đồ họa NVIDIA và máy in Canon LBP2900 (CAPT)."
        }},
        {{
            tag: "04 / 04 — ĐỒNG HÀNH CÙNG CỘNG ĐỒNG VNLF",
            title: "Góp ý, hỗ trợ trực tiếp và cập nhật liền mạch",
            body: "Biểu tượng dấu chấm hỏi ở góc phải thanh tác vụ giúp bạn gửi câu hỏi, báo lỗi tới cộng đồng Vietnam Linux Family và cập nhật hệ thống an toàn."
        }}
    ]

    Image {{
        anchors.fill: parent
        source: "welcome.png"
        fillMode: Image.PreserveAspectCrop
    }}

    Rectangle {{
        anchors.fill: parent
        color: "#88141d17"
    }}

    Timer {{
        id: slideTimer
        interval: 6500
        running: true
        repeat: true
        onTriggered: root.currentSlide = (root.currentSlide + 1) % root.slides.length
    }}

    Rectangle {{
        anchors.centerIn: parent
        width: parent.width * 0.84
        height: parent.height * 0.64
        radius: 20
        color: "#e6fffdf7"
        border.color: "#e3dfd1"
        border.width: 1

        Column {{
            anchors.fill: parent
            anchors.margins: 32
            spacing: 14

            Row {{
                spacing: 12
                Image {{
                    source: "logo.png"
                    width: 44
                    height: 44
                    fillMode: Image.PreserveAspectFit
                }}
                Text {{
                    anchors.verticalCenter: parent.verticalCenter
                    text: root.slides[root.currentSlide].tag
                    color: "#2f7048"
                    font.pixelSize: 13
                    font.bold: true
                }}
            }}

            Text {{
                width: parent.width
                text: root.slides[root.currentSlide].title
                color: "#1f4f32"
                font.pixelSize: 24
                font.bold: true
                wrapMode: Text.WordWrap
            }}

            Text {{
                width: parent.width
                text: root.slides[root.currentSlide].body
                color: "#1f2a22"
                font.pixelSize: 15
                lineHeight: 1.45
                wrapMode: Text.WordWrap
            }}
        }}
    }}

    Row {{
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.bottom: parent.bottom
        anchors.bottomMargin: 22
        spacing: 10
        Repeater {{
            model: root.slides.length
            Rectangle {{
                width: index === root.currentSlide ? 26 : 10
                height: 10
                radius: 5
                color: index === root.currentSlide ? "#f59f22" : "#88ffffff"
            }}
        }}
    }}
}}
"##,
        v = version
    );
    atomic_write_bytes(
        &calamares_dir.join("branding.desc"),
        calamares_desc.as_bytes(),
    )?;
    atomic_write_bytes(&calamares_dir.join("show.qml"), calamares_qml.as_bytes())?;

    // 5b. Cấu hình Fastfetch chuẩn kèm đầy đủ danh sách modules & tắt ngắt dòng tự động (kể cả khi cập nhật qua OTA)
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
    for ff_rel in [
        "etc/fastfetch/config.jsonc",
        "etc/xdg/fastfetch/config.jsonc",
    ] {
        atomic_write_bytes(&output_root.join(ff_rel), fastfetch_cfg.as_bytes())?;
    }

    // 6. LightDM & Slick Greeter (bản Education XFCE — Desktop dùng GDM3 sẽ cắt bỏ /etc/lightdm)
    let lightdm_conf = r##"[Seat:*]
user-session=xfce
autologin-session=xfce
greeter-session=slick-greeter
greeter-hide-users=false
"##;
    let slick_conf = r##"[Greeter]
background=/usr/share/backgrounds/caramos-login.png
draw-user-backgrounds=false
draw-grid=false
theme-name=Cinnamon-Delight-Dark
icon-theme-name=Tela-circle-dark
cursor-theme-name=Bibata-Modern-Classic
font-name=Be Vietnam Pro 11
show-hostname=true
show-clock=true
clock-format=%H:%M
"##;
    atomic_write_bytes(
        &output_root.join("etc/lightdm/lightdm.conf.d/50-caramos.conf"),
        lightdm_conf.as_bytes(),
    )?;
    atomic_write_bytes(
        &output_root.join("etc/lightdm/slick-greeter.conf"),
        slick_conf.as_bytes(),
    )?;

    // 7. Đóng gói bản dịch tiếng Việt + tệp .desktop & autostart chuẩn nhận diện CaramOS
    stage_locale_assets(output_root, includes_dir.as_deref())?;

    let apps_dir = output_root.join("usr/share/applications");
    let autostart_dir = output_root.join("etc/xdg/autostart");

    let desktop_files: &[(&str, &str)] = &[
        (
            "caramos-app-center.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=App Center CaramOS
GenericName=Trung tâm Ứng dụng
Comment=Chọn và cài đặt bộ văn phòng, trình duyệt, Zalo, tiện ích và phần mềm học tập
Exec=/usr/local/bin/caramos-app-center
Icon=caramos-logo
Terminal=false
Categories=System;Settings;PackageManager;
StartupNotify=true
StartupWMClass=org.caramos.AppCenter
"##,
        ),
        (
            "caramos-app-center-link.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Cài đặt ứng dụng CaramOS
Exec=/usr/local/bin/caramos-app-center %u
Icon=caramos-logo
Terminal=false
NoDisplay=true
MimeType=x-scheme-handler/caramos-app;
"##,
        ),
        (
            "caramos-deb-installer.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Trình cài đặt gói .deb CaramOS
GenericName=Cài đặt gói Debian (.deb)
Comment=Mở và cài đặt trực quan tệp .deb kèm tự động tải gói phụ thuộc bằng App Center CaramOS
Exec=/usr/local/bin/caramos-app-center --install-deb %f
Icon=package-x-generic
Terminal=false
NoDisplay=true
MimeType=application/vnd.debian.binary-package;application/x-deb;
Categories=System;PackageManager;
StartupNotify=true
StartupWMClass=org.caramos.AppCenter
"##,
        ),
        (
            "caramos-open-document.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Mở tài liệu văn phòng trên CaramOS
Comment=Mở tệp Word, Excel, PowerPoint bằng bộ văn phòng đã cài hoặc gợi ý cài đặt từ App Center
Exec=/usr/local/bin/caramos-app-center --open-document %U
Icon=x-office-document
Terminal=false
NoDisplay=true
StartupNotify=true
"##,
        ),
        (
            "caramos-driver-check.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Kiểm tra driver
GenericName=Trình điều khiển phần cứng CaramOS
Comment=Kiểm tra và cài đặt driver Wi-Fi, đồ họa, âm thanh, webcam và máy in USB (Canon CAPT, HP, Epson, Brother, Samsung...)
Exec=/usr/local/bin/caramos-driver-check
Icon=computer
Terminal=false
Categories=System;Settings;HardwareSettings;
StartupNotify=true
StartupWMClass=org.caramos.DriverCheck
"##,
        ),
        (
            "caramos-update-center.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Trung tâm cập nhật CaramOS
GenericName=Cập nhật hệ thống CaramOS
Comment=Kiểm tra và cài đặt bản cập nhật OTA của CaramOS, Debian 13 và Flathub
Exec=/usr/local/bin/caramos-update-center
Icon=system-software-update
Terminal=false
Categories=System;Settings;
StartupNotify=true
StartupWMClass=org.caramos.UpdateCenter
"##,
        ),
        (
            "caramos-task-manager.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Trình quản lý tác vụ
GenericName=Task Manager CaramOS
Comment=Theo dõi CPU, RAM, ZRAM, ổ đĩa, mạng, GPU, ứng dụng khởi động và kết thúc tiến trình (Ctrl+Shift+Esc)
Exec=/usr/local/bin/caramos-task-manager
Icon=utilities-system-monitor
Terminal=false
Categories=System;Monitor;
Keywords=task;manager;system;monitor;cpu;ram;memory;process;tac vu;hieu nang;
StartupNotify=true
StartupWMClass=org.caramos.TaskManager
"##,
        ),
        (
            "caramos-settings.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Tùy biến CaramOS
GenericName=Trung tâm Tùy biến & Điều khiển CaramOS
Comment=Tùy chỉnh giao diện Sáng/Tối, màu nhấn, hình nền, phông chữ, thanh tác vụ 3 đảo, đồ họa GTK4, khởi động và dọn ổ đĩa
Exec=/usr/local/bin/caramos-settings
Icon=preferences-desktop-theme
Terminal=false
Categories=Settings;DesktopSettings;GTK;
Keywords=tweaks;settings;theme;accent;font;panel;wallpaper;graphics;tuy bien;giao dien;
StartupNotify=true
StartupWMClass=org.caramos.Settings
"##,
        ),
        (
            "caramos-disk-analyzer.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Phân tích ổ đĩa CaramOS
GenericName=Phân tích dung lượng & Dọn dẹp ổ đĩa
Comment=Xem dung lượng phân vùng, thư mục chiếm nhiều không gian nhất và dọn Thùng rác / bộ đệm (thuần Rust)
Exec=/usr/local/bin/caramos-settings --page storage
Icon=drive-harddisk
Terminal=false
Categories=System;Utility;Filesystem;
Keywords=disk;storage;baobab;usage;cleaner;o dia;dung luong;don dep;
StartupNotify=true
StartupWMClass=org.caramos.Settings
"##,
        ),
        (
            "caramos-bluetooth.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Quản lý Bluetooth CaramOS
GenericName=Kết nối thiết bị Bluetooth
Comment=Bật/tắt, quét và ghép đôi tai nghe, loa, chuột Bluetooth thuần Rust (không tốn RAM nền)
Exec=/usr/local/bin/caramos-settings --page bluetooth
Icon=bluetooth
Terminal=false
Categories=Settings;HardwareSettings;
Keywords=bluetooth;blueman;tai nghe;loa;ket noi;
StartupNotify=true
StartupWMClass=org.caramos.Settings
"##,
        ),
        (
            "caramos-printers.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Máy in & Hàng đợi CaramOS
GenericName=Quản lý máy in CUPS
Comment=Xem danh sách máy in, đặt mặc định, in thử nghiệm và quản lý hàng đợi thuần Rust
Exec=/usr/local/bin/caramos-settings --page printers
Icon=printer
Terminal=false
Categories=Settings;HardwareSettings;Printing;
Keywords=printer;cups;may in;canon;hp;in an;
StartupNotify=true
StartupWMClass=org.caramos.Settings
"##,
        ),
        (
            "caramos-logs.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Nhật ký hệ thống CaramOS
GenericName=Trình xem nhật ký systemd
Comment=Xem lỗi khởi động, dịch vụ hệ thống và xuất nhật ký đã ẩn danh thuần Rust (thay gnome-logs)
Exec=/usr/local/bin/caramos-task-manager --tab logs
Icon=utilities-system-monitor
Terminal=false
Categories=System;Monitor;Utility;
Keywords=logs;journalctl;gnome-logs;nhat ky;loi he thong;
StartupNotify=true
StartupWMClass=org.caramos.TaskManager
"##,
        ),
        (
            "caramos-help.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Báo lỗi & Góp ý CaramOS
GenericName=Cổng báo lỗi CaramOS
Comment=Gửi báo lỗi, hỗ trợ driver hoặc góp ý trực tiếp cho đội ngũ CaramOS (không cần tài khoản GitHub)
Exec=/usr/local/bin/caramos-help
Icon=help-browser
Terminal=false
Categories=System;Utility;
StartupNotify=true
StartupWMClass=org.caramos.Help
"##,
        ),
        (
            "caramos-guide.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Hướng dẫn CaramOS
GenericName=Hướng dẫn làm quen lần đầu
Comment=Khám phá phím tắt, bộ gõ Tiếng Việt, Terminal, kiểm tra driver và App Center trên CaramOS
Exec=/usr/local/bin/caramos-help --guide
Icon=system-help
Terminal=false
Categories=System;Utility;Documentation;
StartupNotify=true
StartupWMClass=org.caramos.Guide
"##,
        ),
        (
            "caramos-accent-picker.desktop",
            r##"[Desktop Entry]
Type=Application
Version=1.0
Name=Chọn màu nhấn CaramOS
GenericName=Tùy biến giao diện CaramOS
Comment=Chọn màu nhấn giao diện cho thanh tác vụ và ứng dụng CaramOS
Exec=/usr/local/bin/caramos-help --accent-picker
Icon=preferences-desktop-theme
Terminal=false
NoDisplay=true
Categories=Settings;DesktopSettings;
StartupNotify=true
StartupWMClass=org.caramos.AccentPicker
"##,
        ),
    ];
    for (name, body) in desktop_files {
        atomic_write_bytes_with_mode(&apps_dir.join(name), body.as_bytes(), 0o644)?;
    }

    let autostart_files: &[(&str, &str)] = &[
        (
            "caramos-theme.desktop",
            r##"[Desktop Entry]
Type=Application
Name=CaramOS Session Setup
Comment=Đồng bộ giao diện, biểu tượng Màn hình nền và thư mục Mẫu của CaramOS
Exec=/usr/local/bin/caramos-ui apply-theme
X-GNOME-Autostart-enabled=true
NoDisplay=true
OnlyShowIn=GNOME;XFCE;X-Cinnamon;
"##,
        ),
        (
            "caramos-driver-check-autostart.desktop",
            r##"[Desktop Entry]
Type=Application
Name=CaramOS Driver Check Autostart
Exec=/usr/local/bin/caramos-ui autostart-dispatch --delay 2 driver-check
X-GNOME-Autostart-enabled=true
NoDisplay=true
OnlyShowIn=GNOME;XFCE;X-Cinnamon;
"##,
        ),
        (
            "caramos-guide-firstboot.desktop",
            r##"[Desktop Entry]
Type=Application
Name=CaramOS First-Boot Guide
Exec=/usr/local/bin/caramos-ui autostart-dispatch --delay 4 first-boot-guide
X-GNOME-Autostart-enabled=true
NoDisplay=true
OnlyShowIn=GNOME;XFCE;X-Cinnamon;
"##,
        ),
        (
            "caramos-update-notifier.desktop",
            r##"[Desktop Entry]
Type=Application
Name=CaramOS Update Notifier
Exec=/usr/local/bin/caramos-ui autostart-dispatch --delay 25 update-notifier
X-GNOME-Autostart-enabled=true
NoDisplay=true
OnlyShowIn=GNOME;XFCE;X-Cinnamon;
"##,
        ),
    ];
    for (name, body) in autostart_files {
        atomic_write_bytes_with_mode(&autostart_dir.join(name), body.as_bytes(), 0o644)?;
    }

    Ok(())
}

#[derive(Debug, Deserialize)]
struct OtaReleaseInfo {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
}

fn parse_ota_release_json(raw: &str) -> Result<OtaReleaseInfo, String> {
    if let Ok(list) = serde_json::from_str::<Vec<OtaReleaseInfo>>(raw) {
        return list
            .into_iter()
            .find(|r| !r.draft)
            .ok_or_else(|| "Chưa có bản phát hành công khai nào.".to_string());
    }
    serde_json::from_str::<OtaReleaseInfo>(raw)
        .map_err(|e| format!("Không đọc được JSON bản phát hành: {}", e))
}

fn fetch_ota_summary(endpoint: &str, version: &str, dry_run: bool) -> String {
    if dry_run {
        return format!(
            "Chế độ kiểm thử (--dry-run)\nNguồn: {}\nHệ thống hiện tại: CaramOS {} (Debian 13 Trixie)\nTrạng thái: Sẵn sàng.",
            endpoint, version
        );
    }
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(20))
        .build();
    match agent
        .get(endpoint)
        .set("User-Agent", &format!("caramos-ui-ota/{}", version))
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(resp) => match resp.into_string() {
            Ok(raw) => match parse_ota_release_json(&raw) {
                Ok(rel) => {
                    let badge = if rel.prerelease {
                        " [Thử nghiệm]"
                    } else {
                        ""
                    };
                    format!(
                        "Phiên bản hiện tại: {}\nPhiên bản mới nhất: {}{} ({})\n\n{}",
                        version,
                        rel.tag_name,
                        badge,
                        rel.name,
                        if rel.body.trim().is_empty() {
                            "Không có ghi chú phát hành."
                        } else {
                            rel.body.trim()
                        }
                    )
                }
                Err(msg) => msg,
            },
            Err(e) => format!("Không đọc được phản hồi máy chủ cập nhật: {}", e),
        },
        Err(e) => format!("Không thể kết nối máy chủ cập nhật: {}", e),
    }
}

fn run_ota_tui(endpoint: &str, dry_run: bool) -> Result<(), CaramUiError> {
    let version = resolve_version(None);
    let summary = fetch_ota_summary(endpoint, &version, dry_run);
    let mut out = io::stdout();
    let is_tty = out.is_terminal();
    if is_tty {
        let _ = write!(out, "\x1b[2J\x1b[H");
    }
    let bar = "══════════════════════════════════════════════════════════════";
    writeln!(out, "\x1b[1;38;2;47;112;72m{}\x1b[0m", bar).map_err(|e| CaramUiError::Io {
        context: "Ghi OTA TUI".to_string(),
        source: e,
    })?;
    writeln!(
        out,
        "\x1b[1;38;2;245;159;34m  CaramOS {} — Trình kiểm tra cập nhật OTA (Debian 13)\x1b[0m",
        version
    )
    .map_err(|e| CaramUiError::Io {
        context: "Ghi OTA TUI".to_string(),
        source: e,
    })?;
    writeln!(out, "\x1b[1;38;2;47;112;72m{}\x1b[0m\n{}\n", bar, summary).map_err(|e| {
        CaramUiError::Io {
            context: "Ghi OTA TUI".to_string(),
            source: e,
        }
    })?;
    out.flush().map_err(|e| CaramUiError::Io {
        context: "flush stdout".to_string(),
        source: e,
    })?;

    if is_tty && io::stdin().is_terminal() {
        let _ = write!(out, "Nhấn Enter để thoát...");
        let _ = out.flush();
        let mut buf = String::new();
        let _ = io::stdin().lock().read_line(&mut buf);
    }
    Ok(())
}

fn run_autostart_dispatch(target: &str, delay_secs: u64) -> Result<(), CaramUiError> {
    // Trên USB Live: thoát tức thì bằng nhị phân thuần CLI -> tuyệt đối không nạp libgtk-4/libadwaita vào RAM
    if theme_apply::is_live_session() {
        return Ok(());
    }
    if target == "first-boot-guide" {
        let cfg_home = env::var_os("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        if let Some(base) = cfg_home {
            if base.join("caramos/first-boot-guide-done").exists() {
                return Ok(());
            }
        }
    }
    let (bin, arg): (&str, &str) = match target {
        "driver-check" => ("/usr/local/bin/caramos-driver-check", "--autostart"),
        "first-boot-guide" => ("/usr/local/bin/caramos-help", "--first-boot-guide"),
        "update-notifier" => ("/usr/local/bin/caramos-update-center", "--auto-check"),
        other => {
            return Err(CaramUiError::InvalidArgs(format!(
                "Mục tiêu autostart không hợp lệ: {}",
                other
            )))
        }
    };
    if !Path::new(bin).is_file() {
        return Ok(());
    }
    if delay_secs > 0 {
        std::thread::sleep(Duration::from_secs(delay_secs.min(120)));
    }
    let _ = std::process::Command::new(bin)
        .arg(arg)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    Ok(())
}

fn dispatch_multicall_argv0() -> Option<Result<(), CaramUiError>> {
    let raw_args: Vec<String> = env::args().collect();
    let argv0 = raw_args.first()?;
    let bin_name = Path::new(argv0).file_name()?.to_str()?;
    match bin_name {
        "60-caramos-graphics" => Some(graphics_env::run_systemd_env_generator()),
        "caramos-terminal" => {
            let forwarded: Vec<String> = raw_args.into_iter().skip(1).collect();
            Some(control::run_launch_terminal(&forwarded))
        }
        "bootloader-config" => Some(control::run_install_bootloader()),
        _ => None,
    }
}

fn main() -> ExitCode {
    if let Some(mc_result) = dispatch_multicall_argv0() {
        return match mc_result {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("[caramos-ui] Lỗi: {}", e);
                ExitCode::FAILURE
            }
        };
    }

    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Branding {
            output_root,
            wallpaper_dir,
            assets_dir,
            version_str,
            width,
            height,
        } => {
            let ver = resolve_version(version_str.as_deref());
            build_caramos_branding_overlay(
                &output_root,
                wallpaper_dir.as_deref(),
                assets_dir.as_deref(),
                &ver,
                width,
                height,
            )
        }
        Commands::ApplyTheme { force } => theme_apply::run_apply_theme(force),
        Commands::Control { action } => control::run_control_command(action),
        Commands::LiveSetup => control::run_live_setup(),
        Commands::EnsureLotusUsers => control::run_ensure_lotus_users(),
        Commands::LaunchInstaller => control::run_launch_installer(),
        Commands::LaunchTerminal { args } => control::run_launch_terminal(&args),
        Commands::RunCalamares {
            display,
            xauthority,
            lang,
        } => control::run_calamares(display.as_deref(), xauthority.as_deref(), lang.as_deref()),
        Commands::InstallBootloader => control::run_install_bootloader(),
        Commands::PostInstall => control::run_post_install(),
        Commands::BootSuccess => system_guards::run_boot_success(),
        Commands::SoundLevelGuard => system_guards::run_sound_level_guard(),
        Commands::SyncLimine => system_guards::run_sync_limine(),
        Commands::DailyWallpaper {
            enable,
            disable,
            dry_run,
        } => system_guards::run_daily_wallpaper(enable, disable, dry_run),
        Commands::RestoreLook => system_guards::run_restore_look(),
        Commands::EducationLang { mode } => system_guards::run_education_lang(&mode),
        Commands::Memory { json, top, compact } => memory::run_memory_command(json, top, compact),
        Commands::GraphicsEnv { json } => graphics_env::run_graphics_env_command(json),
        Commands::SyncOtaSys => system_guards::run_sync_ota_sys(),
        Commands::VerifyOtaBundle { bundle } => system_guards::run_verify_ota_bundle(&bundle),
        Commands::AutostartDispatch { target, delay } => run_autostart_dispatch(&target, delay),
        Commands::NemoAction { kind, paths } => control::run_nemo_action(&kind, &paths),
        Commands::Ota { endpoint, dry_run } => run_ota_tui(&endpoint, dry_run),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("[caramos-ui] Lỗi: {}", e);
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
    fn branding_discovers_real_assets_and_emits_overlays() {
        let dir = tempdir().unwrap();
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let wp_dir = repo_root.join("config/includes.chroot/usr/share/backgrounds");
        let assets_dir = repo_root.join("assets");
        build_caramos_branding_overlay(
            dir.path(),
            Some(&wp_dir),
            Some(&assets_dir),
            "0.1.0",
            1280,
            720,
        )
        .unwrap();

        assert!(dir
            .path()
            .join("usr/share/backgrounds/caramos/sage-mist.png")
            .is_file());
        assert!(dir
            .path()
            .join("usr/share/backgrounds/caramos/indigo-night.png")
            .is_file());
        assert!(dir
            .path()
            .join("boot/grub/themes/caramos/background.png")
            .is_file());
        assert!(dir
            .path()
            .join("boot/grub/themes/caramos/select_c.png")
            .is_file());
        assert!(dir
            .path()
            .join("boot/grub/themes/caramos/dejavu-sans-mono-20.pf2")
            .is_file());
        assert!(dir.path().join("boot/limine/background.png").is_file());
        let grub_txt =
            fs::read_to_string(dir.path().join("boot/grub/themes/caramos/theme.txt")).unwrap();
        assert!(grub_txt.contains("desktop-image-scale-method: \"crop\""));
        assert!(grub_txt.contains("selected_item_pixmap_style = \"select_*.png\""));
        assert!(grub_txt.contains("terminal-width: \"100%\""));
        assert!(dir
            .path()
            .join("boot/grub/themes/caramos/splash.png")
            .is_file());
        assert!(dir
            .path()
            .join("etc/calamares/branding/caramos/show.qml")
            .is_file());
        assert!(dir
            .path()
            .join("etc/calamares/branding/caramos/logo.png")
            .is_file());
        assert!(dir
            .path()
            .join("etc/calamares/branding/caramos/welcome.png")
            .is_file());
        let desc = fs::read_to_string(
            dir.path()
                .join("etc/calamares/branding/caramos/branding.desc"),
        )
        .unwrap();
        assert!(desc.contains("strings:\n    productName:"));
        assert!(desc.contains("images:\n    productLogo:"));
        assert!(desc.contains("style:\n    sidebarBackground:"));
        let ff = fs::read_to_string(dir.path().join("etc/fastfetch/config.jsonc")).unwrap();
        assert!(ff.contains("\"disableLinewrap\": true"));
        assert!(ff.contains("\"modules\""));
        assert!(dir
            .path()
            .join("usr/share/applications/caramos-open-document.desktop")
            .is_file());
        assert!(dir
            .path()
            .join("usr/share/applications/caramos-help.desktop")
            .is_file());
        assert!(dir
            .path()
            .join("usr/share/applications/caramos-guide.desktop")
            .is_file());
        assert!(dir
            .path()
            .join("etc/xdg/autostart/caramos-guide-firstboot.desktop")
            .is_file());
        assert!(dir
            .path()
            .join("etc/xdg/autostart/caramos-driver-check-autostart.desktop")
            .is_file());
        assert!(dir
            .path()
            .join("usr/share/applications/caramos-accent-picker.desktop")
            .is_file());
        assert!(dir
            .path()
            .join("usr/share/applications/caramos-settings.desktop")
            .is_file());
        assert!(dir
            .path()
            .join("usr/share/applications/caramos-disk-analyzer.desktop")
            .is_file());
        let ldm = fs::read_to_string(
            dir.path()
                .join("etc/lightdm/lightdm.conf.d/50-caramos.conf"),
        )
        .unwrap();
        assert!(ldm.contains("user-session=xfce"));
        assert!(!ldm.contains("cinnamon"));
    }

    #[test]
    fn ota_release_parser_handles_prerelease_array_and_skips_drafts() {
        let arr = r#"[
            {"tag_name":"v0.2.0","name":"Draft","draft":true,"prerelease":false,"body":""},
            {"tag_name":"v0.1.2-testing.1","name":"CaramOS 0.1.2-testing.1 [Testing]","draft":false,"prerelease":true,"body":"Fix UI"}
        ]"#;
        let rel = parse_ota_release_json(arr).unwrap();
        assert_eq!(rel.tag_name, "v0.1.2-testing.1");
        assert!(rel.prerelease);
        let single = r#"{"tag_name":"v0.1.1","name":"0.1.1","body":"ok"}"#;
        assert_eq!(parse_ota_release_json(single).unwrap().tag_name, "v0.1.1");
        assert!(parse_ota_release_json("[]").is_err());
    }
}
