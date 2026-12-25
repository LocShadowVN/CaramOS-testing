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

//! Thư viện lõi Rust cho bộ ứng dụng Desktop của CaramOS (App Center, Driver Check, Update Center, Help & Task Manager)
//! với bảng màu chuẩn Vietnam Linux Family (xanh rừng `#1f4f32`, giấy kem `#f7f3e9`, cam khế `#f59f22`)
//! và phông chữ Be Vietnam Pro.

pub mod de_settings;
pub mod deb_pkg;
pub mod looks;
pub mod task_monitor;
pub mod vn_office;
pub mod win_migrate;

use libadwaita as adw;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::NamedTempFile;
use thiserror::Error;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

// ============================================================================
// 1. KIẾN TRÚC LỖI ĐỊNH KIỂU (STRONGLY-TYPED DOMAIN ERRORS)
// ============================================================================

#[derive(Debug, Error)]
pub enum CaramDesktopError {
    #[error("Tham số gói '{arg}' bị từ chối: {reason}")]
    InvalidTarget { arg: String, reason: &'static str },

    #[error("Liên kết cài đặt không hợp lệ: {raw}")]
    InvalidInstallLink { raw: String },

    #[error("Không thể kết nối tới '{url}': {reason}")]
    Network { url: String, reason: String },

    #[error("Không tìm thấy ứng dụng '{app_id}' trên Flathub")]
    FlathubNotFound { app_id: String },

    #[error("Lỗi xác thực SHA-256 cho '{file}': dữ liệu tải về không toàn vẹn")]
    ChecksumMismatch { file: String },

    #[error("Không thể thực thi '{binary}': {source}")]
    SpawnFailed {
        binary: String,
        #[source]
        source: io::Error,
    },

    #[error("Thao tác '{action}' thất bại: {detail}")]
    CommandFailed { action: String, detail: String },

    #[error("Người dùng đã hủy xác thực quyền quản trị")]
    AuthCancelled,

    #[error("Lỗi đọc/ghi tệp ({context}): {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
}

// ============================================================================
// 2. GIAO DIỆN LIBADWAITA CHUẨN 100% CARAMOS GỐC (VNLF BOTANICAL DESIGN SYSTEM)
// Headerbar xanh rừng #1f4f32, nền giấy kem #f3e6ca→#f8f3e9→#e2e4d6, thẻ trắng
// ngà #fefdf7, nút xanh rừng #2f7148, thẻ Update Center chuyển sắc #1f5133→#2e6e46
// ============================================================================

pub const CARAMOS_STYLE_CSS: &str = r#"
@define-color caramos_forest_header #1f4f32;
@define-color caramos_forest_cta #2f7148;
@define-color caramos_forest_cta_hover #245b39;
@define-color caramos_forest_heading #1f4a30;
@define-color caramos_selected_ring #38684a;
@define-color caramos_selected_bg #f3f5eb;
@define-color caramos_card_bg #fefdf7;
@define-color caramos_line_color #dfddd0;
@define-color caramos_body_fg #23261e;
@define-color caramos_muted_fg #676c63;
@define-color caramos_amber #f59e21;

window, .background {
    font-family: "Be Vietnam Pro", "Noto Sans", sans-serif;
    background-image: linear-gradient(135deg, #f3e6ca 0%, #f8f3e9 52%, #e2e4d6 100%);
    background-color: #f8f3e9;
    color: @caramos_body_fg;
}

headerbar {
    background-color: @caramos_forest_header;
    background-image: none;
    color: #ffffff;
    min-height: 47px;
    border-bottom: 1px solid rgba(0, 0, 0, 0.14);
    box-shadow: none;
}

headerbar .title {
    color: #ffffff;
    font-weight: 700;
}

headerbar .subtitle,
headerbar windowtitle .subtitle {
    color: rgba(255, 255, 255, 0.86);
    opacity: 1;
    font-size: 12px;
}

headerbar button,
headerbar button.flat {
    color: #ffffff;
    background-color: rgba(255, 255, 255, 0.14);
    border-radius: 999px;
    border: 1px solid rgba(255, 255, 255, 0.16);
}

headerbar button:hover,
headerbar button.flat:hover {
    background-color: rgba(255, 255, 255, 0.24);
}

headerbar togglebutton.caramos-hdr-tab {
    color: rgba(255, 255, 255, 0.92);
    background-color: rgba(255, 255, 255, 0.12);
    border-radius: 999px;
    border: 1px solid rgba(255, 255, 255, 0.16);
    padding: 4px 14px;
    font-weight: 600;
}

headerbar togglebutton.caramos-hdr-tab:hover {
    background-color: rgba(255, 255, 255, 0.22);
}

headerbar togglebutton.caramos-hdr-tab:checked {
    background-color: #fefdf7;
    color: #1f4f32;
    border-color: #fefdf7;
    font-weight: 700;
}

headerbar windowcontrols button {
    background-color: rgba(255, 255, 255, 0.14);
    color: #ffffff;
    border-radius: 999px;
    min-width: 26px;
    min-height: 26px;
}

headerbar windowcontrols button:hover {
    background-color: rgba(255, 255, 255, 0.26);
}

.welcome-surface {
    background-color: transparent;
}

button.pill {
    border-radius: 999px;
    padding: 9px 22px;
    font-weight: 700;
}

button.suggested-action {
    background-color: @caramos_forest_cta;
    background-image: none;
    color: #ffffff;
    border-radius: 999px;
    border: none;
    font-weight: 700;
}

button.suggested-action:hover {
    background-color: @caramos_forest_cta_hover;
}

button.destructive-action {
    background-color: #faebe7;
    background-image: none;
    color: #922e33;
    border-radius: 999px;
    border: 1px solid rgba(146, 46, 51, 0.22);
    font-weight: 700;
}

button.destructive-action:hover {
    background-color: #f4d8d1;
}

button.pill-outline {
    border-radius: 999px;
    padding: 9px 20px;
    font-weight: 600;
    background-color: @caramos_card_bg;
    background-image: none;
    border: 1px solid @caramos_line_color;
    color: @caramos_body_fg;
}

button.pill-outline:hover {
    border-color: @caramos_selected_ring;
    background-color: @caramos_selected_bg;
}

button.see-more {
    color: @caramos_forest_heading;
    font-weight: 700;
    padding: 4px 10px;
}

.hero-card {
    padding: 20px 24px;
    border-radius: 16px;
    background-color: @caramos_card_bg;
    color: @caramos_body_fg;
    border: 1px solid @caramos_line_color;
    box-shadow: 0 2px 8px rgba(31, 79, 50, 0.06);
}

.update-hero-card {
    padding: 22px 24px;
    border-radius: 16px;
    background-image: linear-gradient(135deg, #1f5133 0%, #2e6e46 100%);
    background-color: #1f5133;
    color: #ffffff;
    border: 1px solid rgba(255, 255, 255, 0.14);
    box-shadow: 0 6px 18px rgba(31, 79, 50, 0.22);
}

.update-hero-badge {
    padding: 3px 11px;
    border-radius: 999px;
    background-color: rgba(255, 255, 255, 0.18);
    color: #ffffff;
    font-size: 11.5px;
    font-weight: 700;
}

.hero-card-warning {
    border: 1.5px solid #d48c1c;
}

.hero-card-critical {
    border: 1.5px solid #b3412a;
}

.update-ver-box {
    padding: 10px 16px;
    border-radius: 12px;
    background-color: rgba(255, 255, 255, 0.15);
    color: #ffffff;
    border: 1px solid rgba(255, 255, 255, 0.16);
}

.update-pill {
    padding: 6px 14px;
    border-radius: 999px;
    background-color: @caramos_card_bg;
    color: @caramos_body_fg;
    border: 1px solid @caramos_line_color;
    font-size: 13px;
    font-weight: 600;
}

.hero-title,
.page-title {
    font-size: 1.75em;
    font-weight: 700;
    color: @caramos_forest_heading;
}

.hero-title-light {
    font-size: 1.65em;
    font-weight: 700;
    color: #ffffff;
}

.hero-subtitle {
    font-size: 14px;
    opacity: 0.86;
}

.status-bubble {
    min-width: 60px;
    min-height: 60px;
    border-radius: 999px;
}

.bubble-ok {
    background-color: #e2e9dd;
    color: #31573f;
}

.bubble-warn {
    background-color: #f4e4c5;
    color: #72561f;
}

.bubble-err {
    background-color: #faebe7;
    color: #922e33;
}

.section-number {
    min-width: 26px;
    min-height: 26px;
    border-radius: 999px;
    background-color: @caramos_forest_cta;
    color: #ffffff;
    font-weight: 700;
}

.section-title {
    font-size: 18px;
    font-weight: 700;
    color: @caramos_forest_heading;
}

.section-hint {
    font-size: 12px;
    font-weight: 600;
    padding: 2px 9px;
    border-radius: 999px;
    background-color: #e9eae3;
    color: @caramos_muted_fg;
}

.app-card,
.hw-card {
    padding: 16px 18px;
    border-radius: 14px;
    background-color: @caramos_card_bg;
    color: @caramos_body_fg;
    border: 1px solid @caramos_line_color;
    box-shadow: 0 2px 8px rgba(31, 79, 50, 0.05);
}

.app-card-selected {
    border: 2px solid @caramos_selected_ring;
    background-color: @caramos_selected_bg;
}

.card-title {
    font-size: 15px;
    font-weight: 700;
    color: @caramos_body_fg;
}

.row-title {
    font-weight: 600;
}

.secondary {
    font-size: 13px;
    color: @caramos_muted_fg;
}

.update-hero-card .secondary {
    color: rgba(255, 255, 255, 0.84);
}

.pro-line {
    font-size: 12.5px;
    color: @caramos_body_fg;
}

.pro-mark {
    color: #3f6d52;
    font-weight: 700;
}

.con-mark {
    color: #977128;
    font-weight: 700;
}

.badge {
    font-size: 11.5px;
    font-weight: 600;
    padding: 3px 9px;
    border-radius: 999px;
}

.badge-rec {
    background-color: #f4e4c5;
    color: #72561f;
}

.badge-src, .badge-ok {
    background-color: #e2e9dd;
    color: #31573f;
}

.badge-warn {
    background-color: #f4e4c5;
    color: #72561f;
}

.badge-err {
    background-color: #faebe7;
    color: #922e33;
}

.badge-absent {
    background-color: #e9eae3;
    color: #676c63;
}

.install-bar, .wizard-bar {
    padding: 14px 24px;
    border-top: 1px solid @caramos_line_color;
    background-color: @caramos_card_bg;
    box-shadow: 0 -2px 10px rgba(31, 79, 50, 0.05);
}

.bar-total {
    font-size: 14px;
    font-weight: 700;
    color: @caramos_body_fg;
}

.more-apps-bar {
    padding: 14px 18px;
    border-radius: 14px;
    background-color: @caramos_card_bg;
    border: 1px solid @caramos_line_color;
}

.more-apps-bar:hover {
    border-color: @caramos_selected_ring;
    background-color: @caramos_selected_bg;
}

list.boxed-list {
    border-radius: 16px;
    background-color: @caramos_card_bg;
    border: 1px solid @caramos_line_color;
    box-shadow: 0 2px 8px rgba(31, 79, 50, 0.05);
}

list.boxed-list > row.app-row,
list.boxed-list > row.text-row {
    padding: 12px 16px;
}

.section-heading {
    font-weight: 700;
    color: @caramos_forest_heading;
    margin-top: 8px;
}

.summary-card {
    padding: 16px 18px;
}

.status-ok {
    color: #31573f;
    font-weight: 700;
}

.status-warn {
    color: #977128;
    font-weight: 700;
}

.status-err {
    color: #922e33;
    font-weight: 700;
}

button.kind-card {
    padding: 16px 18px;
    border-radius: 14px;
    background-color: @caramos_card_bg;
    background-image: none;
    border: 1px solid @caramos_line_color;
    color: @caramos_body_fg;
}

button.kind-card:checked {
    border: 2px solid @caramos_selected_ring;
    background-color: #e9efe6;
}
"#;

pub const CARAMOS_STYLE_DARK_CSS: &str = r#"
@define-color caramos_forest_header #163824;
@define-color caramos_forest_cta #2f7148;
@define-color caramos_forest_cta_hover #3d8a5a;
@define-color caramos_forest_heading #a6e0b7;
@define-color caramos_selected_ring #4fa36d;
@define-color caramos_selected_bg #1f3326;
@define-color caramos_card_bg #1d2620;
@define-color caramos_line_color #2f3e34;
@define-color caramos_body_fg #eef2ea;
@define-color caramos_muted_fg #a3b0a2;

window, .background {
    background-image: linear-gradient(135deg, #171d18 0%, #131a15 55%, #161f1a 100%);
    background-color: #141b16;
    color: @caramos_body_fg;
}

.update-hero-card {
    background-image: linear-gradient(135deg, #184229 0%, #265f3c 100%);
    background-color: #184229;
}

.bubble-ok {
    background-color: rgba(79, 163, 109, 0.20);
    color: #9ee0b3;
}

.bubble-warn {
    background-color: rgba(245, 158, 33, 0.20);
    color: #ffcc66;
}

.bubble-err {
    background-color: rgba(229, 128, 107, 0.20);
    color: #f39a87;
}

.badge-ok, .badge-src {
    background-color: rgba(79, 163, 109, 0.22);
    color: #a6e0b7;
}

.badge-rec, .badge-warn {
    background-color: rgba(245, 158, 33, 0.22);
    color: #ffd07a;
}

.badge-err {
    background-color: rgba(229, 128, 107, 0.22);
    color: #f5a08e;
}

.badge-absent, .section-hint {
    background-color: rgba(255, 255, 255, 0.08);
    color: #b7c2b6;
}

button.destructive-action {
    background-color: rgba(229, 128, 107, 0.18);
    color: #f7a796;
    border-color: rgba(229, 128, 107, 0.32);
}

button.kind-card:checked {
    background-color: #213629;
}

.pro-mark, .status-ok {
    color: #8ad4a1;
}

.con-mark, .status-warn {
    color: #ffc55c;
}

.status-err {
    color: #f59b89;
}
"#;

/// Cài CSS chuẩn 100% VNLF CaramOS (xanh rừng #1f4f32, giấy kem ấm #f8f3e9, thẻ ngà #fefdf7),
/// đặt biểu tượng cửa sổ mặc định `caramos-logo` và tự động theo dõi chế độ Sáng/Tối.
pub fn install_caramos_css() {
    gtk4::Window::set_default_icon_name("caramos-logo");

    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };

    let base_provider = gtk4::CssProvider::new();
    base_provider.load_from_string(CARAMOS_STYLE_CSS);
    gtk4::style_context_add_provider_for_display(
        &display,
        &base_provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let dark_provider = gtk4::CssProvider::new();
    let style_mgr = adw::StyleManager::default();
    dark_provider.load_from_string(if style_mgr.is_dark() {
        CARAMOS_STYLE_DARK_CSS
    } else {
        ""
    });
    gtk4::style_context_add_provider_for_display(
        &display,
        &dark_provider,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1,
    );

    style_mgr.connect_dark_notify(move |mgr| {
        dark_provider.load_from_string(if mgr.is_dark() {
            CARAMOS_STYLE_DARK_CSS
        } else {
            ""
        });
    });
}

// ============================================================================
// 3. TIỆN ÍCH CHUNG: PHIÊN BẢN, XDG DESKTOP, BỎ DẤU TIẾNG VIỆT & ẨN DANH LOG
// ============================================================================

pub fn read_caramos_version() -> String {
    fs::read_to_string("/etc/caramos-version")
        .ok()
        .map(|s| s.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

pub fn read_caramos_edition() -> String {
    fs::read_to_string("/etc/caramos-edition")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "desktop" | "education" | "server"))
        .unwrap_or_else(|| "desktop".to_string())
}

const HARDWARE_GPU_DRIVERS: &[&str] = &["i915", "xe", "amdgpu", "nvidia"];
const LEGACY_UNSTABLE_GPU_DRIVERS: &[&str] = &["nouveau", "radeon"];
const CAIRO_MEMORY_THRESHOLD_KIB: u64 = 8 * 1024 * 1024 + 512 * 1024;

pub fn choose_gtk_renderer(
    existing_renderer: Option<&str>,
    drm_drivers: &HashSet<String>,
    mem_total_kib: Option<u64>,
) -> Option<&'static str> {
    if existing_renderer.is_some_and(|v| !v.trim().is_empty()) {
        return None;
    }
    if drm_drivers
        .iter()
        .any(|d| LEGACY_UNSTABLE_GPU_DRIVERS.contains(&d.as_str()))
    {
        return Some("cairo");
    }
    let has_hw_gpu = drm_drivers
        .iter()
        .any(|d| HARDWARE_GPU_DRIVERS.contains(&d.as_str()));
    if !has_hw_gpu {
        return Some("cairo");
    }
    if mem_total_kib.is_some_and(|m| m <= CAIRO_MEMORY_THRESHOLD_KIB) {
        return Some("cairo");
    }
    None
}

fn detect_drm_drivers() -> HashSet<String> {
    let mut drivers = HashSet::new();
    let Ok(rd) = fs::read_dir("/sys/class/drm") else {
        return drivers;
    };
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(rest) = name.strip_prefix("card") else {
            continue;
        };
        if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if let Ok(resolved) = fs::canonicalize(entry.path().join("device/driver")) {
            if let Some(drv) = resolved.file_name().and_then(|n| n.to_str()) {
                drivers.insert(drv.to_string());
            }
        }
    }
    drivers
}

fn read_mem_total_kib() -> Option<u64> {
    let raw = fs::read_to_string("/proc/meminfo").ok()?;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            return rest.split_whitespace().next()?.parse::<u64>().ok();
        }
    }
    None
}

/// Bảo vệ mọi ứng dụng GTK4 của CaramOS trên CPU/iGPU đời cũ, BIOS cũ hoặc máy ≤ 8.5 GiB RAM:
/// tự đặt `GSK_RENDERER=cairo` + `GDK_DISABLE=vulkan` trước khi khởi tạo GTK (giảm ~50% RAM và tránh treo Wayland).
pub fn apply_gtk_renderer_guard() {
    let existing = env::var("GSK_RENDERER").ok();
    let drivers = detect_drm_drivers();
    let mem = read_mem_total_kib();
    let is_legacy_bios_intel = !Path::new("/sys/firmware/efi").is_dir() && drivers.contains("i915");
    let chosen = choose_gtk_renderer(existing.as_deref(), &drivers, mem).or_else(|| {
        if existing.as_deref().is_none_or(|v| v.trim().is_empty()) && is_legacy_bios_intel {
            Some("cairo")
        } else {
            None
        }
    });
    if let Some(renderer) = chosen {
        env::set_var("GSK_RENDERER", renderer);
        if env::var("GDK_DISABLE")
            .ok()
            .is_none_or(|v| v.trim().is_empty())
        {
            env::set_var("GDK_DISABLE", "vulkan");
        }
    }
}

pub fn is_live_environment() -> bool {
    if Path::new("/run/live/medium").exists() || Path::new("/lib/live/mount/medium").exists() {
        return true;
    }
    fs::read_to_string("/proc/cmdline")
        .map(|s| s.split_whitespace().any(|tok| tok == "boot=live"))
        .unwrap_or(false)
}

pub fn detect_virtual_machine() -> bool {
    if let Ok(out) = Command::new("systemd-detect-virt").arg("--vm").output() {
        if out.status.success() {
            let v = String::from_utf8_lossy(&out.stdout)
                .trim()
                .to_ascii_lowercase();
            if !v.is_empty() && v != "none" {
                return true;
            }
        }
    }
    for dmi_path in [
        "/sys/class/dmi/id/sys_vendor",
        "/sys/class/dmi/id/product_name",
        "/sys/class/dmi/id/board_vendor",
    ] {
        if let Ok(raw) = fs::read_to_string(dmi_path) {
            let low = raw.to_ascii_lowercase();
            if low.contains("qemu")
                || low.contains("kvm")
                || low.contains("virtualbox")
                || low.contains("vmware")
                || low.contains("bochs")
                || low.contains("parallels")
            {
                return true;
            }
        }
    }
    false
}

pub fn detect_kernel_release() -> String {
    Command::new("uname")
        .arg("-r")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "6.12".to_string())
}

pub fn user_xdg_desktop_dir() -> PathBuf {
    if let Ok(out) = Command::new("xdg-user-dir").arg("DESKTOP").output() {
        if out.status.success() {
            let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
            if p.is_dir() {
                return p;
            }
        }
    }
    if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
        let vi = home.join("Màn hình nền");
        if vi.is_dir() {
            return vi;
        }
        return home.join("Desktop");
    }
    PathBuf::from("/tmp")
}

/// Chuyển chuỗi tiếng Việt có dấu / viết hoa về dạng ASCII thường không dấu để tìm kiếm tự nhiên
/// (ví dụ `"Cốc Cốc"` -> `"coc coc"`, `"Đồ họa"` -> `"do hoa"`).
pub fn fold_vietnamese_ascii(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        let mapped = match ch {
            'à' | 'á' | 'ả' | 'ã' | 'ạ' | 'ă' | 'ằ' | 'ắ' | 'ẳ' | 'ẵ' | 'ặ' | 'â' | 'ầ' | 'ấ'
            | 'ẩ' | 'ẫ' | 'ậ' | 'À' | 'Á' | 'Ả' | 'Ã' | 'Ạ' | 'Ă' | 'Ằ' | 'Ắ' | 'Ẳ' | 'Ẵ' | 'Ặ'
            | 'Â' | 'Ầ' | 'Ấ' | 'Ẩ' | 'Ẫ' | 'Ậ' => 'a',
            'đ' | 'Đ' => 'd',
            'è' | 'é' | 'ẻ' | 'ẽ' | 'ẹ' | 'ê' | 'ề' | 'ế' | 'ể' | 'ễ' | 'ệ' | 'È' | 'É' | 'Ẻ'
            | 'Ẽ' | 'Ẹ' | 'Ê' | 'Ề' | 'Ế' | 'Ể' | 'Ễ' | 'Ệ' => 'e',
            'ì' | 'í' | 'ỉ' | 'ĩ' | 'ị' | 'Ì' | 'Í' | 'Ỉ' | 'Ĩ' | 'Ị' => 'i',
            'ò' | 'ó' | 'ỏ' | 'õ' | 'ọ' | 'ô' | 'ồ' | 'ố' | 'ổ' | 'ỗ' | 'ộ' | 'ơ' | 'ờ' | 'ớ'
            | 'ở' | 'ỡ' | 'ợ' | 'Ò' | 'Ó' | 'Ỏ' | 'Õ' | 'Ọ' | 'Ô' | 'Ồ' | 'Ố' | 'Ổ' | 'Ỗ' | 'Ộ'
            | 'Ơ' | 'Ờ' | 'Ớ' | 'Ở' | 'Ỡ' | 'Ợ' => 'o',
            'ù' | 'ú' | 'ủ' | 'ũ' | 'ụ' | 'ư' | 'ừ' | 'ứ' | 'ử' | 'ữ' | 'ự' | 'Ù' | 'Ú' | 'Ủ'
            | 'Ũ' | 'Ụ' | 'Ư' | 'Ừ' | 'Ứ' | 'Ử' | 'Ữ' | 'Ự' => 'u',
            'ỳ' | 'ý' | 'ỷ' | 'ỹ' | 'ỵ' | 'Ỳ' | 'Ý' | 'Ỷ' | 'Ỹ' | 'Ỵ' => 'y',
            other => other.to_ascii_lowercase(),
        };
        out.push(mapped);
    }
    out
}

