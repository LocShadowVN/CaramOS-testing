#![forbid(unsafe_code)]

//! Backend thuần Rust cho Trung tâm Tùy biến & Điều khiển CaramOS (`caramos-settings`).
//!
//! Thay thế trực tiếp `gnome-tweaks` (Python GTK3) và `baobab` (phân tích dung lượng ổ đĩa)
//! bằng mã Rust an toàn bộ nhớ:
//! - Giao diện, chế độ Sáng/Tối, Màu nhấn, Hình nền CaramOS & "Việt Nam mỗi ngày", Phông chữ & Tỷ lệ
//! - Thanh tác vụ 3 cụm đảo (Giữa ↔ Trái), cỡ thanh, biểu tượng màn hình nền (DING), nút cửa sổ
//! - Kiểm soát kết xuất đồ họa GTK4 (`GSK_RENDERER` / `GDK_DISABLE`), Chế độ nguồn & Ánh sáng đêm
//! - Phân tích dung lượng ổ đĩa & dọn bộ đệm thuần Rust (không theo symlink, không tràn stack)

use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::NamedTempFile;

#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};

const SYS_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const MAX_SCAN_ENTRIES_PER_TREE: usize = 120_000;

/// 8 màu nhấn chuẩn thiết kế thực vật Việt Nam của CaramOS.
pub const ACCENT_PRESETS: &[(&str, &str)] = &[
    ("#2f7148", "Xanh rừng CaramOS"),
    ("#f59f22", "Cam khế CaramOS"),
    ("#3584e4", "Xanh dương"),
    ("#1a9aa0", "Xanh ngọc"),
    ("#8c5dd8", "Tím Huế"),
    ("#d9488b", "Hồng sen"),
    ("#d1433a", "Đỏ phù sa"),
    ("#66707c", "Xám đá"),
];

pub const FONT_FAMILIES: &[&str] = &[
    "Be Vietnam Pro",
    "Noto Sans",
    "DejaVu Sans",
    "Liberation Sans",
    "Cantarell",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopKind {
    Gnome,
    Xfce,
    Other,
}

impl DesktopKind {
    pub fn detect() -> Self {
        if let Ok(xdg) = env::var("XDG_CURRENT_DESKTOP") {
            let low = xdg.to_ascii_lowercase();
            if low.contains("gnome") {
                return Self::Gnome;
            }
            if low.contains("xfce") {
                return Self::Xfce;
            }
        }
        match fs::read_to_string("/etc/caramos-edition")
            .ok()
            .map(|s| s.trim().to_ascii_lowercase())
            .as_deref()
        {
            Some("education") => Self::Xfce,
            Some("desktop") => Self::Gnome,
            _ => Self::Gnome,
        }
    }

    pub fn display_label(self) -> &'static str {
        match self {
            Self::Gnome => "Desktop · GNOME 48 Wayland",
            Self::Xfce => "Education · XFCE 3 đảo nổi",
            Self::Other => "CaramOS Desktop",
        }
    }
}

#[derive(Debug, Clone)]
pub struct WallpaperItem {
    pub name: String,
    pub path: PathBuf,
    pub is_dark_hint: bool,
}

#[derive(Debug, Clone)]
pub struct AppearanceState {
    pub is_dark: bool,
    pub accent_hex: String,
    pub font_family: String,
    pub font_size: u8,
    pub text_scaling: f64,
    pub font_hinting: String,
    pub font_antialiasing: String,
    pub daily_wallpaper_enabled: bool,
    pub current_wallpaper: String,
}

#[derive(Debug, Clone)]
pub struct PanelAndWindowState {
    pub panel_align_left: bool,
    pub panel_size: i32,
    pub clock_show_seconds: bool,
    pub clock_show_weekday: bool,
    pub enable_hot_corners: bool,
    pub center_new_windows: bool,
    pub buttons_left: bool,
    pub ding_show_home: bool,
    pub ding_show_trash: bool,
    pub ding_show_volumes: bool,
    pub ding_icon_size: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphicsOverrideMode {
    Auto,
    SafeCairo,
    HardwareGl,
}

impl GraphicsOverrideMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Tự động theo phần cứng (Khuyến nghị)",
            Self::SafeCairo => "Tương thích an toàn (Cairo · tắt Vulkan — cho BIOS cũ / 4 GB RAM)",
            Self::HardwareGl => "Tăng tốc phần cứng (OpenGL / NGL — cho GPU đời mới)",
        }
    }
}

#[derive(Debug, Clone)]
pub struct GraphicsGuardStatus {
    pub override_mode: GraphicsOverrideMode,
    pub active_gsk_renderer: String,
    pub active_gdk_disable: String,
    pub drm_drivers: Vec<String>,
    pub is_uefi: bool,
    pub mem_total_mib: u64,
    pub decision_reason: String,
}

#[derive(Debug, Clone)]
pub struct PerformanceState {
    pub graphics: GraphicsGuardStatus,
    pub power_profile: String,
    pub power_profiles_available: bool,
    pub night_light_enabled: bool,
    pub night_light_temp: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MountUsage {
    pub device: String,
    pub mount_point: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub avail_bytes: u64,
}

impl MountUsage {
    pub fn used_ratio(&self) -> f64 {
        if self.total_bytes == 0 {
            0.0
        } else {
            (self.used_bytes as f64 / self.total_bytes as f64).clamp(0.0, 1.0)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirUsageEntry {
    pub name: String,
    pub path: PathBuf,
    pub bytes: u64,
    pub is_dir: bool,
    pub item_count: usize,
}

#[derive(Debug, Clone)]
pub struct DirUsageScan {
    pub root: PathBuf,
    pub total_bytes: u64,
    pub entries: Vec<DirUsageEntry>,
    pub truncated: bool,
}

#[derive(Debug, Clone)]
pub struct ReclaimableSpace {
    pub trash_bytes: u64,
    pub thumbnails_bytes: u64,
    pub cache_total_bytes: u64,
}

pub fn user_home() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn run_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin)
        .env("PATH", SYS_PATH)
        .env("LC_ALL", "C")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn run_quiet(bin: &str, args: &[&str]) -> bool {
    Command::new(bin)
        .env("PATH", SYS_PATH)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn spawn_detached(bin: &str, args: &[&str]) {
    let _ = Command::new(bin)
        .env("PATH", SYS_PATH)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn atomic_write_user_file(dest: &Path, content: &[u8]) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| format!("Đường dẫn không hợp lệ: {}", dest.display()))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Không tạo được '{}': {}", parent.display(), e))?;
    let mut tmp =
        NamedTempFile::new_in(parent).map_err(|e| format!("Không tạo được tệp tạm: {}", e))?;
    tmp.write_all(content)
        .map_err(|e| format!("Không ghi được '{}': {}", dest.display(), e))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("Lỗi fsync '{}': {}", dest.display(), e))?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o644));
    }
    tmp.persist(dest)
        .map_err(|e| format!("Không lưu được '{}': {}", dest.display(), e.error))?;
    Ok(())
}

