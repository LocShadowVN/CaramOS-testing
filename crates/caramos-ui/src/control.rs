use crate::{atomic_write_bytes, atomic_write_bytes_with_mode, CaramUiError};
use clap::Subcommand;
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DesktopEnv {
    Gnome,
    Xfce,
    Cinnamon,
    Headless,
}

pub(crate) fn detect_desktop_env() -> DesktopEnv {
    if let Ok(xdg) = env::var("XDG_CURRENT_DESKTOP") {
        let low = xdg.to_ascii_lowercase();
        if low.contains("gnome") {
            return DesktopEnv::Gnome;
        }
        if low.contains("xfce") {
            return DesktopEnv::Xfce;
        }
        if low.contains("cinnamon") {
            return DesktopEnv::Cinnamon;
        }
    }
    match fs::read_to_string("/etc/caramos-edition")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("desktop") => DesktopEnv::Gnome,
        Some("education") => DesktopEnv::Xfce,
        Some("server") => DesktopEnv::Headless,
        _ => DesktopEnv::Gnome,
    }
}

#[derive(Debug, Subcommand)]
pub enum ControlAction {
    /// Xuất trạng thái hiện tại dạng JSON gọn
    Status,
    /// Đổi chế độ Sáng / Tối đồng bộ GTK, GNOME/XFCE, WM, Portal, biểu tượng & hình nền mặc định
    ToggleDark,
    /// Đặt tường minh chế độ Sáng hoặc Tối (`dark` / `light` / `true` / `false`)
    SetDark { mode: String },
    /// Áp màu nhấn CaramOS (#RRGGBB) cho hệ thống & ứng dụng GTK3/GTK4
    SetAccent { hex: String },
    /// Đổi bố cục thanh tác vụ GNOME Dash-to-Panel: Giữa (Windows 11) ↔ Trái (Windows 10)
    TogglePanelLayout,
    /// Chuyển chế độ nguồn (performance | balanced | power-saver)
    SetPower { profile: String },
    /// Đặt mức âm lượng đầu ra (0..=100) qua PipeWire/wpctl
    SetVolume { percent: u8 },
    /// Bật/tắt tiếng đầu ra mặc định
    ToggleMute,
    /// Đặt độ sáng màn hình (5..=100) qua brightnessctl, sysfs và ddcutil
    SetBrightness { percent: u8 },
    /// Bật/tắt Ánh sáng đêm (GNOME/Cinnamon Color plugin + xrandr dự phòng)
    ToggleNightLight,
    /// Thực thi nhanh một hành động an toàn trong danh sách trắng
    Action { name: String },
}

pub(crate) fn user_home() -> PathBuf {
    env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

fn user_state_dir() -> PathBuf {
    env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| user_home().join(".local/state"))
}

pub(crate) const SYS_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

fn resolve_sys_bin(bin: &str) -> PathBuf {
    if bin.contains('/') {
        return PathBuf::from(bin);
    }
    for dir in [
        "/usr/local/sbin",
        "/usr/local/bin",
        "/usr/sbin",
        "/usr/bin",
        "/sbin",
        "/bin",
    ] {
        let candidate = Path::new(dir).join(bin);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(bin)
}

pub(crate) fn cmd_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(resolve_sys_bin(bin))
        .env("PATH", SYS_PATH)
        .args(args)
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

pub(crate) fn run_quiet(bin: &str, args: &[&str]) -> bool {
    Command::new(resolve_sys_bin(bin))
        .env("PATH", SYS_PATH)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn spawn_detached(bin: &str, args: &[&str]) {
    let _ = Command::new(resolve_sys_bin(bin))
        .env("PATH", SYS_PATH)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn is_valid_hex_color(hex: &str) -> bool {
    hex.len() == 7 && hex.starts_with('#') && hex.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
}

pub fn parse_wpctl_volume(output: &str) -> Option<(u8, bool)> {
    let raw = output.split_whitespace().nth(1)?;
    let val: f32 = raw.parse().ok()?;
    let pct = (val * 100.0).round().clamp(0.0, 100.0) as u8;
    let muted = output.contains("[MUTED]");
    Some((pct, muted))
}

pub fn parse_passwd_human_users(content: &str) -> Vec<(String, PathBuf)> {
    let mut users = Vec::new();
    for line in content.lines() {
        let parts: Vec<&str> = line.split(':').collect();
        let Some(&name) = parts.first() else {
            continue;
        };
        let Some(uid) = parts.get(2).and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let Some(&home) = parts.get(5) else {
            continue;
        };
        let shell = parts.get(6).copied().unwrap_or("");
        if (1000..65_534).contains(&uid)
            && name != "nobody"
            && !shell.ends_with("nologin")
            && !shell.ends_with("/false")
        {
            users.push((name.to_string(), PathBuf::from(home)));
        }
    }
    users
}

fn read_sysfs_percent(val_path: &Path, max_path: &Path) -> Option<u8> {
    let val: u64 = fs::read_to_string(val_path).ok()?.trim().parse().ok()?;
    let max: u64 = fs::read_to_string(max_path).ok()?.trim().parse().ok()?;
    if max == 0 {
        return None;
    }
    Some((val.saturating_mul(100) / max).min(100) as u8)
}

fn read_backlight_percent() -> u8 {
    let Ok(rd) = fs::read_dir("/sys/class/backlight") else {
        return 100;
    };
    for entry in rd.flatten() {
        let p = entry.path();
        if let Some(pct) = read_sysfs_percent(&p.join("brightness"), &p.join("max_brightness")) {
            return pct;
        }
    }
    100
}

fn read_battery_percent() -> Option<u8> {
    let rd = fs::read_dir("/sys/class/power_supply").ok()?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("BAT") {
            if let Ok(raw) = fs::read_to_string(entry.path().join("capacity")) {
                if let Ok(pct) = raw.trim().parse::<u8>() {
                    return Some(pct.min(100));
                }
            }
        }
    }
    None
}

fn is_dark_mode() -> bool {
    cmd_stdout(
        "gsettings",
        &["get", "org.gnome.desktop.interface", "color-scheme"],
    )
    .or_else(|| cmd_stdout("gsettings", &["get", "org.x.apps.portal", "color-scheme"]))
    .map(|s| s.contains("prefer-dark"))
    .unwrap_or(false)
}

fn is_night_light_enabled() -> bool {
    for schema in [
        "org.gnome.settings-daemon.plugins.color",
        "org.cinnamon.settings-daemon.plugins.color",
    ] {
        if let Some(val) = cmd_stdout("gsettings", &["get", schema, "night-light-enabled"]) {
            return val.trim() == "true";
        }
    }
    fs::read_to_string(user_home().join(".config/caramos/night-light"))
        .map(|s| s.trim() == "1")
        .unwrap_or(false)
}

fn read_power_profile() -> String {
    if let Some(p) = cmd_stdout("powerprofilesctl", &["get"]) {
        if matches!(p.as_str(), "performance" | "balanced" | "power-saver") {
            return p;
        }
    }
    "balanced".to_string()
}

fn print_control_status() {
    let home = user_home();
    let dark = is_dark_mode();
    let accent = fs::read_to_string(home.join(".config/caramos/accent.hex"))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| is_valid_hex_color(s))
        .unwrap_or_else(|| "#f59f22".to_string());
    let night_light = is_night_light_enabled();
    let power = read_power_profile();
    let (volume, muted) = cmd_stdout("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"])
        .and_then(|s| parse_wpctl_volume(&s))
        .unwrap_or((75, false));
    let brightness = read_backlight_percent();
    let battery_json = read_battery_percent()
        .map(|b| b.to_string())
        .unwrap_or_else(|| "null".to_string());

    println!(
        "{{\"dark\":{},\"accent\":\"{}\",\"night_light\":{},\"power\":\"{}\",\"volume\":{},\"muted\":{},\"brightness\":{},\"battery\":{}}}",
        dark, accent, night_light, power, volume, muted, brightness, battery_json
    );
}

pub(crate) fn gset(schema: &str, key: &str, val: &str) {
    let _ = run_quiet("gsettings", &["set", schema, key, val]);
}

pub(crate) fn xfconf_set(channel: &str, property: &str, val_type: &str, val: &str) {
    let _ = run_quiet(
        "xfconf-query",
        &[
            "-c", channel, "-p", property, "--create", "-t", val_type, "-s", val,
        ],
    );
}

fn pick_installed_dir(base: &str, names: &[&str], marker: &str) -> Option<String> {
    let root = Path::new(base);
    for &name in names {
        if root.join(name).join(marker).exists() {
            return Some(name.to_string());
        }
    }
    None
}

fn apply_wallpaper_pair(active_uri: &str, dark_uri: Option<&str>) {
    let de = detect_desktop_env();
    if de == DesktopEnv::Cinnamon {
        gset("org.cinnamon.desktop.background", "picture-uri", active_uri);
        gset("org.cinnamon.desktop.background", "picture-options", "zoom");
    }
    gset("org.gnome.desktop.background", "picture-uri", active_uri);
    gset(
        "org.gnome.desktop.background",
        "picture-uri-dark",
        dark_uri.unwrap_or(active_uri),
    );
    gset("org.gnome.desktop.background", "picture-options", "zoom");
    if de == DesktopEnv::Xfce {
        let local = active_uri.strip_prefix("file://").unwrap_or(active_uri);
        crate::system_guards::apply_xfce_wallpaper_all_monitors(Path::new(local));
    }
}

fn is_caramos_default_wallpaper(uri: &str) -> bool {
    let cleaned = uri.trim().trim_matches('\'');
    cleaned.is_empty()
        || cleaned.ends_with("/03-sage-mist-2k.jpg")
        || cleaned.ends_with("/02-indigo-night-2k.jpg")
        || cleaned.ends_with("/sage-mist.jpg")
        || cleaned.ends_with("/sage-mist.png")
        || cleaned.ends_with("/indigo-night.jpg")
        || cleaned.ends_with("/indigo-night.png")
        || cleaned.ends_with("/default.png")
}

fn parse_dark_mode_arg(raw: &str) -> Result<bool, CaramUiError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "dark" | "true" | "1" | "on" | "yes" => Ok(true),
        "light" | "false" | "0" | "off" | "no" => Ok(false),
        other => Err(CaramUiError::InvalidArgs(format!(
            "Chế độ giao diện không hợp lệ '{}'. Dùng 'dark' hoặc 'light'.",
            other
        ))),
    }
}

fn toggle_dark_mode() {
    set_dark_mode(!is_dark_mode());
}