pub fn matches_vietnamese_query(haystack: &str, query: &str) -> bool {
    let q = fold_vietnamese_ascii(query.trim());
    if q.is_empty() {
        return true;
    }
    let hay = fold_vietnamese_ascii(haystack);
    q.split_whitespace().all(|tok| hay.contains(tok))
}

fn redact_token_with_boundaries(text: &str, token: &str, replacement: &str) -> String {
    if token.is_empty() || !text.contains(token) {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    while let Some(rel) = text.get(cursor..).and_then(|s| s.find(token)) {
        let start = cursor.saturating_add(rel);
        let end = start.saturating_add(token.len());
        let prev_is_word = text
            .get(..start)
            .and_then(|s| s.chars().next_back())
            .map(char::is_alphanumeric)
            .unwrap_or(false);
        let next_is_word = text
            .get(end..)
            .and_then(|s| s.chars().next())
            .map(char::is_alphanumeric)
            .unwrap_or(false);
        if let Some(prefix) = text.get(cursor..start) {
            out.push_str(prefix);
        }
        if !prev_is_word && !next_is_word {
            out.push_str(replacement);
        } else {
            out.push_str(token);
        }
        cursor = end;
    }
    if let Some(tail) = text.get(cursor..) {
        out.push_str(tail);
    }
    out
}

fn redact_bearer_and_auth_headers(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split_inclusive('\n').enumerate() {
        let _ = idx;
        let trimmed = line.trim_start();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("authorization:") {
            let leading = line.len().saturating_sub(trimmed.len());
            if let Some(prefix) = line.get(..leading) {
                out.push_str(prefix);
            }
            out.push_str("Authorization: <REDACTED_TOKEN>");
            if line.ends_with('\n') {
                out.push('\n');
            }
            continue;
        }
        // Ẩn danh mọi mẫu `Bearer <token>` (không phân biệt hoa/thường cho từ `Bearer`)
        let mut cursor = 0usize;
        while let Some(rel) = line
            .get(cursor..)
            .and_then(|s| s.to_ascii_lowercase().find("bearer "))
        {
            // An toàn khi `rel` khớp trên ASCII; đảm bảo chỉ cắt ở ranh giới UTF-8 hợp lệ
            let abs = cursor.saturating_add(rel);
            if !line.is_char_boundary(abs) {
                break;
            }
            let prev_is_word = line
                .get(..abs)
                .and_then(|s| s.chars().next_back())
                .map(char::is_alphanumeric)
                .unwrap_or(false);
            let tok_start = abs.saturating_add(7);
            if !line.is_char_boundary(tok_start) || prev_is_word {
                let step_end = abs.saturating_add(1);
                if let Some(chunk) = line.get(cursor..step_end) {
                    out.push_str(chunk);
                }
                cursor = step_end;
                continue;
            }
            if let Some(prefix) = line.get(cursor..abs) {
                out.push_str(prefix);
            }
            let rest = line.get(tok_start..).unwrap_or("");
            let tok_len = rest
                .chars()
                .take_while(|c| {
                    c.is_ascii_alphanumeric()
                        || matches!(c, '-' | '_' | '.' | '~' | '+' | '/' | '=')
                })
                .map(char::len_utf8)
                .sum::<usize>();
            if tok_len >= 6 {
                out.push_str("Bearer <REDACTED_TOKEN>");
                cursor = tok_start.saturating_add(tok_len);
            } else {
                out.push_str("Bearer ");
                cursor = tok_start;
            }
        }
        if let Some(tail) = line.get(cursor..) {
            out.push_str(tail);
        }
    }
    out
}

/// Ẩn danh các token bí mật phổ biến (GitHub PAT/OAuth/App token, Bearer, Authorization header).
pub fn redact_secret_tokens(input: &str) -> String {
    const PREFIXES: &[&str] = &["github_pat_", "ghp_", "gho_", "ghu_", "ghs_"];
    let mut cur = redact_bearer_and_auth_headers(input);
    for prefix in PREFIXES {
        if !cur.contains(prefix) {
            continue;
        }
        let mut out = String::with_capacity(cur.len());
        let mut idx = 0usize;
        while let Some(rel) = cur.get(idx..).and_then(|s| s.find(prefix)) {
            let start = idx.saturating_add(rel);
            let prev_is_word = cur
                .get(..start)
                .and_then(|s| s.chars().next_back())
                .map(|c| c.is_ascii_alphanumeric() || c == '_')
                .unwrap_or(false);
            if let Some(head) = cur.get(idx..start) {
                out.push_str(head);
            }
            let body_start = start.saturating_add(prefix.len());
            let rest = cur.get(body_start..).unwrap_or("");
            let body_len = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .map(char::len_utf8)
                .sum::<usize>();
            if !prev_is_word && body_len >= 8 {
                out.push_str("<REDACTED_TOKEN>");
                idx = body_start.saturating_add(body_len);
            } else {
                out.push_str(prefix);
                idx = body_start;
            }
        }
        if let Some(tail) = cur.get(idx..) {
            out.push_str(tail);
        }
        cur = out;
    }
    cur
}

/// Phiên bản có tham số của `redact_sensitive_log` phục vụ kiểm thử đơn vị và tái sử dụng an toàn.
/// Chỉ thay theo ranh giới từ/đường dẫn để tên ngắn (như `loc`, `an`) không làm hỏng `locale`, `clock`, `localhost` hay chữ tiếng Việt.
pub fn redact_sensitive_log_with(
    raw: &str,
    home: Option<&str>,
    user: Option<&str>,
    host: Option<&str>,
) -> String {
    let mut cleaned = redact_secret_tokens(raw);
    if let Some(h) = home.map(str::trim).filter(|h| !h.is_empty() && *h != "/") {
        cleaned = cleaned.replace(h, "~");
    }
    if let Some(u) = user.map(str::trim).filter(|u| !u.is_empty()) {
        let home_path = format!("/home/{}", u);
        cleaned = redact_token_with_boundaries(&cleaned, &home_path, "~");
        if let Some(h) = host.map(str::trim).filter(|h| !h.is_empty()) {
            let user_at_host = format!("{}@{}", u, h);
            cleaned = redact_token_with_boundaries(&cleaned, &user_at_host, "<user>@<host>");
        }
        if u.chars().count() >= 3 && !matches!(u, "root" | "bin" | "sys" | "man" | "var" | "tmp") {
            cleaned = redact_token_with_boundaries(&cleaned, u, "<user>");
        }
    }
    if let Some(h) = host
        .map(str::trim)
        .filter(|h| h.chars().count() >= 3 && !h.eq_ignore_ascii_case("localhost"))
    {
        cleaned = redact_token_with_boundaries(&cleaned, h, "<host>");
    }
    let max_bytes = 20_000;
    if cleaned.len() > max_bytes {
        let mut start = cleaned.len().saturating_sub(max_bytes);
        while !cleaned.is_char_boundary(start) && start < cleaned.len() {
            start += 1;
        }
        cleaned.get(start..).unwrap_or("").to_string()
    } else {
        cleaned
    }
}

/// Ẩn thông tin nhạy cảm (đường dẫn thư mục nhà, tên người dùng, tên máy) khỏi nhật ký lỗi trước khi gửi hỗ trợ.
pub fn redact_sensitive_log(raw: &str) -> String {
    let home = env::var("HOME").ok();
    let user = env::var("USER").ok();
    let host = fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string());
    redact_sensitive_log_with(raw, home.as_deref(), user.as_deref(), host.as_deref())
}

/// Lưu nhật ký lỗi đã ẩn danh và mở cửa sổ `caramos-help --type bug` để tạo GitHub Issue trên repo CaramOS.
pub fn launch_caramos_help_bug(default_message: &str, log_name: &str, log_body: &str) {
    let cache_base = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let log_dir = cache_base.join("caramos-logs");
    let _ = fs::create_dir_all(&log_dir);
    let log_path = log_dir.join(log_name);
    let redacted = redact_sensitive_log(log_body);
    let _ = fs::write(&log_path, redacted.as_bytes());

    let help_bin = if Path::new("/usr/local/bin/caramos-help").is_file() {
        "/usr/local/bin/caramos-help"
    } else {
        "caramos-help"
    };
    let mut cmd = Command::new(help_bin);
    cmd.args(["--type", "bug", "--message", default_message]);
    if log_path.is_file() {
        cmd.arg("--log").arg(&log_path);
    }
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

pub fn build_caramos_logo_image(pixel_size: i32) -> gtk4::Image {
    for candidate in [
        "/usr/share/icons/hicolor/scalable/apps/caramos-logo.svg",
        "/usr/share/icons/Tela-circle/scalable/apps/caramos-logo.svg",
        "/usr/share/pixmaps/caramos-logo.png",
        "assets/Logo/CaramOS_only_icon.svg",
        "assets/Logo/CaramOS_only_icon.png",
    ] {
        let p = Path::new(candidate);
        if p.is_file() {
            let img = gtk4::Image::from_file(p);
            img.set_pixel_size(pixel_size);
            return img;
        }
    }
    let img = gtk4::Image::from_icon_name("caramos-logo");
    img.set_pixel_size(pixel_size);
    img
}

// ============================================================================
// 4. DANH MỤC ỨNG DỤNG CARAMOS APP CENTER (6 NHÓM CHUẨN CARAMOS GỐC — GIAO DIỆN 1 TRANG)
// ============================================================================

pub const CARAMOS_REPO_URL: &str = "https://github.com/LocShadowVN/CaramOS-debian";
pub const CARAMOS_ISSUES_URL: &str = "https://github.com/LocShadowVN/CaramOS-debian/issues";
pub const CARAMOS_REPORT_PORTAL_URL: &str = "https://caramos-report.pages.dev";
pub const VNLF_APPS_URL: &str = "https://apps.vietnamlinuxfamily.net/?from=caramos";
pub const CARAMOS_LINK_PREFIX: &str = "caramos-app://install/";

pub fn caramos_issues_url() -> String {
    env::var("CARAMOS_ISSUES_URL")
        .ok()
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|s| s.starts_with("https://"))
        .unwrap_or_else(|| CARAMOS_ISSUES_URL.to_string())
}

pub fn caramos_report_portal_url() -> String {
    if let Ok(val) = env::var("CARAMOS_REPORT_URL") {
        let trimmed = val.trim().trim_end_matches('/');
        if trimmed.starts_with("https://") {
            return trimmed.to_string();
        }
    }
    if let Ok(raw) = fs::read_to_string("/etc/caramos-report-url") {
        if let Some(first) = raw
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let trimmed = first.trim_end_matches('/');
            if trimmed.starts_with("https://") {
                return trimmed.to_string();
            }
        }
    }
    CARAMOS_REPORT_PORTAL_URL.to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepSelectionMode {
    SingleOptional,
    Multi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppCategory {
    Office,
    Browsers,
    ChatAndMeetings,
    EverydayTools,
    MediaAndDesign,
    Education,
}

impl AppCategory {
    pub const ALL: [Self; 6] = [
        Self::Office,
        Self::Browsers,
        Self::ChatAndMeetings,
        Self::EverydayTools,
        Self::MediaAndDesign,
        Self::Education,
    ];

    pub fn number(self) -> u8 {
        match self {
            Self::Office => 1,
            Self::Browsers => 2,
            Self::ChatAndMeetings => 3,
            Self::EverydayTools => 4,
            Self::MediaAndDesign => 5,
            Self::Education => 6,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Office => "Bộ ứng dụng văn phòng",
            Self::Browsers => "Trình duyệt web",
            Self::ChatAndMeetings => "Liên lạc và họp trực tuyến",
            Self::EverydayTools => "Tiện ích thường dùng",
            Self::MediaAndDesign => "Phim, nhạc, ảnh và thiết kế",
            Self::Education => "Giáo dục và học tập",
        }
    }

    pub fn hint_badge(self) -> &'static str {
        match self {
            Self::Office => "Chọn một",
            _ => "Chọn tùy ý",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Office => {
                "Soạn văn bản, bảng tính và trình chiếu. Chọn một bộ, cài thêm bộ khác lúc nào cũng được trong App Center."
            }
            Self::Browsers => "Firefox ESR đã có sẵn. Chọn thêm trình duyệt bạn quen dùng hằng ngày.",
            Self::ChatAndMeetings => {
                "Nhắn tin, gọi thoại, gọi video và họp trực tuyến. Zalo bản cộng đồng VNLF được chọn sẵn."
            }
            Self::EverydayTools => {
                "Phông chữ Microsoft chuẩn cho tệp Word, thư điện tử, ghi chú, điều khiển từ xa và VPN cơ quan."
            }
            Self::MediaAndDesign => {
                "Xem phim, nghe nhạc, quay màn hình bài giảng, dựng video, sửa ảnh và vẽ vector."
            }
            Self::Education => {
                "Tập dùng chuột, luyện gõ 10 ngón, vẽ, Scratch 3, Logo Rùa (KTurtle), Python, Toán và Thiên văn."
            }
        }
    }

    pub fn selection_mode(self) -> StepSelectionMode {
        match self {
            Self::Office => StepSelectionMode::SingleOptional,
            _ => StepSelectionMode::Multi,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallSource {
    Preinstalled {
        check_pkgs: &'static [&'static str],
    },
    Apt {
        packages: &'static [&'static str],
        check_pkgs: &'static [&'static str],
    },
    Flatpak {
        app_id: &'static str,
    },
    GithubDeb {
        repo: &'static str,
        check_pkgs: &'static [&'static str],
        remove_pkgs: &'static [&'static str],
    },
    GithubAppImage {
        repo: &'static str,
        binary_name: &'static str,
        desktop_name: &'static str,
        categories: &'static str,
    },
    DirectDeb {
        url: &'static str,
        check_pkgs: &'static [&'static str],
        remove_pkgs: &'static [&'static str],
    },
    ExternalWebsite {
        url: &'static str,
    },
}

impl InstallSource {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::Preinstalled { .. } => "Có sẵn",
            Self::Apt { .. } => "Kho Debian",
            Self::Flatpak { .. } => "Flathub",
            Self::GithubDeb { .. } | Self::GithubAppImage { .. } => "Bản VNLF",
            Self::DirectDeb { .. } => "Từ nhà phát triển",
            Self::ExternalWebsite { .. } => "Cổng VNLF",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct AppEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub category: AppCategory,
    pub icon_name: &'static str,
    pub summary: &'static str,
    pub pros: &'static [&'static str],
    pub cons: &'static [&'static str],
    pub licence_note: &'static str,
    pub website: &'static str,
    pub flathub_id: Option<&'static str>,
    pub size_mb: u32,
    pub featured: bool,
    pub recommended: bool,
    pub default_selected: bool,
    pub source: InstallSource,
}

impl AppEntry {
    pub fn is_preinstalled(&self) -> bool {
        matches!(self.source, InstallSource::Preinstalled { .. })
    }
}