fn gsettings_get(schema: &str, key: &str) -> Option<String> {
    run_stdout("gsettings", &["get", schema, key])
}

fn gsettings_set(schema: &str, key: &str, val: &str) -> bool {
    run_quiet("gsettings", &["set", schema, key, val])
}

fn dconf_read(path: &str) -> Option<String> {
    run_stdout("dconf", &["read", path]).filter(|s| !s.is_empty())
}

fn dconf_write(path: &str, gvariant: &str) -> bool {
    run_quiet("dconf", &["write", path, gvariant])
}

pub fn parse_gvariant_string(raw: &str) -> String {
    let t = raw.trim();
    if let Some(inner) = t.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        inner.to_string()
    } else if let Some(inner) = t.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        inner.to_string()
    } else {
        t.to_string()
    }
}

pub fn parse_gvariant_bool(raw: &str) -> Option<bool> {
    match raw.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub fn parse_gvariant_i32(raw: &str) -> Option<i32> {
    raw.trim()
        .trim_start_matches("uint32 ")
        .trim_start_matches("int32 ")
        .trim()
        .parse::<i32>()
        .ok()
}

/// Tách chuỗi phông GTK/GNOME (vd `"Be Vietnam Pro 10"` hoặc `"Be Vietnam Pro Semi-Bold 11"`)
/// thành `(tên_họ, cỡ_chữ)`.
pub fn parse_font_spec(spec: &str) -> (String, u8) {
    let cleaned = parse_gvariant_string(spec);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return ("Be Vietnam Pro".to_string(), 10);
    }
    if let Some((head, tail)) = trimmed.rsplit_once(' ') {
        if let Ok(sz) = tail.trim().parse::<u8>() {
            let family = head.trim();
            if !family.is_empty() {
                return (family.to_string(), sz.clamp(8, 20));
            }
        }
    }
    (trimmed.to_string(), 10)
}

pub fn format_font_spec(family: &str, size: u8) -> String {
    let fam = family.trim();
    let base = if fam.is_empty() {
        "Be Vietnam Pro"
    } else {
        fam
    };
    format!("{} {}", base, size.clamp(8, 20))
}

fn friendly_wallpaper_name(file_name: &str) -> (&'static str, bool) {
    match file_name {
        "03-sage-mist-2k.jpg" | "sage-mist.png" => ("Sương xanh (Mặc định sáng)", false),
        "02-indigo-night-2k.jpg" | "indigo-night.png" => ("Đêm chàm (Mặc định tối)", true),
        "01-paper-dawn-2k.jpg" => ("Bình minh giấy kem", false),
        "04-terracotta-cutout-2k.jpg" => ("Đất nung thủ công", false),
        "05-glass-aurora-2k.jpg" => ("Cực quang pha lê", true),
        _ => ("", false),
    }
}

pub fn discover_caramos_wallpapers() -> Vec<WallpaperItem> {
    discover_wallpapers_in(Path::new("/usr/share/backgrounds/caramos"))
}

pub fn is_valid_image_magic(bytes: &[u8]) -> bool {
    let is_jpeg = bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    let is_png =
        bytes.len() >= 8 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let is_webp =
        bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP");
    is_jpeg || is_png || is_webp
}

fn file_has_valid_image_magic(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 12];
    let Ok(n) = file.read(&mut header) else {
        return false;
    };
    header.get(..n).is_some_and(is_valid_image_magic)
}

pub fn parse_xrandr_monitor_names(xrandr_out: &str) -> Vec<String> {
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

pub fn collect_xfce_wallpaper_targets(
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

pub fn discover_wallpapers_in(dir: &Path) -> Vec<WallpaperItem> {
    let mut items = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else {
        return items;
    };
    let mut paths: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_file())
                && p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "jpg" | "jpeg" | "png" | "webp"
                    )
                })
                && file_has_valid_image_magic(p)
        })
        .collect();
    paths.sort();

    let mut seen_stems: HashSet<String> = HashSet::new();
    let mut seen_canon: HashSet<PathBuf> = HashSet::new();
    // Ưu tiên bản 2K JPEG chính thức trước khi lấy bản fallback PNG trùng tên
    paths.sort_by_key(|p| {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        match name {
            "03-sage-mist-2k.jpg" => 0,
            "02-indigo-night-2k.jpg" => 1,
            "01-paper-dawn-2k.jpg" => 2,
            "04-terracotta-cutout-2k.jpg" => 3,
            "05-glass-aurora-2k.jpg" => 4,
            _ => 50,
        }
    });

    for path in paths {
        if let Ok(canon) = fs::canonicalize(&path) {
            if !seen_canon.insert(canon) {
                continue;
            }
        }
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        if fname == "sage-mist.png" && seen_stems.contains("03-sage-mist-2k.jpg") {
            continue;
        }
        if fname == "indigo-night.png" && seen_stems.contains("02-indigo-night-2k.jpg") {
            continue;
        }
        seen_stems.insert(fname.clone());
        let (friendly, dark_hint) = friendly_wallpaper_name(&fname);
        let label = if !friendly.is_empty() {
            friendly.to_string()
        } else {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Hình nền")
                .replace(['-', '_'], " ")
        };
        items.push(WallpaperItem {
            name: label,
            path,
            is_dark_hint: dark_hint,
        });
    }
    items
}

pub fn is_valid_hex_color(hex: &str) -> bool {
    let t = hex.trim();
    t.len() == 7 && t.starts_with('#') && t.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
}

fn xfconf_set_prop(channel: &str, prop: &str, typ: &str, val: &str) {
    let _ = run_quiet(
        "xfconf-query",
        &["-c", channel, "-p", prop, "--create", "-t", typ, "-s", val],
    );
}