fn set_dark_mode(next_dark: bool) {
    let de = detect_desktop_env();
    let light_wp = find_themed_wallpaper(false);
    let dark_wp = find_themed_wallpaper(true);
    let current_wp = cmd_stdout(
        "gsettings",
        &["get", "org.gnome.desktop.background", "picture-uri"],
    )
    .or_else(|| {
        cmd_stdout(
            "gsettings",
            &["get", "org.cinnamon.desktop.background", "picture-uri"],
        )
    })
    .unwrap_or_default()
    .trim_matches('\'')
    .to_string();
    let saved_wp_file = user_state_dir()
        .join("caramos-control-center")
        .join("wallpaper-before-dark");

    if next_dark {
        gset("org.gnome.desktop.interface", "color-scheme", "prefer-dark");
        gset("org.x.apps.portal", "color-scheme", "prefer-dark");
        let gtk = pick_installed_dir(
            "/usr/share/themes",
            &["Cinnamon-Delight-Dark", "Arc-Dark", "Adwaita-dark"],
            "gtk-3.0",
        )
        .unwrap_or_else(|| "Adwaita-dark".to_string());
        let icon = pick_installed_dir(
            "/usr/share/icons",
            &["Tela-circle-dark", "Tela-circle", "Papirus-Dark", "Papirus"],
            "index.theme",
        )
        .unwrap_or_else(|| "Papirus".to_string());

        match de {
            DesktopEnv::Gnome => {
                gset("org.gnome.desktop.interface", "icon-theme", &icon);
            }
            DesktopEnv::Xfce => {
                xfconf_set("xsettings", "/Net/ThemeName", "string", &gtk);
                xfconf_set("xsettings", "/Net/IconThemeName", "string", &icon);
                xfconf_set("xfwm4", "/general/theme", "string", &gtk);
                xfconf_set("xfce4-panel", "/panels/dark-mode", "bool", "true");
                gset("org.gnome.desktop.interface", "gtk-theme", &gtk);
                gset("org.gnome.desktop.interface", "icon-theme", &icon);
            }
            DesktopEnv::Cinnamon => {
                let shell = pick_installed_dir(
                    "/usr/share/themes",
                    &["Cinnamon-Delight-Dark", "Arc-Dark", "Cinnamon-Delight"],
                    "cinnamon",
                )
                .unwrap_or_else(|| "Cinnamon-Delight-Dark".to_string());
                gset("org.cinnamon.theme", "name", &shell);
                gset("org.cinnamon.desktop.interface", "gtk-theme", &gtk);
                gset("org.cinnamon.desktop.wm.preferences", "theme", &gtk);
                gset("org.cinnamon.desktop.interface", "icon-theme", &icon);
                gset("org.gnome.desktop.interface", "gtk-theme", &gtk);
                gset("org.gnome.desktop.interface", "icon-theme", &icon);
            }
            DesktopEnv::Headless => {}
        }

        if is_caramos_default_wallpaper(&current_wp) {
            if !current_wp.is_empty() {
                let _ = atomic_write_bytes(&saved_wp_file, current_wp.as_bytes());
            }
            if let Some(ref wp) = dark_wp {
                apply_wallpaper_pair(wp, Some(wp));
            }
        }
    } else {
        gset("org.gnome.desktop.interface", "color-scheme", "default");
        gset("org.x.apps.portal", "color-scheme", "default");
        let gtk = pick_installed_dir("/usr/share/themes", &["Cinnamon-Delight", "Arc"], "gtk-3.0")
            .unwrap_or_else(|| "Adwaita".to_string());
        let icon = pick_installed_dir(
            "/usr/share/icons",
            &["Tela-circle-light", "Tela-circle", "Papirus"],
            "index.theme",
        )
        .unwrap_or_else(|| "Papirus".to_string());

        match de {
            DesktopEnv::Gnome => {
                gset("org.gnome.desktop.interface", "icon-theme", &icon);
            }
            DesktopEnv::Xfce => {
                xfconf_set("xsettings", "/Net/ThemeName", "string", &gtk);
                xfconf_set("xsettings", "/Net/IconThemeName", "string", &icon);
                xfconf_set("xfwm4", "/general/theme", "string", &gtk);
                xfconf_set("xfce4-panel", "/panels/dark-mode", "bool", "false");
                gset("org.gnome.desktop.interface", "gtk-theme", &gtk);
                gset("org.gnome.desktop.interface", "icon-theme", &icon);
            }
            DesktopEnv::Cinnamon => {
                let shell = pick_installed_dir(
                    "/usr/share/themes",
                    &["Cinnamon-Delight", "Arc"],
                    "cinnamon",
                )
                .unwrap_or_else(|| "Cinnamon-Delight".to_string());
                gset("org.cinnamon.theme", "name", &shell);
                gset("org.cinnamon.desktop.interface", "gtk-theme", &gtk);
                gset("org.cinnamon.desktop.wm.preferences", "theme", &gtk);
                gset("org.cinnamon.desktop.interface", "icon-theme", &icon);
                gset("org.gnome.desktop.interface", "gtk-theme", &gtk);
                gset("org.gnome.desktop.interface", "icon-theme", &icon);
            }
            DesktopEnv::Headless => {}
        }

        if is_caramos_default_wallpaper(&current_wp) {
            let restored = fs::read_to_string(&saved_wp_file)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| s.starts_with("file://"));
            let _ = fs::remove_file(&saved_wp_file);
            if let Some(ref wp) = restored.or(light_wp) {
                apply_wallpaper_pair(wp, dark_wp.as_deref());
            }
        }
    }
}

pub(crate) fn find_themed_wallpaper(dark: bool) -> Option<String> {
    let dir = Path::new("/usr/share/backgrounds/caramos");
    let preferred: &[&str] = if dark {
        &[
            "02-indigo-night-2k.jpg",
            "indigo-night.jpg",
            "indigo-night.png",
            "indigo-night.webp",
        ]
    } else {
        &[
            "03-sage-mist-2k.jpg",
            "sage-mist.jpg",
            "sage-mist.png",
            "sage-mist.webp",
            "default.png",
        ]
    };
    for name in preferred {
        let p = dir.join(name);
        if p.is_file() {
            return Some(format!("file://{}", p.display()));
        }
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    entries.sort();
    let target = if dark {
        entries.iter().find(|p| {
            let s = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            s.contains("indigo") || s.contains("night") || s.contains("dark")
        })
    } else {
        entries.iter().find(|p| {
            let s = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            s == "default.png" || s.contains("sage") || s.contains("light")
        })
    };
    target.map(|p| format!("file://{}", p.display()))
}

pub(crate) fn nearest_gnome_accent_name(hex: &str) -> &'static str {
    let trimmed = hex.trim().trim_start_matches('#');
    let (Some(rs), Some(gs), Some(bs)) = (trimmed.get(0..2), trimmed.get(2..4), trimmed.get(4..6))
    else {
        return "orange";
    };
    let r = i32::from(u8::from_str_radix(rs, 16).unwrap_or(245));
    let g = i32::from(u8::from_str_radix(gs, 16).unwrap_or(159));
    let b = i32::from(u8::from_str_radix(bs, 16).unwrap_or(34));
    let palette: [(&str, i32, i32, i32); 8] = [
        ("blue", 53, 132, 228),
        ("teal", 33, 144, 164),
        ("green", 58, 148, 74),
        ("yellow", 200, 136, 0),
        ("orange", 237, 91, 0),
        ("red", 230, 45, 66),
        ("pink", 213, 97, 153),
        ("purple", 145, 65, 172),
    ];
    let mut best = "orange";
    let mut best_dist = i32::MAX;
    for (name, pr, pg, pb) in palette {
        let dist = (r - pr).pow(2) + (g - pg).pow(2) + (b - pb).pow(2);
        if dist < best_dist {
            best_dist = dist;
            best = name;
        }
    }
    best
}

fn set_accent_color(hex: &str) -> Result<(), CaramUiError> {
    if !is_valid_hex_color(hex) {
        return Err(CaramUiError::InvalidArgs(format!(
            "Mã màu phải đúng định dạng #RRGGBB, nhận được: '{}'",
            hex
        )));
    }
    let norm = hex.to_ascii_lowercase();
    let home = user_home();
    atomic_write_bytes(
        &home.join(".config/caramos/accent.hex"),
        format!("{}\n", norm).as_bytes(),
    )?;
    gset(
        "org.gnome.desktop.interface",
        "accent-color",
        nearest_gnome_accent_name(&norm),
    );
    gset(
        "net.vietnamlinuxfamily.caramos.control-center",
        "custom-accent",
        &norm,
    );
    gset(
        "net.vietnamlinuxfamily.caramos.control-center",
        "accent-color",
        "custom",
    );

    let gtk3_css = format!(
        "@define-color accent_bg_color {h};\n@define-color accent_color {h};\n@define-color accent_fg_color #ffffff;\n",
        h = norm
    );
    let gtk4_css = format!(
        "{base}\n:root {{\n  --accent-bg-color: {h};\n  --accent-color: {h};\n  --accent-fg-color: #ffffff;\n}}\n",
        base = gtk3_css,
        h = norm
    );
    atomic_write_bytes(&home.join(".config/gtk-4.0/gtk.css"), gtk4_css.as_bytes())?;
    atomic_write_bytes(&home.join(".config/gtk-3.0/gtk.css"), gtk3_css.as_bytes())?;
    Ok(())
}

fn toggle_panel_layout() -> Result<(), CaramUiError> {
    let state_file = user_home().join(".config/caramos/panel-align");
    let current = fs::read_to_string(&state_file)
        .unwrap_or_else(|_| "center".to_string())
        .trim()
        .to_ascii_lowercase();
    let next = if current == "left" { "center" } else { "left" };
    let dtp_positions = if next == "left" {
        r##"'{"0":[{"element":"showAppsButton","visible":false,"position":"stackedTL"},{"element":"activitiesButton","visible":false,"position":"stackedTL"},{"element":"leftBox","visible":true,"position":"stackedTL"},{"element":"taskbar","visible":true,"position":"stackedTL"},{"element":"rightBox","visible":true,"position":"stackedBR"},{"element":"dateMenu","visible":true,"position":"stackedBR"},{"element":"systemMenu","visible":true,"position":"stackedBR"},{"element":"centerBox","visible":true,"position":"stackedBR"},{"element":"desktopButton","visible":false,"position":"stackedBR"}]}'"##
    } else {
        r##"'{"0":[{"element":"showAppsButton","visible":false,"position":"stackedTL"},{"element":"activitiesButton","visible":false,"position":"stackedTL"},{"element":"leftBox","visible":true,"position":"stackedTL"},{"element":"taskbar","visible":true,"position":"centerMonitor"},{"element":"rightBox","visible":true,"position":"stackedBR"},{"element":"dateMenu","visible":true,"position":"stackedBR"},{"element":"systemMenu","visible":true,"position":"stackedBR"},{"element":"centerBox","visible":true,"position":"stackedBR"},{"element":"desktopButton","visible":false,"position":"stackedBR"}]}'"##
    };
    let _ = run_quiet(
        "dconf",
        &[
            "write",
            "/org/gnome/shell/extensions/dash-to-panel/panel-element-positions",
            dtp_positions,
        ],
    );
    atomic_write_bytes(&state_file, format!("{}\n", next).as_bytes())
}

fn set_power_profile(profile: &str) -> Result<(), CaramUiError> {
    if !matches!(profile, "performance" | "balanced" | "power-saver") {
        return Err(CaramUiError::InvalidArgs(format!(
            "Chế độ nguồn không hợp lệ: '{}'",
            profile
        )));
    }
    if !run_quiet("powerprofilesctl", &["set", profile]) {
        return Err(CaramUiError::SystemCommand(format!(
            "Thiết bị không hỗ trợ hoặc không áp được chế độ nguồn '{}'",
            profile
        )));
    }
    Ok(())
}

fn set_volume(percent: u8) {
    let clamped = percent.min(100);
    let frac = format!("{:.2}", f32::from(clamped) / 100.0);
    if !run_quiet("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &frac]) {
        let pct_s = format!("{}%", clamped);
        let _ = run_quiet("pactl", &["set-sink-volume", "@DEFAULT_SINK@", &pct_s]);
    }
}

fn toggle_mute() {
    if !run_quiet("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]) {
        let _ = run_quiet("pactl", &["set-sink-mute", "@DEFAULT_SINK@", "toggle"]);
    }
}

fn set_brightness(percent: u8) {
    let clamped = percent.clamp(5, 100);
    let pct_arg = format!("{}%", clamped);
    if run_quiet("brightnessctl", &["-q", "set", &pct_arg]) {
        return;
    }
    let mut wrote_backlight = false;
    if let Ok(rd) = fs::read_dir("/sys/class/backlight") {
        for entry in rd.flatten() {
            let p = entry.path();
            if let Ok(max_s) = fs::read_to_string(p.join("max_brightness")) {
                if let Ok(max_v) = max_s.trim().parse::<u64>() {
                    let target = max_v.saturating_mul(u64::from(clamped)) / 100;
                    if fs::write(p.join("brightness"), target.to_string()).is_ok() {
                        wrote_backlight = true;
                    }
                }
            }
        }
    }
    if !wrote_backlight {
        spawn_detached("ddcutil", &["setvcp", "10", &clamped.to_string()]);
    }
}