pub const CARAMOS_APP_CATALOG: &[AppEntry] = &[
    // --- 1. Bộ ứng dụng văn phòng ---
    AppEntry {
        id: "onlyoffice",
        name: "ONLYOFFICE",
        category: AppCategory::Office,
        icon_name: "x-office-document",
        summary: "Văn bản, bảng tính, trình chiếu theo kiểu tab",
        pros: &[
            "Mở và lưu .docx, .xlsx, .pptx giữ định dạng rất tốt",
            "Giao diện ribbon quen thuộc như Microsoft Office",
            "Miễn phí, mã nguồn mở",
        ],
        cons: &[
            "Tốn dung lượng đĩa và RAM hơn LibreOffice",
            "Macro VBA của Excel chạy hạn chế",
        ],
        licence_note: "Mã nguồn mở, dùng miễn phí cho cả cá nhân và công ty.",
        website: "https://www.onlyoffice.com/",
        flathub_id: Some("org.onlyoffice.desktopeditors"),
        size_mb: 1300,
        featured: true,
        recommended: true,
        default_selected: true,
        source: InstallSource::Flatpak {
            app_id: "org.onlyoffice.desktopeditors",
        },
    },
    AppEntry {
        id: "chitup-office",
        name: "CHITUP Office",
        category: AppCategory::Office,
        icon_name: "x-office-document",
        summary: "Bộ văn phòng thuần Việt 4-trong-1 (Văn bản, Bảng tính, Trình chiếu, PDF)",
        pros: &[
            "Hỗ trợ thể thức văn bản hành chính Nghị định 30, LaTeX & MathType",
            "Hoạt động ngoại tuyến, phân phối gói AppImage chính thức cho Linux",
            "Miễn phí cho người dùng cá nhân (mở trực tiếp .docx, .xlsx, .pptx)",
        ],
        cons: &["Cần kích hoạt miễn phí cho 1 máy từ trang chính thức"],
        licence_note: "Miễn phí cá nhân; bản doanh nghiệp theo điều khoản CHITUP.",
        website: "https://chitup.com/",
        flathub_id: None,
        size_mb: 320,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::ExternalWebsite {
            url: "https://apps.vietnamlinuxfamily.net/",
        },
    },
    AppEntry {
        id: "wps-office",
        name: "WPS Office",
        category: AppCategory::Office,
        icon_name: "x-office-spreadsheet",
        summary: "Bộ văn phòng gọn nhẹ, giống Microsoft Office",
        pros: &[
            "Giao diện gần giống Microsoft Office nhất",
            "Nhẹ, mở nhanh trên máy cấu hình thấp",
            "Có sẵn trình đọc và chỉnh sửa PDF",
        ],
        cons: &[
            "Mã nguồn đóng",
            "Bản Linux qua Flathub do cộng đồng đóng gói lại",
        ],
        licence_note: "Mã nguồn đóng; điều khoản dùng trong doanh nghiệp theo quy định Kingsoft.",
        website: "https://www.wps.com/",
        flathub_id: Some("com.wps.Office"),
        size_mb: 1100,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "com.wps.Office",
        },
    },
    AppEntry {
        id: "libreoffice",
        name: "LibreOffice",
        category: AppCategory::Office,
        icon_name: "libreoffice-writer",
        summary: "Bộ văn phòng mã nguồn mở đầy đủ nhất",
        pros: &[
            "Đầy đủ Writer, Calc, Impress, Draw, Base, Math",
            "Giao diện và kiểm tra chính tả tiếng Việt đầy đủ",
            "Miễn phí, mã nguồn mở, cập nhật đều cùng Debian",
        ],
        cons: &[
            "Giao diện khác Microsoft Office",
            "Tệp .docx phức tạp có thể lệch định dạng nhẹ",
        ],
        licence_note: "Mã nguồn mở, dùng miễn phí cho cả cá nhân và công ty.",
        website: "https://www.libreoffice.org/",
        flathub_id: Some("org.libreoffice.LibreOffice"),
        size_mb: 420,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &[
                "libreoffice-writer",
                "libreoffice-calc",
                "libreoffice-impress",
                "libreoffice-gtk3",
                "libreoffice-l10n-vi",
            ],
            check_pkgs: &["libreoffice-writer"],
        },
    },
    // --- 2. Trình duyệt web ---
    AppEntry {
        id: "google-chrome",
        name: "Google Chrome",
        category: AppCategory::Browsers,
        icon_name: "web-browser",
        summary: "Trình duyệt chính thức của Google (.deb gốc)",
        pros: &[
            "Đồng bộ dấu trang, mật khẩu với tài khoản Google",
            "Tương thích đầy đủ cổng dịch vụ công, ngân hàng và chữ ký số",
            "Tự thêm kho cập nhật chính thức của Google",
        ],
        cons: &["Tốn RAM hơn khi mở nhiều tab", "Mã nguồn đóng"],
        licence_note: "Miễn phí, mã nguồn đóng theo điều khoản Google.",
        website: "https://www.google.com/chrome/",
        flathub_id: Some("com.google.Chrome"),
        size_mb: 340,
        featured: true,
        recommended: true,
        default_selected: true,
        source: InstallSource::DirectDeb {
            url: "https://dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb",
            check_pkgs: &["google-chrome-stable"],
            remove_pkgs: &["google-chrome-stable"],
        },
    },
    AppEntry {
        id: "coccoc",
        name: "Cốc Cốc",
        category: AppCategory::Browsers,
        icon_name: "web-browser",
        summary: "Trình duyệt Việt Nam hỗ trợ tải video và chặn quảng cáo sẵn",
        pros: &[
            "Tải video, nhạc từ trang web chỉ một cú bấm",
            "Chặn quảng cáo có sẵn",
            "Giao diện và từ điển Anh-Việt tích hợp",
        ],
        cons: &["Bản Linux đóng gói dạng .deb riêng", "Mã nguồn đóng"],
        licence_note: "Miễn phí, mã nguồn đóng theo điều khoản Cốc Cốc.",
        website: "https://coccoc.com/",
        flathub_id: None,
        size_mb: 450,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::DirectDeb {
            url: "https://files.coccoc.com/browser/coccoc-browser-stable_amd64.deb",
            check_pkgs: &["coccoc-browser-stable"],
            remove_pkgs: &["coccoc-browser-stable"],
        },
    },
    AppEntry {
        id: "firefox",
        name: "Firefox ESR",
        category: AppCategory::Browsers,
        icon_name: "firefox-esr",
        summary: "Trình duyệt mã nguồn mở cài sẵn trong CaramOS",
        pros: &[
            "Có sẵn cùng hệ thống, nhận bản vá bảo mật đều đặn từ Debian",
            "Nhẹ, tôn trọng quyền riêng tư",
        ],
        cons: &["Một vài trang nội bộ chỉ tối ưu cho nhân Chromium"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://www.mozilla.org/firefox/",
        flathub_id: Some("org.mozilla.firefox"),
        size_mb: 250,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Preinstalled {
            check_pkgs: &["firefox-esr", "firefox"],
        },
    },
    AppEntry {
        id: "microsoft-edge",
        name: "Microsoft Edge",
        category: AppCategory::Browsers,
        icon_name: "web-browser",
        summary: "Trình duyệt của Microsoft, đồng bộ tài khoản Microsoft 365",
        pros: &[
            "Đồng bộ tốt với Outlook, OneDrive và tài khoản công việc",
            "Có chế độ đọc PDF và dịch trang tích hợp",
        ],
        cons: &["Nhiều gợi ý dịch vụ Microsoft", "Mã nguồn đóng"],
        licence_note: "Miễn phí, mã nguồn đóng theo điều khoản Microsoft.",
        website: "https://www.microsoft.com/edge",
        flathub_id: Some("com.microsoft.Edge"),
        size_mb: 520,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "com.microsoft.Edge",
        },
    },
    AppEntry {
        id: "brave",
        name: "Brave",
        category: AppCategory::Browsers,
        icon_name: "web-browser",
        summary: "Trình duyệt chặn quảng cáo và trình theo dõi ngay khi cài",
        pros: &[
            "Chặn quảng cáo và theo dõi mặc định",
            "Dùng chung kho tiện ích mở rộng với Chrome",
        ],
        cons: &["Một số trang cần tắt khiên chặn mới hiển thị đúng"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://brave.com/",
        flathub_id: Some("com.brave.Browser"),
        size_mb: 420,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "com.brave.Browser",
        },
    },
    // --- 3. Liên lạc và họp trực tuyến ---
    AppEntry {
        id: "zalo-full",
        name: "Zalo",
        category: AppCategory::ChatAndMeetings,
        icon_name: "internet-chat",
        summary: "Nhắn tin, gọi thoại, gọi video không cần Wine (bản VNLF)",
        pros: &[
            "Gọi thoại, gọi video, chia sẻ màn hình mượt mà",
            "Tương thích hoàn toàn bộ gõ Fcitx5 Lotus trên CaramOS",
        ],
        cons: &["Bản Linux do cộng đồng VNLF đóng gói"],
        licence_note: "Miễn phí, mã nguồn đóng theo điều khoản Zalo.",
        website: "https://github.com/VN-Linux-Family/Zalo-for-linux",
        flathub_id: None,
        size_mb: 170,
        featured: true,
        recommended: true,
        default_selected: true,
        source: InstallSource::GithubAppImage {
            repo: "VN-Linux-Family/Zalo-for-linux",
            binary_name: "zalo-desktop",
            desktop_name: "Zalo",
            categories: "Network;InstantMessaging;Chat;",
        },
    },
    AppEntry {
        id: "telegram",
        name: "Telegram",
        category: AppCategory::ChatAndMeetings,
        icon_name: "internet-chat",
        summary: "Nhắn tin nhanh, nhóm lớn và gửi tệp tới 2 GB",
        pros: &[
            "Nhẹ, đồng bộ tức thì giữa máy tính và điện thoại",
            "Gửi tệp dung lượng lớn ổn định",
        ],
        cons: &["Cuộc trò chuyện thường không bật mã hóa đầu cuối mặc định"],
        licence_note: "Ứng dụng mã nguồn mở, dùng miễn phí.",
        website: "https://telegram.org/",
        flathub_id: Some("org.telegram.desktop"),
        size_mb: 200,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "org.telegram.desktop",
        },
    },
    AppEntry {
        id: "zoom",
        name: "Zoom",
        category: AppCategory::ChatAndMeetings,
        icon_name: "camera-video",
        summary: "Họp và học trực tuyến phổ biến",
        pros: &[
            "Trường học và doanh nghiệp sử dụng rộng rãi",
            "Chia sẻ màn hình và phòng thảo luận đầy đủ",
        ],
        cons: &["Mã nguồn đóng", "Gói cài đặt khá lớn"],
        licence_note: "Miễn phí có giới hạn thời lượng theo điều khoản Zoom.",
        website: "https://zoom.us/",
        flathub_id: Some("us.zoom.Zoom"),
        size_mb: 800,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "us.zoom.Zoom",
        },
    },
    AppEntry {
        id: "teams",
        name: "Teams for Linux",
        category: AppCategory::ChatAndMeetings,
        icon_name: "internet-chat",
        summary: "Dùng Microsoft Teams trên Linux",
        pros: &[
            "Tham gia họp và nhắn tin Teams của công ty, trường học",
            "Có thông báo desktop và chia sẻ màn hình",
        ],
        cons: &["Ứng dụng cộng đồng mã nguồn mở, không do Microsoft phát hành"],
        licence_note: "Ứng dụng mã nguồn mở; tài khoản Teams theo điều khoản Microsoft.",
        website: "https://github.com/IsmaelMartinez/teams-for-linux",
        flathub_id: Some("com.github.IsmaelMartinez.teams_for_linux"),
        size_mb: 300,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "com.github.IsmaelMartinez.teams_for_linux",
        },
    },
    AppEntry {
        id: "discord",
        name: "Discord",
        category: AppCategory::ChatAndMeetings,
        icon_name: "internet-chat",
        summary: "Trò chuyện thoại, cộng đồng học tập và công nghệ",
        pros: &[
            "Kênh thoại chất lượng ổn định",
            "Tự cập nhật gọn qua Flathub",
        ],
        cons: &["Tốn RAM mức trung bình", "Mã nguồn đóng"],
        licence_note: "Miễn phí, mã nguồn đóng theo điều khoản Discord.",
        website: "https://discord.com/",
        flathub_id: Some("com.discordapp.Discord"),
        size_mb: 300,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "com.discordapp.Discord",
        },
    },
    // --- 4. Tiện ích thường dùng ---
    AppEntry {
        id: "ms-fonts",
        name: "Phông chữ Microsoft gốc",
        category: AppCategory::EverydayTools,
        icon_name: "font-x-generic",
        summary: "Bộ phông Times New Roman, Arial, Verdana, Georgia chính gốc",
        pros: &[
            "Văn bản hành chính .docx dùng Times New Roman hiển thị chuẩn 100%",
            "Tự động chấp nhận điều khoản EULA và cập nhật bộ đệm phông chữ",
        ],
        cons: &["Tải các tệp phông chữ từ SourceForge trong lúc cài"],
        licence_note: "Miễn phí theo giấy phép phân phối phông chữ cốt lõi của Microsoft.",
        website: "https://packages.debian.org/trixie/ttf-mscorefonts-installer",
        flathub_id: None,
        size_mb: 30,
        featured: true,
        recommended: true,
        default_selected: true,
        source: InstallSource::Apt {
            packages: &["ttf-mscorefonts-installer"],
            check_pkgs: &["ttf-mscorefonts-installer"],
        },
    },
    AppEntry {
        id: "thunderbird",
        name: "Thunderbird",
        category: AppCategory::EverydayTools,
        icon_name: "mail-client",
        summary: "Đọc thư Gmail, Outlook và quản lý lịch ngay trên máy",
        pros: &[
            "Gom nhiều hộp thư vào một chỗ",
            "Có sẵn tiếng Việt và tích hợp lịch, danh bạ",
        ],
        cons: &["Không cần thiết nếu bạn chỉ đọc thư trên trình duyệt"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://www.thunderbird.net/",
        flathub_id: Some("org.mozilla.Thunderbird"),
        size_mb: 150,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["thunderbird", "thunderbird-l10n-vi"],
            check_pkgs: &["thunderbird"],
        },
    },
    AppEntry {
        id: "rustdesk",
        name: "RustDesk",
        category: AppCategory::EverydayTools,
        icon_name: "preferences-desktop-remote-desktop",
        summary: "Điều khiển máy tính từ xa mã nguồn mở, thay UltraViewer",
        pros: &[
            "Nhờ người thân hoặc kỹ thuật hỗ trợ từ xa không giới hạn phiên",
            "Viết bằng Rust, miễn phí và mã nguồn mở",
        ],
        cons: &["Người hỗ trợ cũng cần cài RustDesk"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://rustdesk.com/",
        flathub_id: Some("com.rustdesk.RustDesk"),
        size_mb: 70,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "com.rustdesk.RustDesk",
        },
    },
    AppEntry {
        id: "obsidian",
        name: "Obsidian",
        category: AppCategory::EverydayTools,
        icon_name: "accessories-text-editor",
        summary: "Ghi chú cá nhân lưu tệp Markdown trực tiếp trên máy",
        pros: &[
            "Dùng hoàn toàn ngoại tuyến, dữ liệu thuộc về bạn",
            "Liên kết ghi chú và tìm kiếm tức thì",
        ],
        cons: &["Mã nguồn đóng", "Đồng bộ đám mây chính hãng có phí"],
        licence_note: "Miễn phí cho cá nhân và thương mại theo điều khoản Obsidian.",
        website: "https://obsidian.md/",
        flathub_id: Some("md.obsidian.Obsidian"),
        size_mb: 670,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "md.obsidian.Obsidian",
        },
    },
    AppEntry {
        id: "vn-digital-signature",
        name: "Chữ ký số & USB Token VN",
        category: AppCategory::EverydayTools,
        icon_name: "security-high",
        summary: "Bộ dịch vụ pcscd/OpenSC PKCS#11 cho USB Token ký số & dịch vụ công VN",
        pros: &[
            "Hỗ trợ Feitian ePass2003, VNPT-CA, Viettel-CA, BKAV-CA, Gemalto, SafeNet",
            "Tự bật pcscd & tự đăng ký mô-đun PKCS#11 vào hồ sơ Firefox ESR",
            "Nhẹ (~12 MB), cài trực tiếp từ kho Debian 13 chính thức",
        ],
        cons: &["Cần cắm USB Token vật lý và nhập mã PIN khi ký văn bản/hóa đơn"],
        licence_note: "Mã nguồn mở (LGPL/BSD), dùng miễn phí.",
        website: "https://github.com/OpenSC/OpenSC",
        flathub_id: None,
        size_mb: 12,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &[
                "pcscd",
                "libccid",
                "opensc",
                "opensc-pkcs11",
                "libnss3-tools",
            ],
            check_pkgs: &["pcscd", "opensc-pkcs11"],
        },
    },
    AppEntry {
        id: "openconnect",
        name: "OpenConnect VPN",
        category: AppCategory::EverydayTools,
        icon_name: "network-vpn",
        summary: "Kết nối VPN Cisco AnyConnect, GlobalProtect, Fortinet của cơ quan",
        pros: &[
            "Tích hợp thẳng vào Cài đặt mạng và Control Center",
            "Vào được cổng thông tin nội bộ cơ quan, trường học",
        ],
        cons: &["Cần địa chỉ máy chủ VPN và tài khoản do cơ quan cấp"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://www.infradead.org/openconnect/",
        flathub_id: None,
        size_mb: 11,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["openconnect", "network-manager-openconnect-gnome"],
            check_pkgs: &["network-manager-openconnect-gnome"],
        },
    },
    // --- 5. Phim, nhạc, ảnh và thiết kế ---
    AppEntry {
        id: "vlc",
        name: "VLC",
        category: AppCategory::MediaAndDesign,
        icon_name: "multimedia-video-player",
        summary: "Xem phim, nghe nhạc mọi định dạng không cần cài codec",
        pros: &[
            "Mở gần như mọi tệp phim, nhạc và phụ đề tiếng Việt",
            "Nhẹ, cài trực tiếp từ kho Debian",
        ],
        cons: &["Giao diện cổ điển đơn giản"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://www.videolan.org/vlc/",
        flathub_id: Some("org.videolan.VLC"),
        size_mb: 80,
        featured: true,
        recommended: true,
        default_selected: true,
        source: InstallSource::Apt {
            packages: &["vlc"],
            check_pkgs: &["vlc"],
        },
    },
    AppEntry {
        id: "obs-studio",
        name: "OBS Studio",
        category: AppCategory::MediaAndDesign,
        icon_name: "camera-video",
        summary: "Quay màn hình bài giảng và phát trực tiếp chất lượng cao",
        pros: &[
            "Quay bài giảng mượt với PipeWire",
            "Livestream YouTube, Facebook",
        ],
        cons: &["Nhiều tùy chỉnh, cần làm quen ban đầu"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://obsproject.com/",
        flathub_id: Some("com.obsproject.Studio"),
        size_mb: 160,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["obs-studio"],
            check_pkgs: &["obs-studio"],
        },
    },
    AppEntry {
        id: "gimp",
        name: "GIMP",
        category: AppCategory::MediaAndDesign,
        icon_name: "applications-graphics",
        summary: "Chỉnh sửa ảnh chuyên sâu thay thế Photoshop",
        pros: &[
            "Đầy đủ layer, mặt nạ, bộ lọc và xuất PSD",
            "Miễn phí, mã nguồn mở",
        ],
        cons: &["Bố cục công cụ khác Photoshop"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://www.gimp.org/",
        flathub_id: Some("org.gimp.GIMP"),
        size_mb: 450,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "org.gimp.GIMP",
        },
    },
    AppEntry {
        id: "spotify",
        name: "Spotify",
        category: AppCategory::MediaAndDesign,
        icon_name: "audio-x-generic",
        summary: "Nghe nhạc và podcast trực tuyến",
        pros: &[
            "Đồng bộ danh sách nhạc với điện thoại",
            "Chạy ổn định qua gói Flathub",
        ],
        cons: &["Cần tài khoản Spotify và kết nối Internet"],
        licence_note: "Miễn phí có quảng cáo, mã nguồn đóng theo điều khoản Spotify.",
        website: "https://www.spotify.com/",
        flathub_id: Some("com.spotify.Client"),
        size_mb: 390,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "com.spotify.Client",
        },
    },
    AppEntry {
        id: "kdenlive",
        name: "Kdenlive",
        category: AppCategory::MediaAndDesign,
        icon_name: "applications-multimedia",
        summary: "Dựng video: cắt ghép, thêm chữ, nhạc nền và hiệu ứng",
        pros: &[
            "Biên tập bài giảng từ video quay bằng OBS Studio",
            "Miễn phí, không gắn watermark",
        ],
        cons: &["Cần máy đủ mạnh khi xuất video dài"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://kdenlive.org/",
        flathub_id: Some("org.kde.kdenlive"),
        size_mb: 1100,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "org.kde.kdenlive",
        },
    },
    AppEntry {
        id: "inkscape",
        name: "Inkscape",
        category: AppCategory::MediaAndDesign,
        icon_name: "applications-graphics",
        summary: "Vẽ hình vector: logo, áp phích và sơ đồ bài giảng",
        pros: &[
            "Thay thế Illustrator, xuất PDF, PNG, SVG sắc nét",
            "Miễn phí, mã nguồn mở",
        ],
        cons: &["Tệp .ai phức tạp có thể lệch chi tiết nhỏ"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://inkscape.org/",
        flathub_id: Some("org.inkscape.Inkscape"),
        size_mb: 840,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "org.inkscape.Inkscape",
        },
    },
    // --- 6. Giáo dục và học tập ---
    AppEntry {
        id: "gcompris",
        name: "GCompris",
        category: AppCategory::Education,
        icon_name: "applications-education",
        summary: "Hơn 180 trò chơi học tập cho bé từ 2 đến 10 tuổi",
        pros: &[
            "Tập dùng chuột, bàn phím cho tiết Tin học tiểu học",
            "Toán, đọc, khoa học, địa lý qua trò chơi trực quan",
        ],
        cons: &["Một số trò chơi dùng tiếng Anh"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://gcompris.net/",
        flathub_id: Some("org.kde.gcompris"),
        size_mb: 98,
        featured: true,
        recommended: true,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["gcompris-qt"],
            check_pkgs: &["gcompris-qt"],
        },
    },
    AppEntry {
        id: "turbowarp",
        name: "Scratch 3 (TurboWarp)",
        category: AppCategory::Education,
        icon_name: "applications-development",
        summary: "Lập trình kéo thả Scratch 3 ngoại tuyến có tiếng Việt",
        pros: &[
            "Mở và lưu tệp .sb3 như Scratch trên web mà không cần mạng",
            "Có giao diện tiếng Việt",
        ],
        cons: &["Lần đầu tải bộ chạy Flatpak"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://turbowarp.org/",
        flathub_id: Some("org.turbowarp.TurboWarp"),
        size_mb: 400,
        featured: true,
        recommended: true,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "org.turbowarp.TurboWarp",
        },
    },
    AppEntry {
        id: "geogebra",
        name: "GeoGebra",
        category: AppCategory::Education,
        icon_name: "accessories-calculator",
        summary: "Hình học, đồ thị hàm số và đại số động cho môn Toán",
        pros: &[
            "Có tiếng Việt, mở được tệp .ggb",
            "Kéo thả hình học trực quan",
        ],
        cons: &["Miễn phí học tập, không phải mã nguồn mở"],
        licence_note: "Miễn phí cho học tập và sử dụng phi thương mại.",
        website: "https://www.geogebra.org/",
        flathub_id: Some("org.geogebra.GeoGebra"),
        size_mb: 350,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Flatpak {
            app_id: "org.geogebra.GeoGebra",
        },
    },
    AppEntry {
        id: "tuxpaint",
        name: "Tux Paint",
        category: AppCategory::Education,
        icon_name: "applications-graphics",
        summary: "Vẽ tranh cho học sinh tiểu học, có con dấu và giao diện tiếng Việt",
        pros: &[
            "Dễ dùng hơn Paint, rất hợp học sinh nhỏ",
            "Có giao diện tiếng Việt",
        ],
        cons: &["Không có lớp vẽ nâng cao"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://tuxpaint.org/",
        flathub_id: Some("org.tuxpaint.Tuxpaint"),
        size_mb: 276,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["tuxpaint"],
            check_pkgs: &["tuxpaint"],
        },
    },
    AppEntry {
        id: "kolourpaint",
        name: "KolourPaint",
        category: AppCategory::Education,
        icon_name: "applications-graphics",
        summary: "Vẽ và sửa ảnh đơn giản giống Paint trên Windows",
        pros: &["Công cụ quen thuộc cho bài vẽ Tin học", "Nhẹ, mở tức thì"],
        cons: &["Kéo theo một số thư viện KDE"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://apps.kde.org/kolourpaint/",
        flathub_id: Some("org.kde.kolourpaint"),
        size_mb: 82,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["kolourpaint"],
            check_pkgs: &["kolourpaint"],
        },
    },
    AppEntry {
        id: "kturtle",
        name: "KTurtle (Logo Rùa)",
        category: AppCategory::Education,
        icon_name: "applications-education",
        summary: "Học tư duy lập trình cơ bản bằng ngôn ngữ rùa Logo",
        pros: &[
            "Trực quan cho bài học điều khiển Rùa vẽ hình ở bậc Tiểu học & THCS",
            "Nhẹ, chạy hoàn toàn ngoại tuyến",
        ],
        cons: &["Dành cho bài học nhập môn"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://apps.kde.org/kturtle/",
        flathub_id: Some("org.kde.kturtle"),
        size_mb: 45,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["kturtle"],
            check_pkgs: &["kturtle"],
        },
    },
    AppEntry {
        id: "klavaro",
        name: "Klavaro",
        category: AppCategory::Education,
        icon_name: "input-keyboard",
        summary: "Luyện gõ bàn phím 10 ngón có bài tập tiếng Việt",
        pros: &[
            "Rất nhẹ, chạy tốt trên máy cũ",
            "Có bài tập với văn bản tiếng Việt",
        ],
        cons: &["Giao diện tiếng Anh"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://klavaro.sourceforge.io/",
        flathub_id: Some("net.sourceforge.Klavaro"),
        size_mb: 4,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["klavaro"],
            check_pkgs: &["klavaro"],
        },
    },
    AppEntry {
        id: "thonny",
        name: "Thonny",
        category: AppCategory::Education,
        icon_name: "applications-development",
        summary: "Viết Python trực quan cho học sinh THCS, THPT",
        pros: &[
            "Chạy từng dòng để xem biến thay đổi",
            "Gọn nhẹ, mở lên là lập trình được ngay",
        ],
        cons: &["Giao diện tiếng Anh"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://thonny.org/",
        flathub_id: Some("org.thonny.Thonny"),
        size_mb: 88,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["thonny"],
            check_pkgs: &["thonny"],
        },
    },
    AppEntry {
        id: "stellarium",
        name: "Stellarium",
        category: AppCategory::Education,
        icon_name: "applications-science",
        summary: "Bầu trời sao 3D cho môn Khoa học tự nhiên và Địa lý",
        pros: &["Giao diện tiếng Việt, mô phỏng chòm sao và nhật thực sống động"],
        cons: &["Dung lượng khoảng 575 MB, cần đồ họa OpenGL cơ bản"],
        licence_note: "Mã nguồn mở, dùng miễn phí.",
        website: "https://stellarium.org/",
        flathub_id: Some("org.stellarium.Stellarium"),
        size_mb: 575,
        featured: false,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["stellarium"],
            check_pkgs: &["stellarium"],
        },
    },
    AppEntry {
        id: "veyon",
        name: "Veyon (Quản lý phòng máy)",
        category: AppCategory::Education,
        icon_name: "computer",
        summary: "Giám sát, chiếu màn hình và điều khiển phòng máy trường học qua mạng LAN",
        pros: &[
            "Cài sẵn từ kho Debian 13, hoạt động ổn định trong phòng tin học",
            "Hỗ trợ giám sát màn hình, phát bài giảng và khóa máy học sinh",
        ],
        cons: &["Cần thiết lập khóa xác thực giữa máy giáo viên và máy học sinh"],
        licence_note: "Mã nguồn mở (GPL-2.0+), dùng miễn phí cho trường học.",
        website: "https://veyon.io/",
        flathub_id: None,
        size_mb: 45,
        featured: true,
        recommended: false,
        default_selected: false,
        source: InstallSource::Apt {
            packages: &["veyon-master", "veyon-service"],
            check_pkgs: &["veyon-master"],
        },
    },
];

pub fn find_catalog_app_by_flathub_id(flathub_id: &str) -> Option<&'static AppEntry> {
    CARAMOS_APP_CATALOG.iter().find(|entry| {
        entry.flathub_id == Some(flathub_id)
            || matches!(entry.source, InstallSource::Flatpak { app_id } if app_id == flathub_id)
    })
}

pub fn format_size_mb(size_mb: u32) -> String {
    if size_mb >= 1000 {
        let gb = f64::from(size_mb) / 1000.0;
        format!("{:.1} GB", gb).replace('.', ",")
    } else {
        format!("{} MB", size_mb)
    }
}

// ============================================================================
// 5. PHÂN TÍCH LIÊN KẾT SÂU `caramos-app://install/<Flathub-id>` & FLATHUB API
// ============================================================================

#[derive(Debug, Clone, Deserialize)]
pub struct FlathubAppMeta {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub developer_name: Option<String>,
    #[serde(default)]
    pub project_license: Option<String>,
    #[serde(default)]
    pub urls: HashMap<String, String>,
}

pub fn parse_install_link(raw: &str) -> Result<String, CaramDesktopError> {
    let trimmed = raw.trim();
    let rest = trimmed.strip_prefix(CARAMOS_LINK_PREFIX).ok_or_else(|| {
        CaramDesktopError::InvalidInstallLink {
            raw: trimmed.to_string(),
        }
    })?;
    let app_id = rest
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');

    let segments: Vec<&str> = app_id.split('.').collect();
    let valid_len = !app_id.is_empty() && app_id.len() <= 160 && segments.len() >= 3;
    let valid_segments = segments.iter().all(|seg| {
        !seg.is_empty()
            && seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            && seg
                .chars()
                .next()
                .map(|c| c.is_ascii_alphabetic() || c == '_')
                .unwrap_or(false)
    });

    if valid_len && valid_segments {
        Ok(app_id.to_string())
    } else {
        Err(CaramDesktopError::InvalidInstallLink {
            raw: trimmed.to_string(),
        })
    }
}

