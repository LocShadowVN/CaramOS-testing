//! CaramOS Looks — chuyển đổi 6 phong cách giao diện toàn hệ thống (1 chạm + Hoàn tác + `.caramos-look`):
//! đồng bộ hóa GNOME (Desktop) và XFCE 3 đảo (Education) từ lõi Rust thuần.

use crate::de_settings::{
    apply_accent_color, apply_dark_mode, is_valid_hex_color, read_appearance_state,
    read_panel_and_window_state_for, set_ding_options, set_panel_size, set_window_behavior,
    user_home, DesktopKind,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::NamedTempFile;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

pub const LOOK_SCHEMA_VERSION: u32 = 1;
pub const MAX_LOOK_FILE_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookPresetId {
    CaramOs,
    CaramOsClassic,
    Windows,
    MacOs,
    Hyprland,
    Unity,
}

impl LookPresetId {
    pub const ALL: [Self; 6] = [
        Self::CaramOs,
        Self::CaramOsClassic,
        Self::Windows,
        Self::MacOs,
        Self::Hyprland,
        Self::Unity,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::CaramOs => "caramos",
            Self::CaramOsClassic => "caramos-classic",
            Self::Windows => "windows",
            Self::MacOs => "macos",
            Self::Hyprland => "hyprland",
            Self::Unity => "unity",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::CaramOs => "CaramOS mới",
            Self::CaramOsClassic => "CaramOS cổ điển",
            Self::Windows => "Kiểu Windows",
            Self::MacOs => "Kiểu macOS",
            Self::Hyprland => "Kiểu Hyprland",
            Self::Unity => "Kiểu Unity",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::CaramOs => "Thanh 3 đảo ở đáy căn giữa, xanh rừng #1f4f32, cân đối hiện đại.",
            Self::CaramOsClassic => "Thanh tác vụ gọn ở đáy căn trái, thao tác truyền thống.",
            Self::Windows => {
                "Thanh đáy cao 46px căn giữa, nút cửa sổ bên phải, xanh dương #0067c0."
            }
            Self::MacOs => "Dock nổi ở đáy tự ẩn thông minh, nút cửa sổ bên trái, góc nóng.",
            Self::Hyprland => "Thanh mảnh 34px ở cạnh trên, ẩn biểu tượng desktop, tối giản.",
            Self::Unity => "Thanh dọc 48px bên trái, nút cửa sổ bên trái, cam Ubuntu #e95420.",
        }
    }

    pub fn preview_accent(self) -> &'static str {
        match self {
            Self::CaramOs | Self::CaramOsClassic => "#1f4f32",
            Self::Windows => "#0067c0",
            Self::MacOs => "#2b6cb0",
            Self::Hyprland => "#5e81ac",
            Self::Unity => "#e95420",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelEdge {
    Bottom,
    Top,
    Left,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookProfile {
    pub schema_version: u32,
    pub name: String,
    pub preset_id: Option<String>,
    pub dark_mode: bool,
    pub accent_hex: String,
    pub panel_edge: PanelEdge,
    pub panel_align_left: bool,
    pub panel_size: i32,
    pub panel_intellihide: bool,
    pub buttons_left: bool,
    pub hot_corners: bool,
    pub show_desktop_icons: bool,
}

pub fn preset_profile(id: LookPresetId, dark_mode: bool) -> LookProfile {
    let (
        accent_hex,
        panel_edge,
        panel_align_left,
        panel_size,
        panel_intellihide,
        buttons_left,
        hot_corners,
        show_desktop_icons,
    ) = match id {
        LookPresetId::CaramOs => (
            "#1f4f32",
            PanelEdge::Bottom,
            false,
            44,
            false,
            false,
            false,
            true,
        ),
        LookPresetId::CaramOsClassic => (
            "#1f4f32",
            PanelEdge::Bottom,
            true,
            40,
            false,
            false,
            false,
            true,
        ),
        LookPresetId::Windows => (
            "#0067c0",
            PanelEdge::Bottom,
            false,
            46,
            false,
            false,
            false,
            true,
        ),
        LookPresetId::MacOs => (
            "#2b6cb0",
            PanelEdge::Bottom,
            false,
            50,
            true,
            true,
            true,
            true,
        ),
        LookPresetId::Hyprland => (
            "#5e81ac",
            PanelEdge::Top,
            false,
            34,
            false,
            false,
            true,
            false,
        ),
        LookPresetId::Unity => (
            "#e95420",
            PanelEdge::Left,
            true,
            48,
            false,
            true,
            true,
            true,
        ),
    };
    LookProfile {
        schema_version: LOOK_SCHEMA_VERSION,
        name: id.title().to_string(),
        preset_id: Some(id.slug().to_string()),
        dark_mode,
        accent_hex: accent_hex.to_string(),
        panel_edge,
        panel_align_left,
        panel_size,
        panel_intellihide,
        buttons_left,
        hot_corners,
        show_desktop_icons,
    }
}

pub fn validate_look_profile(profile: &LookProfile) -> Result<LookProfile, String> {
    if profile.schema_version != LOOK_SCHEMA_VERSION {
        return Err(format!(
            "Phiên bản định dạng .caramos-look không được hỗ trợ (nhận {}, cần {}).",
            profile.schema_version, LOOK_SCHEMA_VERSION
        ));
    }
    if !is_valid_hex_color(&profile.accent_hex) {
        return Err(format!(
            "Mã màu nhấn không hợp lệ trong .caramos-look: '{}'",
            profile.accent_hex
        ));
    }
    let clean_name: String = profile
        .name
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    let trimmed_name = clean_name.trim().to_string();
    if trimmed_name.is_empty() {
        return Err("Tên phong cách trong .caramos-look không được để trống.".to_string());
    }
    let clean_preset = profile.preset_id.as_deref().and_then(|s| {
        let filtered: String = s
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(40)
            .collect();
        (!filtered.is_empty()).then_some(filtered)
    });
    Ok(LookProfile {
        schema_version: LOOK_SCHEMA_VERSION,
        name: trimmed_name,
        preset_id: clean_preset,
        dark_mode: profile.dark_mode,
        accent_hex: profile.accent_hex.to_ascii_lowercase(),
        panel_edge: profile.panel_edge,
        panel_align_left: profile.panel_align_left,
        panel_size: profile.panel_size.clamp(32, 64),
        panel_intellihide: profile.panel_intellihide,
        buttons_left: profile.buttons_left,
        hot_corners: profile.hot_corners,
        show_desktop_icons: profile.show_desktop_icons,
    })
}

fn undo_file_path(home: &Path) -> PathBuf {
    home.join(".config/caramos/looks-undo.json")
}

fn active_file_path(home: &Path) -> PathBuf {
    home.join(".config/caramos/active-look.json")
}

fn atomic_write_private_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("Không mã hóa được JSON phong cách: {}", e))?;
    let Some(parent) = path.parent() else {
        return Err("Đường dẫn cấu hình phong cách không hợp lệ.".to_string());
    };
    fs::create_dir_all(parent)
        .map_err(|e| format!("Không tạo được '{}': {}", parent.display(), e))?;
    let mut tmp = NamedTempFile::new_in(parent)
        .map_err(|e| format!("Không tạo được tệp tạm tại '{}': {}", parent.display(), e))?;
    tmp.write_all(&bytes)
        .map_err(|e| format!("Không ghi được tệp tạm '{}': {}", path.display(), e))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("Không đồng bộ được '{}': {}", path.display(), e))?;
    #[cfg(unix)]
    {
        let _ = tmp
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600));
    }
    tmp.persist(path)
        .map_err(|e| format!("Không lưu được '{}': {}", path.display(), e.error))?;
    Ok(())
}