fn toggle_night_light() -> Result<(), CaramUiError> {
    let next_on = !is_night_light_enabled();
    let marker = user_home().join(".config/caramos/night-light");
    let flag = if next_on { "true" } else { "false" };
    let gnome_ok = run_quiet(
        "gsettings",
        &[
            "set",
            "org.gnome.settings-daemon.plugins.color",
            "night-light-enabled",
            flag,
        ],
    );
    let cinnamon_ok = run_quiet(
        "gsettings",
        &[
            "set",
            "org.cinnamon.settings-daemon.plugins.color",
            "night-light-enabled",
            flag,
        ],
    );
    if !gnome_ok && !cinnamon_ok {
        let gamma = if next_on {
            "1.0:0.86:0.70"
        } else {
            "1.0:1.0:1.0"
        };
        if let Some(xr) = cmd_stdout("xrandr", &["--query"]) {
            for line in xr.lines() {
                if line.contains(" connected") {
                    if let Some(output_name) = line.split_whitespace().next() {
                        let _ = run_quiet("xrandr", &["--output", output_name, "--gamma", gamma]);
                    }
                }
            }
        }
    }
    atomic_write_bytes(&marker, if next_on { b"1\n" } else { b"0\n" })
}

fn run_whitelisted_action(name: &str) -> Result<(), CaramUiError> {
    let de = detect_desktop_env();
    match name {
        "screenshot" => match de {
            DesktopEnv::Gnome => spawn_detached(
                "gdbus",
                &[
                    "call",
                    "--session",
                    "--dest",
                    "org.gnome.Shell.Screenshot",
                    "--object-path",
                    "/org/gnome/Shell/Screenshot",
                    "--method",
                    "org.gnome.Shell.Screenshot.InteractiveScreenshot",
                ],
            ),
            DesktopEnv::Xfce => spawn_detached("xfce4-screenshooter", &["-r"]),
            _ => spawn_detached("xfce4-screenshooter", &["-r"]),
        },
        "apps" => spawn_detached("/usr/local/bin/caramos-app-center", &[]),
        "drivers" => spawn_detached("/usr/local/bin/caramos-driver-check", &[]),
        "updates" => spawn_detached("/usr/local/bin/caramos-update-center", &[]),
        "help" => spawn_detached("/usr/local/bin/caramos-help", &[]),
        "guide" => spawn_detached("/usr/local/bin/caramos-help", &["--guide"]),
        "accent" => spawn_detached("/usr/local/bin/caramos-help", &["--accent-picker"]),
        "tweaks" => spawn_detached("/usr/local/bin/caramos-settings", &[]),
        "storage" => spawn_detached("/usr/local/bin/caramos-settings", &["--page", "storage"]),
        "restore-look" => spawn_detached("/usr/local/bin/caramos-ui", &["restore-look"]),
        "settings" => match de {
            DesktopEnv::Gnome => spawn_detached("gnome-control-center", &[]),
            DesktopEnv::Xfce => spawn_detached("xfce4-settings-manager", &[]),
            _ => spawn_detached("cinnamon-settings", &[]),
        },
        "network" => match de {
            DesktopEnv::Gnome => spawn_detached("gnome-control-center", &["wifi"]),
            DesktopEnv::Xfce => spawn_detached("nm-connection-editor", &[]),
            _ => spawn_detached("cinnamon-settings", &["network"]),
        },
        "bluetooth" => match de {
            DesktopEnv::Gnome => spawn_detached("gnome-control-center", &["bluetooth"]),
            _ => spawn_detached("/usr/local/bin/caramos-settings", &["--page", "bluetooth"]),
        },
        "printers" => spawn_detached("/usr/local/bin/caramos-settings", &["--page", "printers"]),
        "lock" => match de {
            DesktopEnv::Gnome => spawn_detached("loginctl", &["lock-session"]),
            DesktopEnv::Xfce => spawn_detached("xflock4", &[]),
            _ => spawn_detached("cinnamon-screensaver-command", &["-l"]),
        },
        "reboot" => match de {
            DesktopEnv::Gnome => spawn_detached("gnome-session-quit", &["--reboot"]),
            DesktopEnv::Xfce => spawn_detached("xfce4-session-logout", &["--reboot"]),
            _ => spawn_detached("cinnamon-session-quit", &["--reboot"]),
        },
        "poweroff" => match de {
            DesktopEnv::Gnome => spawn_detached("gnome-session-quit", &["--power-off"]),
            DesktopEnv::Xfce => spawn_detached("xfce4-session-logout", &["--halt"]),
            _ => spawn_detached("cinnamon-session-quit", &["--power-off"]),
        },
        "logout" => match de {
            DesktopEnv::Gnome => spawn_detached("gnome-session-quit", &["--logout"]),
            DesktopEnv::Xfce => spawn_detached("xfce4-session-logout", &["--logout"]),
            _ => spawn_detached("cinnamon-session-quit", &["--logout"]),
        },
        _ => {
            return Err(CaramUiError::InvalidArgs(format!(
                "Hành động Control Center không được phép: '{}'",
                name
            )));
        }
    }
    Ok(())
}

pub fn run_control_command(action: ControlAction) -> Result<(), CaramUiError> {
    match action {
        ControlAction::Status => {
            print_control_status();
            Ok(())
        }
        ControlAction::ToggleDark => {
            toggle_dark_mode();
            Ok(())
        }
        ControlAction::SetDark { mode } => {
            let dark = parse_dark_mode_arg(&mode)?;
            set_dark_mode(dark);
            Ok(())
        }
        ControlAction::SetAccent { hex } => set_accent_color(&hex),
        ControlAction::TogglePanelLayout => toggle_panel_layout(),
        ControlAction::SetPower { profile } => set_power_profile(&profile),
        ControlAction::SetVolume { percent } => {
            set_volume(percent);
            Ok(())
        }
        ControlAction::ToggleMute => {
            toggle_mute();
            Ok(())
        }
        ControlAction::SetBrightness { percent } => {
            set_brightness(percent);
            Ok(())
        }
        ControlAction::ToggleNightLight => toggle_night_light(),
        ControlAction::Action { name } => run_whitelisted_action(&name),
    }
}

fn passwd_has_user(passwd_content: &str, username: &str) -> bool {
    passwd_content
        .lines()
        .any(|line| line.split(':').next() == Some(username))
}

fn user_exists(username: &str) -> bool {
    if let Ok(raw) = fs::read_to_string("/etc/passwd") {
        if passwd_has_user(&raw, username) {
            return true;
        }
    }
    run_quiet("id", &["-u", username])
}

fn group_exists(group: &str) -> bool {
    if let Ok(raw) = fs::read_to_string("/etc/group") {
        if raw
            .lines()
            .any(|line| line.split(':').next() == Some(group))
        {
            return true;
        }
    }
    run_quiet("getent", &["group", group])
}

fn copy_skel_missing(src: &Path, dst: &Path) {
    let Ok(rd) = fs::read_dir(src) else {
        return;
    };
    let _ = fs::create_dir_all(dst);
    for entry in rd.flatten() {
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            copy_skel_missing(&src_path, &dst_path);
        } else if ft.is_file() && !dst_path.exists() {
            if let Ok(meta) = fs::metadata(&src_path) {
                if fs::copy(&src_path, &dst_path).is_ok() {
                    let _ = fs::set_permissions(&dst_path, meta.permissions());
                }
            }
        }
    }
}

pub(crate) fn patch_lightdm_conf_for_live(raw: &str, session: &str) -> String {
    let mut out = Vec::new();
    let mut in_seat = false;
    let mut injected = false;
    let autologin_sess = format!("autologin-session={}", session);
    let user_sess = format!("user-session={}", session);
    let live_block: [&str; 6] = [
        "autologin-user=user",
        "autologin-user-timeout=0",
        &autologin_sess,
        &user_sess,
        "greeter-session=slick-greeter",
        "greeter-hide-users=false",
    ];

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_seat && !injected {
                for item in live_block {
                    out.push(item.to_string());
                }
                injected = true;
            }
            in_seat = trimmed == "[Seat:*]" || trimmed == "[SeatDefaults]";
            out.push(line.to_string());
            continue;
        }
        if in_seat {
            let active_override = [
                "autologin-user=",
                "autologin-user-timeout=",
                "autologin-session=",
                "user-session=",
                "greeter-session=",
                "greeter-hide-users=",
            ]
            .iter()
            .any(|prefix| trimmed.starts_with(prefix));
            if active_override {
                continue;
            }
        }
        out.push(line.to_string());
    }

    if in_seat && !injected {
        for item in live_block {
            out.push(item.to_string());
        }
    } else if !injected {
        out.push(String::new());
        out.push("[Seat:*]".to_string());
        for item in live_block {
            out.push(item.to_string());
        }
    }
    format!("{}\n", out.join("\n"))
}

pub(crate) fn patch_gdm3_conf_for_live(raw: &str) -> String {
    let mut out = Vec::new();
    let mut in_daemon = false;
    let mut injected = false;
    let live_block = [
        "WaylandEnable=true",
        "AutomaticLoginEnable=True",
        "AutomaticLogin=user",
    ];

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_daemon && !injected {
                for item in live_block {
                    out.push(item.to_string());
                }
                injected = true;
            }
            in_daemon = trimmed == "[daemon]";
            out.push(line.to_string());
            continue;
        }
        if in_daemon
            && (trimmed.starts_with("AutomaticLoginEnable=")
                || trimmed.starts_with("AutomaticLogin=")
                || trimmed.starts_with("WaylandEnable="))
        {
            continue;
        }
        out.push(line.to_string());
    }

    if in_daemon && !injected {
        for item in live_block {
            out.push(item.to_string());
        }
    } else if !injected {
        out.push("[daemon]".to_string());
        for item in live_block {
            out.push(item.to_string());
        }
    }
    format!("{}\n", out.join("\n"))
}

pub(crate) fn clean_gdm3_conf_post_install(raw: &str) -> String {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.eq_ignore_ascii_case("AutomaticLoginEnable=True")
            || trimmed == "AutomaticLogin=user"
        {
            continue;
        }
        out.push(line);
    }
    format!("{}\n", out.join("\n"))
}

pub(crate) fn clean_lightdm_conf_post_install(raw: &str) -> String {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed == "autologin-user=user" || trimmed == "autologin-user-timeout=0" {
            continue;
        }
        out.push(line);
    }
    format!("{}\n", out.join("\n"))
}

/// Thiết lập người dùng `user` (mật khẩu `live`), nhóm thiết bị, Polkit Live và tự đăng nhập Cinnamon trên Live USB.
/// Hành động chuột phải thuần Rust cho Nemo trên CaramOS Education
/// (thay thế hoàn toàn 2 Spice `.py`/`.sh` tải từ GitHub: `copy-path` & `create-shortcut`).
pub fn run_nemo_action(kind: &str, paths: &[PathBuf]) -> Result<(), CaramUiError> {
    if paths.is_empty() {
        return Ok(());
    }
    match kind {
        "copy-path" => {
            let joined = paths
                .iter()
                .map(|p| p.to_string_lossy().to_string())
                .collect::<Vec<_>>()
                .join("\n");
            let write_clip = |bin: &str, args: &[&str]| -> bool {
                let Ok(mut child) = Command::new(bin)
                    .args(args)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                else {
                    return false;
                };
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(joined.as_bytes());
                }
                child.wait().map(|s| s.success()).unwrap_or(false)
            };
            let copied = write_clip("wl-copy", &[])
                || write_clip("xclip", &["-selection", "clipboard"])
                || write_clip("xsel", &["--clipboard", "--input"]);
            if !copied {
                return Err(CaramUiError::SystemCommand(
                    "Không tìm thấy công cụ sao chép clipboard (wl-copy/xclip/xsel)".to_string(),
                ));
            }
            Ok(())
        }
        "create-shortcut" => {
            let desktop = cmd_stdout("xdg-user-dir", &["DESKTOP"])
                .map(PathBuf::from)
                .filter(|p| p.is_dir())
                .unwrap_or_else(|| {
                    env::var_os("HOME")
                        .map(|h| PathBuf::from(h).join("Desktop"))
                        .unwrap_or_else(|| PathBuf::from("/tmp"))
                });
            let _ = fs::create_dir_all(&desktop);
            for src in paths {
                let Some(fname) = src.file_name() else {
                    continue;
                };
                let mut dst = desktop.join(fname);
                let mut idx = 1usize;
                while dst.exists() || dst.symlink_metadata().is_ok() {
                    dst = desktop.join(format!("{} ({})", fname.to_string_lossy(), idx));
                    idx = idx.saturating_add(1);
                }
                #[cfg(unix)]
                {
                    let _ = std::os::unix::fs::symlink(src, &dst);
                }
            }
            Ok(())
        }
        other => Err(CaramUiError::InvalidArgs(format!(
            "Hành động Nemo không hợp lệ: '{}' (chỉ hỗ trợ copy-path | create-shortcut)",
            other
        ))),
    }
}