pub fn fetch_flathub_app_meta(app_id: &str) -> Result<FlathubAppMeta, CaramDesktopError> {
    let url = format!("https://flathub.org/api/v2/appstream/{}", app_id);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(25))
        .build();

    let resp = match agent
        .get(&url)
        .set(
            "User-Agent",
            &format!("caramos-app-center/{}", read_caramos_version()),
        )
        .set("Accept", "application/json")
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => {
            return Err(CaramDesktopError::FlathubNotFound {
                app_id: app_id.to_string(),
            });
        }
        Err(e) => {
            return Err(CaramDesktopError::Network {
                url,
                reason: e.to_string(),
            });
        }
    };

    resp.into_json::<FlathubAppMeta>()
        .map_err(|e| CaramDesktopError::Network {
            url,
            reason: format!("Phản hồi JSON Flathub không hợp lệ: {}", e),
        })
}

// ============================================================================
// 6. KIỂM ĐỊNH GÓI HÀNG LOẠT, VÙNG ĐỆM TẢI RIÊNG TƯ & THỰC THI ĐẶC QUYỀN
// ============================================================================

pub fn snapshot_installed_debs() -> HashSet<String> {
    let Ok(out) = Command::new("dpkg-query")
        .args(["-W", "-f=${Package}\t${Status}\n"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return HashSet::new();
    };
    if !out.status.success() {
        return HashSet::new();
    }

    let text = String::from_utf8_lossy(&out.stdout);
    let mut set = HashSet::new();
    for line in text.lines() {
        if let Some((pkg, status)) = line.split_once('\t') {
            if status.contains("install ok installed") {
                set.insert(pkg.trim().to_string());
            }
        }
    }
    set
}

pub fn snapshot_installed_flatpaks() -> HashSet<String> {
    let Ok(out) = Command::new("flatpak")
        .args(["list", "--app", "--columns=application"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return HashSet::new();
    };
    if !out.status.success() {
        return HashSet::new();
    }

    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub fn detect_installed_catalog_ids() -> HashSet<String> {
    let debs = snapshot_installed_debs();
    let flatpaks = snapshot_installed_flatpaks();
    let mut installed = HashSet::new();

    for entry in CARAMOS_APP_CATALOG {
        let is_present = match entry.source {
            InstallSource::Preinstalled { check_pkgs }
            | InstallSource::Apt { check_pkgs, .. }
            | InstallSource::GithubDeb { check_pkgs, .. }
            | InstallSource::DirectDeb { check_pkgs, .. } => {
                check_pkgs.iter().any(|p| debs.contains(*p))
            }
            InstallSource::Flatpak { app_id } => flatpaks.contains(app_id),
            InstallSource::GithubAppImage { binary_name, .. } => {
                is_github_appimage_installed(entry.id, binary_name)
            }
            InstallSource::ExternalWebsite { .. } => false,
        };
        if is_present {
            installed.insert(entry.id.to_string());
        }
    }
    installed
}

pub fn is_deb_pkg_installed(pkg: &str) -> bool {
    Command::new("dpkg-query")
        .args(["-W", "-f=${Status}", pkg])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout).contains("install ok installed")
        })
        .unwrap_or(false)
}

pub fn is_flatpak_installed(app_id: &str) -> bool {
    Command::new("flatpak")
        .args(["info", app_id])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Tạo thư mục vùng đệm tải riêng theo từng UID trong `/run/user/$UID/caramos-staging-$UID`
/// (chống tấn công tranh chấp symlink trong `/tmp` trên máy nhiều người dùng).
pub fn private_download_dir() -> Result<PathBuf, CaramDesktopError> {
    let base = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let uid = Command::new("id")
        .arg("-u")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or_else(|| "user".to_string());
    let dir = base.join(format!("caramos-staging-{}", uid));
    fs::create_dir_all(&dir).map_err(|e| CaramDesktopError::Io {
        context: format!("Tạo thư mục tải tạm '{}'", dir.display()),
        source: e,
    })?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o755));
    }
    Ok(dir)
}

pub fn validate_apt_target(arg: &str) -> Result<(), CaramDesktopError> {
    if arg.is_empty()
        || arg.len() > 220
        || arg.contains("..")
        || arg.contains('\0')
        || arg.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(CaramDesktopError::InvalidTarget {
            arg: arg.to_string(),
            reason: "Độ dài không hợp lệ hoặc chứa ký tự nguy hiểm / leo thang đường dẫn",
        });
    }

    if arg.starts_with('/') {
        let in_allowed_prefix = |s: &str| {
            s.ends_with(".deb")
                && (s.starts_with("/tmp/caramos-")
                    || (s.starts_with("/run/user/") && s.contains("/caramos-"))
                    || s.starts_with("/var/cache/caramos-debs/"))
        };
        if !in_allowed_prefix(arg) {
            return Err(CaramDesktopError::InvalidTarget {
                arg: arg.to_string(),
                reason: "Đường dẫn tệp .deb cục bộ không nằm trong vùng đệm CaramOS hợp lệ",
            });
        }
        let is_regular_file = fs::symlink_metadata(arg)
            .map(|m| m.file_type().is_file())
            .unwrap_or(false);
        if !is_regular_file {
            return Err(CaramDesktopError::InvalidTarget {
                arg: arg.to_string(),
                reason: "Tệp .deb cục bộ không tồn tại hoặc là symlink bị từ chối",
            });
        }
        let canon = fs::canonicalize(arg).map_err(|_| CaramDesktopError::InvalidTarget {
            arg: arg.to_string(),
            reason: "Không thể xác minh đường dẫn chuẩn hóa của tệp .deb",
        })?;
        let canon_str = canon.to_string_lossy();
        return if in_allowed_prefix(&canon_str) {
            Ok(())
        } else {
            Err(CaramDesktopError::InvalidTarget {
                arg: arg.to_string(),
                reason: "Đường dẫn thực của tệp .deb nằm ngoài vùng đệm CaramOS hợp lệ",
            })
        };
    }

    // Cho phép tùy chọn hậu tố kiến trúc multiarch như `pkg:i386`, `pkg:amd64`
    let (pkg_part, arch_part) = match arg.split_once(':') {
        Some((p, a)) => (p, Some(a)),
        None => (arg, None),
    };
    let valid_pkg_name = pkg_part
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '.' | '+'))
        && pkg_part
            .chars()
            .next()
            .map(|c| c.is_ascii_alphanumeric())
            .unwrap_or(false);
    let valid_arch = arch_part.is_none_or(|a| {
        !a.is_empty()
            && a.len() <= 16
            && a.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    });

    if valid_pkg_name && valid_arch {
        Ok(())
    } else {
        Err(CaramDesktopError::InvalidTarget {
            arg: arg.to_string(),
            reason: "Tên gói Debian chứa ký tự không hợp lệ",
        })
    }
}

fn summarize_stderr(stderr_bytes: &[u8], fallback: &str) -> String {
    let text = String::from_utf8_lossy(stderr_bytes);
    let tail: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .rev()
        .take(5)
        .collect();
    if tail.is_empty() {
        fallback.to_string()
    } else {
        tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
    }
}

fn preseed_mscorefonts_eula() {
    if let Ok(mut child) = Command::new("debconf-set-selections")
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(
                b"ttf-mscorefonts-installer msttcorefonts/accepted-mscorefonts-eula select true\n",
            );
            drop(stdin);
        }
        let _ = child.wait();
    }
}

const DEBIAN_DEFAULT_SOURCES: &str = "\
deb http://deb.debian.org/debian trixie main contrib non-free non-free-firmware
deb http://deb.debian.org/debian trixie-updates main contrib non-free non-free-firmware
deb http://security.debian.org/debian-security trixie-security main contrib non-free non-free-firmware
";

const REQUIRED_DEBIAN_COMPONENTS: &[&str] = &["main", "contrib", "non-free", "non-free-firmware"];

/// Đảm bảo các dòng kho Debian trong `/etc/apt/sources.list` có đủ `main contrib non-free non-free-firmware`
/// và vô hiệu hóa dòng `deb cdrom:` (ngăn lỗi thiếu `ttf-mscorefonts-installer` / `nvidia-driver` sau khi cài Calamares).
pub fn patch_debian_sources_list(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().saturating_add(128));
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
        let (code_part, comment_part) = match trimmed.split_once('#') {
            Some((code, cmt)) => (code.trim_end(), Some(cmt)),
            None => (trimmed, None),
        };
        let tokens: Vec<&str> = code_part.split_whitespace().collect();
        // Bỏ qua khối tùy chọn `[...]` nếu có ngay sau `deb` / `deb-src`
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
        let existing_comps: Vec<&str> = tokens.iter().skip(comp_start).copied().collect();
        let mut merged: Vec<&str> = tokens.clone();
        for &req in REQUIRED_DEBIAN_COMPONENTS {
            if !existing_comps.contains(&req) {
                merged.push(req);
            }
        }
        out.push_str(&merged.join(" "));
        if let Some(cmt) = comment_part {
            out.push_str(" #");
            out.push_str(cmt);
        }
        out.push('\n');
    }
    out
}

/// Đảm bảo tệp nguồn Deb822 (`/etc/apt/sources.list.d/debian.sources`) bật đủ `contrib non-free non-free-firmware`.
pub fn patch_debian_deb822_sources(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().saturating_add(64));
    for line in raw.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Components:") {
            let mut comps: Vec<&str> = rest.split_whitespace().collect();
            for &req in REQUIRED_DEBIAN_COMPONENTS {
                if !comps.contains(&req) {
                    comps.push(req);
                }
            }
            out.push_str("Components: ");
            out.push_str(&comps.join(" "));
            out.push('\n');
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

pub fn ensure_debian_contrib_nonfree_sources() {
    let deb822 = Path::new("/etc/apt/sources.list.d/debian.sources");
    let has_deb822 = deb822.is_file();
    if has_deb822 {
        if let Ok(raw) = fs::read_to_string(deb822) {
            let patched = patch_debian_deb822_sources(&raw);
            if patched != raw {
                let _ = fs::write(deb822, patched.as_bytes());
            }
        }
    }

    let list_path = Path::new("/etc/apt/sources.list");
    if let Ok(raw) = fs::read_to_string(list_path) {
        let patched = patch_debian_sources_list(&raw);
        let has_active_deb = patched.lines().any(|l| l.trim_start().starts_with("deb "));
        if !has_active_deb && !has_deb822 {
            let _ = fs::write(list_path, DEBIAN_DEFAULT_SOURCES.as_bytes());
        } else if patched != raw {
            let _ = fs::write(list_path, patched.as_bytes());
        }
    } else if !has_deb822 {
        let _ = fs::write(list_path, DEBIAN_DEFAULT_SOURCES.as_bytes());
    }
}

fn run_apt_get_update_once() {
    if let Ok(update_out) = Command::new("apt-get")
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(["-o", "DPkg::Lock::Timeout=120", "update"])
        .output()
    {
        if !update_out.status.success() {
            let hint =
                summarize_stderr(&update_out.stderr, "apt-get update gặp cảnh báo kho nguồn");
            eprintln!("[WARN] apt-get update: {}", hint);
        }
    }
}

fn run_apt_get_install_targets(targets: &[String]) -> Result<(), CaramDesktopError> {
    run_apt_get_install_targets_with_flags(targets, &[])
}

fn run_apt_get_install_targets_with_flags(
    targets: &[String],
    extra_flags: &[&str],
) -> Result<(), CaramDesktopError> {
    let mut cmd = Command::new("apt-get");
    cmd.env(
        "PATH",
        "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    )
    .env("DEBIAN_FRONTEND", "noninteractive")
    .args([
        "-o",
        "DPkg::Lock::Timeout=120",
        "install",
        "-y",
        "--no-install-recommends",
    ]);
    for fl in extra_flags {
        cmd.arg(fl);
    }
    for t in targets {
        cmd.arg(t);
    }

    let output = cmd.output().map_err(|e| CaramDesktopError::SpawnFailed {
        binary: "apt-get".to_string(),
        source: e,
    })?;
    if output.status.success() {
        if targets.iter().any(|t| t.contains("captdriver"))
            && Path::new("/usr/lib/printer-driver-captdriver/setup-printers").is_file()
        {
            let _ = Command::new("/usr/lib/printer-driver-captdriver/setup-printers").status();
        }
        let installed_printer_pkg = targets.iter().any(|t| {
            t.contains("printer-driver")
                || t.contains("hplip")
                || t.contains("foomatic")
                || t.contains("openprinting-ppds")
        });
        if installed_printer_pkg {
            let _ = Command::new("systemctl")
                .args(["start", "cups.service"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = Command::new("udevadm")
                .args([
                    "trigger",
                    "--action=add",
                    "--subsystem-match=usb",
                    "--attr-match=bInterfaceClass=07",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = Command::new("udevadm")
                .args(["trigger", "--action=add", "--subsystem-match=usbmisc"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let installed_smartcard_pkg = targets
            .iter()
            .any(|t| t == "pcscd" || t == "opensc-pkcs11" || t == "libccid");
        if installed_smartcard_pkg {
            let _ = Command::new("systemctl")
                .args(["enable", "--now", "pcscd.socket"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let _ = Command::new("systemctl")
                .args(["start", "pcscd.service"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        Ok(())
    } else {
        Err(CaramDesktopError::CommandFailed {
            action: "apt-get install".to_string(),
            detail: summarize_stderr(&output.stderr, "Cài đặt gói APT/.deb thất bại"),
        })
    }
}

pub fn run_privileged_apt_install(targets: &[String]) -> Result<(), CaramDesktopError> {
    if targets.is_empty() {
        return Ok(());
    }
    for t in targets {
        validate_apt_target(t)?;
    }

    ensure_debian_contrib_nonfree_sources();
    if targets.iter().any(|t| t == "ttf-mscorefonts-installer") {
        preseed_mscorefonts_eula();
    }

    run_apt_get_update_once();
    run_apt_get_install_targets(targets)
}

/// Cài đặt một tệp `.deb` cục bộ qua APT hỗ trợ đúng chế độ cài mới / cài đặt lại (`--reinstall`) / hạ cấp (`--allow-downgrades`).
pub fn run_privileged_deb_install(mode: &str, deb_path: &str) -> Result<(), CaramDesktopError> {
    if !deb_path.starts_with('/') {
        return Err(CaramDesktopError::InvalidTarget {
            arg: deb_path.to_string(),
            reason: "Đường dẫn tệp .deb cục bộ phải là đường dẫn tuyệt đối",
        });
    }
    validate_apt_target(deb_path)?;
    let extra_flags: &[&str] = match mode {
        "install" => &[],
        "reinstall" => &["--reinstall"],
        "downgrade" => &["--allow-downgrades"],
        other => {
            return Err(CaramDesktopError::InvalidTarget {
                arg: other.to_string(),
                reason: "Chế độ cài đặt .deb không hợp lệ (chỉ nhận install|reinstall|downgrade)",
            });
        }
    };
    ensure_debian_contrib_nonfree_sources();
    run_apt_get_update_once();
    run_apt_get_install_targets_with_flags(&[deb_path.to_string()], extra_flags)
}

/// Cài đặt nhiều nhóm ứng dụng APT/`.deb` trong MỘT phiên `pkexec` duy nhất:
/// thử cài gộp một lượt cho nhanh; nếu có gói lỗi, tự tách cài riêng từng ứng dụng để không kéo hỏng các ứng dụng khác.
pub fn run_privileged_apt_batch(groups: &[Vec<String>]) -> Result<(), CaramDesktopError> {
    if groups.is_empty() {
        return Ok(());
    }
    let mut all_targets: Vec<String> = Vec::new();
    for grp in groups {
        if grp.is_empty() {
            return Err(CaramDesktopError::InvalidTarget {
                arg: String::new(),
                reason: "Nhóm gói cài đặt rỗng",
            });
        }
        for t in grp {
            validate_apt_target(t)?;
            all_targets.push(t.clone());
        }
    }

    ensure_debian_contrib_nonfree_sources();
    if all_targets.iter().any(|t| t == "ttf-mscorefonts-installer") {
        preseed_mscorefonts_eula();
    }
    run_apt_get_update_once();

    if run_apt_get_install_targets(&all_targets).is_ok() {
        for idx in 0..groups.len() {
            println!("CARAMOS_BATCH_OK:{}", idx);
        }
        return Ok(());
    }

    let mut any_failed = false;
    for (idx, grp) in groups.iter().enumerate() {
        match run_apt_get_install_targets(grp) {
            Ok(()) => println!("CARAMOS_BATCH_OK:{}", idx),
            Err(e) => {
                any_failed = true;
                let clean = e.to_string().replace(['\r', '\n'], " ");
                println!("CARAMOS_BATCH_ERR:{}:{}", idx, clean);
            }
        }
    }
    if any_failed {
        Err(CaramDesktopError::CommandFailed {
            action: "apt-get install".to_string(),
            detail: "Một hoặc nhiều ứng dụng APT/.deb cài đặt thất bại".to_string(),
        })
    } else {
        Ok(())
    }
}

pub fn split_batch_args(raw: &[String]) -> Vec<Vec<String>> {
    let mut groups: Vec<Vec<String>> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    for item in raw {
        if item == "--next" {
            if !current.is_empty() {
                groups.push(std::mem::take(&mut current));
            }
        } else {
            current.push(item.clone());
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    groups
}

pub fn parse_batch_install_output(
    stdout: &str,
    group_count: usize,
    fallback_err: &str,
) -> Vec<Result<(), String>> {
    let mut results: Vec<Option<Result<(), String>>> = vec![None; group_count];
    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("CARAMOS_BATCH_OK:") {
            if let Ok(idx) = rest.trim().parse::<usize>() {
                if let Some(slot) = results.get_mut(idx) {
                    *slot = Some(Ok(()));
                }
            }
        } else if let Some(rest) = line.strip_prefix("CARAMOS_BATCH_ERR:") {
            if let Some((idx_s, msg)) = rest.split_once(':') {
                if let Ok(idx) = idx_s.trim().parse::<usize>() {
                    if let Some(slot) = results.get_mut(idx) {
                        *slot = Some(Err(msg.trim().to_string()));
                    }
                }
            }
        }
    }
    results
        .into_iter()
        .map(|slot| slot.unwrap_or_else(|| Err(fallback_err.to_string())))
        .collect()
}

pub fn run_privileged_apt_remove(packages: &[String]) -> Result<(), CaramDesktopError> {
    if packages.is_empty() {
        return Ok(());
    }
    let installed_now = snapshot_installed_debs();
    let mut existing: Vec<String> = Vec::new();
    for p in packages {
        if p.starts_with('/') {
            return Err(CaramDesktopError::InvalidTarget {
                arg: p.clone(),
                reason: "Không chấp nhận đường dẫn khi gỡ gói APT",
            });
        }
        validate_apt_target(p)?;
        if installed_now.contains(p) {
            existing.push(p.clone());
        }
    }

    if existing.is_empty() {
        return Ok(());
    }

    let mut cmd = Command::new("apt-get");
    cmd.env(
        "PATH",
        "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    )
    .env("DEBIAN_FRONTEND", "noninteractive")
    .args(["-o", "DPkg::Lock::Timeout=120", "remove", "-y"]);
    for p in &existing {
        cmd.arg(p);
    }

    let output = cmd.output().map_err(|e| CaramDesktopError::SpawnFailed {
        binary: "apt-get".to_string(),
        source: e,
    })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(CaramDesktopError::CommandFailed {
            action: "apt-get remove".to_string(),
            detail: summarize_stderr(&output.stderr, "Gỡ gói APT thất bại"),
        })
    }
}

pub fn run_privileged_apt_autoremove() -> Result<(), CaramDesktopError> {
    let output = Command::new("apt-get")
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(["-o", "DPkg::Lock::Timeout=120", "autoremove", "-y"])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "apt-get".to_string(),
            source: e,
        })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(CaramDesktopError::CommandFailed {
            action: "apt-get autoremove".to_string(),
            detail: summarize_stderr(&output.stderr, "Dọn gói thừa thất bại"),
        })
    }
}

pub fn run_privileged_apt_fix_broken() -> Result<(), CaramDesktopError> {
    let _ = Command::new("dpkg")
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(["--configure", "-a"])
        .output();

    let output = Command::new("apt-get")
        .env(
            "PATH",
            "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
        )
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(["-o", "DPkg::Lock::Timeout=120", "install", "-f", "-y"])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "apt-get".to_string(),
            source: e,
        })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(CaramDesktopError::CommandFailed {
            action: "apt-get install -f".to_string(),
            detail: summarize_stderr(&output.stderr, "Sửa lỗi gói phụ thuộc thất bại"),
        })
    }
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

pub fn select_amd64_deb_url(assets_raw: &[(&str, &str)]) -> Option<String> {
    assets_raw
        .iter()
        .find(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".deb")
                && !lower.contains("dbgsym")
                && (lower.contains("amd64") || lower.contains("x86_64"))
        })
        .map(|(_, url)| (*url).to_string())
}

fn stream_download_deb(
    agent: &ureq::Agent,
    url: &str,
    app_id: &str,
    expected_sha256: Option<&str>,
) -> Result<PathBuf, CaramDesktopError> {
    let dir = private_download_dir()?;
    let safe_id: String = app_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let dst_path = dir.join(format!("caramos-{}.deb", safe_id));

    let resp = agent
        .get(url)
        .set(
            "User-Agent",
            &format!("caramos-app-center/{}", read_caramos_version()),
        )
        .call()
        .map_err(|e| CaramDesktopError::Network {
            url: url.to_string(),
            reason: e.to_string(),
        })?;

    let mut reader = resp.into_reader();
    let mut tmp = NamedTempFile::new_in(&dir).map_err(|e| CaramDesktopError::Io {
        context: "Khởi tạo tệp đệm tải .deb".to_string(),
        source: e,
    })?;

    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| CaramDesktopError::Network {
                url: url.to_string(),
                reason: format!("Đứt luồng đọc dữ liệu: {}", e),
            })?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
            tmp.write_all(chunk).map_err(|e| CaramDesktopError::Io {
                context: "Ghi dữ liệu .deb tạm".to_string(),
                source: e,
            })?;
        }
    }

    let actual_sha = hex::encode(hasher.finalize());
    if let Some(expected) = expected_sha256 {
        if actual_sha != expected.to_ascii_lowercase() {
            return Err(CaramDesktopError::ChecksumMismatch {
                file: dst_path.display().to_string(),
            });
        }
    }

    tmp.as_file()
        .sync_all()
        .map_err(|e| CaramDesktopError::Io {
            context: "Đồng bộ fsync tệp .deb".to_string(),
            source: e,
        })?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o755));
        let _ = fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o644));
    }

    tmp.persist(&dst_path).map_err(|e| CaramDesktopError::Io {
        context: format!("Lưu tệp .deb tại '{}'", dst_path.display()),
        source: e.error,
    })?;
    Ok(dst_path)
}