fn percent_encode_file_uri(path: &Path) -> String {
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

pub fn read_appearance_state(de: DesktopKind) -> AppearanceState {
    let is_dark = match de {
        DesktopKind::Gnome => gsettings_get("org.gnome.desktop.interface", "color-scheme")
            .map(|s| s.contains("prefer-dark"))
            .unwrap_or(false),
        DesktopKind::Xfce => {
            run_stdout("xfconf-query", &["-c", "xsettings", "-p", "/Net/ThemeName"])
                .map(|s| s.to_ascii_lowercase().contains("dark"))
                .unwrap_or(false)
        }
        DesktopKind::Other => false,
    };

    let accent_hex = fs::read_to_string(user_home().join(".config/caramos/accent.hex"))
        .or_else(|_| fs::read_to_string(user_home().join(".config/caramos/accent-color")))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| is_valid_hex_color(s))
        .unwrap_or_else(|| "#2f7148".to_string());

    let raw_font = match de {
        DesktopKind::Xfce => {
            run_stdout("xfconf-query", &["-c", "xsettings", "-p", "/Gtk/FontName"])
                .or_else(|| gsettings_get("org.gnome.desktop.interface", "font-name"))
        }
        _ => gsettings_get("org.gnome.desktop.interface", "font-name"),
    }
    .unwrap_or_else(|| "Be Vietnam Pro 10".to_string());
    let (font_family, font_size) = parse_font_spec(&raw_font);

    let text_scaling = match de {
        DesktopKind::Xfce => run_stdout("xfconf-query", &["-c", "xsettings", "-p", "/Xft/DPI"])
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|&dpi| dpi > 0.0)
            .map(|dpi| (dpi / 96.0).clamp(0.85, 1.6))
            .unwrap_or(1.0),
        _ => gsettings_get("org.gnome.desktop.interface", "text-scaling-factor")
            .and_then(|s| s.trim().parse::<f64>().ok())
            .map(|v| v.clamp(0.85, 1.6))
            .unwrap_or(1.0),
    };

    let font_hinting = match de {
        DesktopKind::Xfce => {
            run_stdout("xfconf-query", &["-c", "xsettings", "-p", "/Xft/HintStyle"])
                .map(|s| {
                    s.trim()
                        .strip_prefix("hint")
                        .unwrap_or(s.trim())
                        .to_string()
                })
                .filter(|s| matches!(s.as_str(), "none" | "slight" | "medium" | "full"))
                .unwrap_or_else(|| "slight".to_string())
        }
        _ => gsettings_get("org.gnome.desktop.interface", "font-hinting")
            .map(|s| parse_gvariant_string(&s))
            .filter(|s| matches!(s.as_str(), "none" | "slight" | "medium" | "full"))
            .unwrap_or_else(|| "slight".to_string()),
    };

    let font_antialiasing = match de {
        DesktopKind::Xfce => {
            let aa_on = run_stdout("xfconf-query", &["-c", "xsettings", "-p", "/Xft/Antialias"])
                .and_then(|s| s.trim().parse::<i32>().ok())
                .unwrap_or(1);
            if aa_on == 0 {
                "none".to_string()
            } else {
                match run_stdout("xfconf-query", &["-c", "xsettings", "-p", "/Xft/RGBA"])
                    .as_deref()
                    .map(str::trim)
                {
                    Some("rgb" | "bgr" | "vrgb" | "vbgr") => "rgba".to_string(),
                    _ => "grayscale".to_string(),
                }
            }
        }
        _ => gsettings_get("org.gnome.desktop.interface", "font-antialiasing")
            .map(|s| parse_gvariant_string(&s))
            .filter(|s| matches!(s.as_str(), "none" | "grayscale" | "rgba"))
            .unwrap_or_else(|| "grayscale".to_string()),
    };

    let daily_wallpaper_enabled = user_home()
        .join(".config/caramos/vietnam-everyday.enabled")
        .is_file();

    let wp_key = if is_dark {
        "picture-uri-dark"
    } else {
        "picture-uri"
    };
    let current_wallpaper = match de {
        DesktopKind::Xfce => {
            let xrandr_monitors = run_stdout("xrandr", &["--query"])
                .map(|out| parse_xrandr_monitor_names(&out))
                .unwrap_or_default();
            let mut found = None;
            for mon in &xrandr_monitors {
                let prop = format!("/backdrop/screen0/monitor{}/workspace0/last-image", mon);
                if let Some(val) = run_stdout("xfconf-query", &["-c", "xfce4-desktop", "-p", &prop])
                {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        found = Some(trimmed.to_string());
                        break;
                    }
                }
            }
            found
                .or_else(|| {
                    run_stdout("xfconf-query", &["-c", "xfce4-desktop", "-l"]).and_then(|props| {
                        props
                            .lines()
                            .map(str::trim)
                            .find(|p| p.ends_with("/last-image"))
                            .and_then(|prop| {
                                run_stdout("xfconf-query", &["-c", "xfce4-desktop", "-p", prop])
                            })
                    })
                })
                .unwrap_or_default()
        }
        _ => gsettings_get("org.gnome.desktop.background", wp_key)
            .map(|s| parse_gvariant_string(&s))
            .map(|s| s.strip_prefix("file://").unwrap_or(&s).to_string())
            .unwrap_or_default(),
    };

    AppearanceState {
        is_dark,
        accent_hex,
        font_family,
        font_size,
        text_scaling,
        font_hinting,
        font_antialiasing,
        daily_wallpaper_enabled,
        current_wallpaper,
    }
}

pub fn apply_dark_mode(dark: bool) -> bool {
    let mode = if dark { "dark" } else { "light" };
    run_quiet("/usr/local/bin/caramos-ui", &["control", "set-dark", mode])
}

pub fn apply_accent_color(hex: &str) -> Result<(), String> {
    let trimmed = hex.trim();
    if !is_valid_hex_color(trimmed) {
        return Err(format!("Mã màu không hợp lệ: '{}'", trimmed));
    }
    if !run_quiet(
        "/usr/local/bin/caramos-ui",
        &["control", "set-accent", trimmed],
    ) {
        return Err("Không áp được màu nhấn qua caramos-ui".to_string());
    }
    Ok(())
}

pub fn apply_font_settings(
    de: DesktopKind,
    family: &str,
    size: u8,
    text_scaling: f64,
    hinting: &str,
    antialiasing: &str,
) {
    let ui_font = format_font_spec(family, size);
    let title_font = format!("{} Semi-Bold {}", family.trim(), size.clamp(8, 20));
    let scale_str = format!("{:.2}", text_scaling.clamp(0.85, 1.60));

    gsettings_set("org.gnome.desktop.interface", "font-name", &ui_font);
    gsettings_set(
        "org.gnome.desktop.interface",
        "document-font-name",
        &ui_font,
    );
    gsettings_set(
        "org.gnome.desktop.interface",
        "text-scaling-factor",
        &scale_str,
    );
    gsettings_set(
        "org.gnome.desktop.wm.preferences",
        "titlebar-font",
        &title_font,
    );

    if matches!(hinting, "none" | "slight" | "medium" | "full") {
        gsettings_set("org.gnome.desktop.interface", "font-hinting", hinting);
    }
    if matches!(antialiasing, "none" | "grayscale" | "rgba") {
        gsettings_set(
            "org.gnome.desktop.interface",
            "font-antialiasing",
            antialiasing,
        );
    }
    if de == DesktopKind::Xfce {
        xfconf_set_prop("xsettings", "/Gtk/FontName", "string", &ui_font);
        xfconf_set_prop("xfwm4", "/general/title_font", "string", &title_font);
        let dpi = (96.0 * text_scaling.clamp(0.85, 1.60)).round() as i32;
        xfconf_set_prop("xsettings", "/Xft/DPI", "int", &dpi.to_string());
        if matches!(hinting, "none" | "slight" | "medium" | "full") {
            let hint_on = if hinting == "none" { "0" } else { "1" };
            xfconf_set_prop("xsettings", "/Xft/Hinting", "int", hint_on);
            xfconf_set_prop(
                "xsettings",
                "/Xft/HintStyle",
                "string",
                &format!("hint{}", hinting),
            );
        }
        if matches!(antialiasing, "none" | "grayscale" | "rgba") {
            let aa_on = if antialiasing == "none" { "0" } else { "1" };
            let rgba = if antialiasing == "rgba" {
                "rgb"
            } else {
                "none"
            };
            xfconf_set_prop("xsettings", "/Xft/Antialias", "int", aa_on);
            xfconf_set_prop("xsettings", "/Xft/RGBA", "string", rgba);
        }
    }
}