pub fn run_live_setup() -> Result<(), CaramUiError> {
    let _ = fs::remove_file("/etc/nologin");
    let _ = run_quiet("modprobe", &["uinput"]);
    let _ = run_quiet("modprobe", &["i2c-dev"]);
    for grp in ["lotus", "i2c", "autologin", "nopasswdlogin"] {
        let _ = run_quiet("groupadd", &["-r", "-f", grp]);
    }

    if !user_exists("user") {
        let created = run_quiet(
            "useradd",
            &[
                "-m",
                "-u",
                "1000",
                "-s",
                "/bin/bash",
                "-c",
                "CaramOS Live",
                "user",
            ],
        ) || run_quiet(
            "useradd",
            &["-m", "-s", "/bin/bash", "-c", "CaramOS Live", "user"],
        );
        if !created && !user_exists("user") {
            let _ = fs::remove_file("/etc/lightdm/lightdm.conf.d/60-caramos-live-autologin.conf");
            return Err(CaramUiError::SystemCommand(
                "Không thể tạo tài khoản Live 'user'".to_string(),
            ));
        }
    }

    // Đóng rõ ràng đầu ghi `stdin` (`take()` + `drop()`) để `chpasswd` nhận EOF ngay và mở khóa shadow
    if let Ok(mut child) = Command::new(resolve_sys_bin("chpasswd"))
        .env("PATH", SYS_PATH)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(b"user:live\n");
            drop(stdin);
        }
        let _ = child.wait();
    }
    let _ = run_quiet("passwd", &["-u", "user"]);

    let live_home = Path::new("/home/user");
    copy_skel_missing(Path::new("/etc/skel"), live_home);

    let edition = fs::read_to_string("/etc/caramos-edition")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "desktop".to_string());
    let session_name = match edition.as_str() {
        "education" => "xfce",
        "server" => "none",
        _ => "gnome",
    };

    if session_name != "none" {
        let dmrc = format!("[Desktop]\nSession={}\n", session_name);
        let _ = atomic_write_bytes(&live_home.join(".dmrc"), dmrc.as_bytes());
        let avatar_src = Path::new("/usr/share/pixmaps/caramos-logo.png");
        let face_dst = live_home.join(".face");
        if avatar_src.is_file() && !face_dst.exists() {
            let _ = fs::copy(avatar_src, &face_dst);
        }
        let icon_line = if avatar_src.is_file() {
            "Icon=/usr/share/pixmaps/caramos-logo.png\n"
        } else {
            ""
        };
        let accounts_user = format!(
            "[User]\nSession={s}\nXSession={s}\n{icon}SystemAccount=false\n",
            s = session_name,
            icon = icon_line,
        );
        let _ = atomic_write_bytes(
            Path::new("/var/lib/AccountsService/users/user"),
            accounts_user.as_bytes(),
        );
    }
    let _ = run_quiet("chown", &["-R", "user:user", "/home/user"]);

    for grp in [
        "sudo",
        "audio",
        "cdrom",
        "dip",
        "video",
        "plugdev",
        "netdev",
        "bluetooth",
        "input",
        "lotus",
        "i2c",
        "lp",
        "lpadmin",
        "autologin",
        "nopasswdlogin",
    ] {
        if group_exists(grp) {
            let _ = run_quiet("usermod", &["-aG", grp, "user"]);
        }
    }

    atomic_write_bytes_with_mode(
        Path::new("/etc/sudoers.d/caramos-live"),
        b"user ALL=(ALL) NOPASSWD: ALL\n",
        0o440,
    )?;

    let live_polkit = r##"// CaramOS Live USB: mở trình cài đặt Calamares & công cụ phần cứng không hỏi mật khẩu
polkit.addRule(function(action, subject) {
    if (subject.user == "user" || subject.isInGroup("sudo")) {
        return polkit.Result.YES;
    }
});
"##;
    let _ = atomic_write_bytes_with_mode(
        Path::new("/etc/polkit-1/rules.d/49-caramos-live.rules"),
        live_polkit.as_bytes(),
        0o644,
    );

    if !user_exists("user") {
        let _ = fs::remove_file("/etc/lightdm/lightdm.conf.d/60-caramos-live-autologin.conf");
        return Err(CaramUiError::SystemCommand(
            "Không tìm thấy tài khoản Live 'user' trong /etc/passwd".to_string(),
        ));
    }

    match edition.as_str() {
        "desktop" => {
            let gdm_conf = Path::new("/etc/gdm3/daemon.conf");
            let existing = fs::read_to_string(gdm_conf).unwrap_or_default();
            let patched = patch_gdm3_conf_for_live(&existing);
            atomic_write_bytes(gdm_conf, patched.as_bytes())?;
        }
        "server" => {
            let getty_dropin = "[Service]\nExecStart=\nExecStart=-/sbin/agetty --autologin user --noclear %I $TERM\n";
            atomic_write_bytes(
                Path::new("/etc/systemd/system/getty@tty1.service.d/caramos-live-autologin.conf"),
                getty_dropin.as_bytes(),
            )?;
        }
        _ => {
            let pam_autologin = Path::new("/etc/pam.d/lightdm-autologin");
            if !pam_autologin.is_file() {
                let pam_content = r##"#%PAM-1.0
auth      requisite pam_nologin.so
auth      required  pam_succeed_if.so user != root quiet_success
auth      required  pam_permit.so
@include common-account
session   optional  pam_keyinit.so force revoke
session   required  pam_limits.so
session   required  pam_env.so readenv=1
session   required  pam_env.so readenv=1 envfile=/etc/default/locale
@include common-session
session   optional  pam_gnome_keyring.so auto_start
@include common-password
"##;
                let _ = atomic_write_bytes(pam_autologin, pam_content.as_bytes());
            }

            let autologin = format!(
                "[Seat:*]\n\
                 pam-service=lightdm\n\
                 pam-autologin-service=lightdm-autologin\n\
                 pam-greeter-service=lightdm-greeter\n\
                 autologin-user=user\n\
                 autologin-user-timeout=0\n\
                 autologin-session={s}\n\
                 user-session={s}\n\
                 greeter-session=slick-greeter\n\
                 greeter-hide-users=false\n",
                s = session_name
            );
            atomic_write_bytes(
                Path::new("/etc/lightdm/lightdm.conf.d/60-caramos-live-autologin.conf"),
                autologin.as_bytes(),
            )?;

            let main_lightdm = Path::new("/etc/lightdm/lightdm.conf");
            if let Ok(raw_ldm) = fs::read_to_string(main_lightdm) {
                let patched_ldm = patch_lightdm_conf_for_live(&raw_ldm, session_name);
                let _ = atomic_write_bytes(main_lightdm, patched_ldm.as_bytes());
            }

            // Trên Live USB (autologin) tắt tiến trình nền xfce4-screensaver để tiết kiệm 25-45 MiB RAM
            let live_ss = "[Desktop Entry]\nType=Application\nName=XFCE Screensaver (Live Disabled)\nExec=/bin/true\nHidden=true\n";
            let _ = atomic_write_bytes(
                Path::new("/etc/xdg/caramos-xfce/autostart/xfce4-screensaver.desktop"),
                live_ss.as_bytes(),
            );
        }
    }
    Ok(())
}

/// Đảm bảo mọi tài khoản người dùng thật (kể cả tài khoản tạo thêm sau khi cài đặt) đều có quyền `input,lotus`
/// và bật sẵn `fcitx5-lotus-server@<user>.service` mà không chặn luồng khởi động hoặc hỏi Polkit 2 lần (#64, #65).
pub fn run_ensure_lotus_users() -> Result<(), CaramUiError> {
    // Đồng bộ trước cấu hình OTA đã giải nén vào /usr/share/caramos/ota-sys trước khi mở phiên đồ họa
    crate::system_guards::sync_ota_sys_best_effort();
    let _ = run_quiet("groupadd", &["-f", "lotus"]);
    let passwd = fs::read_to_string("/etc/passwd").map_err(|e| CaramUiError::Io {
        context: "Đọc /etc/passwd".to_string(),
        source: e,
    })?;
    let lotus_service_exists = Path::new("/usr/lib/systemd/system/fcitx5-lotus-server@.service")
        .exists()
        || Path::new("/lib/systemd/system/fcitx5-lotus-server@.service").exists();

    for (username, _) in parse_passwd_human_users(&passwd) {
        let _ = run_quiet("usermod", &["-aG", "input,lotus,video", &username]);
        for extra_grp in ["lp", "lpadmin", "i2c"] {
            if group_exists(extra_grp) {
                let _ = run_quiet("usermod", &["-aG", extra_grp, &username]);
            }
        }
        if lotus_service_exists {
            let unit = format!("fcitx5-lotus-server@{}.service", username);
            let already_enabled = cmd_stdout("systemctl", &["is-enabled", &unit])
                .map(|s| s == "enabled")
                .unwrap_or(false);
            if !already_enabled {
                let _ = run_quiet("systemctl", &["enable", &unit]);
            }
            if Path::new("/run/systemd/system").is_dir() {
                let _ = run_quiet("systemctl", &["--no-block", "start", &unit]);
            }
        }
    }
    Ok(())
}

/// Suy ra thiết bị đĩa cha từ phân vùng gốc (hỗ trợ cả hậu tố Btrfs subvolume `[/@]`,
/// ví dụ `/dev/nvme0n1p2[/@]` -> `/dev/nvme0n1`, `/dev/vda2` -> `/dev/vda`).
pub(crate) fn derive_parent_disk(partition: &str) -> Option<String> {
    let trimmed = partition
        .trim()
        .split_once('[')
        .map(|(head, _)| head)
        .unwrap_or_else(|| partition.trim())
        .trim();
    if !trimmed.starts_with("/dev/") {
        return None;
    }
    let dev = trimmed.strip_prefix("/dev/")?;
    if dev.starts_with("nvme") || dev.starts_with("mmcblk") || dev.starts_with("loop") {
        if let Some((base, part)) = dev.rsplit_once('p') {
            if !base.is_empty() && !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()) {
                return Some(format!("/dev/{}", base));
            }
        }
        return Some(trimmed.to_string());
    }
    let base = dev.trim_end_matches(|c: char| c.is_ascii_digit());
    if base.is_empty() {
        None
    } else {
        Some(format!("/dev/{}", base))
    }
}

fn detect_root_parent_disk() -> Option<String> {
    if let Some(src) = cmd_stdout("findmnt", &["-no", "SOURCE", "/"]) {
        if let Some(disk) = derive_parent_disk(&src) {
            return Some(disk);
        }
    }
    if let Some(pk) = cmd_stdout("lsblk", &["-no", "PKNAME", "/"]) {
        let first = pk.lines().next().map(str::trim).unwrap_or("");
        if !first.is_empty() {
            return Some(format!("/dev/{}", first));
        }
    }
    None
}