pub fn download_github_deb_to_tmp(repo: &str, app_id: &str) -> Result<PathBuf, CaramDesktopError> {
    let api_url = format!("https://api.github.com/repos/{}/releases/latest", repo);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(300))
        .build();

    let release: GithubRelease = agent
        .get(&api_url)
        .set(
            "User-Agent",
            &format!("caramos-app-center/{}", read_caramos_version()),
        )
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| CaramDesktopError::Network {
            url: api_url.clone(),
            reason: e.to_string(),
        })?
        .into_json()
        .map_err(|e| CaramDesktopError::Network {
            url: api_url.clone(),
            reason: format!("Dữ liệu GitHub Releases không hợp lệ: {}", e),
        })?;

    let asset = release
        .assets
        .iter()
        .find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.ends_with(".deb")
                && !lower.contains("dbgsym")
                && (lower.contains("amd64") || lower.contains("x86_64"))
        })
        .ok_or_else(|| CaramDesktopError::Network {
            url: api_url,
            reason: format!(
                "Không tìm thấy gói .deb amd64 trong bản phát hành {}",
                release.tag_name
            ),
        })?;

    let expected_sha = asset
        .digest
        .as_deref()
        .and_then(|d| d.trim().strip_prefix("sha256:"));

    stream_download_deb(&agent, &asset.browser_download_url, app_id, expected_sha)
}

pub fn download_direct_deb_to_tmp(url: &str, app_id: &str) -> Result<PathBuf, CaramDesktopError> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(300))
        .build();
    stream_download_deb(&agent, url, app_id, None)
}

pub fn select_amd64_appimage_url(assets_raw: &[(&str, &str)]) -> Option<String> {
    assets_raw
        .iter()
        .find(|(name, _)| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".appimage")
                && (lower.contains("x86_64") || lower.contains("amd64"))
                && !lower.contains("arm64")
                && !lower.contains("aarch64")
        })
        .or_else(|| {
            assets_raw.iter().find(|(name, _)| {
                let lower = name.to_ascii_lowercase();
                lower.ends_with(".appimage")
                    && !lower.contains("arm64")
                    && !lower.contains("aarch64")
                    && !lower.contains("i386")
            })
        })
        .map(|(_, url)| (*url).to_string())
}

fn sanitize_local_slug(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

fn appimage_user_paths(
    app_id: &str,
    binary_name: &str,
) -> Option<(PathBuf, PathBuf, PathBuf, PathBuf)> {
    let home = env::var_os("HOME").map(PathBuf::from)?;
    let safe_id = sanitize_local_slug(app_id);
    let safe_bin = sanitize_local_slug(binary_name);
    if safe_id.is_empty() || safe_bin.is_empty() {
        return None;
    }
    let app_dir = home.join(".local/opt/caramos-apps").join(&safe_id);
    let appimage_file = app_dir.join(format!("{}.AppImage", safe_bin));
    let launcher_bin = home.join(".local/bin").join(&safe_bin);
    let desktop_file = home
        .join(".local/share/applications")
        .join(format!("caramos-appimage-{}.desktop", safe_id));
    Some((app_dir, appimage_file, launcher_bin, desktop_file))
}

pub fn is_github_appimage_installed(app_id: &str, binary_name: &str) -> bool {
    appimage_user_paths(app_id, binary_name)
        .map(|(_, appimage_file, _, _)| appimage_file.is_file())
        .unwrap_or(false)
}

pub fn install_github_appimage(
    repo: &str,
    app_id: &str,
    binary_name: &str,
    desktop_name: &str,
    icon_name: &str,
    categories: &str,
) -> Result<(), CaramDesktopError> {
    let Some((app_dir, appimage_file, launcher_bin, desktop_file)) =
        appimage_user_paths(app_id, binary_name)
    else {
        return Err(CaramDesktopError::InvalidTarget {
            arg: app_id.to_string(),
            reason: "Không xác định được thư mục cài AppImage trong HOME",
        });
    };

    let api_url = format!("https://api.github.com/repos/{}/releases/latest", repo);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(300))
        .build();
    let ua = format!("caramos-app-center/{}", read_caramos_version());

    let release: GithubRelease = agent
        .get(&api_url)
        .set("User-Agent", &ua)
        .set("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| CaramDesktopError::Network {
            url: api_url.clone(),
            reason: e.to_string(),
        })?
        .into_json()
        .map_err(|e| CaramDesktopError::Network {
            url: api_url.clone(),
            reason: format!("Dữ liệu GitHub Releases không hợp lệ: {}", e),
        })?;

    let pairs: Vec<(&str, &str)> = release
        .assets
        .iter()
        .map(|a| (a.name.as_str(), a.browser_download_url.as_str()))
        .collect();
    let Some(dl_url) = select_amd64_appimage_url(&pairs) else {
        return Err(CaramDesktopError::Network {
            url: api_url,
            reason: format!(
                "Không tìm thấy tệp .AppImage x86_64 trong bản phát hành {}",
                release.tag_name
            ),
        });
    };
    let expected_sha = release
        .assets
        .iter()
        .find(|a| a.browser_download_url == dl_url)
        .and_then(|a| a.digest.as_deref())
        .and_then(|d| d.trim().strip_prefix("sha256:"));

    fs::create_dir_all(&app_dir).map_err(|e| CaramDesktopError::Io {
        context: format!("Tạo thư mục '{}'", app_dir.display()),
        source: e,
    })?;

    let resp = agent
        .get(&dl_url)
        .set("User-Agent", &ua)
        .call()
        .map_err(|e| CaramDesktopError::Network {
            url: dl_url.clone(),
            reason: e.to_string(),
        })?;

    let mut reader = resp.into_reader();
    let mut tmp = NamedTempFile::new_in(&app_dir).map_err(|e| CaramDesktopError::Io {
        context: "Khởi tạo tệp đệm tải AppImage".to_string(),
        source: e,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| CaramDesktopError::Network {
                url: dl_url.clone(),
                reason: format!("Đứt luồng tải AppImage: {}", e),
            })?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
            tmp.write_all(chunk).map_err(|e| CaramDesktopError::Io {
                context: "Ghi dữ liệu AppImage tạm".to_string(),
                source: e,
            })?;
        }
    }

    let actual_sha = hex::encode(hasher.finalize());
    if let Some(expected) = expected_sha {
        if actual_sha != expected.to_ascii_lowercase() {
            return Err(CaramDesktopError::ChecksumMismatch {
                file: appimage_file.display().to_string(),
            });
        }
    }
    tmp.as_file()
        .sync_all()
        .map_err(|e| CaramDesktopError::Io {
            context: "fsync AppImage".to_string(),
            source: e,
        })?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755));
    }
    tmp.persist(&appimage_file)
        .map_err(|e| CaramDesktopError::Io {
            context: format!("Lưu AppImage '{}'", appimage_file.display()),
            source: e.error,
        })?;

    if let Some(bin_dir) = launcher_bin.parent() {
        let _ = fs::create_dir_all(bin_dir);
    }
    let wrapper = format!(
        "#!/bin/sh\n\
         APPIMAGE=\"{app}\"\n\
         if [ -e /dev/fuse ] && {{ [ -e /usr/lib/x86_64-linux-gnu/libfuse.so.2 ] || [ -e /lib/x86_64-linux-gnu/libfuse.so.2 ]; }}; then\n\
           exec \"$APPIMAGE\" \"$@\"\n\
         fi\n\
         export APPIMAGE_EXTRACT_AND_RUN=1\n\
         exec \"$APPIMAGE\" \"$@\"\n",
        app = appimage_file.display()
    );
    fs::write(&launcher_bin, wrapper.as_bytes()).map_err(|e| CaramDesktopError::Io {
        context: format!("Ghi trình chạy '{}'", launcher_bin.display()),
        source: e,
    })?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(&launcher_bin, fs::Permissions::from_mode(0o755));
    }

    if let Some(desk_dir) = desktop_file.parent() {
        let _ = fs::create_dir_all(desk_dir);
    }
    let desktop_entry = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name={name}\n\
         Exec={exec} %U\n\
         Icon={icon}\n\
         Terminal=false\n\
         Categories={cats}\n\
         StartupNotify=true\n",
        name = desktop_name,
        exec = launcher_bin.display(),
        icon = icon_name,
        cats = categories
    );
    fs::write(&desktop_file, desktop_entry.as_bytes()).map_err(|e| CaramDesktopError::Io {
        context: format!("Ghi lối tắt '{}'", desktop_file.display()),
        source: e,
    })?;
    if let Some(desk_dir) = desktop_file.parent() {
        let _ = Command::new("update-desktop-database")
            .arg(desk_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(())
}

pub fn remove_github_appimage(app_id: &str, binary_name: &str) -> Result<(), CaramDesktopError> {
    let Some((app_dir, _appimage_file, launcher_bin, desktop_file)) =
        appimage_user_paths(app_id, binary_name)
    else {
        return Ok(());
    };
    let _ = fs::remove_file(&desktop_file);
    let _ = fs::remove_file(&launcher_bin);
    if app_dir.is_dir() {
        let _ = fs::remove_dir_all(&app_dir);
    }
    if let Some(desk_dir) = desktop_file.parent() {
        let _ = Command::new("update-desktop-database")
            .arg(desk_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(())
}

pub fn ensure_flathub_remote() {
    let _ = Command::new("flatpak")
        .args([
            "remote-add",
            "--if-not-exists",
            "--user",
            "flathub",
            "https://dl.flathub.org/repo/flathub.flatpakrepo",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub fn install_flatpak_app(app_id: &str) -> Result<(), CaramDesktopError> {
    ensure_flathub_remote();
    let output = Command::new("flatpak")
        .args([
            "install",
            "-y",
            "--noninteractive",
            "--user",
            "flathub",
            app_id,
        ])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "flatpak".to_string(),
            source: e,
        })?;
    if output.status.success() {
        Ok(())
    } else {
        Err(CaramDesktopError::CommandFailed {
            action: format!("flatpak install {}", app_id),
            detail: summarize_stderr(&output.stderr, "Cài ứng dụng từ Flathub thất bại"),
        })
    }
}

pub fn remove_flatpak_app(app_id: &str) -> Result<(), CaramDesktopError> {
    let user_out = Command::new("flatpak")
        .args(["uninstall", "-y", "--noninteractive", "--user", app_id])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "flatpak".to_string(),
            source: e,
        })?;
    let user_ok = user_out.status.success();

    // Kiểm tra xem ứng dụng có còn cài ở phạm vi `--system` hay không
    let still_in_system = Command::new("flatpak")
        .args(["info", "--system", app_id])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(!user_ok);

    if user_ok && !still_in_system {
        return Ok(());
    }

    // Bỏ `--noninteractive` ở nhánh `--system` để PolicyKit hiển thị hộp thoại xác thực quản trị
    let sys_out = Command::new("flatpak")
        .args(["uninstall", "-y", "--system", app_id])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "flatpak".to_string(),
            source: e,
        })?;
    if sys_out.status.success() {
        Ok(())
    } else {
        Err(CaramDesktopError::CommandFailed {
            action: format!("flatpak uninstall {}", app_id),
            detail: summarize_stderr(&sys_out.stderr, "Không thể gỡ ứng dụng Flatpak"),
        })
    }
}

/// Giải quyết đường dẫn thực thi ổn định cho `pkexec` kể cả sau khi cập nhật OTA ghi đè tệp nhị phân
/// (lúc `/proc/self/exe` có hậu tố `" (deleted)"`).
pub fn resolve_self_exe_for_pkexec() -> Result<PathBuf, CaramDesktopError> {
    let raw = env::current_exe().map_err(|e| CaramDesktopError::Io {
        context: "Xác định đường dẫn tệp thực thi hiện tại".to_string(),
        source: e,
    })?;
    let raw_s = raw.to_string_lossy();
    let candidate = if let Some(stripped) = raw_s.strip_suffix(" (deleted)") {
        PathBuf::from(stripped)
    } else {
        raw.clone()
    };
    if candidate.is_file() {
        return Ok(candidate);
    }
    if let Some(name) = candidate.file_name() {
        let usr_local = Path::new("/usr/local/bin").join(name);
        if usr_local.is_file() {
            return Ok(usr_local);
        }
    }
    Ok(candidate)
}

fn is_pkexec_auth_cancelled(code: Option<i32>, stderr: &[u8]) -> bool {
    match code {
        Some(126) => true,
        Some(127) => {
            let msg = String::from_utf8_lossy(stderr).to_ascii_lowercase();
            // Exit 127 từ pkexec có thể do hủy xác thực hoặc không tìm thấy binary
            !(msg.contains("no such file")
                || msg.contains("not found")
                || msg.contains("cannot execute"))
        }
        _ => false,
    }
}

pub fn invoke_self_pkexec(flag: &str, args: &[String]) -> Result<(), CaramDesktopError> {
    let exe = resolve_self_exe_for_pkexec()?;
    let mut cmd = Command::new("pkexec");
    cmd.arg(exe).arg(flag);
    for a in args {
        cmd.arg(a);
    }
    let output = cmd.output().map_err(|e| CaramDesktopError::SpawnFailed {
        binary: "pkexec".to_string(),
        source: e,
    })?;
    if output.status.success() {
        return Ok(());
    }
    if is_pkexec_auth_cancelled(output.status.code(), &output.stderr) {
        return Err(CaramDesktopError::AuthCancelled);
    }
    Err(CaramDesktopError::CommandFailed {
        action: format!("pkexec {}", flag),
        detail: summarize_stderr(&output.stderr, "Thao tác quản trị thất bại"),
    })
}

pub fn invoke_self_pkexec_batch(
    groups: &[Vec<String>],
) -> Result<Vec<Result<(), String>>, CaramDesktopError> {
    let exe = resolve_self_exe_for_pkexec()?;
    let mut cmd = Command::new("pkexec");
    cmd.arg(exe).arg("--pkexec-install-batch");
    for (idx, grp) in groups.iter().enumerate() {
        if idx > 0 {
            cmd.arg("--next");
        }
        for target in grp {
            cmd.arg(target);
        }
    }
    let output = cmd.output().map_err(|e| CaramDesktopError::SpawnFailed {
        binary: "pkexec".to_string(),
        source: e,
    })?;
    if is_pkexec_auth_cancelled(output.status.code(), &output.stderr) {
        return Err(CaramDesktopError::AuthCancelled);
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    if output.status.success() && !stdout.contains("CARAMOS_BATCH_ERR:") {
        return Ok(vec![Ok(()); groups.len()]);
    }
    let fallback = summarize_stderr(&output.stderr, "Thao tác quản trị thất bại");
    Ok(parse_batch_install_output(&stdout, groups.len(), &fallback))
}

// ============================================================================
// 7. BỘ QUÉT PHẦN CỨNG & HỖ TRỢ ĐỦ 25 DÒNG MÁY IN CANON CAPT (`caramos-driver-check`)
// ============================================================================

pub const CANON_CAPT_V271_URL: &str =
    "https://gdlp01.c-wss.com/gds/6/0100004596/05/linux-capt-drv-v271-uken.tar.gz";
pub const CANON_CAPT_V271_SHA256: &str =
    "8565a2fd8ff9a9bb8af57fb5beb5d68db1df82cd7c2f5b44cf4bf10bc8b7c0c7";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HardwareCategory {
    Wifi,
    Ethernet,
    Graphics,
    Audio,
    Bluetooth,
    Webcam,
    Fingerprint,
    Printer,
    SmartCard,
}

impl HardwareCategory {
    /// 6 nhóm phần cứng chính luôn hiển thị trên lưới 2 cột (giống 1:1 `driver-check.webp`).
    pub const CORE_SIX: [Self; 6] = [
        Self::Wifi,
        Self::Ethernet,
        Self::Graphics,
        Self::Audio,
        Self::Bluetooth,
        Self::Webcam,
    ];

    pub const ALL: [Self; 9] = [
        Self::Wifi,
        Self::Ethernet,
        Self::Graphics,
        Self::Audio,
        Self::Bluetooth,
        Self::Webcam,
        Self::Fingerprint,
        Self::Printer,
        Self::SmartCard,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::Wifi => "Wi-Fi",
            Self::Ethernet => "Mạng dây",
            Self::Graphics => "Đồ họa",
            Self::Audio => "Âm thanh",
            Self::Bluetooth => "Bluetooth",
            Self::Webcam => "Webcam",
            Self::Fingerprint => "Đầu đọc vân tay",
            Self::Printer => "Máy in",
            Self::SmartCard => "Chữ ký số / USB Token",
        }
    }

    pub fn icon_name(self) -> &'static str {
        match self {
            Self::Wifi => "network-wireless-symbolic",
            Self::Ethernet => "network-wired-symbolic",
            Self::Graphics => "video-display-symbolic",
            Self::Audio => "audio-speakers-symbolic",
            Self::Bluetooth => "bluetooth-active-symbolic",
            Self::Webcam => "camera-web-symbolic",
            Self::Fingerprint => "auth-fingerprint-symbolic",
            Self::Printer => "printer-symbolic",
            Self::SmartCard => "security-high-symbolic",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverStatus {
    Working,
    MissingDriver,
    MissingFirmware,
    Blocked,
    NeedsReboot,
}

impl DriverStatus {
    pub fn status_text(self) -> &'static str {
        match self {
            Self::Working => "Hoạt động",
            Self::MissingDriver => "Chưa có driver",
            Self::MissingFirmware => "Thiếu firmware",
            Self::Blocked => "Bị chặn",
            Self::NeedsReboot => "Cần khởi động lại",
        }
    }

    pub fn is_issue(self) -> bool {
        !matches!(self, Self::Working)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanonCaptAction {
    None,
    OpenSourceCaptdriver,
    OfficialCanonV271,
}

#[derive(Debug, Clone)]
pub struct HardwareFinding {
    pub category: HardwareCategory,
    pub device_name: String,
    pub driver_in_use: Option<String>,
    pub status: DriverStatus,
    pub explanation: String,
    pub recommended_packages: Vec<String>,
    pub canon_capt_action: CanonCaptAction,
}

#[derive(Debug, Clone)]
pub struct DriverScanReport {
    pub secure_boot_enabled: bool,
    pub nomodeset_active: bool,
    pub is_live_usb: bool,
    pub is_virtual_machine: bool,
    pub kernel_release: String,
    pub root_free_mb: Option<u64>,
    pub findings: Vec<HardwareFinding>,
    pub firmware_errors: Vec<String>,
}

impl DriverScanReport {
    pub fn issue_count(&self) -> usize {
        self.findings.iter().filter(|f| f.status.is_issue()).count()
    }

    pub fn present_core_group_count(&self) -> usize {
        HardwareCategory::CORE_SIX
            .iter()
            .filter(|&&cat| self.findings.iter().any(|f| f.category == cat))
            .count()
    }

    pub fn has_wifi_issue(&self) -> bool {
        self.findings
            .iter()
            .any(|f| f.category == HardwareCategory::Wifi && f.status.is_issue())
    }

    pub fn all_recommended_packages(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for f in &self.findings {
            if f.status.is_issue() {
                for p in &f.recommended_packages {
                    set.insert(p.clone());
                }
            }
        }
        set.into_iter().collect()
    }

    pub fn requires_large_disk_space(&self) -> bool {
        self.all_recommended_packages()
            .iter()
            .any(|p| p == "nvidia-driver")
    }

    pub fn has_enough_disk_for_fix(&self) -> bool {
        let min_mb = if self.requires_large_disk_space() {
            2500
        } else {
            300
        };
        self.root_free_mb.map(|free| free >= min_mb).unwrap_or(true)
    }

    pub fn fingerprint(&self) -> String {
        let mut lines: Vec<String> = self
            .findings
            .iter()
            .map(|f| format!("{:?}|{}|{:?}", f.category, f.device_name, f.status))
            .collect();
        lines.sort();
        let joined = lines.join("\n");
        let digest = Sha256::digest(joined.as_bytes());
        hex::encode(digest)
    }

    pub fn format_text_report(&self) -> String {
        let mut out = format!(
            "=== BÁO CÁO PHẦN CỨNG & DRIVER CARAMOS {} ===\n",
            read_caramos_version()
        );
        out.push_str(&format!(
            "Nhân Linux: {}\nPhiên chạy: {}\nMáy ảo: {}\nSecure Boot: {}\nTham số nomodeset: {}\nDung lượng trống '/': {}\nTổng vấn đề: {}\n\n",
            self.kernel_release,
            if self.is_live_usb { "Live USB" } else { "Đã cài lên ổ cứng" },
            if self.is_virtual_machine { "Có" } else { "Không" },
            if self.secure_boot_enabled { "BẬT" } else { "TẮT / Không xác định" },
            if self.nomodeset_active { "CÓ" } else { "Không" },
            self.root_free_mb
                .map(|m| format!("{} MB", m))
                .unwrap_or_else(|| "Không xác định".to_string()),
            self.issue_count()
        ));
        for f in &self.findings {
            out.push_str(&format!(
                "[{}] {} | Trạng thái: {} | Driver: {}\n  Giải thích: {}\n",
                f.category.title(),
                f.device_name,
                f.status.status_text(),
                f.driver_in_use.as_deref().unwrap_or("Chưa nạp"),
                f.explanation
            ));
            if !f.recommended_packages.is_empty() {
                out.push_str(&format!(
                    "  Gói đề xuất: {}\n",
                    f.recommended_packages.join(", ")
                ));
            }
        }
        if !self.firmware_errors.is_empty() {
            out.push_str("\n--- Cảnh báo Firmware từ Nhân Linux ---\n");
            for err in &self.firmware_errors {
                out.push_str(err);
                out.push('\n');
            }
        }
        out
    }
}

#[derive(Debug, Clone)]
pub struct PciDeviceInfo {
    pub slot: String,
    pub vendor_id: u16,
    pub device_id: u16,
    pub class_code: u32,
    pub driver: Option<String>,
    pub human_name: String,
}

fn parse_hex_u32(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    let hex_str = trimmed.strip_prefix("0x").unwrap_or(trimmed);
    u32::from_str_radix(hex_str, 16).ok()
}

pub fn detect_secure_boot_enabled() -> bool {
    let dir = Path::new("/sys/firmware/efi/efivars");
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("SecureBoot-") {
            if let Ok(bytes) = fs::read(entry.path()) {
                return bytes.last().copied() == Some(1);
            }
        }
    }
    false
}

pub fn detect_nomodeset_in_cmdline(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|tok| tok == "nomodeset")
}

fn detect_root_free_mb() -> Option<u64> {
    let out = Command::new("df").args(["-PB1", "/"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let data_line = text.lines().nth(1)?;
    let avail_bytes: u64 = data_line.split_whitespace().nth(3)?.parse().ok()?;
    Some(avail_bytes / (1024 * 1024))
}

fn collect_blacklisted_modules() -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    let Ok(entries) = fs::read_dir("/etc/modprobe.d") else {
        return set;
    };
    for entry in entries.flatten() {
        if let Ok(text) = fs::read_to_string(entry.path()) {
            for line in text.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("blacklist ") {
                    if let Some(module) = rest.split_whitespace().next() {
                        set.insert(module.to_string());
                    }
                }
            }
        }
    }
    set
}

fn collect_kernel_firmware_errors() -> Vec<String> {
    let out = match Command::new("journalctl")
        .args(["-k", "-b", "--no-pager", "-q"])
        .output()
    {
        Ok(o) if o.status.success() && !o.stdout.is_empty() => o,
        _ => match Command::new("dmesg").output() {
            Ok(o) if o.status.success() => o,
            _ => return Vec::new(),
        },
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut errors = Vec::new();
    for line in text.lines() {
        if line.contains("Direct firmware load for") && line.contains("failed") {
            errors.push(line.trim().to_string());
            if errors.len() >= 10 {
                break;
            }
        }
    }
    errors
}

fn lspci_name_map() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(out) = Command::new("lspci").args(["-D", "-mm"]).output() else {
        return map;
    };
    if !out.status.success() {
        return map;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        if let Some((slot, rest)) = line.split_once(' ') {
            let quoted: Vec<&str> = rest.split('"').collect();
            let vendor = quoted.get(3).copied().unwrap_or("");
            let device = quoted.get(5).copied().unwrap_or("");
            let full = format!("{} {}", vendor, device).trim().to_string();
            if !full.is_empty() {
                map.insert(slot.to_string(), full);
            }
        }
    }
    map
}

fn read_sysfs_pci_devices() -> Vec<PciDeviceInfo> {
    let names = lspci_name_map();
    let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") else {
        return Vec::new();
    };

    let mut list = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let slot = entry.file_name().to_string_lossy().to_string();
        let Some(vendor) = fs::read_to_string(path.join("vendor"))
            .ok()
            .and_then(|s| parse_hex_u32(&s))
            .and_then(|v| u16::try_from(v).ok())
        else {
            continue;
        };
        let Some(device) = fs::read_to_string(path.join("device"))
            .ok()
            .and_then(|s| parse_hex_u32(&s))
            .and_then(|v| u16::try_from(v).ok())
        else {
            continue;
        };
        let Some(class_code) = fs::read_to_string(path.join("class"))
            .ok()
            .and_then(|s| parse_hex_u32(&s))
        else {
            continue;
        };
        let driver = fs::read_link(path.join("driver"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()));
        let human_name = names
            .get(&slot)
            .cloned()
            .unwrap_or_else(|| format!("Thiết bị PCI {:04x}:{:04x}", vendor, device));

        list.push(PciDeviceInfo {
            slot,
            vendor_id: vendor,
            device_id: device,
            class_code,
            driver,
            human_name,
        });
    }
    list
}