pub fn apply_wallpaper(de: DesktopKind, path: &Path) -> Result<(), String> {
    if !path.is_file() {
        return Err(format!("Không tìm thấy ảnh nền '{}'", path.display()));
    }
    if !file_has_valid_image_magic(path) {
        return Err(format!(
            "Tệp '{}' không phải ảnh JPEG/PNG/WebP hợp lệ",
            path.display()
        ));
    }
    let _ = fs::remove_file(user_home().join(".config/caramos/vietnam-everyday.enabled"));
    let uri = percent_encode_file_uri(path);
    gsettings_set("org.gnome.desktop.background", "picture-uri", &uri);
    gsettings_set("org.gnome.desktop.background", "picture-uri-dark", &uri);
    gsettings_set("org.gnome.desktop.background", "picture-options", "zoom");
    if de == DesktopKind::Xfce {
        let props = run_stdout("xfconf-query", &["-c", "xfce4-desktop", "-l"]).unwrap_or_default();
        let xrandr_monitors = run_stdout("xrandr", &["--query"])
            .map(|out| parse_xrandr_monitor_names(&out))
            .unwrap_or_default();
        let targets = collect_xfce_wallpaper_targets(&props, &xrandr_monitors);
        let path_str = path.to_string_lossy();
        for prefix in targets {
            let img_prop = format!("{}/last-image", prefix);
            let style_prop = format!("{}/image-style", prefix);
            let cycle_prop = format!("{}/backdrop-cycle-enable", prefix);
            xfconf_set_prop("xfce4-desktop", &img_prop, "string", &path_str);
            xfconf_set_prop("xfce4-desktop", &style_prop, "int", "5");
            xfconf_set_prop("xfce4-desktop", &cycle_prop, "bool", "false");
        }
    }
    Ok(())
}

pub fn set_daily_wallpaper(enable: bool) -> bool {
    let flag = if enable { "--enable" } else { "--disable" };
    run_quiet("/usr/local/bin/caramos-ui", &["daily-wallpaper", flag])
}

pub fn read_panel_and_window_state() -> PanelAndWindowState {
    read_panel_and_window_state_for(DesktopKind::detect())
}

pub fn read_panel_and_window_state_for(de: DesktopKind) -> PanelAndWindowState {
    let panel_align_left = fs::read_to_string(user_home().join(".config/caramos/panel-align"))
        .map(|s| s.trim().eq_ignore_ascii_case("left"))
        .unwrap_or(false);

    let panel_size = dconf_read("/org/gnome/shell/extensions/dash-to-panel/panel-size")
        .and_then(|s| parse_gvariant_i32(&s))
        .map(|v| v.clamp(34, 60))
        .unwrap_or(44);

    let clock_show_seconds = match de {
        DesktopKind::Xfce => run_stdout(
            "xfconf-query",
            &[
                "-c",
                "xfce4-panel",
                "-p",
                "/plugins/plugin-5/digital-time-format",
            ],
        )
        .map(|s| s.contains("%S"))
        .unwrap_or(false),
        _ => gsettings_get("org.gnome.desktop.interface", "clock-show-seconds")
            .and_then(|s| parse_gvariant_bool(&s))
            .unwrap_or(false),
    };

    let clock_show_weekday = match de {
        DesktopKind::Xfce => run_stdout(
            "xfconf-query",
            &[
                "-c",
                "xfce4-panel",
                "-p",
                "/plugins/plugin-5/digital-date-format",
            ],
        )
        .map(|s| s.contains("%a") || s.contains("%A"))
        .unwrap_or(false),
        _ => gsettings_get("org.gnome.desktop.interface", "clock-show-weekday")
            .and_then(|s| parse_gvariant_bool(&s))
            .unwrap_or(true),
    };

    let enable_hot_corners = gsettings_get("org.gnome.desktop.interface", "enable-hot-corners")
        .and_then(|s| parse_gvariant_bool(&s))
        .unwrap_or(false);

    let center_new_windows = match de {
        DesktopKind::Xfce => run_stdout(
            "xfconf-query",
            &["-c", "xfwm4", "-p", "/general/placement_mode"],
        )
        .map(|s| s.trim() == "center")
        .unwrap_or(true),
        _ => gsettings_get("org.gnome.mutter", "center-new-windows")
            .and_then(|s| parse_gvariant_bool(&s))
            .unwrap_or(true),
    };

    let buttons_left = match de {
        DesktopKind::Xfce => run_stdout(
            "xfconf-query",
            &["-c", "xfwm4", "-p", "/general/button_layout"],
        )
        .map(|s| {
            s.trim()
                .split('|')
                .next()
                .map(|left| left.contains('C'))
                .unwrap_or(false)
        })
        .unwrap_or(false),
        _ => gsettings_get("org.gnome.desktop.wm.preferences", "button-layout")
            .map(|s| parse_gvariant_string(&s).starts_with("close"))
            .unwrap_or(false),
    };

    let ding_show_home = dconf_read("/org/gnome/shell/extensions/ding/show-home")
        .and_then(|s| parse_gvariant_bool(&s))
        .unwrap_or(true);
    let ding_show_trash = dconf_read("/org/gnome/shell/extensions/ding/show-trash")
        .and_then(|s| parse_gvariant_bool(&s))
        .unwrap_or(true);
    let ding_show_volumes = dconf_read("/org/gnome/shell/extensions/ding/show-volumes")
        .and_then(|s| parse_gvariant_bool(&s))
        .unwrap_or(true);
    let ding_icon_size = dconf_read("/org/gnome/shell/extensions/ding/icon-size")
        .map(|s| parse_gvariant_string(&s))
        .filter(|s| matches!(s.as_str(), "tiny" | "small" | "standard" | "large"))
        .unwrap_or_else(|| "standard".to_string());

    PanelAndWindowState {
        panel_align_left,
        panel_size,
        clock_show_seconds,
        clock_show_weekday,
        enable_hot_corners,
        center_new_windows,
        buttons_left,
        ding_show_home,
        ding_show_trash,
        ding_show_volumes,
        ding_icon_size,
    }
}