/// Cài đặt Bootloader hoàn toàn ngoại tuyến trong Calamares/Server Installer cho cả
/// UEFI Secure Boot (`\EFI\debian` + `--removable`), Legacy BIOS (`i386-pc`) và Limine (`--bootloader limine`).
pub fn run_install_bootloader() -> Result<(), CaramUiError> {
    let target_disk = detect_root_parent_disk();
    let bootloader = fs::read_to_string("/etc/caramos-bootloader")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_else(|| "grub".to_string());

    if bootloader == "limine" {
        return crate::system_guards::install_limine_bootloader(target_disk.as_deref());
    }

    if Path::new("/sys/firmware/efi").is_dir() && Path::new("/boot/efi").is_dir() {
        let primary_ok = run_quiet(
            "grub-install",
            &[
                "--target=x86_64-efi",
                "--efi-directory=/boot/efi",
                "--bootloader-id=debian",
                "--recheck",
            ],
        );
        let removable_ok = run_quiet(
            "grub-install",
            &[
                "--target=x86_64-efi",
                "--efi-directory=/boot/efi",
                "--bootloader-id=caramos",
                "--removable",
            ],
        );
        if !primary_ok && !removable_ok {
            return Err(CaramUiError::SystemCommand(
                "grub-install UEFI thất bại cho cả bootloader-id=debian và --removable".to_string(),
            ));
        }
    } else if let Some(ref disk) = target_disk {
        if !run_quiet(
            "grub-install",
            &["--target=i386-pc", "--recheck", disk.as_str()],
        ) {
            return Err(CaramUiError::SystemCommand(format!(
                "grub-install BIOS thất bại trên thiết bị '{}'",
                disk
            )));
        }
    } else {
        return Err(CaramUiError::SystemCommand(
            "Không xác định được phân vùng EFI hoặc đĩa đích để cài đặt GRUB".to_string(),
        ));
    }
    let cfg_ok = if Path::new("/usr/sbin/update-grub").is_file() {
        run_quiet("/usr/sbin/update-grub", &[])
    } else {
        run_quiet("grub-mkconfig", &["-o", "/boot/grub/grub.cfg"])
    };
    if !cfg_ok {
        return Err(CaramUiError::SystemCommand(
            "Không thể tạo tệp cấu hình /boot/grub/grub.cfg".to_string(),
        ));
    }
    Ok(())
}

/// Đồng bộ `/etc/default/locale`: nếu người dùng chọn ngôn ngữ khác tiếng Việt trong Calamares (ví dụ `en_US.UTF-8`),
/// xóa dòng `LANGUAGE=vi_VN:vi` để ứng dụng không bị kẹt giao diện tiếng Việt (#65).
pub fn normalize_locale_file_content(raw: &str) -> String {
    let is_non_vi_lang = raw.lines().any(|l| {
        let trimmed = l.trim();
        if let Some(val) = trimmed.strip_prefix("LANG=") {
            let clean = val.trim_matches(['"', '\'']);
            !clean.is_empty() && !clean.starts_with("vi")
        } else {
            false
        }
    });
    if !is_non_vi_lang {
        return raw.to_string();
    }
    let mut out = String::new();
    for line in raw.lines() {
        if line.trim().starts_with("LANGUAGE=vi") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Trích xuất mọi giá trị locale (`LANG=`, `LC_*=`) từ `/etc/default/locale` hoặc `/etc/locale.conf`.
pub(crate) fn extract_locale_tokens(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, val)) = trimmed.split_once('=') {
            let k = key.trim();
            if k == "LANG" || (k.starts_with("LC_") && k != "LC_ALL") {
                let clean = val.trim().trim_matches(['"', '\'']).trim();
                if !clean.is_empty()
                    && clean != "C"
                    && clean != "POSIX"
                    && is_valid_locale_token(clean)
                    && !out.iter().any(|existing| existing == clean)
                {
                    out.push(clean.to_string());
                }
            }
        }
    }
    out
}

/// Giữ nguyên toàn bộ danh sách locale được chú thích trong `/etc/locale.gen` của Debian
/// đồng thời mở chú thích (hoặc bổ sung) mọi locale UTF-8 cần thiết để `gnome-terminal-server` không thoát mã 8/9.
pub(crate) fn ensure_locale_gen_for_tokens(existing: &str, extra_tokens: &[String]) -> String {
    let mut required: Vec<(String, String)> = vec![
        ("vi_VN".to_string(), "UTF-8".to_string()),
        ("vi_VN.UTF-8".to_string(), "UTF-8".to_string()),
        ("en_US.UTF-8".to_string(), "UTF-8".to_string()),
        ("C.UTF-8".to_string(), "UTF-8".to_string()),
    ];
    for tok in extra_tokens {
        let trimmed = tok.trim();
        if trimmed.is_empty() || trimmed == "C" || trimmed == "POSIX" {
            continue;
        }
        if !required.iter().any(|(l, _)| l == trimmed) {
            required.push((trimmed.to_string(), "UTF-8".to_string()));
        }
    }

    let mut satisfied: Vec<bool> = vec![false; required.len()];
    let mut out = String::with_capacity(existing.len().saturating_add(128));
    for line in existing.lines() {
        let trimmed = line.trim();
        let (is_commented, body) = if let Some(rest) = trimmed.strip_prefix('#') {
            (true, rest.trim())
        } else {
            (false, trimmed)
        };
        let mut parts = body.split_whitespace();
        let matched_idx = match (parts.next(), parts.next()) {
            (Some(loc), Some(charset)) if parts.next().is_none() => required
                .iter()
                .position(|(rl, rc)| rl == loc && rc.eq_ignore_ascii_case(charset)),
            _ => None,
        };
        if let Some(idx) = matched_idx {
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

    for (idx, (loc, charset)) in required.iter().enumerate() {
        if !satisfied.get(idx).copied().unwrap_or(false) {
            out.push_str(loc);
            out.push(' ');
            out.push_str(charset);
            out.push('\n');
        }
    }
    out
}

/// Bảo đảm `/etc/apt/sources.list` sau khi cài Calamares giữ đủ `main contrib non-free non-free-firmware`
/// và vô hiệu hóa dòng `deb cdrom:` (tránh `sources-final` của `calamares-settings-debian` cắt mất `contrib`/`non-free`).
pub(crate) fn ensure_debian_sources_list_content(raw: &str) -> String {
    const REQ: &[&str] = &["main", "contrib", "non-free", "non-free-firmware"];
    let mut out = String::with_capacity(raw.len().saturating_add(128));
    let mut has_active_deb = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("deb cdrom:") || trimmed.starts_with("deb-src cdrom:") {
            out.push_str("# ");
            out.push_str(trimmed);
            out.push('\n');
            continue;
        }
        if !trimmed.starts_with("deb ") && !trimmed.starts_with("deb-src ") {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if trimmed.starts_with("deb ") {
            has_active_deb = true;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let mut uri_idx = 1usize;
        if let Some(tok) = tokens.get(uri_idx) {
            if tok.starts_with('[') {
                while let Some(t) = tokens.get(uri_idx) {
                    uri_idx = uri_idx.saturating_add(1);
                    if t.ends_with(']') {
                        break;
                    }
                }
            }
        }
        let uri = tokens.get(uri_idx).copied().unwrap_or("");
        let suite = tokens.get(uri_idx.saturating_add(1)).copied().unwrap_or("");
        let comp_start = uri_idx.saturating_add(2);
        let is_debian = uri.contains("debian.org")
            || suite == "trixie"
            || suite == "trixie-updates"
            || suite == "trixie-security"
            || suite == "trixie-backports";
        if !is_debian || comp_start >= tokens.len() {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let existing: Vec<&str> = tokens.iter().skip(comp_start).copied().collect();
        let mut merged = tokens.clone();
        for &c in REQ {
            if !existing.contains(&c) {
                merged.push(c);
            }
        }
        out.push_str(&merged.join(" "));
        out.push('\n');
    }
    if !has_active_deb {
        out.push_str(
            "deb http://deb.debian.org/debian trixie main contrib non-free non-free-firmware\n\
deb http://deb.debian.org/debian trixie-updates main contrib non-free non-free-firmware\n\
deb http://security.debian.org/debian-security trixie-security main contrib non-free non-free-firmware\n",
        );
    }
    out
}

/// Kiểm tra nội dung `/etc/sudoers` đã có quy tắc cấp quyền cho nhóm `%sudo` hay chưa.
pub(crate) fn sudoers_content_grants_sudo_group(raw: &str) -> bool {
    raw.lines().any(|line| {
        let trimmed = line.trim();
        !trimmed.starts_with('#') && trimmed.starts_with("%sudo") && trimmed.contains("ALL")
    })
}

/// Bảo đảm người dùng vừa cài đặt có đủ nhóm `sudo`, tệp `/etc/sudoers.d/10-installer` hợp lệ
/// và hệ thống luôn cấp quyền `sudo` chuẩn Debian.
fn ensure_installed_users_sudo_and_sudoers() {
    let _ = run_quiet("groupadd", &["-r", "-f", "sudo"]);
    if let Ok(passwd) = fs::read_to_string("/etc/passwd") {
        for (username, _) in parse_passwd_human_users(&passwd) {
            let _ = run_quiet("usermod", &["-aG", "sudo", &username]);
        }
    }

    let installer_dropin = Path::new("/etc/sudoers.d/10-installer");
    if installer_dropin.is_file() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(installer_dropin, fs::Permissions::from_mode(0o440));
        }
        if Path::new("/usr/sbin/visudo").is_file()
            && !run_quiet("/usr/sbin/visudo", &["-cf", "/etc/sudoers.d/10-installer"])
        {
            let _ = fs::remove_file(installer_dropin);
        }
    }

    let main_sudoers_ok = fs::read_to_string("/etc/sudoers")
        .map(|raw| sudoers_content_grants_sudo_group(&raw))
        .unwrap_or(false);
    if !main_sudoers_ok && !installer_dropin.is_file() {
        let _ = atomic_write_bytes_with_mode(
            Path::new("/etc/sudoers.d/10-caramos-sudo"),
            b"%sudo ALL=(ALL:ALL) ALL\n",
            0o440,
        );
    }
}

pub fn run_post_install() -> Result<(), CaramUiError> {
    let _ = run_quiet("systemd-sysusers", &[]);
    run_ensure_lotus_users()?;
    ensure_installed_users_sudo_and_sudoers();

    if let Ok(passwd) = fs::read_to_string("/etc/passwd") {
        let avatar_src = Path::new("/usr/share/pixmaps/caramos-logo.png");
        for (username, home_dir) in parse_passwd_human_users(&passwd) {
            for desk in ["Desktop", "Màn hình nền"] {
                let _ = fs::remove_file(home_dir.join(desk).join("install-caramos.desktop"));
            }
            if avatar_src.is_file() && home_dir.is_dir() {
                let face_dst = home_dir.join(".face");
                if !face_dst.exists() {
                    let _ = fs::copy(avatar_src, &face_dst);
                    let owner = format!("{u}:{u}", u = username);
                    let _ = run_quiet("chown", &[&owner, &face_dst.to_string_lossy()]);
                }
            }
        }
    }
    for skel_desk in [
        "/usr/share/applications/install-caramos.desktop",
        "/etc/skel/Desktop/install-caramos.desktop",
        "/etc/skel/Màn hình nền/install-caramos.desktop",
    ] {
        let _ = fs::remove_file(skel_desk);
    }

    let _ = run_quiet(
        "systemctl",
        &["disable", "fcitx5-lotus-server@user.service"],
    );
    let _ = run_quiet("systemctl", &["disable", "caramos-live-setup.service"]);
    for live_artifact in [
        "/etc/lightdm/lightdm.conf.d/60-caramos-live-autologin.conf",
        "/etc/sudoers.d/caramos-live",
        "/etc/polkit-1/rules.d/49-caramos-live.rules",
        "/usr/lib/live/config/0035-caramos-live-user",
        "/usr/lib/systemd/system/caramos-live-setup.service",
        "/etc/systemd/system/multi-user.target.wants/caramos-live-setup.service",
        "/etc/systemd/system/graphical.target.wants/caramos-live-setup.service",
        "/etc/systemd/system/lightdm.service.d/10-caramos-live-order.conf",
        "/etc/systemd/system/gdm3.service.d/10-caramos-live-order.conf",
        "/etc/systemd/system/getty@tty1.service.d/caramos-live-autologin.conf",
    ] {
        let _ = fs::remove_file(live_artifact);
    }

    let main_lightdm = Path::new("/etc/lightdm/lightdm.conf");
    if let Ok(raw_ldm) = fs::read_to_string(main_lightdm) {
        let cleaned = clean_lightdm_conf_post_install(&raw_ldm);
        if cleaned != raw_ldm {
            let _ = atomic_write_bytes(main_lightdm, cleaned.as_bytes());
        }
    }
    let main_gdm = Path::new("/etc/gdm3/daemon.conf");
    if let Ok(raw_gdm) = fs::read_to_string(main_gdm) {
        let cleaned = clean_gdm3_conf_post_install(&raw_gdm);
        if cleaned != raw_gdm {
            let _ = atomic_write_bytes(main_gdm, cleaned.as_bytes());
        }
    }
    if !user_exists("user") {
        let _ = fs::remove_file("/var/lib/AccountsService/users/user");
    }

    let mut all_locale_tokens: Vec<String> = Vec::new();
    for loc_file in ["/etc/default/locale", "/etc/locale.conf"] {
        let p = Path::new(loc_file);
        if let Ok(raw_loc) = fs::read_to_string(p) {
            let normalized = normalize_locale_file_content(&raw_loc);
            if normalized != raw_loc {
                let _ = atomic_write_bytes(p, normalized.as_bytes());
            }
            for tok in extract_locale_tokens(&normalized) {
                if !all_locale_tokens.iter().any(|t| t == &tok) {
                    all_locale_tokens.push(tok);
                }
            }
        }
    }

    // Biên dịch đủ toàn bộ locale xuất hiện trong /etc/default/locale & /etc/locale.conf + vi_VN/vi_VN.UTF-8/en_US.UTF-8
    // để ngăn gnome-terminal-server thoát ngầm với mã 8/9 ("Locale not supported" / "Non UTF-8 locale").
    let locale_gen_path = Path::new("/etc/locale.gen");
    let existing_lg = fs::read_to_string(locale_gen_path).unwrap_or_default();
    let updated_lg = ensure_locale_gen_for_tokens(&existing_lg, &all_locale_tokens);
    if updated_lg != existing_lg {
        let _ = atomic_write_bytes(locale_gen_path, updated_lg.as_bytes());
    }
    if Path::new("/usr/sbin/locale-gen").is_file() {
        let _ = run_quiet("/usr/sbin/locale-gen", &[]);
    }

    // Đảm bảo kho nguồn Debian sau khi Calamares chạy `sources-final` vẫn bật `contrib non-free non-free-firmware`
    let sources_list = Path::new("/etc/apt/sources.list");
    if let Ok(raw_src) = fs::read_to_string(sources_list) {
        let patched_src = ensure_debian_sources_list_content(&raw_src);
        if patched_src != raw_src {
            let _ = atomic_write_bytes(sources_list, patched_src.as_bytes());
        }
    } else if !Path::new("/etc/apt/sources.list.d/debian.sources").is_file() {
        let _ = atomic_write_bytes(
            sources_list,
            ensure_debian_sources_list_content("").as_bytes(),
        );
    }

    if Path::new("/usr/bin/flatpak").is_file() {
        let _ = run_quiet(
            "flatpak",
            &[
                "remote-add",
                "--if-not-exists",
                "--system",
                "flathub",
                "https://dl.flathub.org/repo/flathub.flatpakrepo",
            ],
        );
    }

    run_install_bootloader()?;
    Ok(())
}

pub(crate) fn is_valid_x11_display(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.len() < 2 || trimmed.len() > 32 {
        return false;
    }
    let Some(rest) = trimmed.strip_prefix(':') else {
        return false;
    };
    let mut parts = rest.split('.');
    let Some(disp) = parts.next() else {
        return false;
    };
    if disp.is_empty() || !disp.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(screen) => {
            !screen.is_empty()
                && screen.bytes().all(|b| b.is_ascii_digit())
                && parts.next().is_none()
        }
    }
}

pub(crate) fn is_valid_locale_token(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && trimmed.len() <= 48
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-' | b'@'))
}

pub(crate) fn parse_proc_status_is_root(raw: &str) -> bool {
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("Uid:") {
            let mut cols = rest.split_whitespace();
            if let Some(euid) = cols.nth(1) {
                return euid == "0";
            }
        }
    }
    false
}