fn has_firmware_error_matching(firmware_errors: &[String], keywords: &[&str]) -> bool {
    firmware_errors.iter().any(|line| {
        let lower = line.to_ascii_lowercase();
        keywords.iter().any(|kw| lower.contains(kw))
    })
}

/// Danh sách mã PCI Broadcom cũ thực sự cần `broadcom-sta-dkms` (`wl`).
/// Các dòng Broadcom hiện đại chạy `brcmfmac` TUYỆT ĐỐI không được cài `broadcom-sta-dkms` vì gói này chặn (`blacklist`) `brcmfmac`.
pub fn is_broadcom_wl_pci_id(device_id: u16) -> bool {
    matches!(
        device_id,
        0x4311
            | 0x4312
            | 0x4313
            | 0x4328
            | 0x4329
            | 0x432b
            | 0x432c
            | 0x432d
            | 0x4353
            | 0x4357
            | 0x4358
            | 0x4359
            | 0x4365
            | 0x43a0
            | 0x43b1
    )
}

pub fn classify_pci_device(
    dev: &PciDeviceInfo,
    blacklisted: &BTreeSet<String>,
    firmware_errors: &[String],
    nomodeset_active: bool,
    is_virtual_machine: bool,
) -> Option<HardwareFinding> {
    let base_class = (dev.class_code >> 16) & 0xff;
    let sub_class = (dev.class_code >> 8) & 0xff;

    // 1. Wi-Fi (0x0280)
    if base_class == 0x02 && sub_class == 0x80 {
        let brcm_needs_wl =
            dev.vendor_id == 0x14e4 && dev.driver.is_none() && is_broadcom_wl_pci_id(dev.device_id);
        let (pkgs, fw_keys, expected_mods): (Vec<&str>, &[&str], &[&str]) = match dev.vendor_id {
            0x8086 => (vec!["firmware-iwlwifi"], &["iwlwifi"], &["iwlwifi"]),
            0x10ec => (
                vec!["firmware-realtek"],
                &["rtw", "rtlwifi"],
                &["rtw88_pci", "rtw89_pci"],
            ),
            0x14e4 if brcm_needs_wl => (
                vec!["broadcom-sta-dkms", "linux-headers-amd64"],
                &["brcm"],
                &["wl", "brcmfmac", "b43"],
            ),
            0x14e4 => (
                vec!["firmware-brcm80211"],
                &["brcm"],
                &["brcmfmac", "brcmsmac", "b43"],
            ),
            0x168c | 0x17cb => (
                vec!["firmware-atheros"],
                &["ath"],
                &["ath9k", "ath10k_pci", "ath11k_pci"],
            ),
            0x14c3 => (
                vec!["firmware-mediatek", "firmware-misc-nonfree"],
                &["mediatek", "mt79"],
                &["mt7921e", "mt7925e"],
            ),
            _ => (vec!["firmware-misc-nonfree"], &["wifi", "wlan"], &[]),
        };

        let (status, explanation, rec) =
            if expected_mods.iter().any(|m| blacklisted.contains(*m)) && dev.driver.is_none() {
                (
                    DriverStatus::Blocked,
                    "Trình điều khiển Wi-Fi đang bị chặn trong /etc/modprobe.d.".to_string(),
                    Vec::new(),
                )
            } else if has_firmware_error_matching(firmware_errors, fw_keys) {
                let fw_pkgs = if dev.vendor_id == 0x14e4 {
                    vec!["firmware-brcm80211".to_string()]
                } else {
                    pkgs.into_iter().map(ToString::to_string).collect()
                };
                (
                    DriverStatus::MissingFirmware,
                    "Nhân Linux báo thiếu tệp firmware cho card Wi-Fi này.".to_string(),
                    fw_pkgs,
                )
            } else if dev.driver.is_some() {
                (
                    DriverStatus::Working,
                    "Card Wi-Fi đã nhận trình điều khiển ổn định.".to_string(),
                    Vec::new(),
                )
            } else {
                (
                    DriverStatus::MissingDriver,
                    "Card Wi-Fi chưa có trình điều khiển hoạt động.".to_string(),
                    pkgs.into_iter().map(ToString::to_string).collect(),
                )
            };

        return Some(HardwareFinding {
            category: HardwareCategory::Wifi,
            device_name: dev.human_name.clone(),
            driver_in_use: dev.driver.clone(),
            status,
            explanation,
            recommended_packages: rec,
            canon_capt_action: CanonCaptAction::None,
        });
    }

    // 2. Ethernet (0x0200)
    if base_class == 0x02 && sub_class == 0x00 {
        let (status, explanation, rec) = if dev.driver.is_some() {
            (
                DriverStatus::Working,
                "Cổng mạng dây đã sẵn sàng hoạt động.".to_string(),
                Vec::new(),
            )
        } else {
            let pkgs = match dev.vendor_id {
                0x10ec => vec!["firmware-realtek".to_string()],
                0x14e4 => vec!["firmware-bnx2".to_string()],
                _ => vec!["firmware-misc-nonfree".to_string()],
            };
            (
                DriverStatus::MissingDriver,
                "Cổng mạng dây chưa nạp được trình điều khiển.".to_string(),
                pkgs,
            )
        };

        return Some(HardwareFinding {
            category: HardwareCategory::Ethernet,
            device_name: dev.human_name.clone(),
            driver_in_use: dev.driver.clone(),
            status,
            explanation,
            recommended_packages: rec,
            canon_capt_action: CanonCaptAction::None,
        });
    }

    // 3. Graphics / GPU (0x03xx)
    if base_class == 0x03 {
        if is_virtual_machine {
            return Some(HardwareFinding {
                category: HardwareCategory::Graphics,
                device_name: dev.human_name.clone(),
                driver_in_use: dev.driver.clone(),
                status: DriverStatus::Working,
                explanation: "Đồ họa máy ảo hoạt động bình thường.".to_string(),
                recommended_packages: Vec::new(),
                canon_capt_action: CanonCaptAction::None,
            });
        }

        let drv = dev.driver.as_deref().unwrap_or("");
        let (vendor_status, vendor_explanation, vendor_rec) = match dev.vendor_id {
            0x10de => {
                if drv == "nvidia" {
                    (
                        DriverStatus::Working,
                        "Card đồ họa NVIDIA đang dùng trình điều khiển chính hãng.".to_string(),
                        Vec::new(),
                    )
                } else {
                    (
                        DriverStatus::MissingDriver,
                        "Đang chạy đồ họa cơ bản; cài driver NVIDIA chính hãng (kèm linux-headers-amd64) để mượt video, xuất HDMI và tiết kiệm điện."
                            .to_string(),
                        vec![
                            "linux-headers-amd64".to_string(),
                            "nvidia-driver".to_string(),
                            "firmware-misc-nonfree".to_string(),
                        ],
                    )
                }
            }
            0x1002 => {
                if matches!(drv, "amdgpu" | "radeon")
                    && !has_firmware_error_matching(firmware_errors, &["amdgpu", "radeon"])
                {
                    (
                        DriverStatus::Working,
                        "Card đồ họa AMD đang chạy tăng tốc phần cứng bình thường.".to_string(),
                        Vec::new(),
                    )
                } else {
                    (
                        DriverStatus::MissingFirmware,
                        "Cần gói firmware-amd-graphics cho card đồ họa AMD.".to_string(),
                        vec!["firmware-amd-graphics".to_string()],
                    )
                }
            }
            0x8086 => {
                if matches!(drv, "i915" | "xe")
                    && !has_firmware_error_matching(firmware_errors, &["i915", "xe/"])
                {
                    (
                        DriverStatus::Working,
                        "Đồ họa tích hợp Intel đang hoạt động bình thường.".to_string(),
                        Vec::new(),
                    )
                } else {
                    (
                        DriverStatus::MissingFirmware,
                        "Thiếu firmware đồ họa Intel (GuC/HuC).".to_string(),
                        vec!["firmware-intel-graphics".to_string()],
                    )
                }
            }
            _ => (
                if dev.driver.is_some() {
                    DriverStatus::Working
                } else {
                    DriverStatus::MissingDriver
                },
                if dev.driver.is_some() {
                    "Thiết bị hiển thị đã nhận trình điều khiển.".to_string()
                } else {
                    "Thiết bị hiển thị chưa có trình điều khiển riêng.".to_string()
                },
                Vec::new(),
            ),
        };

        let (status, explanation, rec) = if nomodeset_active
            && !matches!(drv, "nvidia" | "amdgpu" | "i915" | "xe" | "radeon")
        {
            (
                DriverStatus::Blocked,
                if vendor_rec.is_empty() {
                    "Hệ thống đang khởi động với tham số 'nomodeset', tắt tăng tốc đồ họa phần cứng."
                            .to_string()
                } else {
                    "Hệ thống đang khởi động ở chế độ đồ họa an toàn (nomodeset). Bạn vẫn có thể cài driver đề xuất rồi khởi động lại bình thường."
                            .to_string()
                },
                vendor_rec,
            )
        } else {
            (vendor_status, vendor_explanation, vendor_rec)
        };

        return Some(HardwareFinding {
            category: HardwareCategory::Graphics,
            device_name: dev.human_name.clone(),
            driver_in_use: dev.driver.clone(),
            status,
            explanation,
            recommended_packages: rec,
            canon_capt_action: CanonCaptAction::None,
        });
    }

    // 4. Audio (0x0403 / 0x0401)
    if base_class == 0x04 && matches!(sub_class, 0x01 | 0x03) {
        let sof_missing = has_firmware_error_matching(firmware_errors, &["sof-", "intel/dsp_fw"]);
        let (status, explanation, rec) = if sof_missing || dev.driver.is_none() {
            (
                DriverStatus::MissingFirmware,
                "Thiếu firmware âm thanh (Intel SOF/DSP) cho loa hoặc micro tích hợp.".to_string(),
                vec![
                    "firmware-sof-signed".to_string(),
                    "alsa-ucm-conf".to_string(),
                ],
            )
        } else {
            (
                DriverStatus::Working,
                "Bộ điều khiển âm thanh đang hoạt động bình thường.".to_string(),
                Vec::new(),
            )
        };

        return Some(HardwareFinding {
            category: HardwareCategory::Audio,
            device_name: dev.human_name.clone(),
            driver_in_use: dev.driver.clone(),
            status,
            explanation,
            recommended_packages: rec,
            canon_capt_action: CanonCaptAction::None,
        });
    }

    // 5. Camera MIPI Intel IPU6 / IPU7 / Atom ISP trên bus PCI (0x0480)
    if base_class == 0x04
        && sub_class == 0x80
        && dev.vendor_id == 0x8086
        && matches!(
            dev.device_id,
            0x9a19 | 0x465d | 0xa75d | 0x7d19 | 0x645d | 0x0f38 | 0x22b8
        )
    {
        let video_ok = has_any_entry_starting_with("/dev", "video");
        return Some(HardwareFinding {
            category: HardwareCategory::Webcam,
            device_name: format!("{} (Camera MIPI Intel IPU)", dev.human_name),
            driver_in_use: dev.driver.clone(),
            status: if video_ok {
                DriverStatus::Working
            } else {
                DriverStatus::MissingDriver
            },
            explanation: if video_ok {
                "Camera MIPI Intel IPU đã hoạt động.".to_string()
            } else {
                "Laptop dùng camera MIPI Intel IPU6/IPU7 đặc thù, cần bộ cầu nối v4l2-relayd hoặc kernel mới hơn."
                    .to_string()
            },
            recommended_packages: Vec::new(),
            canon_capt_action: CanonCaptAction::None,
        });
    }

    None
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

fn has_any_entry_starting_with(dir: &str, prefix: &str) -> bool {
    fs::read_dir(dir)
        .ok()
        .map(|rd| {
            rd.flatten()
                .any(|e| e.file_name().to_string_lossy().starts_with(prefix))
        })
        .unwrap_or(false)
}

/// Đầy đủ 25 mã USB product ID Canon CAPT (5 mã mở `captdriver` + 20 mã Canon CAPT v2.71).
pub const CANON_CAPT_ALL_PIDS: &[&str] = &[
    "260a", "2617", "262b", "2636", "2654", "2657", "266a", "266e", "2676", "2679", "267e", "268b",
    "26a1", "26a4", "26b9", "26ba", "26da", "26db", "26ea", "26f1", "26ff", "271a", "271b", "271c",
    "2771",
];

/// Đầy đủ 25 mẫu máy in laser Canon CAPT phổ biến tại Việt Nam (khớp `caramos-canon-capt.usb-quirks` & `usb.ids`):
/// trả về `(Tên máy in, hỗ trợ bởi gói nguồn mở printer-driver-captdriver hay cần bản Canon CAPT v2.71)`.
pub fn canon_capt_model_info(product_id: &str) -> Option<(&'static str, bool)> {
    let pid = product_id.trim().to_ascii_lowercase();
    match pid.as_str() {
        // 5 nhóm máy chạy trực tiếp với `printer-driver-captdriver` (không cần 32-bit hay daemon ccpd)
        "2676" => Some(("Canon LBP2900 / LBP2900B (CAPT)", true)),
        "266a" => Some(("Canon LBP3000 (CAPT)", true)),
        "26da" => Some(("Canon LBP3010 / LBP3018 / LBP3050 (CAPT)", true)),
        "26db" => Some(("Canon LBP3100 / LBP3108 / LBP3150 (CAPT)", true)),
        "271a" => Some(("Canon LBP6000 / LBP6018 (CAPT)", true)),
        // 20 dòng máy Canon CAPT dùng bộ trình điều khiển chính hãng Canon CAPT v2.71
        "260a" => Some(("Canon LBP-810 (CAPT)", false)),
        "2617" => Some(("Canon LBP-1210 (CAPT)", false)),
        "262b" => Some(("Canon LBP1120 (CAPT)", false)),
        "2636" => Some(("Canon LBP3200 (CAPT)", false)),
        "2654" => Some(("Canon LBP3600 (CAPT)", false)),
        "2657" => Some(("Canon LBP3210 (CAPT)", false)),
        "266e" => Some(("Canon LBP5200 (CAPT)", false)),
        "2679" => Some(("Canon LBP5000 (CAPT)", false)),
        "267e" => Some(("Canon LBP3300 (CAPT)", false)),
        "268b" => Some(("Canon LBP3500 (CAPT)", false)),
        "26a1" => Some(("Canon LBP5300 (CAPT)", false)),
        "26a4" => Some(("Canon LBP5100 (CAPT)", false)),
        "26b9" => Some(("Canon LBP3310 (CAPT)", false)),
        "26ba" => Some(("Canon LBP5050 (CAPT)", false)),
        "26ea" => Some(("Canon LBP9100Cdn (CAPT)", false)),
        "26f1" => Some(("Canon LBP7200C (CAPT)", false)),
        "26ff" => Some(("Canon LBP6300dn (CAPT)", false)),
        "271b" => Some(("Canon LBP6200d (CAPT)", false)),
        "271c" => Some(("Canon LBP7010C / LBP7018C (CAPT)", false)),
        "2771" => Some(("Canon LBP6020 / LBP6020B (CAPT)", false)),
        _ => None,
    }
}

pub fn usb_printer_vendor_name(vendor: &str) -> Option<&'static str> {
    let v = vendor.trim().to_ascii_lowercase();
    match v.as_str() {
        "03f0" => Some("HP"),
        "04a9" => Some("Canon"),
        "04b8" => Some("Epson"),
        "04f9" => Some("Brother"),
        "04e8" => Some("Samsung"),
        "0924" => Some("Xerox"),
        "05ca" => Some("Ricoh"),
        "0482" => Some("Kyocera"),
        "043d" => Some("Lexmark"),
        "413c" => Some("Dell"),
        "04da" => Some("Panasonic"),
        "132b" => Some("Konica Minolta"),
        "06bc" => Some("OKI"),
        "232b" => Some("Pantum"),
        "0a5f" => Some("Zebra"),
        "0519" => Some("Star Micronics"),
        "1504" => Some("Bixolon"),
        "1d90" => Some("Citizen"),
        "0fe6" | "28e9" | "154f" | "6868" | "20d1" => Some("Xprinter / Máy in nhiệt POS"),
        "067b" | "1a86" => Some("Cáp chuyển USB-Parallel (Máy in cũ)"),
        _ => None,
    }
}

/// Nhận diện hãng/dòng USB Token chữ ký số & đầu đọc thẻ thông minh CCID phổ biến tại Việt Nam.
pub fn usb_smartcard_vendor_name(vendor: &str, _product: &str) -> Option<&'static str> {
    let v = vendor.trim().to_ascii_lowercase();
    match v.as_str() {
        "096e" => Some("Feitian ePass2003 / VNPT-CA / Viettel-CA / BKAV-CA"),
        "08e6" => Some("Gemalto SmartCard Token"),
        "0529" => Some("SafeNet / Thales eToken"),
        "072f" => Some("ACS CCID SmartCard Reader"),
        "0a89" => Some("ActivIdentity USB Token"),
        "04e6" => Some("SCM / Identiv SmartCard Reader"),
        "2022" | "09c3" => Some("USB Token CA Việt Nam"),
        _ => None,
    }
}

/// Trả về `true` khi thiết bị là đầu đọc thẻ thông minh chuẩn USB CCID (`0b`) hoặc USB Token CA đã biết.
pub fn is_usb_smartcard_device(
    vendor: &str,
    product: &str,
    dev_class: &str,
    iface_classes: &[String],
) -> bool {
    dev_class.eq_ignore_ascii_case("0b")
        || iface_classes.iter().any(|c| c.eq_ignore_ascii_case("0b"))
        || usb_smartcard_vendor_name(vendor, product).is_some()
}