pub fn set_panel_align_left(want_left: bool) -> bool {
    let cur_left = fs::read_to_string(user_home().join(".config/caramos/panel-align"))
        .map(|s| s.trim().eq_ignore_ascii_case("left"))
        .unwrap_or(false);
    if cur_left != want_left {
        run_quiet(
            "/usr/local/bin/caramos-ui",
            &["control", "toggle-panel-layout"],
        )
    } else {
        true
    }
}

pub fn set_panel_size(size: i32) {
    let clamped = size.clamp(34, 60);
    let size_s = clamped.to_string();
    let map_s = format!("'{{\"0\":{}}}'", clamped);
    let _ = dconf_write(
        "/org/gnome/shell/extensions/dash-to-panel/panel-size",
        &size_s,
    );
    let _ = dconf_write(
        "/org/gnome/shell/extensions/dash-to-panel/panel-sizes",
        &map_s,
    );
}

pub fn set_clock_options(show_weekday: bool, show_seconds: bool) {
    set_clock_options_for(DesktopKind::detect(), show_weekday, show_seconds);
}

pub fn set_clock_options_for(de: DesktopKind, show_weekday: bool, show_seconds: bool) {
    gsettings_set(
        "org.gnome.desktop.interface",
        "clock-show-weekday",
        if show_weekday { "true" } else { "false" },
    );
    gsettings_set(
        "org.gnome.desktop.interface",
        "clock-show-seconds",
        if show_seconds { "true" } else { "false" },
    );
    if de == DesktopKind::Xfce {
        let time_fmt = if show_seconds { "%H:%M:%S" } else { "%H:%M" };
        let date_fmt = if show_weekday {
            "%a %d/%m/%Y"
        } else {
            "%d/%m/%Y"
        };
        xfconf_set_prop(
            "xfce4-panel",
            "/plugins/plugin-5/digital-time-format",
            "string",
            time_fmt,
        );
        xfconf_set_prop(
            "xfce4-panel",
            "/plugins/plugin-5/digital-date-format",
            "string",
            date_fmt,
        );
    }
}

pub fn set_window_behavior(
    de: DesktopKind,
    buttons_left: bool,
    center_new: bool,
    hot_corners: bool,
) {
    let layout = if buttons_left {
        "close,minimize,maximize:"
    } else {
        ":minimize,maximize,close"
    };
    gsettings_set("org.gnome.desktop.wm.preferences", "button-layout", layout);
    gsettings_set(
        "org.gnome.mutter",
        "center-new-windows",
        if center_new { "true" } else { "false" },
    );
    gsettings_set(
        "org.gnome.desktop.interface",
        "enable-hot-corners",
        if hot_corners { "true" } else { "false" },
    );
    if de == DesktopKind::Xfce {
        let xfce_layout = if buttons_left { "CMH|O" } else { "O|HMC" };
        xfconf_set_prop("xfwm4", "/general/button_layout", "string", xfce_layout);
        let placement_mode = if center_new { "center" } else { "mouse" };
        let placement_ratio = if center_new { "100" } else { "20" };
        xfconf_set_prop("xfwm4", "/general/placement_mode", "string", placement_mode);
        xfconf_set_prop("xfwm4", "/general/placement_ratio", "int", placement_ratio);
    }
}

pub fn set_ding_options(show_home: bool, show_trash: bool, show_volumes: bool, icon_size: &str) {
    let _ = dconf_write(
        "/org/gnome/shell/extensions/ding/show-home",
        if show_home { "true" } else { "false" },
    );
    let _ = dconf_write(
        "/org/gnome/shell/extensions/ding/show-trash",
        if show_trash { "true" } else { "false" },
    );
    let _ = dconf_write(
        "/org/gnome/shell/extensions/ding/show-volumes",
        if show_volumes { "true" } else { "false" },
    );
    if matches!(icon_size, "tiny" | "small" | "standard" | "large") {
        let quoted = format!("'{}'", icon_size);
        let _ = dconf_write("/org/gnome/shell/extensions/ding/icon-size", &quoted);
    }
}

pub fn run_restore_look() -> bool {
    run_quiet("/usr/local/bin/caramos-ui", &["restore-look"])
}

pub fn set_education_lang(mode: &str) -> bool {
    if !matches!(mode, "vi" | "en") {
        return false;
    }
    run_quiet(
        "/usr/local/bin/caramos-ui",
        &["education-lang", "--mode", mode],
    )
}

// ============================================================================
// ĐỒ HỌA GTK4 (60-caramos-graphics / 61-caramos-graphics-user.conf) & HIỆU NĂNG
// ============================================================================

pub fn graphics_override_path_in(home: &Path) -> PathBuf {
    home.join(".config/environment.d/61-caramos-graphics-user.conf")
}

pub fn parse_graphics_override_conf(raw: &str) -> GraphicsOverrideMode {
    let mut gsk = "";
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            if k.trim() == "GSK_RENDERER" {
                gsk = v.trim();
            }
        }
    }
    match gsk {
        "cairo" => GraphicsOverrideMode::SafeCairo,
        "ngl" | "gl" | "vulkan" => GraphicsOverrideMode::HardwareGl,
        _ => GraphicsOverrideMode::Auto,
    }
}

pub fn render_graphics_override_conf(mode: GraphicsOverrideMode) -> Option<&'static str> {
    match mode {
        GraphicsOverrideMode::Auto => None,
        GraphicsOverrideMode::SafeCairo => Some(
            "# CaramOS Settings — Chế độ đồ họa GTK4 tương thích an toàn (BIOS cũ / 4 GB RAM)\n\
             GSK_RENDERER=cairo\n\
             GDK_DISABLE=vulkan\n",
        ),
        GraphicsOverrideMode::HardwareGl => Some(
            "# CaramOS Settings — Bật tăng tốc phần cứng OpenGL/NGL cho GTK4\n\
             GSK_RENDERER=ngl\n",
        ),
    }
}