fn read_cmd_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn dconf_write_raw(key: &str, val: &str) {
    let _ = Command::new("dconf")
        .args(["write", key, val])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn xfconf_set_create(channel: &str, prop: &str, typ: &str, val: &str) {
    let _ = Command::new("xfconf-query")
        .args(["-c", channel, "-p", prop, "--create", "-t", typ, "-s", val])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn has_undo_look(home: &Path) -> bool {
    fs::symlink_metadata(undo_file_path(home))
        .map(|m| m.file_type().is_file())
        .unwrap_or(false)
}

fn is_xfce_pos_code(raw: &str, code: &str) -> bool {
    let t = raw.trim();
    t == code
        || t.strip_prefix(code)
            .is_some_and(|rest| rest.starts_with(';'))
}

pub(crate) fn parse_xfce_look_edge(
    panel1_pos: &str,
    panel2_pos: &str,
) -> (PanelEdge, Option<String>) {
    if is_xfce_pos_code(panel2_pos, "p=9") {
        (PanelEdge::Left, None)
    } else if is_xfce_pos_code(panel2_pos, "p=6") {
        (PanelEdge::Top, None)
    } else if is_xfce_pos_code(panel2_pos, "p=10") && is_xfce_pos_code(panel1_pos, "p=1") {
        (PanelEdge::Bottom, Some("macos".to_string()))
    } else {
        (PanelEdge::Bottom, None)
    }
}

pub(crate) fn rewrite_dtp_json_map(
    existing_raw: Option<&str>,
    new_val: serde_json::Value,
) -> String {
    let mut map = existing_raw
        .and_then(|raw| {
            let trimmed = raw.trim().trim_matches('\'');
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(trimmed).ok()
        })
        .unwrap_or_default();
    map.insert("0".to_string(), new_val.clone());
    let keys: Vec<String> = map.keys().cloned().collect();
    for k in keys {
        map.insert(k, new_val.clone());
    }
    let json = serde_json::to_string(&serde_json::Value::Object(map))
        .unwrap_or_else(|_| format!("{{\"0\":{}}}", new_val));
    format!("'{}'", json)
}

pub(crate) fn gnome_look_panel_metrics(profile: &LookProfile) -> (i32, i32, &'static str) {
    match profile.preset_id.as_deref() {
        Some("windows") | Some("unity") => (0, 0, "0.92"),
        Some("hyprland") => (6, 10, "0.0"),
        _ => (8, 12, "0.0"),
    }
}

fn read_dtp_first_str(key: &str) -> Option<String> {
    let raw = read_cmd_stdout("dconf", &["read", key])?;
    let trimmed = raw.trim().trim_matches('\'');
    if let Ok(map) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(trimmed) {
        if let Some(s) = map.values().find_map(|v| v.as_str()) {
            return Some(s.to_string());
        }
    }
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn read_dtp_first_size(key: &str) -> Option<i32> {
    let raw = read_cmd_stdout("dconf", &["read", key])?;
    let trimmed = raw.trim().trim_matches('\'');
    if let Ok(map) = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(trimmed) {
        if let Some(n) = map.values().find_map(|v| v.as_i64()) {
            return Some(n as i32);
        }
    }
    trimmed.parse::<i32>().ok()
}

fn apply_gnome_look_panels(profile: &LookProfile, home: &Path) {
    let align_str = if profile.panel_align_left {
        "left\n"
    } else {
        "center\n"
    };
    let align_path = home.join(".config/caramos/panel-align");
    if let Some(parent) = align_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&align_path, align_str);

    let size = profile.panel_size.clamp(32, 64);
    set_panel_size(size);
    let existing_sizes = read_cmd_stdout(
        "dconf",
        &[
            "read",
            "/org/gnome/shell/extensions/dash-to-panel/panel-sizes",
        ],
    );
    let sizes_map = rewrite_dtp_json_map(existing_sizes.as_deref(), serde_json::json!(size));
    dconf_write_raw(
        "/org/gnome/shell/extensions/dash-to-panel/panel-sizes",
        &sizes_map,
    );

    let edge_str = match profile.panel_edge {
        PanelEdge::Bottom => "BOTTOM",
        PanelEdge::Top => "TOP",
        PanelEdge::Left => "LEFT",
    };
    let pos_val = format!("'{}'", edge_str);
    let existing_pos = read_cmd_stdout(
        "dconf",
        &[
            "read",
            "/org/gnome/shell/extensions/dash-to-panel/panel-positions",
        ],
    );
    let pos_map = rewrite_dtp_json_map(existing_pos.as_deref(), serde_json::json!(edge_str));
    dconf_write_raw(
        "/org/gnome/shell/extensions/dash-to-panel/panel-position",
        &pos_val,
    );
    dconf_write_raw(
        "/org/gnome/shell/extensions/dash-to-panel/panel-positions",
        &pos_map,
    );

    let taskbar_pos = if profile.panel_edge == PanelEdge::Left || profile.panel_align_left {
        "stackedTL"
    } else {
        "centerMonitor"
    };
    let elem_arr = serde_json::json!([
        {"element": "showAppsButton", "visible": false, "position": "stackedTL"},
        {"element": "activitiesButton", "visible": false, "position": "stackedTL"},
        {"element": "leftBox", "visible": true, "position": "stackedTL"},
        {"element": "taskbar", "visible": true, "position": taskbar_pos},
        {"element": "rightBox", "visible": true, "position": "stackedBR"},
        {"element": "dateMenu", "visible": true, "position": "stackedBR"},
        {"element": "systemMenu", "visible": true, "position": "stackedBR"},
        {"element": "centerBox", "visible": true, "position": "stackedBR"},
        {"element": "desktopButton", "visible": false, "position": "stackedBR"}
    ]);
    let existing_elems = read_cmd_stdout(
        "dconf",
        &[
            "read",
            "/org/gnome/shell/extensions/dash-to-panel/panel-element-positions",
        ],
    );
    let elems_map = rewrite_dtp_json_map(existing_elems.as_deref(), elem_arr);
    dconf_write_raw(
        "/org/gnome/shell/extensions/dash-to-panel/panel-element-positions",
        &elems_map,
    );

    let (tb_margin, side_margin, opacity_str) = gnome_look_panel_metrics(profile);
    dconf_write_raw(
        "/org/gnome/shell/extensions/dash-to-panel/panel-top-bottom-margins",
        &tb_margin.to_string(),
    );
    dconf_write_raw(
        "/org/gnome/shell/extensions/dash-to-panel/panel-side-margins",
        &side_margin.to_string(),
    );
    dconf_write_raw(
        "/org/gnome/shell/extensions/dash-to-panel/trans-use-custom-opacity",
        "true",
    );
    dconf_write_raw(
        "/org/gnome/shell/extensions/dash-to-panel/trans-panel-opacity",
        opacity_str,
    );
    dconf_write_raw(
        "/org/gnome/shell/extensions/dash-to-panel/intellihide",
        if profile.panel_intellihide {
            "true"
        } else {
            "false"
        },
    );
    set_ding_options(
        profile.show_desktop_icons,
        profile.show_desktop_icons,
        profile.show_desktop_icons,
        "standard",
    );
}

pub fn capture_current_look_profile(de: DesktopKind) -> LookProfile {
    let appearance = read_appearance_state(de);
    let panel = read_panel_and_window_state_for(de);

    let (panel_edge, preset_id, panel_intellihide, show_desktop_icons) = match de {
        DesktopKind::Xfce => {
            let p1_pos = read_cmd_stdout(
                "xfconf-query",
                &["-c", "xfce4-panel", "-p", "/panels/panel-1/position"],
            )
            .unwrap_or_default();
            let p2_pos = read_cmd_stdout(
                "xfconf-query",
                &["-c", "xfce4-panel", "-p", "/panels/panel-2/position"],
            )
            .unwrap_or_default();
            let (edge, captured_preset) = parse_xfce_look_edge(&p1_pos, &p2_pos);
            let autohide = read_cmd_stdout(
                "xfconf-query",
                &[
                    "-c",
                    "xfce4-panel",
                    "-p",
                    "/panels/panel-2/autohide-behavior",
                ],
            )
            .map(|s| s.trim() == "1" || s.trim() == "2")
            .unwrap_or(false);
            let desktop_icons = read_cmd_stdout(
                "xfconf-query",
                &["-c", "xfce4-desktop", "-p", "/desktop-icons/style"],
            )
            .map(|s| s.trim() != "0")
            .unwrap_or(true);
            (edge, captured_preset, autohide, desktop_icons)
        }
        _ => {
            let pos_raw =
                read_dtp_first_str("/org/gnome/shell/extensions/dash-to-panel/panel-positions")
                    .or_else(|| {
                        read_dtp_first_str(
                            "/org/gnome/shell/extensions/dash-to-panel/panel-position",
                        )
                    })
                    .unwrap_or_default()
                    .to_ascii_uppercase();
            let edge = if pos_raw.contains("TOP") {
                PanelEdge::Top
            } else if pos_raw.contains("LEFT") {
                PanelEdge::Left
            } else {
                PanelEdge::Bottom
            };
            let intellihide = read_cmd_stdout(
                "dconf",
                &[
                    "read",
                    "/org/gnome/shell/extensions/dash-to-panel/intellihide",
                ],
            )
            .map(|s| s.trim() == "true")
            .unwrap_or(false);
            (
                edge,
                None,
                intellihide,
                panel.ding_show_home || panel.ding_show_trash || panel.ding_show_volumes,
            )
        }
    };

    let captured_size = match de {
        DesktopKind::Xfce => panel.panel_size.clamp(32, 64),
        _ => read_dtp_first_size("/org/gnome/shell/extensions/dash-to-panel/panel-sizes")
            .unwrap_or(panel.panel_size)
            .clamp(32, 64),
    };

    LookProfile {
        schema_version: LOOK_SCHEMA_VERSION,
        name: "Bản sao lưu trước đó".to_string(),
        preset_id,
        dark_mode: appearance.is_dark,
        accent_hex: if is_valid_hex_color(&appearance.accent_hex) {
            appearance.accent_hex
        } else {
            "#1f4f32".to_string()
        },
        panel_edge,
        panel_align_left: panel.panel_align_left,
        panel_size: captured_size,
        panel_intellihide,
        buttons_left: panel.buttons_left,
        hot_corners: panel.enable_hot_corners,
        show_desktop_icons,
    }
}

fn apply_xfce_look_panels(profile: &LookProfile) {
    let size_s = profile.panel_size.clamp(32, 64).to_string();
    let autohide_s = if profile.panel_intellihide { "1" } else { "0" };

    // Đặt lại mode ngang (0) và autohide trước để chuyển đổi qua lại giữa Unity/macOS/Bottom/Top luôn sạch.
    for pid in [1, 2, 3] {
        xfconf_set_create(
            "xfce4-panel",
            &format!("/panels/panel-{}/mode", pid),
            "uint",
            "0",
        );
        xfconf_set_create(
            "xfce4-panel",
            &format!("/panels/panel-{}/autohide-behavior", pid),
            "uint",
            "0",
        );
        xfconf_set_create(
            "xfce4-panel",
            &format!("/panels/panel-{}/size", pid),
            "uint",
            &size_s,
        );
    }

    let is_macos = profile.preset_id.as_deref() == Some("macos");
    match profile.panel_edge {
        PanelEdge::Bottom if is_macos => {
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-1/position",
                "string",
                "p=1;x=0;y=0",
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-2/position",
                "string",
                "p=10;x=0;y=0",
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-2/autohide-behavior",
                "uint",
                autohide_s,
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-3/position",
                "string",
                "p=2;x=0;y=0",
            );
        }
        PanelEdge::Bottom => {
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-1/position",
                "string",
                "p=8;x=0;y=0",
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-2/position",
                "string",
                "p=10;x=0;y=0",
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-2/autohide-behavior",
                "uint",
                autohide_s,
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-3/position",
                "string",
                "p=4;x=0;y=0",
            );
        }
        PanelEdge::Top => {
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-1/position",
                "string",
                "p=1;x=0;y=0",
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-2/position",
                "string",
                "p=6;x=0;y=0",
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-2/autohide-behavior",
                "uint",
                autohide_s,
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-3/position",
                "string",
                "p=2;x=0;y=0",
            );
        }
        PanelEdge::Left => {
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-1/position",
                "string",
                "p=1;x=0;y=0",
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-2/position",
                "string",
                "p=9;x=0;y=0",
            );
            xfconf_set_create("xfce4-panel", "/panels/panel-2/mode", "uint", "1");
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-2/autohide-behavior",
                "uint",
                autohide_s,
            );
            xfconf_set_create(
                "xfce4-panel",
                "/panels/panel-3/position",
                "string",
                "p=2;x=0;y=0",
            );
        }
    }

    xfconf_set_create(
        "xfce4-desktop",
        "/desktop-icons/style",
        "int",
        if profile.show_desktop_icons { "2" } else { "0" },
    );
}