/// Nhận diện máy in hóa đơn nhiệt Xprinter / ESC-POS (CHỈ được gọi sau khi đã xác nhận class máy in USB `07` hoặc `/dev/usb/lp*`).
pub fn is_thermal_pos_printer(vendor: &str, product_label: &str) -> bool {
    let v = vendor.trim().to_ascii_lowercase();
    if matches!(
        v.as_str(),
        "0483"
            | "0416"
            | "1fc9"
            | "0fe6"
            | "28e9"
            | "154f"
            | "6868"
            | "20d1"
            | "1504"
            | "0519"
            | "1d90"
    ) {
        return true;
    }
    let lower = product_label.to_ascii_lowercase();
    [
        "xprinter", "pos-58", "pos-80", "pos58", "pos80", "thermal", "zywell", "rongta", "hprt",
        "gprinter", "birch", "bixolon", "receipt",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

pub fn format_usb_device_label(
    vendor: &str,
    product: &str,
    manufacturer: Option<&str>,
    product_name: Option<&str>,
) -> String {
    let mfg = manufacturer
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| usb_printer_vendor_name(vendor));
    let prod = product_name.map(str::trim).filter(|s| !s.is_empty());
    match (mfg, prod) {
        (Some(m), Some(p)) => {
            if p.to_ascii_lowercase().starts_with(&m.to_ascii_lowercase()) {
                p.to_string()
            } else {
                format!("{} {}", m, p)
            }
        }
        (None, Some(p)) => p.to_string(),
        (Some(m), None) => format!("{} ({}:{})", m, vendor, product),
        (None, None) => format!("Máy in USB ({}:{})", vendor, product),
    }
}

pub fn is_usb_printer_device(dev_class: &str, iface_classes: &[String]) -> bool {
    dev_class.eq_ignore_ascii_case("07")
        || iface_classes.iter().any(|c| c.eq_ignore_ascii_case("07"))
}

/// Xác định bộ driver CUPS phù hợp cho máy in USB phổ thông / đời cũ (ngoài nhóm Canon CAPT)
/// và trả về `(tên driver, danh sách gói Debian 13 còn thiếu)`.
pub fn recommend_usb_printer_packages(
    vendor: &str,
    product_label: &str,
    installed_debs: &HashSet<String>,
) -> (&'static str, Vec<String>) {
    let vendor_low = vendor.trim().to_ascii_lowercase();
    let lower = product_label.to_ascii_lowercase();
    let (driver_name, desired): (&str, Vec<&str>) = if is_thermal_pos_printer(&vendor_low, &lower) {
        (
            "ESC/POS nhiệt (CUPS)",
            vec![
                "cups-filters",
                "printer-driver-escpr",
                "printer-driver-gutenprint",
            ],
        )
    } else {
        match vendor_low.as_str() {
            "03f0" => {
                let mut pkgs = vec!["printer-driver-hpcups"];
                let is_zjstream_hp = [
                    "1000",
                    "1005",
                    "1018",
                    "1020",
                    "p1005",
                    "p1006",
                    "p1007",
                    "p1008",
                    "p1505",
                    "m1120",
                    "p1102",
                    "pro p1102",
                ]
                .iter()
                .any(|m| lower.contains(m));
                if is_zjstream_hp {
                    pkgs.push("printer-driver-foo2zjs");
                }
                (
                    if is_zjstream_hp {
                        "hpcups / foo2zjs"
                    } else {
                        "hpcups"
                    },
                    pkgs,
                )
            }
            "04f9" => (
                "brlaser / gutenprint",
                vec!["printer-driver-brlaser", "printer-driver-gutenprint"],
            ),
            "04b8" => (
                "escpr / gutenprint",
                vec!["printer-driver-escpr", "printer-driver-gutenprint"],
            ),
            "04e8" | "0924" | "413c" => (
                "splix / gutenprint",
                vec!["printer-driver-splix", "printer-driver-gutenprint"],
            ),
            "04a9" => ("gutenprint", vec!["printer-driver-gutenprint"]),
            _ => (
                "gutenprint / foomatic",
                vec!["printer-driver-gutenprint", "foomatic-db-compressed-ppds"],
            ),
        }
    };

    let missing: Vec<String> = desired
        .into_iter()
        .filter(|pkg| !installed_debs.contains(*pkg))
        .map(ToString::to_string)
        .collect();
    (driver_name, missing)
}

fn collect_cups_usb_queues() -> Vec<String> {
    let Ok(out) = Command::new("lpstat")
        .arg("-v")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub fn cups_queue_matches_usb_printer(
    queues: &[String],
    vendor: &str,
    serial: Option<&str>,
    label: &str,
) -> bool {
    if queues.is_empty() {
        return false;
    }
    let serial_norm = serial
        .map(str::trim)
        .filter(|s| s.len() >= 4)
        .map(str::to_ascii_lowercase);
    if let Some(ref ser) = serial_norm {
        let needle = format!("serial={}", ser);
        if queues
            .iter()
            .any(|q| q.to_ascii_lowercase().contains(&needle))
        {
            return true;
        }
    }
    let vendor_hint = usb_printer_vendor_name(vendor).map(|v| v.to_ascii_lowercase());
    let model_tokens: Vec<String> = label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3)
        .map(|t| t.to_ascii_lowercase())
        .collect();
    queues.iter().any(|q| {
        let ql = q.to_ascii_lowercase();
        if !(ql.contains("usb://")
            || ql.contains("hp:/usb/")
            || ql.contains("ipp://")
            || ql.contains("ipps://")
            || ql.contains("dnssd://")
            || ql.contains("ccp://"))
        {
            return false;
        }
        // Nếu thiết bị có serial riêng và hàng đợi ghi rõ một `serial=` khác thì không gộp nhầm hai máy cùng hãng.
        if let Some(ref expected_ser) = serial_norm {
            if let Some((_, after)) = ql.split_once("serial=") {
                let q_ser: String = after
                    .chars()
                    .take_while(|c| !matches!(c, '&' | ' ' | '\t' | '\n'))
                    .collect();
                if !q_ser.is_empty() && q_ser != *expected_ser {
                    return false;
                }
            }
        }
        let vendor_ok = vendor_hint
            .as_deref()
            .map(|vh| ql.contains(vh))
            .unwrap_or(false);
        let numeric_model_tokens: Vec<&str> = model_tokens
            .iter()
            .filter(|t| t.chars().any(|c| c.is_ascii_digit()))
            .map(String::as_str)
            .collect();
        let token_ok = numeric_model_tokens.iter().any(|t| ql.contains(t));
        // Nếu cả tên máy lẫn hàng đợi đều chứa mã model có chữ số (vd. lbp2900 vs lbp3300),
        // yêu cầu trùng ít nhất một mã model để không gộp nhầm hai model khác nhau cùng hãng.
        let before_query = ql.split('?').next().unwrap_or(&ql);
        let queue_has_model_num = before_query
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|t| {
                t.len() >= 3
                    && t.chars().any(|c| c.is_ascii_digit())
                    && !matches!(t, "59687" | "631" | "9100")
            });
        if !numeric_model_tokens.is_empty() && queue_has_model_num {
            token_ok
        } else {
            vendor_ok || token_ok
        }
    })
}

fn collect_usbmisc_printer_sysfs_paths_in(usbmisc_dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(usbmisc_dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let fname = entry.file_name().to_string_lossy().to_string();
        if !fname.starts_with("lp") {
            continue;
        }
        let dev_link = entry.path().join("device");
        if let Ok(canon) = fs::canonicalize(&dev_link) {
            // .../usb1/1-2/1-2:1.0 -> lấy thư mục thiết bị cha chứa idVendor/idProduct
            for ancestor in canon.ancestors().take(3) {
                if ancestor.join("idVendor").is_file() && ancestor.join("idProduct").is_file() {
                    out.push(ancestor.to_path_buf());
                    break;
                }
            }
        }
    }
    out
}

fn is_usb_fingerprint_vendor(vendor: &str, product: &str) -> bool {
    match vendor {
        "06cb" | "27c6" | "147e" | "138a" | "1c7a" | "2808" | "10a5" | "2541" => true,
        "04f3" => product.starts_with("0c") || product.starts_with("09"),
        _ => false,
    }
}

fn find_cached_captdriver_deb() -> Option<String> {
    let dir = Path::new("/var/cache/caramos-debs");
    let rd = fs::read_dir(dir).ok()?;
    for entry in rd.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with("printer-driver-captdriver") && name.ends_with(".deb") {
            return Some(entry.path().display().to_string());
        }
    }
    None
}

/// Môi trường ngoại vi USB có thể giả lập cho kiểm thử tích hợp không cần phần cứng thật.
#[derive(Debug, Clone)]
pub struct UsbScanEnv<'a> {
    pub sys_usb_dir: &'a Path,
    pub sys_usbmisc_dir: &'a Path,
    pub cups_queues: &'a [String],
    pub has_rastertocapt: bool,
    pub has_ccpd: bool,
    pub has_cupsd: bool,
    pub has_hci_bluetooth: bool,
    pub has_video_dev: bool,
    pub cached_captdriver_deb: Option<&'a str>,
}

fn detect_usb_peripherals(
    installed_debs: &HashSet<String>,
    firmware_errors: &[String],
) -> Vec<HardwareFinding> {
    let cups_queues = collect_cups_usb_queues();
    let cached_deb = find_cached_captdriver_deb();
    let env = UsbScanEnv {
        sys_usb_dir: Path::new("/sys/bus/usb/devices"),
        sys_usbmisc_dir: Path::new("/sys/class/usbmisc"),
        cups_queues: &cups_queues,
        has_rastertocapt: Path::new("/usr/lib/cups/filter/rastertocapt").is_file(),
        has_ccpd: Path::new("/usr/sbin/ccpd").is_file(),
        has_cupsd: Path::new("/usr/sbin/cupsd").is_file(),
        has_hci_bluetooth: has_any_entry_starting_with("/sys/class/bluetooth", "hci"),
        has_video_dev: has_any_entry_starting_with("/dev", "video"),
        cached_captdriver_deb: cached_deb.as_deref(),
    };
    detect_usb_peripherals_in(&env, installed_debs, firmware_errors)
}