pub fn write_graphics_override_in(home: &Path, mode: GraphicsOverrideMode) -> Result<(), String> {
    let path = graphics_override_path_in(home);
    match render_graphics_override_conf(mode) {
        None => {
            if path.exists() {
                fs::remove_file(&path)
                    .map_err(|e| format!("Không xóa được '{}': {}", path.display(), e))?;
            }
            Ok(())
        }
        Some(body) => atomic_write_user_file(&path, body.as_bytes()),
    }
}

pub fn apply_graphics_override(mode: GraphicsOverrideMode) -> Result<(), String> {
    write_graphics_override_in(&user_home(), mode)
}

#[derive(Debug, Deserialize)]
struct GraphicsCliReport {
    probe: GraphicsCliProbe,
    decision: GraphicsCliDecision,
}

#[derive(Debug, Deserialize)]
struct GraphicsCliProbe {
    #[serde(default)]
    drm_drivers: Vec<String>,
    #[serde(default)]
    mem_total_kib: Option<u64>,
    #[serde(default)]
    is_uefi: bool,
}

#[derive(Debug, Deserialize)]
struct GraphicsCliDecision {
    #[serde(default)]
    env_vars: Vec<(String, String)>,
    #[serde(default)]
    reason: String,
}

pub fn read_performance_state() -> PerformanceState {
    let home = user_home();
    let override_mode = fs::read_to_string(graphics_override_path_in(&home))
        .ok()
        .map(|s| parse_graphics_override_conf(&s))
        .unwrap_or(GraphicsOverrideMode::Auto);

    let cli_report = run_stdout("/usr/local/bin/caramos-ui", &["graphics-env", "--json"])
        .and_then(|raw| serde_json::from_str::<GraphicsCliReport>(&raw).ok());

    let (drm_drivers, is_uefi, mem_total_mib, decision_reason, dec_gsk, dec_gdk) =
        if let Some(rep) = cli_report {
            let mut gsk = String::new();
            let mut gdk = String::new();
            for (k, v) in rep.decision.env_vars {
                if k == "GSK_RENDERER" {
                    gsk = v;
                } else if k == "GDK_DISABLE" {
                    gdk = v;
                }
            }
            (
                rep.probe.drm_drivers,
                rep.probe.is_uefi,
                rep.probe.mem_total_kib.unwrap_or(0) / 1024,
                rep.decision.reason,
                gsk,
                gdk,
            )
        } else {
            let mem_kib = fs::read_to_string("/proc/meminfo")
                .ok()
                .and_then(|raw| {
                    raw.lines()
                        .find_map(|l| l.strip_prefix("MemTotal:"))
                        .and_then(|r| r.split_whitespace().next())
                        .and_then(|n| n.parse::<u64>().ok())
                })
                .unwrap_or(0);
            (
                Vec::new(),
                Path::new("/sys/firmware/efi").is_dir(),
                mem_kib / 1024,
                "Tự động bảo vệ ổn định phiên GTK4/Wayland".to_string(),
                String::new(),
                String::new(),
            )
        };

    let active_gsk_renderer = env::var("GSK_RENDERER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!dec_gsk.is_empty()).then_some(dec_gsk))
        .unwrap_or_else(|| "mặc định (GPU phần cứng)".to_string());

    let active_gdk_disable = env::var("GDK_DISABLE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!dec_gdk.is_empty()).then_some(dec_gdk))
        .unwrap_or_else(|| "không".to_string());

    let power_profile_raw = run_stdout("powerprofilesctl", &["get"]);
    let power_profiles_available = power_profile_raw.is_some();
    let power_profile = power_profile_raw.unwrap_or_else(|| "balanced".to_string());

    let night_light_enabled = gsettings_get(
        "org.gnome.settings-daemon.plugins.color",
        "night-light-enabled",
    )
    .and_then(|s| parse_gvariant_bool(&s))
    .unwrap_or_else(|| {
        fs::read_to_string(home.join(".config/caramos/night-light"))
            .map(|s| s.trim() == "1")
            .unwrap_or(false)
    });

    let night_light_temp = gsettings_get(
        "org.gnome.settings-daemon.plugins.color",
        "night-light-temperature",
    )
    .and_then(|s| parse_gvariant_i32(&s))
    .map(|v| v.clamp(2500, 6000) as u32)
    .unwrap_or(3700);

    PerformanceState {
        graphics: GraphicsGuardStatus {
            override_mode,
            active_gsk_renderer,
            active_gdk_disable,
            drm_drivers,
            is_uefi,
            mem_total_mib,
            decision_reason,
        },
        power_profile,
        power_profiles_available,
        night_light_enabled,
        night_light_temp,
    }
}

pub fn set_power_profile(profile: &str) -> bool {
    if !matches!(profile, "performance" | "balanced" | "power-saver") {
        return false;
    }
    run_quiet(
        "/usr/local/bin/caramos-ui",
        &["control", "set-power", profile],
    )
}

pub fn set_night_light(enabled: bool, temperature: u32) {
    let cur = gsettings_get(
        "org.gnome.settings-daemon.plugins.color",
        "night-light-enabled",
    )
    .and_then(|s| parse_gvariant_bool(&s))
    .unwrap_or_else(|| {
        fs::read_to_string(user_home().join(".config/caramos/night-light"))
            .map(|s| s.trim() == "1")
            .unwrap_or(false)
    });
    if cur != enabled {
        let _ = run_quiet(
            "/usr/local/bin/caramos-ui",
            &["control", "toggle-night-light"],
        );
    }
    let temp = temperature.clamp(2500, 6000).to_string();
    gsettings_set(
        "org.gnome.settings-daemon.plugins.color",
        "night-light-temperature",
        &temp,
    );
}

// ============================================================================
// PHÂN TÍCH DUNG LƯỢNG Ổ ĐĨA & DỌN BỘ ĐỆM THUẦN RUST (THAY THẾ BAOBAB)
// ============================================================================

pub fn parse_df_posix_output(raw: &str) -> Vec<MountUsage> {
    let mut mounts = Vec::new();
    let mut seen_mounts: HashSet<String> = HashSet::new();
    for line in raw.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let (Some(&dev), Some(tot_s), Some(used_s), Some(avail_s), Some(mount_tail)) = (
            cols.first(),
            cols.get(1),
            cols.get(2),
            cols.get(3),
            cols.get(5..),
        ) else {
            continue;
        };
        let mount_point = mount_tail.join(" ");
        let is_live_overlay_root = dev == "overlay" && mount_point == "/";
        if (!dev.starts_with("/dev/") || dev.starts_with("/dev/loop")) && !is_live_overlay_root {
            continue;
        }
        if mount_point.starts_with("/run/live") {
            continue;
        }
        let Ok(total_bytes) = tot_s.parse::<u64>() else {
            continue;
        };
        let Ok(used_bytes) = used_s.parse::<u64>() else {
            continue;
        };
        let Ok(avail_bytes) = avail_s.parse::<u64>() else {
            continue;
        };
        if total_bytes == 0 {
            continue;
        }
        if mount_point.starts_with("/boot/efi") && total_bytes < 1024 * 1024 * 1024 {
            // Vẫn cho qua phân vùng thật lớn hơn, bỏ qua phân vùng ESP nhỏ dưới 1 GiB khỏi thanh chính
            continue;
        }
        if !seen_mounts.insert(mount_point.clone()) {
            continue;
        }
        mounts.push(MountUsage {
            device: dev.to_string(),
            mount_point,
            total_bytes,
            used_bytes,
            avail_bytes,
        });
    }
    mounts.sort_by(|a, b| {
        let a_root = usize::from(a.mount_point != "/");
        let b_root = usize::from(b.mount_point != "/");
        a_root.cmp(&b_root).then(a.mount_point.cmp(&b.mount_point))
    });
    mounts
}

pub fn list_local_mounts() -> Vec<MountUsage> {
    run_stdout("df", &["-B1", "-P", "-l"])
        .map(|raw| parse_df_posix_output(&raw))
        .unwrap_or_default()
}

/// Tính tổng kích thước cây thư mục theo phương pháp lặp (không đệ quy tràn stack,
/// tuyệt đối không đi theo symlink, chỉ tính trong cùng một `st_dev` thiết bị).
fn measure_subtree_iterative(
    start: &Path,
    expected_dev: Option<u64>,
    budget_left: &mut usize,
) -> (u64, usize, bool) {
    let mut stack: Vec<PathBuf> = vec![start.to_path_buf()];
    let mut bytes = 0u64;
    let mut items = 0usize;
    let mut truncated = false;

    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            if *budget_left == 0 {
                truncated = true;
                return (bytes, items, truncated);
            }
            *budget_left -= 1;
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            }
            #[cfg(unix)]
            if let Some(dev) = expected_dev {
                if meta.dev() != dev {
                    continue;
                }
            }
            items += 1;
            if ft.is_file() {
                bytes = bytes.saturating_add(meta.len());
            } else if ft.is_dir() {
                stack.push(p);
            }
        }
    }
    (bytes, items, truncated)
}