pub fn apply_look_profile(
    profile: &LookProfile,
    de: DesktopKind,
    save_undo: bool,
) -> Result<(), String> {
    let valid = validate_look_profile(profile)?;
    let home = user_home();
    if save_undo {
        let snapshot = capture_current_look_profile(de);
        atomic_write_private_json(&undo_file_path(&home), &snapshot)?;
    }

    apply_dark_mode(valid.dark_mode);
    apply_accent_color(&valid.accent_hex)?;
    set_window_behavior(de, valid.buttons_left, true, valid.hot_corners);

    match de {
        DesktopKind::Xfce => {
            apply_xfce_look_panels(&valid);
        }
        _ => {
            apply_gnome_look_panels(&valid, &home);
        }
    }

    atomic_write_private_json(&active_file_path(&home), &valid)?;
    Ok(())
}

pub fn undo_last_look(de: DesktopKind) -> Result<LookProfile, String> {
    let home = user_home();
    let path = undo_file_path(&home);
    let profile = import_look_file(&path)?;
    apply_look_profile(&profile, de, false)?;
    let _ = fs::remove_file(&path);
    Ok(profile)
}

pub fn export_look_file(path: &Path, profile: &LookProfile) -> Result<(), String> {
    let valid = validate_look_profile(profile)?;
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err("Từ chối ghi đè lên liên kết tượng trưng (symlink).".to_string());
        }
    }
    atomic_write_private_json(path, &valid)
}