fn is_running_as_root() -> bool {
    fs::read_to_string("/proc/self/status")
        .map(|raw| parse_proc_status_is_root(&raw))
        .unwrap_or(false)
}

pub(crate) fn resolve_xauthority_from(
    explicit: Option<&str>,
    env_xauth: Option<&str>,
    home: &Path,
) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        let pb = PathBuf::from(p);
        if pb.is_absolute() && !p.contains("..") && !p.bytes().any(|b| b < 0x20) {
            candidates.push(pb);
        }
    }
    if let Some(p) = env_xauth.map(str::trim).filter(|s| !s.is_empty()) {
        if !p.contains("..") && !p.bytes().any(|b| b < 0x20) {
            let pb = PathBuf::from(p);
            if pb.is_absolute() {
                candidates.push(pb);
            }
        }
    }
    candidates.push(home.join(".Xauthority"));
    candidates.push(PathBuf::from("/home/user/.Xauthority"));
    candidates.into_iter().find(|p| p.is_file())
}

pub(crate) fn resolve_xauthority_path(explicit: Option<&str>, home: &Path) -> Option<PathBuf> {
    let env_val = env::var("XAUTHORITY").ok();
    resolve_xauthority_from(explicit, env_val.as_deref(), home)
}

struct XhostRootGuard {
    display: String,
    xauthority: Option<PathBuf>,
    granted: bool,
}

impl XhostRootGuard {
    fn grant(display: &str, xauthority: Option<&Path>) -> Self {
        let mut cmd = Command::new("xhost");
        cmd.arg("+si:localuser:root")
            .env("DISPLAY", display)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(xa) = xauthority {
            cmd.env("XAUTHORITY", xa);
        }
        let granted = cmd.status().map(|s| s.success()).unwrap_or(false);
        Self {
            display: display.to_string(),
            xauthority: xauthority.map(Path::to_path_buf),
            granted,
        }
    }
}

impl Drop for XhostRootGuard {
    fn drop(&mut self) {
        if !self.granted {
            return;
        }
        let mut cmd = Command::new("xhost");
        cmd.arg("-si:localuser:root")
            .env("DISPLAY", &self.display)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(ref xa) = self.xauthority {
            cmd.env("XAUTHORITY", xa);
        }
        let _ = cmd.status();
    }
}