pub fn detect_usb_peripherals_in(
    env: &UsbScanEnv<'_>,
    installed_debs: &HashSet<String>,
    firmware_errors: &[String],
) -> Vec<HardwareFinding> {
    let mut findings = Vec::new();
    let Ok(entries) = fs::read_dir(env.sys_usb_dir) else {
        return findings;
    };

    let mut bt_found = false;
    let mut cam_found = false;
    let mut fp_found = false;
    let mut seen_printers = HashSet::new();
    let mut seen_smartcards = HashSet::new();
    let cups_queues = env.cups_queues;
    let usbmisc_paths = collect_usbmisc_printer_sysfs_paths_in(env.sys_usbmisc_dir);

    let mut usb_device_paths: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.contains(':') || name.starts_with("usb") {
                None
            } else {
                Some(entry.path())
            }
        })
        .collect();
    usb_device_paths.sort();
    for lp_parent in &usbmisc_paths {
        let already = usb_device_paths
            .iter()
            .any(|p| p == lp_parent || fs::canonicalize(p).ok().as_ref() == Some(lp_parent));
        if !already {
            usb_device_paths.push(lp_parent.clone());
        }
    }

    for path in usb_device_paths {
        let vendor = read_trimmed(&path.join("idVendor"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let product = read_trimmed(&path.join("idProduct"))
            .unwrap_or_default()
            .to_ascii_lowercase();
        if vendor.is_empty() || product.is_empty() {
            continue;
        }
        let dev_class = read_trimmed(&path.join("bDeviceClass")).unwrap_or_default();
        let manufacturer = read_trimmed(&path.join("manufacturer"));
        let raw_product = read_trimmed(&path.join("product"));
        let serial = read_trimmed(&path.join("serial"));
        let product_label = format_usb_device_label(
            &vendor,
            &product,
            manufacturer.as_deref(),
            raw_product.as_deref(),
        );
        let iface_classes: Vec<String> = fs::read_dir(&path)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|iface| read_trimmed(&iface.path().join("bInterfaceClass")))
            .collect();
        let printer_key = match serial.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(ser) => format!("{}:{}:{}", vendor, product, ser.to_ascii_lowercase()),
            None => format!("{}:{}", vendor, product),
        };

        // 1. Máy in Canon CAPT (đủ 25 mã USB product ID)
        let mut handled_as_capt = false;
        if vendor == "04a9" {
            if let Some((model, supports_open_capt)) = canon_capt_model_info(&product) {
                handled_as_capt = true;
                if seen_printers.insert(printer_key.clone()) {
                    if supports_open_capt {
                        let ready = installed_debs.contains("printer-driver-captdriver")
                            || env.has_rastertocapt;
                        let mut rec = Vec::new();
                        if !ready {
                            if let Some(cached) = env.cached_captdriver_deb {
                                rec.push(cached.to_string());
                            }
                        }
                        findings.push(HardwareFinding {
                            category: HardwareCategory::Printer,
                            device_name: model.to_string(),
                            driver_in_use: ready.then(|| "captdriver".to_string()),
                            status: if ready {
                                DriverStatus::Working
                            } else {
                                DriverStatus::MissingDriver
                            },
                            explanation: if ready {
                                "Đã sẵn sàng in qua trình điều khiển nguồn mở captdriver.".to_string()
                            } else {
                                "Cần cài gói printer-driver-captdriver để máy in Canon CAPT in ổn định."
                                    .to_string()
                            },
                            recommended_packages: rec,
                            canon_capt_action: if ready {
                                CanonCaptAction::None
                            } else {
                                CanonCaptAction::OpenSourceCaptdriver
                            },
                        });
                    } else {
                        let ready = installed_debs.contains("cndrvcups-capt") || env.has_ccpd;
                        findings.push(HardwareFinding {
                            category: HardwareCategory::Printer,
                            device_name: model.to_string(),
                            driver_in_use: ready.then(|| "cndrvcups-capt".to_string()),
                            status: if ready {
                                DriverStatus::Working
                            } else {
                                DriverStatus::MissingDriver
                            },
                            explanation: if ready {
                                "Đã cài đặt trình điều khiển chính hãng Canon CAPT v2.71.".to_string()
                            } else {
                                "Dòng máy này cần tải và cài bộ trình điều khiển chính hãng Canon CAPT v2.71."
                                    .to_string()
                            },
                            recommended_packages: Vec::new(),
                            canon_capt_action: if ready {
                                CanonCaptAction::None
                            } else {
                                CanonCaptAction::OfficialCanonV271
                            },
                        });
                    }
                }
            }
        }

        // 1b. Mọi máy in USB phổ thông / đời cũ khác (USB Printer Class 07 hoặc thiết bị /dev/usb/lp*)
        let is_usbmisc_lp = fs::canonicalize(&path)
            .ok()
            .map(|c| usbmisc_paths.iter().any(|u| u == &c))
            .unwrap_or(false);
        if !handled_as_capt
            && (is_usb_printer_device(&dev_class, &iface_classes) || is_usbmisc_lp)
            && seen_printers.insert(printer_key)
        {
            let (driver_label, missing_pkgs) =
                recommend_usb_printer_packages(&vendor, &product_label, installed_debs);
            let has_queue = cups_queue_matches_usb_printer(
                cups_queues,
                &vendor,
                serial.as_deref(),
                &product_label,
            );
            let cups_ready = installed_debs.contains("cups") || env.has_cupsd;
            let ready = cups_ready && (has_queue || missing_pkgs.is_empty());
            let mut rec = missing_pkgs;
            if !cups_ready && !rec.iter().any(|p| p == "cups") {
                rec.insert(0, "cups".to_string());
            }
            let explanation = if has_queue {
                "Đã nhận máy in USB và cấu hình hàng đợi CUPS sẵn sàng in.".to_string()
            } else if ready {
                "Đã nhận máy in USB và hệ thống đã có sẵn bộ driver. Nhấn \"Mở Cài đặt Máy in\" nếu cần thêm hàng đợi thủ công hoặc in thử."
                    .to_string()
            } else {
                format!(
                    "Đã nhận máy in USB ({}:{}). Bấm \"Cài driver\" để cài bộ trình điều khiển {} chuẩn Debian 13.",
                    vendor, product, driver_label
                )
            };
            findings.push(HardwareFinding {
                category: HardwareCategory::Printer,
                device_name: product_label.clone(),
                driver_in_use: ready.then(|| format!("CUPS ({})", driver_label)),
                status: if ready {
                    DriverStatus::Working
                } else {
                    DriverStatus::MissingDriver
                },
                explanation,
                recommended_packages: if ready { Vec::new() } else { rec },
                canon_capt_action: CanonCaptAction::None,
            });
        }

        // 1c. USB Token Chữ ký số & Đầu đọc thẻ thông minh CCID (class 0b hoặc vendor CA Việt Nam)
        if is_usb_smartcard_device(&vendor, &product, &dev_class, &iface_classes) {
            let sc_key = match serial.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(ser) => format!("{}:{}:{}", vendor, product, ser.to_ascii_lowercase()),
                None => format!("{}:{}", vendor, product),
            };
            if seen_smartcards.insert(sc_key) {
                let sc_ready = ["pcscd", "libccid", "opensc", "opensc-pkcs11"]
                    .iter()
                    .all(|pkg| installed_debs.contains(*pkg));
                let sc_name = usb_smartcard_vendor_name(&vendor, &product)
                    .map(|hint| format!("{} ({})", hint, product_label))
                    .unwrap_or_else(|| product_label.clone());
                findings.push(HardwareFinding {
                    category: HardwareCategory::SmartCard,
                    device_name: sc_name,
                    driver_in_use: sc_ready.then(|| "pcscd / opensc-pkcs11".to_string()),
                    status: if sc_ready {
                        DriverStatus::Working
                    } else {
                        DriverStatus::MissingDriver
                    },
                    explanation: if sc_ready {
                        "Đã cài đủ bộ dịch vụ Chữ ký số / PKCS#11 (pcscd, libccid, OpenSC). Mở Tùy biến → Văn phòng VN để đăng ký vào Firefox ESR."
                            .to_string()
                    } else {
                        "Đã phát hiện USB Token / đầu đọc thẻ CCID. Bấm \"Cài driver\" để cài pcscd, libccid, OpenSC & libnss3-tools."
                            .to_string()
                    },
                    recommended_packages: if sc_ready {
                        Vec::new()
                    } else {
                        vn_office::VN_ADMIN_APT_PACKAGES
                            .iter()
                            .map(|s| (*s).to_string())
                            .collect()
                    },
                    canon_capt_action: CanonCaptAction::None,
                });
            }
        }

        // 2. Đầu đọc vân tay USB
        if !fp_found && is_usb_fingerprint_vendor(&vendor, &product) {
            fp_found = true;
            let fprint_ready =
                installed_debs.contains("fprintd") && installed_debs.contains("libpam-fprintd");
            findings.push(HardwareFinding {
                category: HardwareCategory::Fingerprint,
                device_name: product_label.clone(),
                driver_in_use: fprint_ready.then(|| "libfprint".to_string()),
                status: if fprint_ready {
                    DriverStatus::Working
                } else {
                    DriverStatus::MissingDriver
                },
                explanation: if fprint_ready {
                    "Đã cài dịch vụ nhận diện vân tay fprintd.".to_string()
                } else {
                    "Cài gói fprintd & libpam-fprintd nếu muốn đăng nhập bằng cảm biến vân tay."
                        .to_string()
                },
                recommended_packages: if fprint_ready {
                    Vec::new()
                } else {
                    vec!["fprintd".to_string(), "libpam-fprintd".to_string()]
                },
                canon_capt_action: CanonCaptAction::None,
            });
        }

        // 3. Bluetooth USB chuẩn (e0/01/01 ở cấp thiết bị hoặc interface — tránh nhầm Android USB RNDIS e0/01/03)
        if !bt_found {
            let dev_sub = read_trimmed(&path.join("bDeviceSubClass")).unwrap_or_default();
            let dev_proto = read_trimmed(&path.join("bDeviceProtocol")).unwrap_or_default();
            let is_bt_dev = is_usb_bluetooth_triplet(&dev_class, &dev_sub, &dev_proto);
            let is_bt_iface = !is_bt_dev
                && fs::read_dir(&path)
                    .ok()
                    .map(|sub| {
                        sub.flatten().any(|iface| {
                            let ic = read_trimmed(&iface.path().join("bInterfaceClass"))
                                .unwrap_or_default();
                            let isub = read_trimmed(&iface.path().join("bInterfaceSubClass"))
                                .unwrap_or_default();
                            let iproto = read_trimmed(&iface.path().join("bInterfaceProtocol"))
                                .unwrap_or_default();
                            is_usb_bluetooth_triplet(&ic, &isub, &iproto)
                        })
                    })
                    .unwrap_or(false);
            if is_bt_dev || is_bt_iface {
                bt_found = true;
                let hci_ok = env.has_hci_bluetooth;
                let bt_fw_err = has_firmware_error_matching(
                    firmware_errors,
                    &["bluetooth", "rtl_bt", "intel/ibt"],
                );
                let (status, explanation, rec) = if hci_ok && !bt_fw_err {
                    (
                        DriverStatus::Working,
                        "Bộ thu phát Bluetooth đang hoạt động bình thường.".to_string(),
                        Vec::new(),
                    )
                } else {
                    (
                        DriverStatus::MissingFirmware,
                        "Bluetooth phát hiện lỗi hoặc thiếu firmware.".to_string(),
                        vec![
                            "firmware-realtek".to_string(),
                            "firmware-iwlwifi".to_string(),
                            "firmware-atheros".to_string(),
                        ],
                    )
                };
                findings.push(HardwareFinding {
                    category: HardwareCategory::Bluetooth,
                    device_name: product_label.clone(),
                    driver_in_use: hci_ok.then(|| "btusb".to_string()),
                    status,
                    explanation,
                    recommended_packages: rec,
                    canon_capt_action: CanonCaptAction::None,
                });
            }
        }

        // 4. Webcam USB (interface class 0e)
        if !cam_found {
            let is_video = fs::read_dir(&path)
                .ok()
                .map(|sub| {
                    sub.flatten().any(|iface| {
                        read_trimmed(&iface.path().join("bInterfaceClass"))
                            .map(|c| c.eq_ignore_ascii_case("0e"))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);
            if is_video {
                cam_found = true;
                let video_dev_ok = env.has_video_dev;
                findings.push(HardwareFinding {
                    category: HardwareCategory::Webcam,
                    device_name: product_label,
                    driver_in_use: video_dev_ok.then(|| "uvcvideo".to_string()),
                    status: if video_dev_ok {
                        DriverStatus::Working
                    } else {
                        DriverStatus::MissingDriver
                    },
                    explanation: if video_dev_ok {
                        "Camera chuẩn UVC đã sẵn sàng cho họp trực tuyến.".to_string()
                    } else {
                        "Không tìm thấy thiết bị /dev/video cho camera này.".to_string()
                    },
                    recommended_packages: Vec::new(),
                    canon_capt_action: CanonCaptAction::None,
                });
            }
        }
    }

    findings
}

pub fn is_usb_bluetooth_triplet(class: &str, subclass: &str, protocol: &str) -> bool {
    class.eq_ignore_ascii_case("e0")
        && subclass.eq_ignore_ascii_case("01")
        && protocol.eq_ignore_ascii_case("01")
}

/// Gỡ bỏ các gói GTK2 cũ đã bị loại khỏi Debian 13 Trixie (`libglade2-0`, `libgtk2.0-0`) khỏi trường `Depends:`
/// của gói `.deb` Canon CAPT v2.71 (chỉ dùng cho giao diện theo dõi cũ, không ảnh hưởng daemon `ccpd` & bộ lọc CUPS).
pub fn strip_obsolete_debian_depends_from_control(control: &str) -> String {
    let mut out = String::with_capacity(control.len());
    for line in control.lines() {
        if let Some(rest) = line.strip_prefix("Depends:") {
            let kept: Vec<&str> = rest
                .split(',')
                .map(str::trim)
                .filter(|item| {
                    let pkg_name = item
                        .split(|c: char| c.is_whitespace() || c == '(' || c == '|')
                        .next()
                        .unwrap_or("");
                    !item.is_empty() && !matches!(pkg_name, "libglade2-0" | "libgtk2.0-0")
                })
                .collect();
            if !kept.is_empty() {
                out.push_str("Depends: ");
                out.push_str(&kept.join(", "));
                out.push('\n');
            }
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

fn repack_canon_capt_deb_for_trixie(src_deb: &Path, work_root: &Path, idx: usize) -> PathBuf {
    let unpack_dir = work_root.join(format!("unpack-{}", idx));
    let _ = fs::remove_dir_all(&unpack_dir);
    let ok_extract = Command::new("dpkg-deb")
        .arg("-R")
        .arg(src_deb)
        .arg(&unpack_dir)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok_extract {
        return src_deb.to_path_buf();
    }
    let ctrl_path = unpack_dir.join("DEBIAN/control");
    let Ok(raw_ctrl) = fs::read_to_string(&ctrl_path) else {
        return src_deb.to_path_buf();
    };
    let patched = strip_obsolete_debian_depends_from_control(&raw_ctrl);
    if patched == raw_ctrl {
        let _ = fs::remove_dir_all(&unpack_dir);
        return src_deb.to_path_buf();
    }
    if fs::write(&ctrl_path, patched.as_bytes()).is_err() {
        let _ = fs::remove_dir_all(&unpack_dir);
        return src_deb.to_path_buf();
    }
    let dst_deb = work_root.join(
        src_deb
            .file_name()
            .unwrap_or_else(|| std::ffi::OsStr::new("repacked.deb")),
    );
    let ok_build = Command::new("dpkg-deb")
        .arg("-b")
        .arg(&unpack_dir)
        .arg(&dst_deb)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = fs::remove_dir_all(&unpack_dir);
    if ok_build && dst_deb.is_file() {
        dst_deb
    } else {
        src_deb.to_path_buf()
    }
}

fn canon_capt_v271_queue_and_ppd(product_id: &str) -> Option<(&'static str, &'static str)> {
    match product_id {
        "260a" => Some(("Canon_LBP810", "CNCUPSLBP1120CAPTK.ppd")),
        "2617" => Some(("Canon_LBP1210", "CNCUPSLBP1210CAPTK.ppd")),
        "262b" => Some(("Canon_LBP1120", "CNCUPSLBP1120CAPTK.ppd")),
        "2636" => Some(("Canon_LBP3200", "CNCUPSLBP3200CAPTK.ppd")),
        "2654" => Some(("Canon_LBP3600", "CNCUPSLBP3500CAPTK.ppd")),
        "2657" => Some(("Canon_LBP3210", "CNCUPSLBP3210CAPTK.ppd")),
        "266e" => Some(("Canon_LBP5200", "CNCUPSLBP5200CAPTK.ppd")),
        "2679" => Some(("Canon_LBP5000", "CNCUPSLBP5000CAPTK.ppd")),
        "267e" => Some(("Canon_LBP3300", "CNCUPSLBP3300CAPTK.ppd")),
        "268b" => Some(("Canon_LBP3500", "CNCUPSLBP3500CAPTK.ppd")),
        "26a1" => Some(("Canon_LBP5300", "CNCUPSLBP5300CAPTK.ppd")),
        "26a4" => Some(("Canon_LBP5100", "CNCUPSLBP5100CAPTK.ppd")),
        "26b9" => Some(("Canon_LBP3310", "CNCUPSLBP3310CAPTK.ppd")),
        "26ba" => Some(("Canon_LBP5050", "CNCUPSLBP5050CAPTK.ppd")),
        "26ea" => Some(("Canon_LBP9100C", "CNCUPSLBP9100CCAPTK.ppd")),
        "26f1" => Some(("Canon_LBP7200C", "CNCUPSLBP7200CCAPTK.ppd")),
        "26ff" => Some(("Canon_LBP6300", "CNCUPSLBP6300CAPTK.ppd")),
        "271b" => Some(("Canon_LBP6200", "CNCUPSLBP6200CAPTK.ppd")),
        "271c" => Some(("Canon_LBP7018C", "CNCUPSLBP7018CCAPTK.ppd")),
        "2771" => Some(("Canon_LBP6020", "CNCUPSLBP6020CAPTK.ppd")),
        _ => None,
    }
}

pub fn register_connected_canon_capt_v271_queues() {
    let mut registered_any = false;
    let Ok(usb_entries) = fs::read_dir("/dev/usb") else {
        return;
    };
    for entry in usb_entries.flatten() {
        let fname = entry.file_name().to_string_lossy().to_string();
        let Some(rest) = fname.strip_prefix("canon-capt-") else {
            continue;
        };
        let pid = rest.split('-').next().unwrap_or("").to_ascii_lowercase();
        let Some((queue_name, ppd_file)) = canon_capt_v271_queue_and_ppd(&pid) else {
            continue;
        };
        let ppd_path = Path::new("/usr/share/cups/model").join(ppd_file);
        if !ppd_path.is_file() {
            continue;
        }
        let dev_node = entry.path().display().to_string();
        let already = Command::new("lpstat")
            .args(["-p", queue_name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !already {
            let _ = Command::new("lpadmin")
                .args([
                    "-p",
                    queue_name,
                    "-m",
                    ppd_file,
                    "-v",
                    "ccp://localhost:59687",
                    "-E",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = Command::new("ccpdadmin")
            .args(["-p", queue_name, "-o", &dev_node])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        registered_any = true;
    }
    if registered_any {
        let _ = Command::new("systemctl")
            .args(["restart", "ccpd"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Tải, xác thực SHA-256 và cài đặt bộ trình điều khiển chính hãng Canon CAPT v2.71 (kèm thư viện `i386` cần thiết).
pub fn run_privileged_install_canon_capt_v271() -> Result<(), CaramDesktopError> {
    let stage_dir = PathBuf::from("/var/cache/caramos-canon-capt");
    fs::create_dir_all(&stage_dir).map_err(|e| CaramDesktopError::Io {
        context: "Tạo vùng đệm Canon CAPT".to_string(),
        source: e,
    })?;

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(600))
        .build();
    let resp = agent
        .get(CANON_CAPT_V271_URL)
        .set("User-Agent", "caramos-driver-check/0.1")
        .call()
        .map_err(|e| CaramDesktopError::Network {
            url: CANON_CAPT_V271_URL.to_string(),
            reason: e.to_string(),
        })?;

    let tar_path = stage_dir.join("linux-capt-drv-v271-uken.tar.gz");
    let mut reader = resp.into_reader();
    let mut f = fs::File::create(&tar_path).map_err(|e| CaramDesktopError::Io {
        context: "Tạo tệp tải Canon CAPT".to_string(),
        source: e,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| CaramDesktopError::Network {
                url: CANON_CAPT_V271_URL.to_string(),
                reason: e.to_string(),
            })?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
            f.write_all(chunk).map_err(|e| CaramDesktopError::Io {
                context: "Ghi gói Canon CAPT".to_string(),
                source: e,
            })?;
        }
    }
    let actual_sha = hex::encode(hasher.finalize());
    if actual_sha != CANON_CAPT_V271_SHA256 {
        let _ = fs::remove_file(&tar_path);
        return Err(CaramDesktopError::ChecksumMismatch {
            file: "linux-capt-drv-v271-uken.tar.gz".to_string(),
        });
    }

    const SAFE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
    let _ = Command::new("dpkg")
        .env("PATH", SAFE_PATH)
        .args(["--add-architecture", "i386"])
        .status();
    let _ = Command::new("apt-get")
        .env("PATH", SAFE_PATH)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(["-o", "DPkg::Lock::Timeout=120", "update"])
        .status();

    let extract_dir = stage_dir.join("extracted");
    let _ = fs::remove_dir_all(&extract_dir);
    let _ = fs::create_dir_all(&extract_dir);
    let tar_s = tar_path.to_string_lossy();
    let ext_s = extract_dir.to_string_lossy();
    let ok_tar = Command::new("tar")
        .args(["-xzf", tar_s.as_ref(), "-C", ext_s.as_ref()])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok_tar {
        return Err(CaramDesktopError::CommandFailed {
            action: "tar -xzf Canon CAPT".to_string(),
            detail: "Không thể giải nén gói Canon CAPT v2.71".to_string(),
        });
    }

    let deb_dir = extract_dir.join("linux-capt-drv-v271-uken/64-bit_Driver/Debian");
    let mut debs: Vec<PathBuf> = fs::read_dir(&deb_dir)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("deb"))
        .collect();
    debs.sort();
    if debs.is_empty() {
        return Err(CaramDesktopError::CommandFailed {
            action: "Canon CAPT Debian debs".to_string(),
            detail: "Không tìm thấy gói cndrvcups-*.deb trong bản tải về".to_string(),
        });
    }

    let repack_dir = stage_dir.join("repacked");
    let _ = fs::create_dir_all(&repack_dir);
    let repacked_debs: Vec<PathBuf> = debs
        .iter()
        .enumerate()
        .map(|(idx, d)| repack_canon_capt_deb_for_trixie(d, &repack_dir, idx))
        .collect();

    let mut install_cmd = Command::new("apt-get");
    install_cmd
        .env("PATH", SAFE_PATH)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args([
            "-o",
            "DPkg::Lock::Timeout=120",
            "install",
            "-y",
            "--no-install-recommends",
            "libc6:i386",
            "libpopt0:i386",
            "libxml2:i386",
            "zlib1g:i386",
            "libstdc++6:i386",
            "libgcc-s1:i386",
        ]);
    for d in &repacked_debs {
        install_cmd.arg(d);
    }
    let out = install_cmd
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "apt-get".to_string(),
            source: e,
        })?;
    let _ = fs::remove_dir_all(&stage_dir);

    if out.status.success() {
        let _ = Command::new("systemctl")
            .args(["enable", "--now", "ccpd"])
            .status();
        register_connected_canon_capt_v271_queues();
        Ok(())
    } else {
        Err(CaramDesktopError::CommandFailed {
            action: "Cài Canon CAPT v2.71".to_string(),
            detail: summarize_stderr(&out.stderr, "Cài đặt cndrvcups-capt thất bại"),
        })
    }
}

pub fn run_full_hardware_scan() -> DriverScanReport {
    let secure_boot_enabled = detect_secure_boot_enabled();
    let cmdline = fs::read_to_string("/proc/cmdline").unwrap_or_default();
    let nomodeset_active = detect_nomodeset_in_cmdline(&cmdline);
    let is_live_usb = is_live_environment();
    let is_virtual_machine = detect_virtual_machine();
    let kernel_release = detect_kernel_release();
    let root_free_mb = detect_root_free_mb();
    let blacklisted = collect_blacklisted_modules();
    let firmware_errors = collect_kernel_firmware_errors();
    let installed_debs = snapshot_installed_debs();

    let mut findings = Vec::new();
    for dev in read_sysfs_pci_devices() {
        if let Some(mut finding) = classify_pci_device(
            &dev,
            &blacklisted,
            &firmware_errors,
            nomodeset_active,
            is_virtual_machine,
        ) {
            if finding.status == DriverStatus::MissingFirmware
                && !finding.recommended_packages.is_empty()
                && finding
                    .recommended_packages
                    .iter()
                    .all(|p| installed_debs.contains(p))
            {
                finding.recommended_packages.clear();
                if finding.driver_in_use.is_some() {
                    finding.status = DriverStatus::Working;
                    finding.explanation =
                        "Thiết bị đã nhận trình điều khiển và gói firmware sẵn sàng.".to_string();
                } else {
                    finding.status = DriverStatus::NeedsReboot;
                    finding.explanation =
                        "Gói firmware đã được cài — hãy khởi động lại máy để nạp đầy đủ."
                            .to_string();
                }
            }
            findings.push(finding);
        }
    }
    findings.extend(detect_usb_peripherals(&installed_debs, &firmware_errors));

    DriverScanReport {
        secure_boot_enabled,
        nomodeset_active,
        is_live_usb,
        is_virtual_machine,
        kernel_release,
        root_free_mb,
        findings,
        firmware_errors,
    }
}

fn fingerprint_state_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?;
    Some(base.join("caramos").join("driver-fingerprint.sha256"))
}

pub fn load_saved_fingerprint() -> Option<String> {
    let path = fingerprint_state_path()?;
    read_trimmed(&path)
}

pub fn save_fingerprint(fp: &str) -> Result<(), CaramDesktopError> {
    let Some(path) = fingerprint_state_path() else {
        return Ok(());
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| CaramDesktopError::Io {
            context: format!("Tạo thư mục '{}'", parent.display()),
            source: e,
        })?;
        let mut tmp = NamedTempFile::new_in(parent).map_err(|e| CaramDesktopError::Io {
            context: "Tạo tệp tạm lưu dấu vân tay phần cứng".to_string(),
            source: e,
        })?;
        writeln!(tmp, "{}", fp).map_err(|e| CaramDesktopError::Io {
            context: "Ghi dấu vân tay phần cứng".to_string(),
            source: e,
        })?;
        tmp.as_file()
            .sync_all()
            .map_err(|e| CaramDesktopError::Io {
                context: "fsync dấu vân tay phần cứng".to_string(),
                source: e,
            })?;
        tmp.persist(&path).map_err(|e| CaramDesktopError::Io {
            context: format!("Lưu '{}'", path.display()),
            source: e.error,
        })?;
    }
    Ok(())
}

pub fn open_external_url(url: &str) {
    if url.is_empty()
        || url.len() > 2048
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || !(url.starts_with("https://") || url.starts_with("http://"))
    {
        return;
    }
    let _ = Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn parse_install_link_accepts_valid_flathub_id_and_strips_query() {
        let id = parse_install_link("caramos-app://install/org.videolan.VLC?from=caramos").unwrap();
        assert_eq!(id, "org.videolan.VLC");
    }

    #[test]
    fn parse_install_link_rejects_malicious_inputs() {
        assert!(parse_install_link("caramos-app://install/org.bad;rm -rf /").is_err());
        assert!(parse_install_link("caramos-app://install/notenough").is_err());
        assert!(parse_install_link("https://flathub.org/org.videolan.VLC").is_err());
    }

    #[test]
    fn vietnamese_diacritic_search_matches_accented_and_unaccented() {
        assert!(matches_vietnamese_query("Cốc Cốc", "coc coc"));
        assert!(matches_vietnamese_query("Đồ họa (GPU)", "do hoa"));
        assert!(matches_vietnamese_query(
            "Bộ ứng dụng văn phòng",
            "VAN PHONG"
        ));
        assert!(!matches_vietnamese_query("Firefox ESR", "zalo"));
    }

    #[test]
    fn validate_apt_target_rejects_traversal_and_shell_chars() {
        assert!(validate_apt_target("libreoffice-l10n-vi").is_ok());
        assert!(validate_apt_target("ttf-mscorefonts-installer").is_ok());
        assert!(validate_apt_target("vlc;rm -rf /").is_err());
        assert!(validate_apt_target("/etc/passwd").is_err());
        assert!(validate_apt_target("/tmp/caramos-../evil.deb").is_err());
    }

    #[test]
    fn classify_pci_detects_nvidia_with_headers_and_skips_vm_gpu() {
        let dev = PciDeviceInfo {
            slot: "0000:01:00.0".to_string(),
            vendor_id: 0x10de,
            device_id: 0x2504,
            class_code: 0x030000,
            driver: Some("nouveau".to_string()),
            human_name: "NVIDIA GeForce RTX 3060".to_string(),
        };
        let finding = classify_pci_device(&dev, &BTreeSet::new(), &[], false, false).unwrap();
        assert_eq!(finding.status, DriverStatus::MissingDriver);
        assert!(finding
            .recommended_packages
            .contains(&"nvidia-driver".to_string()));
        assert!(finding
            .recommended_packages
            .contains(&"linux-headers-amd64".to_string()));

        let vm_finding = classify_pci_device(&dev, &BTreeSet::new(), &[], false, true).unwrap();
        assert_eq!(vm_finding.status, DriverStatus::Working);
    }

    #[test]
    fn canon_capt_covers_lbp2900_and_official_models() {
        assert_eq!(
            canon_capt_model_info("2676"),
            Some(("Canon LBP2900 / LBP2900B (CAPT)", true))
        );
        assert_eq!(
            canon_capt_model_info("26ff"),
            Some(("Canon LBP6300dn (CAPT)", false))
        );
    }

    #[test]
    fn catalog_has_unique_ids_and_all_six_categories() {
        let mut ids = HashSet::new();
        let mut cats = HashSet::new();
        for entry in CARAMOS_APP_CATALOG {
            assert!(ids.insert(entry.id), "Trùng ID ứng dụng: {}", entry.id);
            assert!(!entry.pros.is_empty());
            cats.insert(entry.category);
        }
        assert_eq!(cats.len(), AppCategory::ALL.len());
    }

    #[test]
    fn debian_sources_patcher_enables_contrib_and_nonfree_cleanly() {
        let minimal = "deb cdrom:[Debian 13]/ trixie main\ndeb http://deb.debian.org/debian trixie main non-free-firmware\ndeb http://security.debian.org/debian-security/ trixie-security main\n";
        let patched = patch_debian_sources_list(minimal);
        assert!(patched.contains("# deb cdrom:[Debian 13]/ trixie main"));
        assert!(patched.contains(
            "deb http://deb.debian.org/debian trixie main non-free-firmware contrib non-free"
        ));
        assert!(patched.contains("deb http://security.debian.org/debian-security/ trixie-security main contrib non-free non-free-firmware"));

        let deb822 = "Types: deb\nURIs: https://deb.debian.org/debian\nSuites: trixie\nComponents: main non-free-firmware\n";
        let patched822 = patch_debian_deb822_sources(deb822);
        assert!(patched822.contains("Components: main non-free-firmware contrib non-free"));

        let groups = split_batch_args(&[
            "/tmp/caramos-chrome.deb".to_string(),
            "--next".to_string(),
            "ttf-mscorefonts-installer".to_string(),
        ]);
        assert_eq!(groups.len(), 2);
        let parsed = parse_batch_install_output(
            "CARAMOS_BATCH_OK:0\nCARAMOS_BATCH_ERR:1:E: missing\n",
            2,
            "fallback",
        );
        assert_eq!(parsed, vec![Ok(()), Err("E: missing".to_string())]);
    }

    #[test]
    fn redact_sensitive_log_preserves_substrings_like_locale_and_clock() {
        let raw = "User loc logged in at /home/loc/docs on loc@myhost with locale=vi_VN.UTF-8 clock=ok block=1 localhost";
        let out = redact_sensitive_log_with(raw, Some("/home/loc"), Some("loc"), Some("myhost"));
        assert!(out.contains("User <user> logged in at ~/docs on <user>@<host>"));
        assert!(out.contains("locale=vi_VN.UTF-8"));
        assert!(out.contains("clock=ok"));
        assert!(out.contains("block=1"));
        assert!(out.contains("localhost"));

        let short_user = redact_sensitive_log_with(
            "Chế độ an toàn tại /home/an/test và an@box",
            Some("/home/an"),
            Some("an"),
            Some("box"),
        );
        assert!(short_user.contains("Chế độ an toàn"));
        assert!(short_user.contains("~/test"));
        assert!(short_user.contains("<user>@<host>"));
    }

    #[test]
    fn appimage_selector_broadcom_nomodeset_usb_bt_and_canon_repack_helpers() {
        assert_eq!(
            select_amd64_appimage_url(&[
                ("Zalo-arm64.AppImage", "https://example.invalid/arm64"),
                ("Zalo-x86_64.AppImage", "https://example.invalid/x86_64"),
            ])
            .as_deref(),
            Some("https://example.invalid/x86_64")
        );

        let brcm_modern = PciDeviceInfo {
            slot: "0000:02:00.0".to_string(),
            vendor_id: 0x14e4,
            device_id: 0x43ba,
            class_code: 0x028000,
            driver: Some("brcmfmac".to_string()),
            human_name: "Broadcom BCM43602".to_string(),
        };
        let brcm_fw_finding = classify_pci_device(
            &brcm_modern,
            &BTreeSet::new(),
            &["Direct firmware load for brcm/brcmfmac43602-pcie.bin failed".to_string()],
            false,
            false,
        )
        .unwrap();
        assert_eq!(
            brcm_fw_finding.recommended_packages,
            vec!["firmware-brcm80211"]
        );

        let nvidia_dev = PciDeviceInfo {
            slot: "0000:01:00.0".to_string(),
            vendor_id: 0x10de,
            device_id: 0x2504,
            class_code: 0x030000,
            driver: None,
            human_name: "NVIDIA RTX 3060".to_string(),
        };
        let nomodeset_finding =
            classify_pci_device(&nvidia_dev, &BTreeSet::new(), &[], true, false).unwrap();
        assert_eq!(nomodeset_finding.status, DriverStatus::Blocked);
        assert!(nomodeset_finding
            .recommended_packages
            .contains(&"nvidia-driver".to_string()));

        assert!(is_usb_bluetooth_triplet("e0", "01", "01"));
        assert!(!is_usb_bluetooth_triplet("e0", "01", "03"));

        let ctrl = "Package: cndrvcups-common\nDepends: libc6 (>= 2.15), libglade2-0 (>= 1:2.6.1), libgtk2.0-0, cups\n";
        let stripped = strip_obsolete_debian_depends_from_control(ctrl);
        assert!(!stripped.contains("libglade2-0"));
        assert!(!stripped.contains("libgtk2.0-0"));
        assert!(stripped.contains("Depends: libc6 (>= 2.15), cups"));
    }

    #[test]
    fn universal_usb_printer_and_canon_capt_id_mapping_work() {
        assert_eq!(
            canon_capt_model_info("2676"),
            Some(("Canon LBP2900 / LBP2900B (CAPT)", true))
        );
        assert_eq!(
            canon_capt_model_info("267e"),
            Some(("Canon LBP3300 (CAPT)", false))
        );
        assert_eq!(
            canon_capt_model_info("2679"),
            Some(("Canon LBP5000 (CAPT)", false))
        );
        assert_eq!(
            canon_capt_model_info("26f1"),
            Some(("Canon LBP7200C (CAPT)", false))
        );

        assert!(is_usb_printer_device("00", &["07".to_string()]));
        assert!(is_usb_printer_device("07", &[]));
        assert!(!is_usb_printer_device("00", &["08".to_string()]));

        assert_eq!(
            format_usb_device_label(
                "03f0",
                "2b17",
                Some("Hewlett-Packard"),
                Some("HP LaserJet 1020")
            ),
            "Hewlett-Packard HP LaserJet 1020"
        );
        assert_eq!(
            format_usb_device_label("03f0", "2b17", Some("HP"), Some("HP LaserJet 1020")),
            "HP LaserJet 1020"
        );

        let empty_debs = HashSet::new();
        let (_, hp_missing) =
            recommend_usb_printer_packages("03f0", "HP LaserJet 1020", &empty_debs);
        assert!(hp_missing.contains(&"printer-driver-hpcups".to_string()));
        assert!(hp_missing.contains(&"printer-driver-foo2zjs".to_string()));

        let (_, br_missing) =
            recommend_usb_printer_packages("04f9", "Brother HL-2240D", &empty_debs);
        assert!(br_missing.contains(&"printer-driver-brlaser".to_string()));

        let queues = vec![
            "device for HP_LaserJet_1020: usb://HP/LaserJet%201020?serial=FN12345".to_string(),
        ];
        assert!(cups_queue_matches_usb_printer(
            &queues,
            "03f0",
            Some("FN12345"),
            "HP LaserJet 1020"
        ));
    }

    #[test]
    fn gtk_renderer_guard_and_catalog_parity_work() {
        let no_gpu: HashSet<String> = HashSet::new();
        assert_eq!(
            choose_gtk_renderer(None, &no_gpu, Some(16 * 1024 * 1024)),
            Some("cairo")
        );
        let mut intel = HashSet::new();
        intel.insert("i915".to_string());
        assert_eq!(
            choose_gtk_renderer(None, &intel, Some(8 * 1024 * 1024)),
            Some("cairo")
        );
        assert_eq!(
            choose_gtk_renderer(None, &intel, Some(16 * 1024 * 1024)),
            None
        );
        assert_eq!(
            choose_gtk_renderer(Some("gl"), &no_gpu, Some(2 * 1024 * 1024)),
            None
        );

        let mut ids = HashSet::new();
        for entry in CARAMOS_APP_CATALOG {
            assert!(ids.insert(entry.id), "Trùng ID ứng dụng: {}", entry.id);
        }
        assert!(ids.contains("chitup-office"));
        assert!(ids.contains("veyon"));
    }
}