pub fn import_look_file(path: &Path) -> Result<LookProfile, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("Không kiểm tra được tệp '{}': {}", path.display(), e))?;
    if !meta.file_type().is_file() {
        return Err(
            "Tệp .caramos-look phải là tệp thường (không phải symlink/thư mục).".to_string(),
        );
    }
    if meta.len() > MAX_LOOK_FILE_BYTES {
        return Err("Tệp .caramos-look vượt quá giới hạn an toàn 64 KiB.".to_string());
    }
    let raw = fs::read_to_string(path)
        .map_err(|e| format!("Không đọc được tệp '{}': {}", path.display(), e))?;
    let parsed: LookProfile = serde_json::from_str(&raw)
        .map_err(|e| format!("Định dạng JSON .caramos-look không hợp lệ: {}", e))?;
    validate_look_profile(&parsed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_xfce_look_edge_distinguishes_all_presets_without_p1_p10_collision() {
        assert_eq!(
            parse_xfce_look_edge("p=8;x=0;y=0", "p=10;x=0;y=0"),
            (PanelEdge::Bottom, None)
        );
        assert_eq!(
            parse_xfce_look_edge("p=1;x=0;y=0", "p=10;x=0;y=0"),
            (PanelEdge::Bottom, Some("macos".to_string()))
        );
        assert_eq!(
            parse_xfce_look_edge("p=1;x=0;y=0", "p=6;x=0;y=0"),
            (PanelEdge::Top, None)
        );
        assert_eq!(
            parse_xfce_look_edge("p=1;x=0;y=0", "p=9;x=0;y=0"),
            (PanelEdge::Left, None)
        );
        assert_eq!(
            parse_xfce_look_edge("p=10;x=0;y=0", "p=10;x=0;y=0"),
            (PanelEdge::Bottom, None)
        );
    }

    #[test]
    fn rewrite_dtp_json_map_updates_all_monitor_keys_and_metrics() {
        let updated = rewrite_dtp_json_map(
            Some("'{\"0\":\"BOTTOM\",\"HDMI-1\":\"BOTTOM\",\"eDP-1\":\"BOTTOM\"}'"),
            serde_json::json!("TOP"),
        );
        assert!(updated.starts_with('\'') && updated.ends_with('\''));
        assert!(updated.contains("\"0\":\"TOP\""));
        assert!(updated.contains("\"HDMI-1\":\"TOP\""));
        assert!(updated.contains("\"eDP-1\":\"TOP\""));

        let fallback = rewrite_dtp_json_map(None, serde_json::json!(34));
        assert_eq!(fallback, "'{\"0\":34}'");

        assert_eq!(
            gnome_look_panel_metrics(&preset_profile(LookPresetId::Windows, false)),
            (0, 0, "0.92")
        );
        assert_eq!(
            gnome_look_panel_metrics(&preset_profile(LookPresetId::Unity, true)),
            (0, 0, "0.92")
        );
        assert_eq!(
            gnome_look_panel_metrics(&preset_profile(LookPresetId::Hyprland, true)),
            (6, 10, "0.0")
        );
        assert_eq!(
            gnome_look_panel_metrics(&preset_profile(LookPresetId::CaramOs, false)),
            (8, 12, "0.0")
        );
    }
}