fn notify_installer_error(summary: &str, detail: &str) {
    let _ = Command::new("notify-send")
        .args(["-u", "critical", "-i", "caramos-logo", summary, detail])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn read_installer_log_tail(path: &Path) -> String {
    let Ok(raw) = fs::read_to_string(path) else {
        return String::new();
    };
    let mut lines: Vec<&str> = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rev()
        .take(4)
        .collect();
    lines.reverse();
    lines.join("\n")
}

/// Khởi chạy trình cài đặt Calamares an toàn từ màn hình nền / Start Menu:
/// cấp quyền X11 tạm (`xhost +si:localuser:root`), truyền `DISPLAY`/`XAUTHORITY` rõ ràng
/// và ưu tiên `sudo -n` trên Live USB (dự phòng `pkexec`), tránh lỗi im lặng khi `pkexec` xóa biến môi trường.
pub fn run_launch_installer() -> Result<(), CaramUiError> {
    let calamares_bin = Path::new("/usr/bin/calamares");
    if !calamares_bin.is_file() {
        let msg = "Không tìm thấy /usr/bin/calamares trong hệ thống.";
        notify_installer_error("Không thể mở Trình cài đặt CaramOS", msg);
        return Err(CaramUiError::SystemCommand(msg.to_string()));
    }

    let display = env::var("DISPLAY")
        .ok()
        .filter(|d| is_valid_x11_display(d))
        .unwrap_or_else(|| ":0".to_string());
    let home = user_home();
    let xauthority = resolve_xauthority_path(None, &home);
    let lang = env::var("LANG")
        .ok()
        .filter(|l| is_valid_locale_token(l))
        .unwrap_or_else(|| "vi_VN.UTF-8".to_string());

    if is_running_as_root() {
        return run_calamares(
            Some(&display),
            xauthority.as_deref().and_then(Path::to_str),
            Some(&lang),
        );
    }

    let _xhost_guard = XhostRootGuard::grant(&display, xauthority.as_deref());

    let ui_bin = if Path::new("/usr/local/bin/caramos-ui").is_file() {
        PathBuf::from("/usr/local/bin/caramos-ui")
    } else {
        env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/local/bin/caramos-ui"))
    };

    let mut sub_args: Vec<String> = vec![
        "run-calamares".to_string(),
        "--display".to_string(),
        display.clone(),
        "--lang".to_string(),
        lang.clone(),
    ];
    if let Some(xa) = xauthority.as_deref().and_then(Path::to_str) {
        sub_args.push("--xauthority".to_string());
        sub_args.push(xa.to_string());
    }

    let can_nopasswd_sudo = Command::new("sudo")
        .args(["-n", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    let (escalator, status) = if can_nopasswd_sudo {
        let st = Command::new("sudo")
            .arg("-n")
            .arg(&ui_bin)
            .args(&sub_args)
            .env("DISPLAY", &display)
            .status()
            .map_err(|e| CaramUiError::Io {
                context: "Chạy sudo caramos-ui run-calamares".to_string(),
                source: e,
            })?;
        ("sudo", st)
    } else {
        let mut cmd = Command::new("pkexec");
        cmd.arg(&ui_bin).args(&sub_args).env("DISPLAY", &display);
        if let Some(ref xa) = xauthority {
            cmd.env("XAUTHORITY", xa);
        }
        let st = cmd.status().map_err(|e| CaramUiError::Io {
            context: "Chạy pkexec caramos-ui run-calamares".to_string(),
            source: e,
        })?;
        ("pkexec", st)
    };

    if status.success() {
        return Ok(());
    }

    let code = status.code().unwrap_or(-1);
    if escalator == "pkexec" && (code == 126 || code == 127) {
        return Ok(());
    }

    let log_tail = read_installer_log_tail(Path::new("/tmp/caramos-installer.log"));
    let detail = if log_tail.is_empty() {
        format!(
            "Tiến trình cài đặt thoát với mã {}. Kiểm tra /tmp/caramos-installer.log.",
            code
        )
    } else {
        format!(
            "Mã lỗi {}:\n{}\n(Xem chi tiết: /tmp/caramos-installer.log)",
            code, log_tail
        )
    };
    notify_installer_error("Không thể mở Trình cài đặt CaramOS", &detail);
    Err(CaramUiError::SystemCommand(detail))
}

/// Khởi chạy trực tiếp `/usr/bin/calamares` với quyền `root` cùng môi trường X11/Qt6 đầy đủ và nhật ký lỗi.
pub fn run_calamares(
    display: Option<&str>,
    xauthority: Option<&str>,
    lang: Option<&str>,
) -> Result<(), CaramUiError> {
    let calamares_bin = Path::new("/usr/bin/calamares");
    if !calamares_bin.is_file() {
        return Err(CaramUiError::SystemCommand(
            "Không tìm thấy /usr/bin/calamares".to_string(),
        ));
    }

    let eff_display = display
        .filter(|d| is_valid_x11_display(d))
        .map(str::to_string)
        .or_else(|| env::var("DISPLAY").ok().filter(|d| is_valid_x11_display(d)))
        .unwrap_or_else(|| ":0".to_string());
    let eff_xauth = resolve_xauthority_path(xauthority, Path::new("/home/user"));
    let eff_lang = lang
        .filter(|l| is_valid_locale_token(l))
        .map(str::to_string)
        .or_else(|| env::var("LANG").ok().filter(|l| is_valid_locale_token(l)))
        .unwrap_or_else(|| "vi_VN.UTF-8".to_string());

    let _ = fs::create_dir_all("/root/.cache");
    let runtime_dir = Path::new("/run/caramos-calamares-runtime");
    let _ = fs::create_dir_all(runtime_dir);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(runtime_dir, fs::Permissions::from_mode(0o700));
    }

    let log_path = Path::new("/tmp/caramos-installer.log");
    let _ = fs::remove_file(log_path);
    let log_file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(log_path)
        .ok();
    #[cfg(unix)]
    if log_file.is_some() {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(log_path, fs::Permissions::from_mode(0o644));
    }

    // Đảm bảo X11 trên phiên Live đang dùng bố cục bàn phím `us` thuần (không dính XKB `vn` hay bộ gõ Telex)
    // trước khi mở Calamares để mật khẩu người dùng đặt luôn là ASCII chuẩn.
    let mut xkb_cmd = Command::new(resolve_sys_bin("setxkbmap"));
    xkb_cmd
        .args(["-layout", "us", "-variant", "", "-option", ""])
        .env("DISPLAY", &eff_display)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(ref xa) = eff_xauth {
        xkb_cmd.env("XAUTHORITY", xa);
    }
    let _ = xkb_cmd.status();

    let mut cmd = Command::new(calamares_bin);
    cmd.env("HOME", "/root")
        .env("PATH", SYS_PATH)
        .env("DISPLAY", &eff_display)
        .env("QT_QPA_PLATFORM", "xcb")
        .env("NO_AT_BRIDGE", "1")
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env("LANG", &eff_lang)
        .env_remove("GTK_IM_MODULE")
        .env_remove("QT_IM_MODULE")
        .env_remove("XMODIFIERS")
        .env_remove("CLUTTER_IM_MODULE")
        .env_remove("SDL_IM_MODULE")
        .env_remove("GLFW_IM_MODULE")
        .stdin(Stdio::null());
    if eff_lang.starts_with("vi") {
        cmd.env("LANGUAGE", "vi_VN:vi");
    }
    if let Some(ref xa) = eff_xauth {
        cmd.env("XAUTHORITY", xa);
    }
    if let Some(f) = log_file {
        if let Ok(f_err) = f.try_clone() {
            cmd.stdout(Stdio::from(f)).stderr(Stdio::from(f_err));
        } else {
            cmd.stderr(Stdio::from(f));
        }
    }

    let status = cmd.status().map_err(|e| CaramUiError::Io {
        context: "Chạy /usr/bin/calamares".to_string(),
        source: e,
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(CaramUiError::SystemCommand(format!(
            "calamares thoát với mã {}",
            status.code().unwrap_or(-1)
        )))
    }
}

/// Quyết định xem tiến trình Ghostty vừa thoát lỗi nhanh (< 8 giây) để chuyển sang dự phòng
/// (`xfce4-terminal` hoặc OpenGL phần mềm `llvmpipe`) trên GPU/CPU đời cũ hoặc máy ảo.
pub(crate) fn should_retry_ghostty_software_gl(
    exit_code: Option<i32>,
    elapsed: Duration,
    already_software: bool,
) -> bool {
    !already_software && exit_code != Some(0) && elapsed < Duration::from_secs(8)
}

/// Phân tích đầu ra `glxinfo -B`: chỉ trả về `true` khi hệ thống có tăng tốc phần cứng OpenGL thật
/// (không phải `llvmpipe`/`softpipe`/`swrast`/`svga3d`) và hỗ trợ OpenGL core >= 4.3 mà Ghostty yêu cầu.
pub(crate) fn parse_glxinfo_supports_ghostty(output: &str) -> bool {
    let mut accelerated: Option<bool> = None;
    let mut is_software_renderer = false;
    let mut best_version: Option<(u32, u32)> = None;

    for raw_line in output.lines() {
        let line = raw_line.trim();
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("accelerated:") {
            accelerated = Some(rest.trim().starts_with("yes"));
        } else if lower.starts_with("direct rendering:") && accelerated.is_none() {
            accelerated = Some(lower.contains("yes"));
        } else if (lower.starts_with("opengl renderer string:") || lower.starts_with("device:"))
            && (lower.contains("llvmpipe")
                || lower.contains("softpipe")
                || lower.contains("swrast")
                || lower.contains("svga3d")
                || lower.contains("virgl"))
        {
            is_software_renderer = true;
        }

        let version_field = line
            .strip_prefix("Max core profile version:")
            .or_else(|| line.strip_prefix("OpenGL core profile version string:"))
            .or_else(|| line.strip_prefix("OpenGL version string:"));
        if let Some(rest) = version_field {
            if let Some(tok) = rest.split_whitespace().next() {
                if let Some((maj_s, min_s)) = tok.split_once('.') {
                    let min_clean: String =
                        min_s.chars().take_while(|c| c.is_ascii_digit()).collect();
                    if let (Ok(maj), Ok(min)) = (maj_s.parse::<u32>(), min_clean.parse::<u32>()) {
                        let pair = (maj, min);
                        if best_version.map(|cur| pair > cur).unwrap_or(true) {
                            best_version = Some(pair);
                        }
                    }
                }
            }
        }
    }

    if is_software_renderer || accelerated == Some(false) {
        return false;
    }
    best_version.map(|v| v >= (4, 3)).unwrap_or(false)
}

fn has_hardware_opengl_43() -> bool {
    if let Ok(cmdline) = fs::read_to_string("/proc/cmdline") {
        if cmdline.split_whitespace().any(|tok| tok == "nomodeset") {
            return false;
        }
    }
    // Trên phiên Wayland thuần (không đặt DISPLAY/XWayland), dùng eglinfo trước để tránh lỗi giả từ glxinfo.
    let has_wayland = env::var_os("WAYLAND_DISPLAY").is_some();
    let has_x11 = env::var_os("DISPLAY").is_some();

    if has_wayland {
        if let Some(eglinfo_bin) = ["/usr/bin/eglinfo", "/usr/local/bin/eglinfo"]
            .into_iter()
            .find(|p| Path::new(p).is_file())
        {
            if let Ok(out) = Command::new(eglinfo_bin)
                .arg("-B")
                .env("LC_ALL", "C")
                .stdin(Stdio::null())
                .output()
            {
                if out.status.success() {
                    let stdout = String::from_utf8_lossy(&out.stdout);
                    if parse_glxinfo_supports_ghostty(&stdout) {
                        return true;
                    }
                    let lower = stdout.to_ascii_lowercase();
                    if lower.contains("llvmpipe")
                        || lower.contains("softpipe")
                        || lower.contains("swrast")
                    {
                        return false;
                    }
                }
            }
        }
        if !has_x11 {
            // Không có X11 DISPLAY nhưng có node DRI tăng tốc phần cứng -> cho phép Ghostty chạy Wayland gốc
            return Path::new("/dev/dri/renderD128").exists();
        }
    }

    let Some(glxinfo_bin) = ["/usr/bin/glxinfo", "/usr/local/bin/glxinfo"]
        .into_iter()
        .find(|p| Path::new(p).is_file())
    else {
        return true;
    };
    let Ok(out) = Command::new(glxinfo_bin)
        .arg("-B")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
    else {
        return false;
    };
    if !out.status.success() {
        return has_wayland && Path::new("/dev/dri/renderD128").exists();
    }
    parse_glxinfo_supports_ghostty(&String::from_utf8_lossy(&out.stdout))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FallbackTerminalKind {
    Xfce4Terminal,
    GnomeConsole,
    GenericXterm,
}

/// Chuyển đổi tham số dòng lệnh kiểu Ghostty / `x-terminal-emulator` sang terminal dự phòng:
/// luôn lọc bỏ cờ riêng của Ghostty (`--gtk-single-instance`, `--class`, `--quit-after-last-window-closed`),
/// dùng `-x` cho `xfce4-terminal` và `--` cho `kgx`/`ptyxis`/`gnome-terminal`.
pub(crate) fn translate_args_for_fallback_terminal(
    kind: FallbackTerminalKind,
    args: &[String],
) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0usize;
    while let Some(arg) = args.get(i) {
        if arg == "-e" || arg == "--command" {
            let rest = args.get(i.saturating_add(1)..).unwrap_or(&[]);
            if !rest.is_empty() {
                match kind {
                    FallbackTerminalKind::Xfce4Terminal => out.push("-x".to_string()),
                    FallbackTerminalKind::GnomeConsole => out.push("--".to_string()),
                    FallbackTerminalKind::GenericXterm => out.push("-e".to_string()),
                }
                out.extend(rest.iter().cloned());
            }
            break;
        }
        if let Some(cmd_str) = arg.strip_prefix("--command=") {
            match kind {
                FallbackTerminalKind::Xfce4Terminal | FallbackTerminalKind::GenericXterm => {
                    out.push("-e".to_string());
                    out.push(cmd_str.to_string());
                }
                FallbackTerminalKind::GnomeConsole => {
                    out.push("--".to_string());
                    out.push("/bin/sh".to_string());
                    out.push("-c".to_string());
                    out.push(cmd_str.to_string());
                }
            }
            i = i.saturating_add(1);
            continue;
        }
        if arg.starts_with("--gtk-single-instance")
            || arg.starts_with("--class=")
            || arg == "--quit-after-last-window-closed"
            || arg.starts_with("--quit-after-last-window-closed=")
        {
            i = i.saturating_add(1);
            continue;
        }
        out.push(arg.clone());
        i = i.saturating_add(1);
    }
    out
}

/// Giữ hàm tương thích cho unit tests hiện có.
#[cfg(test)]
pub(crate) fn translate_args_for_xfce4_terminal(args: &[String]) -> Vec<String> {
    translate_args_for_fallback_terminal(FallbackTerminalKind::Xfce4Terminal, args)
}

fn find_fallback_terminal() -> Option<(&'static str, FallbackTerminalKind)> {
    let candidates: &[(&str, FallbackTerminalKind)] = match detect_desktop_env() {
        DesktopEnv::Gnome => &[
            ("/usr/bin/kgx", FallbackTerminalKind::GnomeConsole),
            ("/usr/bin/ptyxis", FallbackTerminalKind::GnomeConsole),
            (
                "/usr/bin/gnome-terminal",
                FallbackTerminalKind::GnomeConsole,
            ),
            (
                "/usr/bin/xfce4-terminal",
                FallbackTerminalKind::Xfce4Terminal,
            ),
            ("/usr/bin/xterm", FallbackTerminalKind::GenericXterm),
        ],
        _ => &[
            (
                "/usr/bin/xfce4-terminal",
                FallbackTerminalKind::Xfce4Terminal,
            ),
            ("/usr/bin/kgx", FallbackTerminalKind::GnomeConsole),
            (
                "/usr/bin/gnome-terminal",
                FallbackTerminalKind::GnomeConsole,
            ),
            ("/usr/bin/mate-terminal", FallbackTerminalKind::GenericXterm),
            ("/usr/bin/lxterminal", FallbackTerminalKind::GenericXterm),
            ("/usr/bin/xterm", FallbackTerminalKind::GenericXterm),
        ],
    };
    for &(bin, kind) in candidates {
        if Path::new(bin).is_file() {
            return Some((bin, kind));
        }
    }
    None
}

fn spawn_fallback_terminal(
    bin: &str,
    kind: FallbackTerminalKind,
    args: &[String],
) -> Result<(), CaramUiError> {
    let mapped = translate_args_for_fallback_terminal(kind, args);
    let status = Command::new(bin)
        .args(&mapped)
        .status()
        .map_err(|e| CaramUiError::Io {
            context: format!("Khởi chạy Terminal dự phòng ({})", bin),
            source: e,
        })?;
    if status.success() {
        Ok(())
    } else {
        Err(CaramUiError::SystemCommand(format!(
            "Terminal dự phòng ({}) thoát với mã {}",
            bin,
            status.code().unwrap_or(-1)
        )))
    }
}

/// Khởi chạy Terminal mặc định của CaramOS: dùng **Ghostty** khi GPU có tăng tốc phần cứng OpenGL >= 4.3,
/// tự động chuyển sang **xfce4-terminal** (GTK3 + VTE, không cần OpenGL) trên CPU/iGPU đời cũ, `nomodeset`,
/// máy ảo hoặc nếu Ghostty gặp sự cố khởi chạy.
pub fn run_launch_terminal(args: &[String]) -> Result<(), CaramUiError> {
    let ghostty_bin = ["/usr/bin/ghostty", "/usr/local/bin/ghostty"]
        .into_iter()
        .find(|p| Path::new(p).is_file());
    let fallback_term = find_fallback_terminal();

    let already_software = env::var("LIBGL_ALWAYS_SOFTWARE")
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE"))
        .unwrap_or(false);

    let prefer_ghostty = ghostty_bin.is_some() && !already_software && has_hardware_opengl_43();

    if let (true, Some(ghostty)) = (prefer_ghostty, ghostty_bin) {
        let started = Instant::now();
        if let Ok(status) = Command::new(ghostty).args(args).status() {
            if status.success() {
                return Ok(());
            }
            if !should_retry_ghostty_software_gl(status.code(), started.elapsed(), already_software)
            {
                return Err(CaramUiError::SystemCommand(format!(
                    "Ghostty thoát với mã {}",
                    status.code().unwrap_or(-1)
                )));
            }
        }
    }

    if let Some((fb_bin, is_xfce)) = fallback_term {
        return spawn_fallback_terminal(fb_bin, is_xfce, args);
    }

    if let Some(ghostty) = ghostty_bin {
        let retry_status = Command::new(ghostty)
            .args(args)
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env("GALLIUM_DRIVER", "llvmpipe")
            .env("GSK_RENDERER", "cairo")
            .status()
            .map_err(|e| CaramUiError::Io {
                context: "Khởi chạy lại Ghostty với Mesa llvmpipe".to_string(),
                source: e,
            })?;
        if retry_status.success() {
            return Ok(());
        }
        return Err(CaramUiError::SystemCommand(format!(
            "Ghostty thoát với mã {} (kể cả chế độ OpenGL phần mềm)",
            retry_status.code().unwrap_or(-1)
        )));
    }

    Err(CaramUiError::SystemCommand(
        "Không tìm thấy trình giả lập Terminal nào (ghostty / xfce4-terminal)".to_string(),
    ))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn validates_hex_color_and_rejects_css_injection() {
        assert!(is_valid_hex_color("#2b6a44"));
        assert!(is_valid_hex_color("#F59F22"));
        assert!(!is_valid_hex_color("2b6a44"));
        assert!(!is_valid_hex_color("#2b6a44; } body {"));
    }

    #[test]
    fn parses_wpctl_volume_and_mute_state() {
        assert_eq!(parse_wpctl_volume("Volume: 0.75"), Some((75, false)));
        assert_eq!(parse_wpctl_volume("Volume: 0.42 [MUTED]"), Some((42, true)));
    }

    #[test]
    fn parses_human_users_from_passwd() {
        let sample = "root:x:0:0:root:/root:/bin/bash\n\
                      nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin\n\
                      loc:x:1000:1000:Loc:/home/loc:/bin/bash\n";
        let users = parse_passwd_human_users(sample);
        assert_eq!(users.len(), 1);
        assert_eq!(users[0].0, "loc");
        assert_eq!(users[0].1, PathBuf::from("/home/loc"));
    }

    #[test]
    fn locale_normalizer_drops_forced_vi_language_when_english_installed() {
        let en = "LANG=en_US.UTF-8\nLANGUAGE=vi_VN:vi\n";
        assert_eq!(normalize_locale_file_content(en), "LANG=en_US.UTF-8\n");

        let vi = "LANG=vi_VN.UTF-8\nLANGUAGE=vi_VN:vi\n";
        assert_eq!(normalize_locale_file_content(vi), vi);

        let tokens = extract_locale_tokens("LANG=\"en_GB.UTF-8\"\nLC_TIME=vi_VN\n");
        assert_eq!(tokens, vec!["en_GB.UTF-8", "vi_VN"]);

        let sample_lg = "# C.UTF-8 UTF-8\n# en_GB.UTF-8 UTF-8\n# en_US.UTF-8 UTF-8\n# fr_FR.UTF-8 UTF-8\n# vi_VN UTF-8\n";
        let updated_lg = ensure_locale_gen_for_tokens(sample_lg, &tokens);
        assert!(updated_lg.contains("\nvi_VN UTF-8\n"));
        assert!(updated_lg.contains("\nvi_VN.UTF-8 UTF-8\n"));
        assert!(updated_lg.contains("\nen_GB.UTF-8 UTF-8\n"));
        assert!(updated_lg.contains("# fr_FR.UTF-8 UTF-8\n"));

        let patched_src = ensure_debian_sources_list_content(
            "deb cdrom:[Debian 13]/ trixie main\ndeb http://deb.debian.org/debian trixie main non-free-firmware\n",
        );
        assert!(patched_src.contains("# deb cdrom:[Debian 13]/ trixie main"));
        assert!(patched_src.contains(
            "deb http://deb.debian.org/debian trixie main non-free-firmware contrib non-free"
        ));
    }

    #[test]
    fn checks_passwd_user_and_copies_missing_skel_entries() {
        let sample =
            "root:x:0:0:root:/root:/bin/bash\nuser:x:1000:1000:Live:/home/user:/bin/bash\n";
        assert!(passwd_has_user(sample, "user"));
        assert!(!passwd_has_user(sample, "user2"));

        let tmp = tempfile::tempdir().unwrap();
        let skel = tmp.path().join("skel");
        let home = tmp.path().join("home");
        fs::create_dir_all(skel.join("Desktop")).unwrap();
        fs::write(skel.join("Desktop/install-caramos.desktop"), b"live").unwrap();
        copy_skel_missing(&skel, &home);
        assert!(home.join("Desktop/install-caramos.desktop").is_file());

        let ldm = "[LightDM]\n\n[Seat:*]\n#autologin-user=\ngreeter-hide-users=true\n";
        let live_ldm = patch_lightdm_conf_for_live(ldm, "xfce");
        assert!(live_ldm.contains("autologin-user=user\n"));
        assert!(live_ldm.contains("autologin-session=xfce\n"));
        assert!(live_ldm.contains("greeter-hide-users=false\n"));
        assert!(!live_ldm.contains("greeter-hide-users=true"));

        let post_ldm = clean_lightdm_conf_post_install(&live_ldm);
        assert!(!post_ldm.contains("autologin-user=user"));
    }

    #[test]
    fn validates_x11_display_locale_and_root_status() {
        assert!(is_valid_x11_display(":0"));
        assert!(is_valid_x11_display(":0.0"));
        assert!(is_valid_x11_display(":10"));
        assert!(!is_valid_x11_display(""));
        assert!(!is_valid_x11_display("0"));
        assert!(!is_valid_x11_display(":0;rm -rf /"));
        assert!(!is_valid_x11_display("unix:0"));

        assert!(is_valid_locale_token("vi_VN.UTF-8"));
        assert!(is_valid_locale_token("en_US.UTF-8"));
        assert!(!is_valid_locale_token("vi_VN;id"));

        assert!(parse_proc_status_is_root(
            "Name:\tcaramos-ui\nUid:\t0\t0\t0\t0\n"
        ));
        assert!(!parse_proc_status_is_root(
            "Name:\tcaramos-ui\nUid:\t1000\t1000\t1000\t1000\n"
        ));

        let tmp = tempfile::tempdir().unwrap();
        let xauth = tmp.path().join(".Xauthority");
        fs::write(&xauth, b"cookie").unwrap();
        assert_eq!(
            resolve_xauthority_from(xauth.to_str(), None, tmp.path()),
            Some(xauth.clone())
        );
        assert_eq!(
            resolve_xauthority_from(Some("../etc/passwd"), None, tmp.path()),
            Some(xauth)
        );
    }

    #[test]
    fn dark_mode_sudoers_and_ghostty_fallback_helpers_work() {
        assert_eq!(parse_dark_mode_arg("dark").ok(), Some(true));
        assert_eq!(parse_dark_mode_arg("LIGHT").ok(), Some(false));
        assert!(parse_dark_mode_arg("sepia").is_err());

        assert!(sudoers_content_grants_sudo_group(
            "# comment\n%sudo   ALL=(ALL:ALL) ALL\n"
        ));
        assert!(!sudoers_content_grants_sudo_group(
            "# %sudo ALL=(ALL:ALL) ALL\nroot ALL=(ALL:ALL) ALL\n"
        ));

        assert!(should_retry_ghostty_software_gl(
            Some(1),
            Duration::from_millis(800),
            false
        ));
        assert!(!should_retry_ghostty_software_gl(
            Some(1),
            Duration::from_millis(800),
            true
        ));
        assert!(!should_retry_ghostty_software_gl(
            Some(1),
            Duration::from_secs(10),
            false
        ));
        assert!(!should_retry_ghostty_software_gl(
            Some(0),
            Duration::from_millis(300),
            false
        ));
        assert!(should_retry_ghostty_software_gl(
            None,
            Duration::from_secs(5),
            false
        ));

        let old_intel_gl33 = "Extended renderer info (GLX_MESA_query_renderer):\n\
            Accelerated: yes\n\
            Max core profile version: 3.3\n\
            OpenGL renderer string: Mesa Intel(R) HD Graphics 3000 (SNB GT2)\n";
        assert!(!parse_glxinfo_supports_ghostty(old_intel_gl33));

        let software_llvmpipe = "Accelerated: no\n\
            Max core profile version: 4.5\n\
            OpenGL renderer string: llvmpipe (LLVM 19.1.7, 256 bits)\n";
        assert!(!parse_glxinfo_supports_ghostty(software_llvmpipe));

        let modern_intel_gl46 = "Accelerated: yes\n\
            Max core profile version: 4.6\n\
            OpenGL renderer string: Mesa Intel(R) Iris(R) Xe Graphics\n";
        assert!(parse_glxinfo_supports_ghostty(modern_intel_gl46));

        let mapped = translate_args_for_xfce4_terminal(&[
            "--gtk-single-instance=true".to_string(),
            "-e".to_string(),
            "htop".to_string(),
            "-d".to_string(),
            "10".to_string(),
        ]);
        assert_eq!(mapped, vec!["-x", "htop", "-d", "10"]);

        let mapped_kgx = translate_args_for_fallback_terminal(
            FallbackTerminalKind::GnomeConsole,
            &[
                "--gtk-single-instance=true".to_string(),
                "--class=com.mitchellh.ghostty".to_string(),
                "-e".to_string(),
                "htop".to_string(),
            ],
        );
        assert_eq!(mapped_kgx, vec!["--", "htop"]);

        assert_eq!(
            derive_parent_disk("/dev/nvme0n1p2[/@]"),
            Some("/dev/nvme0n1".to_string())
        );
        assert_eq!(
            derive_parent_disk("/dev/vda2[/@root]"),
            Some("/dev/vda".to_string())
        );

        assert_eq!(
            derive_parent_disk("/dev/nvme0n1p2"),
            Some("/dev/nvme0n1".to_string())
        );
        assert_eq!(
            derive_parent_disk("/dev/vda2"),
            Some("/dev/vda".to_string())
        );
        assert_eq!(
            derive_parent_disk("/dev/mmcblk0p3"),
            Some("/dev/mmcblk0".to_string())
        );
        assert_eq!(derive_parent_disk("UUID=abc"), None);

        let gdm_live = patch_gdm3_conf_for_live("[daemon]\n#WaylandEnable=false\n");
        assert!(gdm_live.contains("WaylandEnable=true"));
        assert!(gdm_live.contains("AutomaticLoginEnable=True"));
        assert!(gdm_live.contains("AutomaticLogin=user"));
        let gdm_clean = clean_gdm3_conf_post_install(&gdm_live);
        assert!(!gdm_clean.contains("AutomaticLogin=user"));
        assert!(gdm_clean.contains("WaylandEnable=true"));

        let ldm_xfce = patch_lightdm_conf_for_live("[Seat:*]\n", "xfce");
        assert!(ldm_xfce.contains("autologin-session=xfce"));
        assert!(ldm_xfce.contains("user-session=xfce"));

        assert_eq!(nearest_gnome_accent_name("#f59f22"), "yellow");
        assert_eq!(nearest_gnome_accent_name("#ed5b00"), "orange");
        assert_eq!(nearest_gnome_accent_name("#1f4f32"), "green");
        assert_eq!(nearest_gnome_accent_name("#3584e4"), "blue");
    }
}