/// Quét dung lượng các thư mục/tệp con trực tiếp của `root`, sắp xếp giảm dần theo dung lượng.
pub fn scan_directory_top_entries(root: &Path, max_results: usize) -> DirUsageScan {
    let expected_dev = {
        #[cfg(unix)]
        {
            fs::symlink_metadata(root).ok().map(|m| m.dev())
        }
        #[cfg(not(unix))]
        {
            None::<u64>
        }
    };

    let mut entries: Vec<DirUsageEntry> = Vec::new();
    let mut total_bytes = 0u64;
    let mut truncated = false;

    let mut top_dirs: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(root) {
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            }
            #[cfg(unix)]
            if let Some(dev) = expected_dev {
                if meta.dev() != dev {
                    continue;
                }
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if ft.is_dir() {
                top_dirs.push((name, p));
            } else if ft.is_file() {
                let sz = meta.len();
                total_bytes = total_bytes.saturating_add(sz);
                entries.push(DirUsageEntry {
                    name,
                    path: p,
                    bytes: sz,
                    is_dir: false,
                    item_count: 1,
                });
            }
        }
    }

    // Phân bổ ngân sách quét công bằng giữa các thư mục cấp 1 (tránh .cache/node_modules nuốt hết ngân sách)
    let dir_count = top_dirs.len();
    let mut remaining_budget = MAX_SCAN_ENTRIES_PER_TREE;
    for (idx, (name, p)) in top_dirs.into_iter().enumerate() {
        let dirs_left = dir_count.saturating_sub(idx).max(1);
        let fair_share = (remaining_budget / dirs_left)
            .max(1_000)
            .min(remaining_budget);
        let mut dir_budget = fair_share;
        let (sz, count, tr) = measure_subtree_iterative(&p, expected_dev, &mut dir_budget);
        let spent = fair_share.saturating_sub(dir_budget);
        remaining_budget = remaining_budget.saturating_sub(spent);
        if tr {
            truncated = true;
        }
        total_bytes = total_bytes.saturating_add(sz);
        entries.push(DirUsageEntry {
            name,
            path: p,
            bytes: sz,
            is_dir: true,
            item_count: count,
        });
    }

    entries.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.name.cmp(&b.name)));
    entries.truncate(max_results.max(1));

    DirUsageScan {
        root: root.to_path_buf(),
        total_bytes,
        entries,
        truncated,
    }
}

pub fn measure_reclaimable_space_in(home: &Path) -> ReclaimableSpace {
    let mut budget_trash = 40_000usize;
    let (trash_bytes, _, _) = measure_subtree_iterative(
        &home.join(".local/share/Trash/files"),
        None,
        &mut budget_trash,
    );
    let mut budget_thumb = 40_000usize;
    let (thumbnails_bytes, _, _) =
        measure_subtree_iterative(&home.join(".cache/thumbnails"), None, &mut budget_thumb);
    let mut budget_cache = 60_000usize;
    let (cache_total_bytes, _, _) =
        measure_subtree_iterative(&home.join(".cache"), None, &mut budget_cache);

    ReclaimableSpace {
        trash_bytes,
        thumbnails_bytes,
        cache_total_bytes,
    }
}

/// Xóa an toàn bộ đệm ảnh thu nhỏ `~/.cache/thumbnails` (chỉ xóa tệp thường, không đi qua symlink).
pub fn clean_thumbnails_cache_in(home: &Path) -> u64 {
    let thumb_dir = home.join(".cache/thumbnails");
    if !thumb_dir.is_dir() {
        return 0;
    }
    let mut freed = 0u64;
    let mut stack = vec![thumb_dir];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let Ok(meta) = fs::symlink_metadata(&p) else {
                continue;
            };
            let ft = meta.file_type();
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(p);
            } else if ft.is_file() {
                let len = meta.len();
                if fs::remove_file(&p).is_ok() {
                    freed = freed.saturating_add(len);
                }
            }
        }
    }
    freed
}

pub fn collect_system_summary() -> HashMap<&'static str, String> {
    let mut info = HashMap::new();
    let version = fs::read_to_string("/etc/caramos-version")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let edition = fs::read_to_string("/etc/caramos-edition")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "desktop".to_string());
    let bootloader = fs::read_to_string("/etc/caramos-bootloader")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "grub".to_string());
    let kernel = run_stdout("uname", &["-r"]).unwrap_or_else(|| "6.12".to_string());
    let session = env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "wayland".to_string());

    info.insert("version", version);
    info.insert("edition", edition);
    info.insert("bootloader", bootloader);
    info.insert("kernel", kernel);
    info.insert("session", session);
    info
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn font_spec_and_gvariant_parsers_handle_edge_cases() {
        assert_eq!(
            parse_font_spec("'Be Vietnam Pro 11'"),
            ("Be Vietnam Pro".to_string(), 11)
        );
        assert_eq!(parse_font_spec("Noto Sans"), ("Noto Sans".to_string(), 10));
        assert_eq!(format_font_spec("Be Vietnam Pro", 10), "Be Vietnam Pro 10");
        assert_eq!(parse_gvariant_bool("true"), Some(true));
        assert_eq!(parse_gvariant_bool("false"), Some(false));
        assert_eq!(parse_gvariant_i32("uint32 3700"), Some(3700));
        assert!(is_valid_hex_color("#2f7148"));
        assert!(!is_valid_hex_color("2f7148"));
        assert!(!is_valid_hex_color("#12345g"));
    }

    #[test]
    fn graphics_override_roundtrip_writes_and_clears_atomically() {
        let dir = tempdir().unwrap();
        let home = dir.path();
        write_graphics_override_in(home, GraphicsOverrideMode::SafeCairo).unwrap();
        let raw = fs::read_to_string(graphics_override_path_in(home)).unwrap();
        assert_eq!(
            parse_graphics_override_conf(&raw),
            GraphicsOverrideMode::SafeCairo
        );
        assert!(raw.contains("GDK_DISABLE=vulkan"));

        write_graphics_override_in(home, GraphicsOverrideMode::HardwareGl).unwrap();
        let raw2 = fs::read_to_string(graphics_override_path_in(home)).unwrap();
        assert_eq!(
            parse_graphics_override_conf(&raw2),
            GraphicsOverrideMode::HardwareGl
        );

        write_graphics_override_in(home, GraphicsOverrideMode::Auto).unwrap();
        assert!(!graphics_override_path_in(home).exists());
    }

    #[test]
    fn df_parser_filters_pseudo_fs_and_orders_root_first() {
        let sample = "\
Filesystem     1024-blocks      Used Available Capacity Mounted on
tmpfs              4000000      1000   3999000       1% /run
/dev/nvme0n1p3  1000000000 250000000 750000000      25% /home
/dev/nvme0n1p2   500000000 200000000 300000000      40% /
/dev/nvme0n1p1   524288000  10000000 514288000       2% /boot/efi
/dev/loop0          100000    100000         0     100% /snap/x
";
        let mounts = parse_df_posix_output(sample);
        assert_eq!(mounts.len(), 2);
        assert_eq!(mounts[0].mount_point, "/");
        assert_eq!(mounts[1].mount_point, "/home");
        assert!((mounts[0].used_ratio() - 0.40).abs() < 0.001);
    }

    #[test]
    fn directory_usage_scanner_sorts_desc_and_ignores_symlink_loops() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("big/sub")).unwrap();
        fs::create_dir_all(root.join("small")).unwrap();
        fs::write(root.join("big/sub/a.bin"), vec![1u8; 4096]).unwrap();
        fs::write(root.join("small/b.bin"), vec![2u8; 512]).unwrap();
        fs::write(root.join("loose.txt"), vec![3u8; 1024]).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root, root.join("big/loop-link")).unwrap();

        let scan = scan_directory_top_entries(root, 10);
        assert!(!scan.truncated);
        assert_eq!(scan.total_bytes, 4096 + 512 + 1024);
        assert_eq!(scan.entries.len(), 3);
        assert_eq!(scan.entries[0].name, "big");
        assert_eq!(scan.entries[0].bytes, 4096);
        assert_eq!(scan.entries[1].name, "loose.txt");
        assert_eq!(scan.entries[1].bytes, 1024);
        assert_eq!(scan.entries[2].name, "small");
        assert_eq!(scan.entries[2].bytes, 512);
    }

    #[test]
    fn thumbnails_cleaner_removes_files_without_touching_symlinks() {
        let dir = tempdir().unwrap();
        let home = dir.path();
        fs::create_dir_all(home.join(".cache/thumbnails/normal")).unwrap();
        fs::write(
            home.join(".cache/thumbnails/normal/pic.png"),
            vec![0u8; 2048],
        )
        .unwrap();
        let external = home.join("keep.txt");
        fs::write(&external, b"safe").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&external, home.join(".cache/thumbnails/normal/link.png"))
            .unwrap();

        let before = measure_reclaimable_space_in(home);
        assert_eq!(before.thumbnails_bytes, 2048);

        let freed = clean_thumbnails_cache_in(home);
        assert_eq!(freed, 2048);
        assert!(external.is_file());
    }

    #[test]
    fn wallpaper_discovery_skips_symlinks_and_rejects_fake_images() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let valid_jpg = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10];
        let valid_png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0];
        let valid_webp = *b"RIFF\x24\x00\x00\x00WEBPVP8 ";
        assert!(is_valid_image_magic(&valid_jpg));
        assert!(is_valid_image_magic(&valid_png));
        assert!(is_valid_image_magic(&valid_webp));
        assert!(!is_valid_image_magic(b"<html>404</html>"));
        assert!(!is_valid_image_magic(&[]));

        let real_sage = root.join("03-sage-mist-2k.jpg");
        let real_indigo = root.join("02-indigo-night-2k.jpg");
        let fake_html = root.join("broken-html.jpg");
        fs::write(&real_sage, valid_jpg).unwrap();
        fs::write(&real_indigo, valid_jpg).unwrap();
        fs::write(&fake_html, b"<html>not an image</html>").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&real_sage, root.join("default.png")).unwrap();
            std::os::unix::fs::symlink(&real_sage, root.join("sage-mist.jpg")).unwrap();
            std::os::unix::fs::symlink(&real_indigo, root.join("indigo-night.jpg")).unwrap();
        }

        let items = discover_wallpapers_in(root);
        let names: Vec<String> = items
            .iter()
            .filter_map(|w| {
                w.path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .map(String::from)
            })
            .collect();
        assert_eq!(names, vec!["03-sage-mist-2k.jpg", "02-indigo-night-2k.jpg"]);
        assert!(apply_wallpaper(DesktopKind::Xfce, &fake_html).is_err());

        let monitors = parse_xrandr_monitor_names(
            "Virtual-1 connected primary 1920x1080+0+0\nDP-1 disconnected\n",
        );
        assert_eq!(monitors, vec!["Virtual-1"]);
        let targets = collect_xfce_wallpaper_targets(
            "/backdrop/screen0/monitor0/workspace0/last-image\n",
            &monitors,
        );
        assert_eq!(
            targets,
            vec![
                "/backdrop/screen0/monitor0/workspace0",
                "/backdrop/screen0/monitorVirtual-1/workspace0",
            ]
        );
    }
}
