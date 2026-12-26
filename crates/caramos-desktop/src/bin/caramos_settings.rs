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

//! Trung tâm Tùy biến & Điều khiển CaramOS (`caramos-settings`)
//! 100% thuần Rust (GTK4 + libadwaita), thay thế `gnome-tweaks` (Python GTK3) và `baobab`
//! (phân tích dung lượng ổ đĩa), đồng bộ thiết kế thực vật Việt Nam CaramOS (Sáng & Tối).

use adw::prelude::*;
use caramos_desktop::de_settings::{
    apply_accent_color, apply_dark_mode, apply_font_settings, apply_graphics_override,
    apply_wallpaper, clean_thumbnails_cache_in, collect_system_summary,
    discover_caramos_wallpapers, is_valid_hex_color, list_local_mounts,
    measure_reclaimable_space_in, read_appearance_state, read_panel_and_window_state_for,
    read_performance_state, run_restore_look, scan_directory_top_entries, set_clock_options_for,
    set_daily_wallpaper, set_ding_options, set_education_lang, set_night_light,
    set_panel_align_left, set_panel_size, set_power_profile, set_window_behavior, spawn_detached,
    user_home, DesktopKind, DirUsageScan, GraphicsOverrideMode, ACCENT_PRESETS, FONT_FAMILIES,
};
use caramos_desktop::looks::{
    apply_look_profile, capture_current_look_profile, export_look_file, has_undo_look,
    import_look_file, preset_profile, undo_last_look, LookPresetId,
};
use caramos_desktop::task_monitor::{
    empty_user_trash, format_bytes, list_startup_apps, run_memory_compact_privileged,
    set_startup_app_enabled,
};
use caramos_desktop::vn_office::{
    convert_text_file_to_unicode, convert_vietnamese_text, inspect_smartcard_status,
    register_opensc_in_firefox_profiles, resolve_user_templates_dir, sync_nd30_templates_to_user,
    VnConvertMode, VN_ADMIN_APT_PACKAGES,
};
use caramos_desktop::win_migrate::{
    copy_selected_categories, discover_windows_users_in, discover_windows_volumes,
    mount_ntfs_readonly, scan_windows_profile_categories, MigrateCategory, MigrateCategorySummary,
    MigrateProgress, MigrateResult, WindowsVolumeStatus,
};
use caramos_desktop::{
    apply_gtk_renderer_guard, build_caramos_logo_image, install_caramos_css, read_caramos_version,
};
use gtk4::{gio, glib};
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;

const APP_ID: &str = "org.caramos.Settings";

type ScanCallback = Rc<dyn Fn(PathBuf)>;
type ScanSlot = Rc<RefCell<Option<ScanCallback>>>;

const SETTINGS_CSS: &str = r#"
.cs-sidebar {
    background-color: @caramos_card_bg;
    border-right: 1px solid @caramos_line_color;
    padding: 14px 10px;
}

.cs-nav-btn {
    border-radius: 11px;
    padding: 9px 12px;
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    color: @caramos_body_fg;
    font-weight: 600;
}

.cs-nav-btn:hover {
    background-color: rgba(47, 113, 72, 0.09);
}

.cs-nav-btn:checked {
    background-color: @caramos_selected_bg;
    border-color: @caramos_selected_ring;
    color: @caramos_forest_heading;
    font-weight: 700;
}

.cs-swatch-dot {
    min-width: 18px;
    min-height: 18px;
    border-radius: 999px;
    border: 1px solid rgba(0, 0, 0, 0.18);
}

.cs-choice-btn {
    padding: 10px 14px;
    border-radius: 12px;
    background-color: @caramos_card_bg;
    background-image: none;
    border: 1px solid @caramos_line_color;
    color: @caramos_body_fg;
    font-weight: 600;
}

.cs-choice-btn:hover {
    border-color: @caramos_selected_ring;
    background-color: @caramos_selected_bg;
}

.cs-choice-btn:checked {
    border: 2px solid @caramos_selected_ring;
    background-color: @caramos_selected_bg;
    color: @caramos_forest_heading;
    font-weight: 700;
}

.cs-disk-bar trough {
    min-height: 9px;
    border-radius: 999px;
    background-color: rgba(128, 128, 128, 0.18);
}

.cs-disk-bar progress {
    min-height: 9px;
    border-radius: 999px;
    background-color: @caramos_forest_cta;
}

.cs-wp-card {
    padding: 8px;
    border-radius: 12px;
    background-color: @caramos_card_bg;
    border: 1px solid @caramos_line_color;
}

.cs-wp-card:hover {
    border-color: @caramos_selected_ring;
    background-color: @caramos_selected_bg;
}

.cs-look-dot-caramos { background-color: #1f4f32; }
.cs-look-dot-caramos-classic { background-color: #1f4f32; }
.cs-look-dot-windows { background-color: #0067c0; }
.cs-look-dot-macos { background-color: #2b6cb0; }
.cs-look-dot-hyprland { background-color: #5e81ac; }
.cs-look-dot-unity { background-color: #e95420; }
"#;

fn install_settings_css() {
    if let Some(display) = gtk4::gdk::Display::default() {
        let provider = gtk4::CssProvider::new();
        provider.load_from_string(SETTINGS_CSS);
        gtk4::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
        );
    }
}

fn parse_initial_page(args: &[String]) -> &'static str {
    let mut i = 1usize;
    while let Some(arg) = args.get(i) {
        if let Some(val) = arg.strip_prefix("--page=") {
            return normalize_page_name(val);
        }
        if arg == "--page" {
            if let Some(val) = args.get(i + 1) {
                return normalize_page_name(val);
            }
        }
        if arg == "--storage" || arg == "--disk" {
            return "storage";
        }
        i += 1;
    }
    "appearance"
}

fn normalize_page_name(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "looks" | "style" | "styles" | "preset" | "presets" => "looks",
        "panel" | "taskbar" | "window" => "panel",
        "office" | "vn-office" | "token" | "tcvn" | "font" | "signature" => "office",
        "migrate" | "windows" | "transfer" => "migrate",
        "performance" | "graphics" | "gpu" => "performance",
        "storage" | "disk" | "disks" | "cleaner" => "storage",
        "startup" | "autostart" | "system" => "startup",
        _ => "appearance",
    }
}

fn make_section_card(title: &str, subtitle: &str) -> (gtk4::Box, gtk4::Box) {
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    card.add_css_class("app-card");

    let head = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    let t = gtk4::Label::new(Some(title));
    t.set_halign(gtk4::Align::Start);
    t.add_css_class("section-title");
    head.append(&t);

    if !subtitle.is_empty() {
        let sub = gtk4::Label::new(Some(subtitle));
        sub.set_halign(gtk4::Align::Start);
        sub.set_wrap(true);
        sub.set_xalign(0.0);
        sub.add_css_class("secondary");
        head.append(&sub);
    }
    card.append(&head);

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    card.append(&body);
    (card, body)
}

fn make_switch_row(title: &str, subtitle: &str, active: bool) -> (gtk4::Box, gtk4::Switch) {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    row.set_valign(gtk4::Align::Center);

    let text_col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    text_col.set_hexpand(true);
    let lbl = gtk4::Label::new(Some(title));
    lbl.set_halign(gtk4::Align::Start);
    lbl.add_css_class("row-title");
    text_col.append(&lbl);

    if !subtitle.is_empty() {
        let sub = gtk4::Label::new(Some(subtitle));
        sub.set_halign(gtk4::Align::Start);
        sub.set_wrap(true);
        sub.set_xalign(0.0);
        sub.add_css_class("secondary");
        text_col.append(&sub);
    }
    row.append(&text_col);

    let sw = gtk4::Switch::new();
    sw.set_active(active);
    sw.set_valign(gtk4::Align::Center);
    row.append(&sw);
    (row, sw)
}

fn add_toast(overlay: &adw::ToastOverlay, msg: &str) {
    let toast = adw::Toast::new(msg);
    toast.set_timeout(3);
    overlay.add_toast(toast);
}

fn build_appearance_page(
    window: &adw::ApplicationWindow,
    toast: &adw::ToastOverlay,
    de: DesktopKind,
) -> gtk4::ScrolledWindow {
    let state = read_appearance_state(de);
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    root.set_margin_top(18);
    root.set_margin_bottom(24);
    root.set_margin_start(20);
    root.set_margin_end(20);

    // 1. Chế độ Sáng / Tối & Màu nhấn CaramOS
    let (theme_card, theme_body) = make_section_card(
        "Chủ đề & Màu nhấn CaramOS",
        "Đồng bộ chế độ Sáng/Tối và màu nhấn cho thanh tác vụ, ứng dụng GTK3/GTK4 và GNOME/XFCE.",
    );

    let mode_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    mode_box.set_homogeneous(true);
    let light_btn = gtk4::ToggleButton::with_label("Giao diện Sáng (Giấy kem)");
    light_btn.add_css_class("cs-choice-btn");
    let dark_btn = gtk4::ToggleButton::with_label("Giao diện Tối (Đêm chàm)");
    dark_btn.add_css_class("cs-choice-btn");
    dark_btn.set_group(Some(&light_btn));
    light_btn.set_active(!state.is_dark);
    dark_btn.set_active(state.is_dark);
    mode_box.append(&light_btn);
    mode_box.append(&dark_btn);
    theme_body.append(&mode_box);

    {
        let t = toast.clone();
        light_btn.connect_toggled(move |b| {
            if b.is_active() && apply_dark_mode(false) {
                add_toast(&t, "Đã chuyển sang giao diện Sáng CaramOS");
            }
        });
    }
    {
        let t = toast.clone();
        dark_btn.connect_toggled(move |b| {
            if b.is_active() && apply_dark_mode(true) {
                add_toast(&t, "Đã chuyển sang giao diện Tối CaramOS");
            }
        });
    }

    let accent_lbl = gtk4::Label::new(Some("Bảng màu nhấn thực vật Việt Nam"));
    accent_lbl.set_halign(gtk4::Align::Start);
    accent_lbl.add_css_class("row-title");
    theme_body.append(&accent_lbl);

    let flow = gtk4::FlowBox::new();
    flow.set_selection_mode(gtk4::SelectionMode::None);
    flow.set_max_children_per_line(4);
    flow.set_min_children_per_line(2);
    flow.set_column_spacing(8);
    flow.set_row_spacing(8);

    let hex_entry = gtk4::Entry::new();
    hex_entry.set_text(&state.accent_hex);
    hex_entry.set_placeholder_text(Some("#2f7148"));
    hex_entry.set_max_length(7);
    hex_entry.set_width_chars(10);

    for &(hex, label) in ACCENT_PRESETS {
        let btn = gtk4::Button::new();
        btn.add_css_class("pill-outline");
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let dot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        dot.add_css_class("cs-swatch-dot");
        let css = gtk4::CssProvider::new();
        css.load_from_string(&format!(".cs-swatch-dot {{ background-color: {}; }}", hex));
        #[allow(deprecated)]
        dot.style_context()
            .add_provider(&css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 5);
        row.append(&dot);
        let txt = gtk4::Label::new(Some(label));
        txt.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        row.append(&txt);
        btn.set_child(Some(&row));

        let t = toast.clone();
        let entry_ref = hex_entry.clone();
        let hex_owned = hex.to_string();
        let name_owned = label.to_string();
        btn.connect_clicked(move |_| {
            entry_ref.set_text(&hex_owned);
            match apply_accent_color(&hex_owned) {
                Ok(()) => add_toast(&t, &format!("Đã áp màu nhấn {}", name_owned)),
                Err(e) => add_toast(&t, &e),
            }
        });
        flow.insert(&btn, -1);
    }
    theme_body.append(&flow);

    let custom_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let custom_lbl = gtk4::Label::new(Some("Mã màu tùy chỉnh (#RRGGBB):"));
    custom_lbl.add_css_class("secondary");
    custom_row.append(&custom_lbl);
    custom_row.append(&hex_entry);
    let apply_hex_btn = gtk4::Button::with_label("Áp dụng màu");
    apply_hex_btn.add_css_class("suggested-action");
    {
        let t = toast.clone();
        let entry_ref = hex_entry.clone();
        apply_hex_btn.connect_clicked(move |_| {
            let val = entry_ref.text().to_string();
            if !is_valid_hex_color(&val) {
                add_toast(&t, "Vui lòng nhập mã màu hợp lệ dạng #RRGGBB (vd #2f7148)");
                return;
            }
            match apply_accent_color(&val) {
                Ok(()) => add_toast(&t, &format!("Đã áp màu nhấn {}", val)),
                Err(e) => add_toast(&t, &e),
            }
        });
    }
    custom_row.append(&apply_hex_btn);
    theme_body.append(&custom_row);
    root.append(&theme_card);

    // 2. Hình nền CaramOS & "Việt Nam mỗi ngày"
    let (wp_card, wp_body) = make_section_card(
        "Hình nền & Việt Nam mỗi ngày",
        "Chọn bộ hình nền 2K chính chủ CaramOS, ảnh cá nhân hoặc bật tự đổi ảnh phong cảnh Việt Nam hằng ngày.",
    );

    let (daily_row, daily_sw) = make_switch_row(
        "Việt Nam mỗi ngày (Wikimedia Commons)",
        "Tự động cập nhật ảnh phong cảnh Việt Nam chọn lọc vào màn hình nền mỗi ngày.",
        state.daily_wallpaper_enabled,
    );
    let syncing_daily = Rc::new(Cell::new(false));
    {
        let t = toast.clone();
        let syncing = Rc::clone(&syncing_daily);
        daily_sw.connect_state_set(move |sw, enabled| {
            if syncing.get() {
                return glib::Propagation::Proceed;
            }
            sw.set_sensitive(false);
            let (tx, rx) = async_channel::bounded::<bool>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(set_daily_wallpaper(enabled));
            });
            let t_async = t.clone();
            let sw_async = sw.clone();
            glib::spawn_future_local(async move {
                match rx.recv().await {
                    Ok(true) => add_toast(
                        &t_async,
                        if enabled {
                            "Đã bật Việt Nam mỗi ngày"
                        } else {
                            "Đã tắt tự đổi hình nền mỗi ngày"
                        },
                    ),
                    _ => add_toast(&t_async, "Không thể thay đổi dịch vụ Việt Nam mỗi ngày"),
                }
                sw_async.set_sensitive(true);
            });
            glib::Propagation::Proceed
        });
    }
    wp_body.append(&daily_row);

    let wp_flow = gtk4::FlowBox::new();
    wp_flow.set_selection_mode(gtk4::SelectionMode::None);
    wp_flow.set_max_children_per_line(3);
    wp_flow.set_min_children_per_line(2);
    wp_flow.set_column_spacing(10);
    wp_flow.set_row_spacing(10);

    for wp in discover_caramos_wallpapers() {
        let tile = gtk4::Button::new();
        tile.add_css_class("cs-wp-card");
        let col = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        let pic = gtk4::Picture::for_filename(&wp.path);
        pic.set_size_request(168, 96);
        pic.set_content_fit(gtk4::ContentFit::Cover);
        pic.set_can_shrink(true);
        col.append(&pic);

        let name_lbl = gtk4::Label::new(Some(&wp.name));
        name_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        name_lbl.add_css_class("row-title");
        col.append(&name_lbl);
        tile.set_child(Some(&col));

        let path = wp.path.clone();
        let name = wp.name.clone();
        let t = toast.clone();
        let sw_sync = daily_sw.clone();
        let syncing = Rc::clone(&syncing_daily);
        tile.connect_clicked(move |_| match apply_wallpaper(de, &path) {
            Ok(()) => {
                if sw_sync.is_active() {
                    syncing.set(true);
                    sw_sync.set_active(false);
                    syncing.set(false);
                }
                add_toast(&t, &format!("Đã đặt hình nền: {}", name));
            }
            Err(e) => add_toast(&t, &e),
        });
        wp_flow.insert(&tile, -1);
    }
    wp_body.append(&wp_flow);

    let custom_wp_btn = gtk4::Button::with_label("Chọn ảnh nền từ máy...");
    custom_wp_btn.add_css_class("pill-outline");
    custom_wp_btn.set_halign(gtk4::Align::Start);
    {
        let win = window.clone();
        let t = toast.clone();
        let sw_sync = daily_sw.clone();
        let syncing = Rc::clone(&syncing_daily);
        custom_wp_btn.connect_clicked(move |_| {
            let filter = gtk4::FileFilter::new();
            filter.set_name(Some("Ảnh hình nền (PNG, JPG, WebP)"));
            filter.add_mime_type("image/png");
            filter.add_mime_type("image/jpeg");
            filter.add_mime_type("image/webp");
            let filters = gtk4::gio::ListStore::new::<gtk4::FileFilter>();
            filters.append(&filter);

            let dlg = gtk4::FileDialog::builder()
                .title("Chọn hình nền CaramOS")
                .filters(&filters)
                .build();
            let t2 = t.clone();
            let sw2 = sw_sync.clone();
            let syncing2 = Rc::clone(&syncing);
            dlg.open(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        match apply_wallpaper(de, &p) {
                            Ok(()) => {
                                if sw2.is_active() {
                                    syncing2.set(true);
                                    sw2.set_active(false);
                                    syncing2.set(false);
                                }
                                add_toast(&t2, "Đã cập nhật hình nền mới");
                            }
                            Err(e) => add_toast(&t2, &e),
                        }
                    }
                }
            });
        });
    }
    wp_body.append(&custom_wp_btn);
    root.append(&wp_card);

    // 3. Phông chữ & Tỷ lệ hiển thị (thay gnome-tweaks -> Fonts)
    let (font_card, font_body) = make_section_card(
        "Phông chữ & Khử răng cưa",
        "Tinh chỉnh phông chữ giao diện, cỡ chữ, tỷ lệ phóng đại chữ và chất lượng hiển thị tiếng Việt.",
    );

    let fam_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let fam_lbl = gtk4::Label::new(Some("Phông chữ hệ thống:"));
    fam_lbl.set_hexpand(true);
    fam_lbl.set_halign(gtk4::Align::Start);
    fam_lbl.add_css_class("row-title");
    let mut families: Vec<String> = FONT_FAMILIES.iter().map(|s| (*s).to_string()).collect();
    if !families.iter().any(|f| f == &state.font_family) {
        families.insert(0, state.font_family.clone());
    }
    let fam_strs: Vec<&str> = families.iter().map(String::as_str).collect();
    let fam_dropdown = gtk4::DropDown::from_strings(&fam_strs);
    if let Some(idx) = families.iter().position(|f| f == &state.font_family) {
        fam_dropdown.set_selected(idx as u32);
    }
    fam_row.append(&fam_lbl);
    fam_row.append(&fam_dropdown);
    font_body.append(&fam_row);

    let size_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let size_lbl = gtk4::Label::new(Some("Cỡ chữ mặc định (pt):"));
    size_lbl.set_hexpand(true);
    size_lbl.set_halign(gtk4::Align::Start);
    size_lbl.add_css_class("row-title");
    let size_spin = gtk4::SpinButton::with_range(8.0, 18.0, 1.0);
    size_spin.set_value(f64::from(state.font_size));
    size_row.append(&size_lbl);
    size_row.append(&size_spin);
    font_body.append(&size_row);

    let scale_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let scale_lbl = gtk4::Label::new(Some("Tỷ lệ phóng đại chữ (Text Scaling):"));
    scale_lbl.set_hexpand(true);
    scale_lbl.set_halign(gtk4::Align::Start);
    scale_lbl.add_css_class("row-title");
    let scale_spin = gtk4::SpinButton::with_range(0.85, 1.50, 0.05);
    scale_spin.set_digits(2);
    scale_spin.set_value(state.text_scaling);
    scale_row.append(&scale_lbl);
    scale_row.append(&scale_spin);
    font_body.append(&scale_row);

    let hint_values = ["none", "slight", "medium", "full"];
    let hint_labels = [
        "Tắt (None)",
        "Nhẹ (Slight · Khuyến nghị)",
        "Trung bình",
        "Đầy đủ",
    ];
    let hint_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let hint_lbl = gtk4::Label::new(Some("Độ sắc nét phông (Hinting):"));
    hint_lbl.set_hexpand(true);
    hint_lbl.set_halign(gtk4::Align::Start);
    hint_lbl.add_css_class("row-title");
    let hint_dd = gtk4::DropDown::from_strings(&hint_labels);
    if let Some(pos) = hint_values.iter().position(|v| *v == state.font_hinting) {
        hint_dd.set_selected(pos as u32);
    }
    hint_row.append(&hint_lbl);
    hint_row.append(&hint_dd);
    font_body.append(&hint_row);

    let aa_values = ["grayscale", "rgba", "none"];
    let aa_labels = [
        "Thang xám (Grayscale · Rõ trên mọi màn hình)",
        "Màu phụ LCD (RGBA)",
        "Tắt",
    ];
    let aa_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let aa_lbl = gtk4::Label::new(Some("Khử răng cưa (Antialiasing):"));
    aa_lbl.set_hexpand(true);
    aa_lbl.set_halign(gtk4::Align::Start);
    aa_lbl.add_css_class("row-title");
    let aa_dd = gtk4::DropDown::from_strings(&aa_labels);
    if let Some(pos) = aa_values.iter().position(|v| *v == state.font_antialiasing) {
        aa_dd.set_selected(pos as u32);
    }
    aa_row.append(&aa_lbl);
    aa_row.append(&aa_dd);
    font_body.append(&aa_row);

    let apply_font_btn = gtk4::Button::with_label("Áp dụng cài đặt phông chữ");
    apply_font_btn.add_css_class("suggested-action");
    apply_font_btn.set_halign(gtk4::Align::End);
    {
        let t = toast.clone();
        let fams = families.clone();
        apply_font_btn.connect_clicked(move |_| {
            let fam = fams
                .get(fam_dropdown.selected() as usize)
                .map(String::as_str)
                .unwrap_or("Be Vietnam Pro");
            let sz = size_spin.value().round().clamp(8.0, 18.0) as u8;
            let sc = scale_spin.value();
            let h = hint_values
                .get(hint_dd.selected() as usize)
                .copied()
                .unwrap_or("slight");
            let aa = aa_values
                .get(aa_dd.selected() as usize)
                .copied()
                .unwrap_or("grayscale");
            apply_font_settings(de, fam, sz, sc, h, aa);
            add_toast(
                &t,
                &format!("Đã áp phông {} {} pt (tỷ lệ {:.2}x)", fam, sz, sc),
            );
        });
    }
    font_body.append(&apply_font_btn);
    root.append(&font_card);

    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&root)
        .build()
}

fn build_panel_page(toast: &adw::ToastOverlay, de: DesktopKind) -> gtk4::ScrolledWindow {
    let state = read_panel_and_window_state_for(de);
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    root.set_margin_top(18);
    root.set_margin_bottom(24);
    root.set_margin_start(20);
    root.set_margin_end(20);

    // 1. Thanh tác vụ 3 cụm đảo
    let (panel_card, panel_body) = make_section_card(
        "Thanh tác vụ 3 cụm đảo CaramOS",
        "Đổi nhanh kiểu căn biểu tượng ứng dụng kiểu Windows 11 (giữa) hoặc Windows 10 (trái), cỡ thanh và đồng hồ.",
    );

    if de == DesktopKind::Gnome {
        let align_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        align_box.set_homogeneous(true);
        let center_btn = gtk4::ToggleButton::with_label("Căn giữa (Windows 11 · Mặc định)");
        center_btn.add_css_class("cs-choice-btn");
        let left_btn = gtk4::ToggleButton::with_label("Căn trái (Windows 10)");
        left_btn.add_css_class("cs-choice-btn");
        left_btn.set_group(Some(&center_btn));
        center_btn.set_active(!state.panel_align_left);
        left_btn.set_active(state.panel_align_left);
        align_box.append(&center_btn);
        align_box.append(&left_btn);
        panel_body.append(&align_box);

        {
            let t = toast.clone();
            center_btn.connect_toggled(move |b| {
                if b.is_active() && set_panel_align_left(false) {
                    add_toast(&t, "Đã căn giữa thanh tác vụ CaramOS");
                }
            });
        }
        {
            let t = toast.clone();
            left_btn.connect_toggled(move |b| {
                if b.is_active() && set_panel_align_left(true) {
                    add_toast(&t, "Đã căn trái thanh tác vụ CaramOS");
                }
            });
        }

        let size_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        let size_lbl = gtk4::Label::new(Some("Chiều cao thanh tác vụ (px):"));
        size_lbl.set_hexpand(true);
        size_lbl.set_halign(gtk4::Align::Start);
        size_lbl.add_css_class("row-title");
        let size_spin = gtk4::SpinButton::with_range(36.0, 56.0, 2.0);
        size_spin.set_value(f64::from(state.panel_size));
        {
            let t = toast.clone();
            size_spin.connect_value_changed(move |sp| {
                let v = sp.value().round() as i32;
                set_panel_size(v);
                add_toast(&t, &format!("Chiều cao thanh tác vụ: {} px", v));
            });
        }
        size_row.append(&size_lbl);
        size_row.append(&size_spin);
        panel_body.append(&size_row);
    }

    let (wk_row, wk_sw) = make_switch_row(
        "Hiển thị thứ trong tuần trên đồng hồ",
        "Ví dụ: T2 20 Thg 12",
        state.clock_show_weekday,
    );
    let (sec_row, sec_sw) = make_switch_row(
        "Hiển thị giây trên đồng hồ",
        "Bật nếu cần theo dõi chính xác từng giây trên thanh hệ thống.",
        state.clock_show_seconds,
    );
    {
        let sec_ref = sec_sw.clone();
        wk_sw.connect_state_set(move |_, active| {
            set_clock_options_for(de, active, sec_ref.is_active());
            glib::Propagation::Proceed
        });
    }
    {
        let wk_ref = wk_sw.clone();
        sec_sw.connect_state_set(move |_, active| {
            set_clock_options_for(de, wk_ref.is_active(), active);
            glib::Propagation::Proceed
        });
    }
    panel_body.append(&wk_row);
    panel_body.append(&sec_row);
    root.append(&panel_card);

    // 2. Biểu tượng Màn hình nền (GNOME DING)
    if de == DesktopKind::Gnome {
        let (ding_card, ding_body) = make_section_card(
            "Biểu tượng trên Màn hình nền",
            "Tùy chỉnh biểu tượng Thư mục cá nhân, Thùng rác, Ổ đĩa gắn ngoài và kích thước biểu tượng.",
        );
        let (home_row, home_sw) =
            make_switch_row("Hiển thị biểu tượng Home", "", state.ding_show_home);
        let (trash_row, trash_sw) =
            make_switch_row("Hiển thị Thùng rác", "", state.ding_show_trash);
        let (vol_row, vol_sw) = make_switch_row(
            "Hiển thị ổ đĩa / USB gắn ngoài",
            "",
            state.ding_show_volumes,
        );

        let sz_values = ["small", "standard", "large"];
        let sz_labels = ["Nhỏ", "Tiêu chuẩn (Mặc định)", "Lớn"];
        let sz_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        let sz_lbl = gtk4::Label::new(Some("Kích thước biểu tượng màn hình nền:"));
        sz_lbl.set_hexpand(true);
        sz_lbl.set_halign(gtk4::Align::Start);
        sz_lbl.add_css_class("row-title");
        let sz_dd = gtk4::DropDown::from_strings(&sz_labels);
        if let Some(pos) = sz_values.iter().position(|v| *v == state.ding_icon_size) {
            sz_dd.set_selected(pos as u32);
        }
        sz_row.append(&sz_lbl);
        sz_row.append(&sz_dd);

        let sync_ding = {
            let h = home_sw.clone();
            let tr = trash_sw.clone();
            let v = vol_sw.clone();
            let dd = sz_dd.clone();
            Rc::new(move || {
                let sz = sz_values
                    .get(dd.selected() as usize)
                    .copied()
                    .unwrap_or("standard");
                set_ding_options(h.is_active(), tr.is_active(), v.is_active(), sz);
            })
        };
        {
            let f = Rc::clone(&sync_ding);
            home_sw.connect_state_set(move |_, _| {
                f();
                glib::Propagation::Proceed
            });
        }
        {
            let f = Rc::clone(&sync_ding);
            trash_sw.connect_state_set(move |_, _| {
                f();
                glib::Propagation::Proceed
            });
        }
        {
            let f = Rc::clone(&sync_ding);
            vol_sw.connect_state_set(move |_, _| {
                f();
                glib::Propagation::Proceed
            });
        }
        {
            let f = Rc::clone(&sync_ding);
            sz_dd.connect_selected_notify(move |_| f());
        }

        ding_body.append(&home_row);
        ding_body.append(&trash_row);
        ding_body.append(&vol_row);
        ding_body.append(&sz_row);
        root.append(&ding_card);
    }

    // 3. Hành vi cửa sổ (thay gnome-tweaks -> Windows)
    let (win_card, win_body) = make_section_card(
        "Cửa sổ & Thao tác màn hình",
        "Vị trí nút Thu nhỏ / Phóng to / Đóng, tự động căn giữa cửa sổ mới và góc nóng.",
    );

    let (btn_left_row, btn_left_sw) = make_switch_row(
        "Đặt nút Đóng/Phóng to sang bên trái (kiểu macOS)",
        "Tắt để giữ nút bên phải quen thuộc kiểu Windows.",
        state.buttons_left,
    );
    let (center_row, center_sw) = make_switch_row(
        "Tự động căn giữa cửa sổ ứng dụng mới mở",
        "Giúp giao diện gọn gàng khi mở ứng dụng trên màn hình rộng.",
        state.center_new_windows,
    );
    let (corner_row, corner_sw) = make_switch_row(
        "Bật góc nóng (Hot Corner)",
        "Đưa chuột lên góc trên trái để mở nhanh chế độ Tổng quan GNOME.",
        state.enable_hot_corners,
    );

    let sync_win = {
        let bl = btn_left_sw.clone();
        let cn = center_sw.clone();
        let hc = corner_sw.clone();
        let t = toast.clone();
        Rc::new(move || {
            set_window_behavior(de, bl.is_active(), cn.is_active(), hc.is_active());
            add_toast(&t, "Đã cập nhật hành vi cửa sổ");
        })
    };
    {
        let f = Rc::clone(&sync_win);
        btn_left_sw.connect_state_set(move |_, _| {
            f();
            glib::Propagation::Proceed
        });
    }
    {
        let f = Rc::clone(&sync_win);
        center_sw.connect_state_set(move |_, _| {
            f();
            glib::Propagation::Proceed
        });
    }
    {
        let f = Rc::clone(&sync_win);
        corner_sw.connect_state_set(move |_, _| {
            f();
            glib::Propagation::Proceed
        });
    }

    win_body.append(&btn_left_row);
    win_body.append(&center_row);
    if de == DesktopKind::Gnome {
        win_body.append(&corner_row);
    }
    root.append(&win_card);

    // 4. Tiện ích riêng cho Education XFCE (nếu đang chạy XFCE)
    if de == DesktopKind::Xfce {
        let (edu_card, edu_body) = make_section_card(
            "Công cụ Phòng máy & Giáo dục",
            "Chuyển đổi ngôn ngữ SGK Tin học (Tiếng Việt ↔ English giữ nguyên bộ gõ Lotus) và công cụ phòng máy.",
        );
        let edu_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let vi_btn = gtk4::Button::with_label("Giao diện Tiếng Việt");
        vi_btn.add_css_class("pill-outline");
        let en_btn = gtk4::Button::with_label("Giao diện English (SGK Tin học)");
        en_btn.add_css_class("pill-outline");
        let freeze_btn = gtk4::Button::with_label("Đóng băng ổ đĩa");
        freeze_btn.add_css_class("pill-outline");
        {
            let t = toast.clone();
            vi_btn.connect_clicked(move |_| {
                if set_education_lang("vi") {
                    add_toast(
                        &t,
                        "Đã đặt giao diện Tiếng Việt (đăng nhập lại để áp toàn bộ)",
                    );
                }
            });
        }
        {
            let t = toast.clone();
            en_btn.connect_clicked(move |_| {
                if set_education_lang("en") {
                    add_toast(&t, "Đã chuyển giao diện English (giữ nguyên bộ gõ Lotus)");
                }
            });
        }
        freeze_btn.connect_clicked(|_| spawn_detached("/usr/local/bin/caramos-freeze", &[]));
        edu_btns.append(&vi_btn);
        edu_btns.append(&en_btn);
        edu_btns.append(&freeze_btn);
        edu_body.append(&edu_btns);
        root.append(&edu_card);
    }

    // 5. Khôi phục mặc định 1 chạm
    let (reset_card, reset_body) = make_section_card(
        "Khôi phục giao diện chuẩn CaramOS",
        "Đưa thanh tác vụ 3 cụm đảo, phông chữ Be Vietnam Pro, biểu tượng Tela-circle và hình nền về mặc định ban đầu.",
    );
    let reset_btn = gtk4::Button::with_label("Khôi phục giao diện mặc định ngay");
    reset_btn.add_css_class("pill-outline");
    reset_btn.set_halign(gtk4::Align::Start);
    {
        let t = toast.clone();
        reset_btn.connect_clicked(move |_| {
            if run_restore_look() {
                add_toast(&t, "Đã khôi phục giao diện chuẩn CaramOS");
            } else {
                add_toast(&t, "Không chạy được lệnh khôi phục giao diện");
            }
        });
    }
    reset_body.append(&reset_btn);
    root.append(&reset_card);

    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&root)
        .build()
}

fn build_performance_page(toast: &adw::ToastOverlay, de: DesktopKind) -> gtk4::ScrolledWindow {
    let state = read_performance_state();
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    root.set_margin_top(18);
    root.set_margin_bottom(24);
    root.set_margin_start(20);
    root.set_margin_end(20);

    // 1. Lớp bảo vệ đồ họa GTK4/Wayland thuần Rust
    let (gfx_card, gfx_body) = make_section_card(
        "Đồ họa GTK4 / Wayland (60-caramos-graphics)",
        "Tự động bảo vệ máy BIOS cũ, RAM ≤ 8.5 GB và iGPU đời cũ khỏi lỗi treo khi mở Tệp tin hoặc ứng dụng GTK4.",
    );

    let drv_text = if state.graphics.drm_drivers.is_empty() {
        "không rõ / simpledrm".to_string()
    } else {
        state.graphics.drm_drivers.join(", ")
    };
    let info_lbl = gtk4::Label::new(Some(&format!(
        "Phần cứng: {} · RAM: {} MiB · Driver GPU: {}\nTrạng thái hiện tại: GSK_RENDERER={} · GDK_DISABLE={}\nNhận định tự động: {}",
        if state.graphics.is_uefi {
            "UEFI"
        } else {
            "Legacy BIOS"
        },
        state.graphics.mem_total_mib,
        drv_text,
        state.graphics.active_gsk_renderer,
        state.graphics.active_gdk_disable,
        state.graphics.decision_reason,
    )));
    info_lbl.set_halign(gtk4::Align::Start);
    info_lbl.set_wrap(true);
    info_lbl.set_xalign(0.0);
    info_lbl.add_css_class("secondary");
    gfx_body.append(&info_lbl);

    let mode_col = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    let auto_btn = gtk4::ToggleButton::with_label(GraphicsOverrideMode::Auto.label());
    auto_btn.add_css_class("cs-choice-btn");
    let safe_btn = gtk4::ToggleButton::with_label(GraphicsOverrideMode::SafeCairo.label());
    safe_btn.add_css_class("cs-choice-btn");
    safe_btn.set_group(Some(&auto_btn));
    let hw_btn = gtk4::ToggleButton::with_label(GraphicsOverrideMode::HardwareGl.label());
    hw_btn.add_css_class("cs-choice-btn");
    hw_btn.set_group(Some(&auto_btn));

    match state.graphics.override_mode {
        GraphicsOverrideMode::Auto => auto_btn.set_active(true),
        GraphicsOverrideMode::SafeCairo => safe_btn.set_active(true),
        GraphicsOverrideMode::HardwareGl => hw_btn.set_active(true),
    }

    for (btn, mode) in [
        (&auto_btn, GraphicsOverrideMode::Auto),
        (&safe_btn, GraphicsOverrideMode::SafeCairo),
        (&hw_btn, GraphicsOverrideMode::HardwareGl),
    ] {
        let t = toast.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                match apply_graphics_override(mode) {
                    Ok(()) => add_toast(
                        &t,
                        "Đã lưu cấu hình đồ họa GTK4 (đăng nhập lại để áp dụng cho toàn phiên)",
                    ),
                    Err(e) => add_toast(&t, &e),
                }
            }
        });
        mode_col.append(btn);
    }
    gfx_body.append(&mode_col);
    root.append(&gfx_card);

    // 2. Chế độ nguồn & Ánh sáng đêm
    let (pwr_card, pwr_body) = make_section_card(
        "Năng lượng & Bảo vệ mắt",
        "Chuyển nhanh chế độ hiệu năng CPU (power-profiles-daemon) và bật Ánh sáng đêm dịu mắt.",
    );

    let pwr_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    pwr_box.set_homogeneous(true);
    let p_save = gtk4::ToggleButton::with_label("Tiết kiệm pin");
    p_save.add_css_class("cs-choice-btn");
    let p_bal = gtk4::ToggleButton::with_label("Cân bằng");
    p_bal.add_css_class("cs-choice-btn");
    p_bal.set_group(Some(&p_save));
    let p_perf = gtk4::ToggleButton::with_label("Hiệu năng cao");
    p_perf.add_css_class("cs-choice-btn");
    p_perf.set_group(Some(&p_save));
    match state.power_profile.as_str() {
        "power-saver" => p_save.set_active(true),
        "performance" => p_perf.set_active(true),
        _ => p_bal.set_active(true),
    }
    for (btn, key, name) in [
        (&p_save, "power-saver", "Tiết kiệm pin"),
        (&p_bal, "balanced", "Cân bằng"),
        (&p_perf, "performance", "Hiệu năng cao"),
    ] {
        btn.set_sensitive(state.power_profiles_available);
        let t = toast.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                if set_power_profile(key) {
                    add_toast(&t, &format!("Chế độ nguồn: {}", name));
                } else {
                    add_toast(&t, "Thiết bị không hỗ trợ chế độ nguồn này");
                }
            }
        });
        pwr_box.append(btn);
    }
    pwr_body.append(&pwr_box);

    let (nl_row, nl_sw) = make_switch_row(
        "Ánh sáng đêm (Night Light)",
        "Giảm ánh sáng xanh khi làm việc buổi tối.",
        state.night_light_enabled,
    );
    let temp_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let temp_lbl = gtk4::Label::new(Some("Nhiệt độ màu ấm (K):"));
    temp_lbl.set_hexpand(true);
    temp_lbl.set_halign(gtk4::Align::Start);
    temp_lbl.add_css_class("row-title");
    let temp_spin = gtk4::SpinButton::with_range(2700.0, 5500.0, 100.0);
    temp_spin.set_value(f64::from(state.night_light_temp));
    temp_row.append(&temp_lbl);
    temp_row.append(&temp_spin);

    {
        let ts = temp_spin.clone();
        nl_sw.connect_state_set(move |_, enabled| {
            set_night_light(enabled, ts.value().round() as u32);
            glib::Propagation::Proceed
        });
    }
    {
        let sw = nl_sw.clone();
        temp_spin.connect_value_changed(move |sp| {
            set_night_light(sw.is_active(), sp.value().round() as u32);
        });
    }
    pwr_body.append(&nl_row);
    if de == DesktopKind::Gnome {
        pwr_body.append(&temp_row);
    }
    root.append(&pwr_card);

    // 3. Tối ưu RAM & Quản lý tác vụ
    let (mem_card, mem_body) = make_section_card(
        "Bộ nhớ RAM & Tác vụ hệ thống",
        "Mở nhanh Trình quản lý tác vụ thuần Rust hoặc dồn bộ nhớ đệm & nhật ký systemd để giải phóng RAM.",
    );
    let mem_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let tm_btn = gtk4::Button::with_label("Mở Trình quản lý tác vụ");
    tm_btn.add_css_class("suggested-action");
    tm_btn.connect_clicked(|_| spawn_detached("/usr/local/bin/caramos-task-manager", &[]));

    let compact_btn = gtk4::Button::with_label("Dồn bộ nhớ RAM ngay");
    compact_btn.add_css_class("pill-outline");
    {
        let t = toast.clone();
        compact_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let btn_c = btn.clone();
            let t_c = t.clone();
            let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(run_memory_compact_privileged());
            });
            glib::spawn_future_local(async move {
                if let Ok(res) = rx.recv().await {
                    match res {
                        Ok(msg) => add_toast(&t_c, &msg),
                        Err(e) => add_toast(&t_c, &e),
                    }
                }
                btn_c.set_sensitive(true);
            });
        });
    }
    mem_btns.append(&tm_btn);
    mem_btns.append(&compact_btn);
    mem_body.append(&mem_btns);
    root.append(&mem_card);

    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&root)
        .build()
}

fn build_storage_page(
    window: &adw::ApplicationWindow,
    toast: &adw::ToastOverlay,
) -> gtk4::ScrolledWindow {
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    root.set_margin_top(18);
    root.set_margin_bottom(24);
    root.set_margin_start(20);
    root.set_margin_end(20);

    // 1. Tổng quan phân vùng ổ đĩa
    let (mounts_card, mounts_body) = make_section_card(
        "Tổng quan phân vùng ổ đĩa",
        "Thay thế Baobab bằng bộ phân tích dung lượng thuần Rust tốc độ cao.",
    );
    let mounts_list = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    let populate_mounts = {
        let box_ref = mounts_list.clone();
        Rc::new(move || {
            while let Some(child) = box_ref.first_child() {
                box_ref.remove(&child);
            }
            let mounts = list_local_mounts();
            if mounts.is_empty() {
                let empty = gtk4::Label::new(Some("Không đọc được danh sách phân vùng nội bộ."));
                empty.add_css_class("secondary");
                box_ref.append(&empty);
                return;
            }
            for m in mounts {
                let item = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
                let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                let title = gtk4::Label::new(Some(&format!("{} ({})", m.mount_point, m.device)));
                title.set_halign(gtk4::Align::Start);
                title.set_hexpand(true);
                title.add_css_class("row-title");
                let pct = (m.used_ratio() * 100.0).round() as u32;
                let detail = gtk4::Label::new(Some(&format!(
                    "Đã dùng {} / {} · Còn trống {} ({}%)",
                    format_bytes(m.used_bytes),
                    format_bytes(m.total_bytes),
                    format_bytes(m.avail_bytes),
                    pct
                )));
                detail.add_css_class("secondary");
                top.append(&title);
                top.append(&detail);
                item.append(&top);

                let bar = gtk4::ProgressBar::new();
                bar.add_css_class("cs-disk-bar");
                bar.set_fraction(m.used_ratio());
                item.append(&bar);
                box_ref.append(&item);
            }
        })
    };
    populate_mounts();
    mounts_body.append(&mounts_list);
    root.append(&mounts_card);

    // 2. Dọn dẹp an toàn người dùng
    let (clean_card, clean_body) = make_section_card(
        "Dọn dẹp an toàn thư mục cá nhân",
        "Giải phóng dung lượng Thùng rác và bộ đệm ảnh thu nhỏ mà không ảnh hưởng dữ liệu ứng dụng.",
    );
    let reclaim_lbl = gtk4::Label::new(Some("Đang tính dung lượng có thể thu hồi..."));
    reclaim_lbl.set_halign(gtk4::Align::Start);
    reclaim_lbl.set_wrap(true);
    reclaim_lbl.set_xalign(0.0);
    reclaim_lbl.add_css_class("secondary");
    clean_body.append(&reclaim_lbl);

    let refresh_reclaim = {
        let lbl = reclaim_lbl.clone();
        Rc::new(move || {
            let lbl_c = lbl.clone();
            let (tx, rx) = async_channel::bounded(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(measure_reclaimable_space_in(&user_home()));
            });
            glib::spawn_future_local(async move {
                if let Ok(r) = rx.recv().await {
                    lbl_c.set_text(&format!(
                        "Thùng rác: {} · Ảnh thu nhỏ: {} · Tổng ~/.cache: {}",
                        format_bytes(r.trash_bytes),
                        format_bytes(r.thumbnails_bytes),
                        format_bytes(r.cache_total_bytes),
                    ));
                }
            });
        })
    };
    refresh_reclaim();

    let clean_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let trash_btn = gtk4::Button::with_label("Dọn Thùng rác");
    trash_btn.add_css_class("pill-outline");
    let thumb_btn = gtk4::Button::with_label("Xóa bộ đệm ảnh thu nhỏ");
    thumb_btn.add_css_class("pill-outline");
    {
        let t = toast.clone();
        let rr = Rc::clone(&refresh_reclaim);
        let pm = Rc::clone(&populate_mounts);
        trash_btn.connect_clicked(move |_| match empty_user_trash() {
            Ok(freed) => {
                add_toast(
                    &t,
                    &format!("Đã dọn Thùng rác, giải phóng {}", format_bytes(freed)),
                );
                rr();
                pm();
            }
            Err(e) => add_toast(&t, &e),
        });
    }
    {
        let t = toast.clone();
        let rr = Rc::clone(&refresh_reclaim);
        let pm = Rc::clone(&populate_mounts);
        thumb_btn.connect_clicked(move |_| {
            let freed = clean_thumbnails_cache_in(&user_home());
            add_toast(
                &t,
                &format!("Đã dọn ảnh thu nhỏ, giải phóng {}", format_bytes(freed)),
            );
            rr();
            pm();
        });
    }
    clean_btns.append(&trash_btn);
    clean_btns.append(&thumb_btn);
    clean_body.append(&clean_btns);
    root.append(&clean_card);

    // 3. Phân tích dung lượng thư mục trực quan (drill-down)
    let (scan_card, scan_body) = make_section_card(
        "Phân tích dung lượng thư mục",
        "Bấm vào bất kỳ thư mục nào bên dưới để đi sâu vào chi tiết xem mục nào đang chiếm nhiều dung lượng nhất.",
    );

    let current_dir = Rc::new(RefCell::new(user_home()));
    let nav_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let up_btn = gtk4::Button::with_label("Lên thư mục cha");
    up_btn.add_css_class("pill-outline");
    let home_btn = gtk4::Button::with_label("Về Home");
    home_btn.add_css_class("pill-outline");
    let pick_btn = gtk4::Button::with_label("Chọn thư mục...");
    pick_btn.add_css_class("pill-outline");
    let open_fm_btn = gtk4::Button::with_label("Mở trong Tệp tin");
    open_fm_btn.add_css_class("pill-outline");
    nav_row.append(&up_btn);
    nav_row.append(&home_btn);
    nav_row.append(&pick_btn);
    nav_row.append(&open_fm_btn);
    scan_body.append(&nav_row);

    let path_lbl = gtk4::Label::new(Some("Đang quét..."));
    path_lbl.set_halign(gtk4::Align::Start);
    path_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    path_lbl.add_css_class("row-title");
    scan_body.append(&path_lbl);

    let results_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    scan_body.append(&results_box);

    let trigger_scan_slot: ScanSlot = Rc::new(RefCell::new(None));
    let scan_gen = Rc::new(std::cell::Cell::new(0u64));
    let run_scan: ScanCallback = {
        let cur_dir = Rc::clone(&current_dir);
        let p_lbl = path_lbl.clone();
        let res_box = results_box.clone();
        let slot_ref = Rc::clone(&trigger_scan_slot);
        let gen_ref = Rc::clone(&scan_gen);
        Rc::new(move |target: PathBuf| {
            let my_gen = gen_ref.get().wrapping_add(1);
            gen_ref.set(my_gen);
            *cur_dir.borrow_mut() = target.clone();
            p_lbl.set_text(&format!("Đang quét {} ...", target.display()));
            while let Some(child) = res_box.first_child() {
                res_box.remove(&child);
            }
            let spinner = gtk4::Spinner::new();
            spinner.start();
            spinner.set_halign(gtk4::Align::Center);
            res_box.append(&spinner);

            let (tx, rx) = async_channel::bounded::<DirUsageScan>(1);
            let target_bg = target.clone();
            thread::spawn(move || {
                let _ = tx.send_blocking(scan_directory_top_entries(&target_bg, 25));
            });

            let p_lbl_c = p_lbl.clone();
            let res_box_c = res_box.clone();
            let slot_c = Rc::clone(&slot_ref);
            let gen_c = Rc::clone(&gen_ref);
            glib::spawn_future_local(async move {
                if let Ok(scan) = rx.recv().await {
                    if gen_c.get() != my_gen {
                        return;
                    }
                    while let Some(child) = res_box_c.first_child() {
                        res_box_c.remove(&child);
                    }
                    let trunc_note = if scan.truncated {
                        " (đạt ngưỡng quét nhanh 120.000 mục)"
                    } else {
                        ""
                    };
                    p_lbl_c.set_text(&format!(
                        "{} — Tổng: {}{}",
                        scan.root.display(),
                        format_bytes(scan.total_bytes),
                        trunc_note
                    ));
                    if scan.entries.is_empty() {
                        let empty =
                            gtk4::Label::new(Some("Thư mục trống hoặc không có quyền đọc."));
                        empty.add_css_class("secondary");
                        res_box_c.append(&empty);
                        return;
                    }
                    let denom = scan.total_bytes.max(1) as f64;
                    for entry in scan.entries {
                        let ratio = (entry.bytes as f64 / denom).clamp(0.0, 1.0);
                        let row_btn = gtk4::Button::new();
                        row_btn.add_css_class("pill-outline");
                        let inner = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
                        let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                        let icon_name = if entry.is_dir {
                            "folder-symbolic"
                        } else {
                            "text-x-generic-symbolic"
                        };
                        line.append(&gtk4::Image::from_icon_name(icon_name));
                        let name = gtk4::Label::new(Some(&entry.name));
                        name.set_halign(gtk4::Align::Start);
                        name.set_hexpand(true);
                        name.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                        name.add_css_class("row-title");
                        let stat = gtk4::Label::new(Some(&format!(
                            "{} ({:.1}%)",
                            format_bytes(entry.bytes),
                            ratio * 100.0
                        )));
                        stat.add_css_class("secondary");
                        line.append(&name);
                        line.append(&stat);
                        inner.append(&line);

                        let bar = gtk4::ProgressBar::new();
                        bar.add_css_class("cs-disk-bar");
                        bar.set_fraction(ratio);
                        inner.append(&bar);
                        row_btn.set_child(Some(&inner));

                        if entry.is_dir {
                            let next_path = entry.path.clone();
                            let slot_click = Rc::clone(&slot_c);
                            row_btn.connect_clicked(move |_| {
                                if let Some(cb) = slot_click.borrow().as_ref() {
                                    cb(next_path.clone());
                                }
                            });
                        } else {
                            row_btn.set_sensitive(false);
                        }
                        res_box_c.append(&row_btn);
                    }
                }
            });
        })
    };
    *trigger_scan_slot.borrow_mut() = Some(Rc::clone(&run_scan));

    {
        let cur = Rc::clone(&current_dir);
        let scan_fn = Rc::clone(&run_scan);
        up_btn.connect_clicked(move |_| {
            let parent = cur.borrow().parent().map(Path::to_path_buf);
            if let Some(p) = parent {
                scan_fn(p);
            }
        });
    }
    {
        let scan_fn = Rc::clone(&run_scan);
        home_btn.connect_clicked(move |_| scan_fn(user_home()));
    }
    {
        let win = window.clone();
        let scan_fn = Rc::clone(&run_scan);
        pick_btn.connect_clicked(move |_| {
            let dlg = gtk4::FileDialog::builder()
                .title("Chọn thư mục cần phân tích dung lượng")
                .build();
            let scan_cb = Rc::clone(&scan_fn);
            dlg.select_folder(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        scan_cb(p);
                    }
                }
            });
        });
    }
    {
        let cur = Rc::clone(&current_dir);
        open_fm_btn.connect_clicked(move |_| {
            let path_s = cur.borrow().to_string_lossy().to_string();
            spawn_detached("xdg-open", &[&path_s]);
        });
    }

    run_scan(user_home());
    root.append(&scan_card);

    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&root)
        .build()
}

fn build_startup_and_about_page(toast: &adw::ToastOverlay) -> gtk4::ScrolledWindow {
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    root.set_margin_top(18);
    root.set_margin_bottom(24);
    root.set_margin_start(20);
    root.set_margin_end(20);

    // 1. Ứng dụng khởi động cùng máy (thay gnome-tweaks -> Startup Applications)
    let (start_card, start_body) = make_section_card(
        "Ứng dụng khởi động cùng máy (XDG Autostart)",
        "Tắt bớt các ứng dụng không cần thiết khi đăng nhập để tiết kiệm RAM và rút ngắn thời gian mở máy.",
    );

    let apps = list_startup_apps(false);
    if apps.is_empty() {
        let empty = gtk4::Label::new(Some("Không tìm thấy ứng dụng khởi động nào."));
        empty.add_css_class("secondary");
        start_body.append(&empty);
    } else {
        for app_entry in apps {
            let sub = if app_entry.comment.is_empty() {
                app_entry.exec.clone()
            } else {
                app_entry.comment.clone()
            };
            let (row, sw) = make_switch_row(&app_entry.name, &sub, app_entry.enabled);
            let entry_clone = app_entry.clone();
            let t = toast.clone();
            sw.connect_state_set(move |_, enabled| {
                match set_startup_app_enabled(&entry_clone, enabled) {
                    Ok(()) => add_toast(
                        &t,
                        &format!(
                            "{} tự khởi động {}",
                            if enabled { "Đã bật" } else { "Đã tắt" },
                            entry_clone.name
                        ),
                    ),
                    Err(e) => add_toast(&t, &e),
                }
                glib::Propagation::Proceed
            });
            start_body.append(&row);
        }
    }
    root.append(&start_card);

    // 2. Thông tin hệ thống & Lối tắt công cụ CaramOS
    let summary = collect_system_summary();
    let (about_card, about_body) = make_section_card(
        "Thông tin CaramOS & Công cụ nhanh",
        "Toàn bộ công cụ lõi của CaramOS được viết 100% bằng Rust an toàn bộ nhớ.",
    );

    let meta = gtk4::Label::new(Some(&format!(
        "Phiên bản: CaramOS {} ({})\nNhân Linux: {} · Trình khởi động: {} · Phiên đồ họa: {}",
        summary
            .get("version")
            .map(String::as_str)
            .unwrap_or("0.1.2"),
        summary
            .get("edition")
            .map(String::as_str)
            .unwrap_or("desktop"),
        summary.get("kernel").map(String::as_str).unwrap_or("6.12"),
        summary
            .get("bootloader")
            .map(String::as_str)
            .unwrap_or("grub"),
        summary
            .get("session")
            .map(String::as_str)
            .unwrap_or("wayland"),
    )));
    meta.set_halign(gtk4::Align::Start);
    meta.set_wrap(true);
    meta.set_xalign(0.0);
    meta.add_css_class("secondary");
    about_body.append(&meta);

    let quick_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    for (label, bin, args) in [
        ("App Center", "/usr/local/bin/caramos-app-center", &[][..]),
        (
            "Kiểm tra Driver",
            "/usr/local/bin/caramos-driver-check",
            &[][..],
        ),
        (
            "Cập nhật hệ thống",
            "/usr/local/bin/caramos-update-center",
            &[][..],
        ),
        ("Báo lỗi & Góp ý", "/usr/local/bin/caramos-help", &[][..]),
    ] {
        let btn = gtk4::Button::with_label(label);
        btn.add_css_class("pill-outline");
        let b_str = bin.to_string();
        let a_vec: Vec<String> = args.iter().map(|s: &&str| (*s).to_string()).collect();
        btn.connect_clicked(move |_| {
            let arg_refs: Vec<&str> = a_vec.iter().map(String::as_str).collect();
            spawn_detached(&b_str, &arg_refs);
        });
        quick_row.append(&btn);
    }
    about_body.append(&quick_row);
    root.append(&about_card);

    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&root)
        .build()
}

fn build_looks_page(
    window: &adw::ApplicationWindow,
    toast: &adw::ToastOverlay,
    de: DesktopKind,
) -> gtk4::ScrolledWindow {
    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(820)
        .margin_start(22)
        .margin_end(22)
        .margin_top(20)
        .margin_bottom(28)
        .build();
    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 16);

    let (mode_card, mode_body) = make_section_card(
        "CaramOS Looks — Đổi giao diện toàn hệ thống",
        "Chọn 1 trong 6 phong cách quen thuộc (đồng bộ cả GNOME và XFCE 3 đảo). Mọi thay đổi đều lưu bản sao lưu để Hoàn tác tức thì.",
    );
    let cur = read_appearance_state(de);
    let (dark_row, dark_sw) = make_switch_row(
        "Áp dụng kèm chế độ tối (Dark mode)",
        "Tự động kết hợp chế độ Sáng / Tối khi bấm Áp dụng bất kỳ phong cách nào bên dưới.",
        cur.is_dark,
    );
    mode_body.append(&dark_row);

    let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let undo_btn = gtk4::Button::with_label("Hoàn tác");
    undo_btn.add_css_class("pill-outline");
    undo_btn.set_sensitive(has_undo_look(&user_home()));
    let export_btn = gtk4::Button::with_label("Xuất .caramos-look...");
    export_btn.add_css_class("pill-outline");
    let import_btn = gtk4::Button::with_label("Nhập .caramos-look...");
    import_btn.add_css_class("pill-outline");
    let reset_btn = gtk4::Button::with_label("Khôi phục mặc định CaramOS");
    reset_btn.add_css_class("pill-outline");
    actions.append(&undo_btn);
    actions.append(&export_btn);
    actions.append(&import_btn);
    actions.append(&reset_btn);
    mode_body.append(&actions);
    vbox.append(&mode_card);

    let grid = gtk4::FlowBox::new();
    grid.set_max_children_per_line(2);
    grid.set_min_children_per_line(1);
    grid.set_column_spacing(12);
    grid.set_row_spacing(12);
    grid.set_selection_mode(gtk4::SelectionMode::None);
    grid.set_homogeneous(true);

    let busy = Rc::new(Cell::new(false));
    for preset in LookPresetId::ALL {
        let card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
        card.add_css_class("app-card");

        let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let dot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        dot.add_css_class("cs-swatch-dot");
        dot.add_css_class(&format!("cs-look-dot-{}", preset.slug()));
        top.append(&dot);

        let title = gtk4::Label::new(Some(preset.title()));
        title.add_css_class("row-title");
        title.set_halign(gtk4::Align::Start);
        title.set_hexpand(true);
        top.append(&title);
        card.append(&top);

        let desc = gtk4::Label::new(Some(preset.subtitle()));
        desc.set_halign(gtk4::Align::Start);
        desc.set_wrap(true);
        desc.set_xalign(0.0);
        desc.set_vexpand(true);
        desc.add_css_class("secondary");
        card.append(&desc);

        let apply_btn = gtk4::Button::with_label("Áp dụng");
        apply_btn.add_css_class("pill");
        apply_btn.add_css_class("suggested-action");
        apply_btn.set_halign(gtk4::Align::Start);

        let sw_c = dark_sw.clone();
        let toast_c = toast.clone();
        let undo_c = undo_btn.clone();
        let busy_c = Rc::clone(&busy);
        apply_btn.connect_clicked(move |_| {
            if busy_c.get() {
                return;
            }
            busy_c.set(true);
            let prof = preset_profile(preset, sw_c.is_active());
            let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(apply_look_profile(&prof, de, true));
            });
            let toast_d = toast_c.clone();
            let undo_d = undo_c.clone();
            let busy_d = Rc::clone(&busy_c);
            glib::spawn_future_local(async move {
                if let Ok(res) = rx.recv().await {
                    busy_d.set(false);
                    match res {
                        Ok(()) => {
                            undo_d.set_sensitive(has_undo_look(&user_home()));
                            add_toast(
                                &toast_d,
                                &format!("Đã áp dụng phong cách \"{}\".", preset.title()),
                            );
                        }
                        Err(e) => add_toast(&toast_d, &format!("Lỗi áp dụng phong cách: {}", e)),
                    }
                }
            });
        });
        card.append(&apply_btn);
        grid.insert(&card, -1);
    }
    vbox.append(&grid);

    {
        let toast_c = toast.clone();
        let undo_c = undo_btn.clone();
        let sw_c = dark_sw.clone();
        let busy_c = Rc::clone(&busy);
        undo_btn.connect_clicked(move |_| {
            if busy_c.get() {
                return;
            }
            busy_c.set(true);
            let (tx, rx) = async_channel::bounded::<Result<(String, bool), String>>(1);
            thread::spawn(move || {
                let res = undo_last_look(de).map(|p| (p.name, p.dark_mode));
                let _ = tx.send_blocking(res);
            });
            let toast_d = toast_c.clone();
            let undo_d = undo_c.clone();
            let sw_d = sw_c.clone();
            let busy_d = Rc::clone(&busy_c);
            glib::spawn_future_local(async move {
                if let Ok(res) = rx.recv().await {
                    busy_d.set(false);
                    undo_d.set_sensitive(has_undo_look(&user_home()));
                    match res {
                        Ok((name, is_dark)) => {
                            sw_d.set_active(is_dark);
                            add_toast(&toast_d, &format!("Đã hoàn tác về \"{}\".", name));
                        }
                        Err(e) => add_toast(&toast_d, &format!("Không thể hoàn tác: {}", e)),
                    }
                }
            });
        });
    }

    {
        let win_c = window.clone();
        let toast_c = toast.clone();
        export_btn.connect_clicked(move |_| {
            let dlg = gtk4::FileDialog::builder()
                .title("Lưu tệp phong cách CaramOS")
                .initial_name("phong-cach.caramos-look")
                .build();
            let toast_d = toast_c.clone();
            dlg.save(Some(&win_c), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(path) = file.path() {
                        let prof = capture_current_look_profile(de);
                        match export_look_file(&path, &prof) {
                            Ok(()) => add_toast(
                                &toast_d,
                                &format!("Đã xuất phong cách ra {}", path.display()),
                            ),
                            Err(e) => add_toast(&toast_d, &format!("Lỗi xuất tệp: {}", e)),
                        }
                    }
                }
            });
        });
    }

    {
        let win_c = window.clone();
        let toast_c = toast.clone();
        let undo_c = undo_btn.clone();
        let busy_c = Rc::clone(&busy);
        import_btn.connect_clicked(move |_| {
            let dlg = gtk4::FileDialog::builder()
                .title("Chọn tệp .caramos-look để nhập")
                .build();
            let toast_d = toast_c.clone();
            let undo_d = undo_c.clone();
            let busy_d = Rc::clone(&busy_c);
            dlg.open(Some(&win_c), gio::Cancellable::NONE, move |res| {
                let Ok(file) = res else {
                    return;
                };
                let Some(path) = file.path() else {
                    return;
                };
                if busy_d.get() {
                    return;
                }
                busy_d.set(true);
                let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
                thread::spawn(move || {
                    let out = import_look_file(&path).and_then(|prof| {
                        let name = prof.name.clone();
                        apply_look_profile(&prof, de, true).map(|()| name)
                    });
                    let _ = tx.send_blocking(out);
                });
                let toast_e = toast_d.clone();
                let undo_e = undo_d.clone();
                let busy_e = Rc::clone(&busy_d);
                glib::spawn_future_local(async move {
                    if let Ok(r) = rx.recv().await {
                        busy_e.set(false);
                        match r {
                            Ok(name) => {
                                undo_e.set_sensitive(has_undo_look(&user_home()));
                                add_toast(&toast_e, &format!("Đã nhập & áp dụng \"{}\".", name));
                            }
                            Err(e) => {
                                add_toast(&toast_e, &format!("Từ chối tệp phong cách: {}", e))
                            }
                        }
                    }
                });
            });
        });
    }

    {
        let toast_c = toast.clone();
        let undo_c = undo_btn.clone();
        let sw_c = dark_sw.clone();
        let busy_c = Rc::clone(&busy);
        reset_btn.connect_clicked(move |_| {
            if busy_c.get() {
                return;
            }
            busy_c.set(true);
            let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
            thread::spawn(move || {
                let _ = run_restore_look();
                let prof = preset_profile(LookPresetId::CaramOs, false);
                let _ = tx.send_blocking(apply_look_profile(&prof, de, true));
            });
            let toast_d = toast_c.clone();
            let undo_d = undo_c.clone();
            let sw_d = sw_c.clone();
            let busy_d = Rc::clone(&busy_c);
            glib::spawn_future_local(async move {
                if let Ok(res) = rx.recv().await {
                    busy_d.set(false);
                    undo_d.set_sensitive(has_undo_look(&user_home()));
                    match res {
                        Ok(()) => {
                            sw_d.set_active(false);
                            add_toast(&toast_d, "Đã khôi phục phong cách mặc định CaramOS.");
                        }
                        Err(e) => add_toast(&toast_d, &format!("Lỗi khôi phục: {}", e)),
                    }
                }
            });
        });
    }

    clamp.set_child(Some(&vbox));
    scroll.set_child(Some(&clamp));
    scroll
}

fn build_vn_office_page(
    window: &adw::ApplicationWindow,
    toast: &adw::ToastOverlay,
) -> gtk4::ScrolledWindow {
    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(820)
        .margin_start(22)
        .margin_end(22)
        .margin_top(20)
        .margin_bottom(28)
        .build();
    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 16);

    // Thẻ 1: Chữ ký số & USB Token PKCS#11
    let (sc_card, sc_body) = make_section_card(
        "Chữ ký số & USB Token Việt Nam (PKCS#11)",
        "Hỗ trợ Feitian ePass2003, VNPT-CA, Viettel-CA, BKAV-CA, Gemalto, SafeNet trên Firefox ESR và dịch vụ công.",
    );
    let sc_status_lbl = gtk4::Label::new(Some("Đang kiểm tra trạng thái pcscd & OpenSC..."));
    sc_status_lbl.set_halign(gtk4::Align::Start);
    sc_status_lbl.set_wrap(true);
    sc_status_lbl.set_xalign(0.0);
    sc_status_lbl.add_css_class("secondary");
    sc_body.append(&sc_status_lbl);

    let sc_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let install_sc_btn = gtk4::Button::with_label("Cài đặt bộ Chữ ký số (1 chạm)");
    install_sc_btn.add_css_class("pill");
    install_sc_btn.add_css_class("suggested-action");
    let reg_ff_btn = gtk4::Button::with_label("Đăng ký PKCS#11 vào Firefox ESR");
    reg_ff_btn.add_css_class("pill-outline");
    let refresh_sc_btn = gtk4::Button::with_label("Quét lại");
    refresh_sc_btn.add_css_class("pill-outline");
    sc_btns.append(&install_sc_btn);
    sc_btns.append(&reg_ff_btn);
    sc_btns.append(&refresh_sc_btn);
    sc_body.append(&sc_btns);
    vbox.append(&sc_card);

    let scan_sc: Rc<dyn Fn()> = Rc::new({
        let lbl = sc_status_lbl.clone();
        let inst_btn = install_sc_btn.clone();
        move || {
            lbl.set_text("Đang kiểm tra trạng thái pcscd & OpenSC...");
            let (tx, rx) = async_channel::bounded::<(String, bool)>(1);
            thread::spawn(move || {
                let st = inspect_smartcard_status(&user_home());
                let summary = format!(
                    "Gói PKCS#11: {}/{} đã cài{}\n\
                     Dịch vụ pcscd: {}\n\
                     Thư viện OpenSC: {}\n\
                     Đầu đọc / USB Token đang cắm: {}\n\
                     Hồ sơ Firefox ESR đã đăng ký: {}/{}",
                    st.installed_packages.len(),
                    VN_ADMIN_APT_PACKAGES.len(),
                    if st.missing_packages.is_empty() {
                        String::new()
                    } else {
                        format!(" (thiếu: {})", st.missing_packages.join(", "))
                    },
                    if st.pcscd_active {
                        "Đang hoạt động"
                    } else {
                        "Chưa chạy"
                    },
                    st.opensc_lib
                        .as_ref()
                        .map(|p| p.display().to_string())
                        .unwrap_or_else(|| "Chưa tìm thấy".to_string()),
                    if st.readers.is_empty() {
                        "Chưa thấy thiết bị (cắm USB Token rồi bấm Quét lại)".to_string()
                    } else {
                        st.readers.join(" | ")
                    },
                    st.firefox_registered,
                    st.firefox_profiles.len()
                );
                let _ = tx.send_blocking((summary, st.packages_ready()));
            });
            let lbl_d = lbl.clone();
            let inst_d = inst_btn.clone();
            glib::spawn_future_local(async move {
                if let Ok((text, ready)) = rx.recv().await {
                    lbl_d.set_text(&text);
                    inst_d.set_sensitive(!ready);
                    if ready {
                        inst_d.set_label("Đã cài đủ bộ Chữ ký số");
                    } else {
                        inst_d.set_label("Cài đặt bộ Chữ ký số (1 chạm)");
                    }
                }
            });
        }
    });
    scan_sc();

    {
        let scan_c = Rc::clone(&scan_sc);
        refresh_sc_btn.connect_clicked(move |_| scan_c());
    }
    {
        let scan_c = Rc::clone(&scan_sc);
        let toast_c = toast.clone();
        let btn_c = install_sc_btn.clone();
        install_sc_btn.connect_clicked(move |_| {
            btn_c.set_sensitive(false);
            let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
            thread::spawn(move || {
                let mut cmd = Command::new("pkexec");
                cmd.args(["/usr/local/bin/caramos-app-center", "--pkexec-install"]);
                cmd.args(VN_ADMIN_APT_PACKAGES);
                let out = cmd.output();
                let res = match out {
                    Ok(o) if o.status.success() => {
                        let rep = register_opensc_in_firefox_profiles(&user_home());
                        Ok(format!(
                            "Đã cài bộ Chữ ký số & đăng ký Firefox ESR (mới: {}, có sẵn: {}, lỗi: {}).",
                            rep.registered.len(),
                            rep.already_present.len(),
                            rep.failed.len()
                        ))
                    }
                    Ok(o) if o.status.code() == Some(126) || o.status.code() == Some(127) => {
                        Err("Đã hủy xác thực quản trị.".to_string())
                    }
                    Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
                    Err(e) => Err(format!("Không gọi được pkexec: {}", e)),
                };
                let _ = tx.send_blocking(res);
            });
            let scan_d = Rc::clone(&scan_c);
            let toast_d = toast_c.clone();
            let btn_d = btn_c.clone();
            glib::spawn_future_local(async move {
                if let Ok(res) = rx.recv().await {
                    btn_d.set_sensitive(true);
                    match res {
                        Ok(msg) => add_toast(&toast_d, &msg),
                        Err(e) => add_toast(&toast_d, &format!("Lỗi: {}", e)),
                    }
                    scan_d();
                }
            });
        });
    }
    {
        let scan_c = Rc::clone(&scan_sc);
        let toast_c = toast.clone();
        reg_ff_btn.connect_clicked(move |_| {
            let (tx, rx) = async_channel::bounded::<String>(1);
            thread::spawn(move || {
                let rep = register_opensc_in_firefox_profiles(&user_home());
                let msg = if rep.lib_path.is_none() {
                    "Chưa tìm thấy opensc-pkcs11.so. Hãy bấm \"Cài đặt bộ Chữ ký số\" trước."
                        .to_string()
                } else {
                    format!(
                        "Firefox ESR: đăng ký mới {}, đã có sẵn {}, lỗi {}.",
                        rep.registered.len(),
                        rep.already_present.len(),
                        rep.failed.len()
                    )
                };
                let _ = tx.send_blocking(msg);
            });
            let scan_d = Rc::clone(&scan_c);
            let toast_d = toast_c.clone();
            glib::spawn_future_local(async move {
                if let Ok(msg) = rx.recv().await {
                    add_toast(&toast_d, &msg);
                    scan_d();
                }
            });
        });
    }

    // Thẻ 2: Chuyển mã phông chữ TCVN3 / VNI-Windows ↔ Unicode
    let (cv_card, cv_body) = make_section_card(
        "Chuyển mã phông chữ tiếng Việt (TCVN3 / VNI ↔ Unicode)",
        "Xử lý thuần Rust 100% ngoại tuyến cho tài liệu cơ quan cũ dùng bảng mã .VnTime (TCVN3) hoặc VNI-Windows.",
    );
    let mode_dd = gtk4::DropDown::from_strings(&[
        "Tự động nhận diện → Unicode",
        "TCVN3 (ABC / .VnTime) → Unicode",
        "VNI-Windows → Unicode",
        "Unicode → TCVN3 (ABC)",
    ]);
    mode_dd.set_halign(gtk4::Align::Start);
    cv_body.append(&mode_dd);

    let in_tv = gtk4::TextView::new();
    in_tv.set_wrap_mode(gtk4::WrapMode::WordChar);
    let in_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(100)
        .child(&in_tv)
        .build();
    in_scroll.set_has_frame(true);
    cv_body.append(&in_scroll);

    let cv_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let paste_btn = gtk4::Button::with_label("Dán từ Bộ nhớ tạm");
    paste_btn.add_css_class("pill-outline");
    let convert_btn = gtk4::Button::with_label("Chuyển mã & Sao chép");
    convert_btn.add_css_class("pill");
    convert_btn.add_css_class("suggested-action");
    let file_btn = gtk4::Button::with_label("Chuyển tệp văn bản (.txt)...");
    file_btn.add_css_class("pill-outline");
    cv_btns.append(&paste_btn);
    cv_btns.append(&convert_btn);
    cv_btns.append(&file_btn);
    cv_body.append(&cv_btns);

    let detected_lbl = gtk4::Label::new(Some("Bảng mã phát hiện: —"));
    detected_lbl.set_halign(gtk4::Align::Start);
    detected_lbl.add_css_class("secondary");
    cv_body.append(&detected_lbl);

    let out_tv = gtk4::TextView::new();
    out_tv.set_editable(false);
    out_tv.set_wrap_mode(gtk4::WrapMode::WordChar);
    let out_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(100)
        .child(&out_tv)
        .build();
    out_scroll.set_has_frame(true);
    cv_body.append(&out_scroll);
    vbox.append(&cv_card);

    let selected_mode = |dd: &gtk4::DropDown| match dd.selected() {
        1 => VnConvertMode::Tcvn3ToUnicode,
        2 => VnConvertMode::VniToUnicode,
        3 => VnConvertMode::UnicodeToTcvn3,
        _ => VnConvertMode::AutoToUnicode,
    };

    {
        let in_buf = in_tv.buffer();
        paste_btn.connect_clicked(move |_| {
            if let Some(display) = gtk4::gdk::Display::default() {
                let buf = in_buf.clone();
                display
                    .clipboard()
                    .read_text_async(gio::Cancellable::NONE, move |res| {
                        if let Ok(Some(text)) = res {
                            buf.set_text(&text);
                        }
                    });
            }
        });
    }
    {
        let in_buf = in_tv.buffer();
        let out_buf = out_tv.buffer();
        let dd = mode_dd.clone();
        let det_lbl = detected_lbl.clone();
        let toast_c = toast.clone();
        convert_btn.connect_clicked(move |_| {
            let text = in_buf
                .text(&in_buf.start_iter(), &in_buf.end_iter(), false)
                .to_string();
            let (enc, converted) = convert_vietnamese_text(&text, selected_mode(&dd));
            det_lbl.set_text(&format!("Bảng mã phát hiện: {}", enc.display_name()));
            out_buf.set_text(&converted);
            if let Some(display) = gtk4::gdk::Display::default() {
                display.clipboard().set_text(&converted);
            }
            add_toast(&toast_c, "Đã chuyển mã và sao chép vào Bộ nhớ tạm.");
        });
    }
    {
        let win_c = window.clone();
        let dd = mode_dd.clone();
        let toast_c = toast.clone();
        file_btn.connect_clicked(move |_| {
            let mode = selected_mode(&dd);
            let dlg = gtk4::FileDialog::builder()
                .title("Chọn tệp văn bản (.txt) để chuyển mã")
                .build();
            let toast_d = toast_c.clone();
            dlg.open(Some(&win_c), gio::Cancellable::NONE, move |res| {
                let Ok(file) = res else {
                    return;
                };
                let Some(path) = file.path() else {
                    return;
                };
                let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
                thread::spawn(move || {
                    let r = convert_text_file_to_unicode(&path, mode).map(|(dst, enc)| {
                        format!("Đã chuyển ({}) → {}", enc.display_name(), dst.display())
                    });
                    let _ = tx.send_blocking(r);
                });
                let toast_e = toast_d.clone();
                glib::spawn_future_local(async move {
                    if let Ok(r) = rx.recv().await {
                        match r {
                            Ok(msg) => add_toast(&toast_e, &msg),
                            Err(e) => add_toast(&toast_e, &format!("Lỗi chuyển tệp: {}", e)),
                        }
                    }
                });
            });
        });
    }

    // Thẻ 3: Mẫu văn bản chuẩn Nghị định 30 & Phông chuẩn
    let (tpl_card, tpl_body) = make_section_card(
        "Mẫu văn bản Nghị định 30/2020/NĐ-CP & Bộ phông chuẩn",
        "Đồng bộ mẫu Công văn hành chính (khổ A4, lề chuẩn NĐ30, Times New Roman) vào menu chuột phải \"Tạo tài liệu mới\".",
    );
    let tpl_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let sync_tpl_btn = gtk4::Button::with_label("Đồng bộ mẫu NĐ30 vào ~/Mẫu");
    sync_tpl_btn.add_css_class("pill-outline");
    let open_tpl_btn = gtk4::Button::with_label("Mở thư mục ~/Mẫu");
    open_tpl_btn.add_css_class("pill-outline");
    let open_ac_btn = gtk4::Button::with_label("Mở App Center (Phông MS / CHITUP)");
    open_ac_btn.add_css_class("pill-outline");
    tpl_btns.append(&sync_tpl_btn);
    tpl_btns.append(&open_tpl_btn);
    tpl_btns.append(&open_ac_btn);
    tpl_body.append(&tpl_btns);
    vbox.append(&tpl_card);

    {
        let toast_c = toast.clone();
        sync_tpl_btn.connect_clicked(move |_| match sync_nd30_templates_to_user(&user_home()) {
            Ok(n) => add_toast(&toast_c, &format!("Đã đồng bộ thêm {} mẫu văn bản mới.", n)),
            Err(e) => add_toast(&toast_c, &format!("Lỗi đồng bộ mẫu: {}", e)),
        });
    }
    open_tpl_btn.connect_clicked(|_| {
        let dir = resolve_user_templates_dir(&user_home());
        let _ = Command::new("xdg-open")
            .arg(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    });
    open_ac_btn.connect_clicked(|_| {
        spawn_detached("/usr/local/bin/caramos-app-center", &[]);
    });

    clamp.set_child(Some(&vbox));
    scroll.set_child(Some(&clamp));
    scroll
}

fn build_windows_migrate_page(
    window: &adw::ApplicationWindow,
    toast: &adw::ToastOverlay,
) -> gtk4::ScrolledWindow {
    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(820)
        .margin_start(22)
        .margin_end(22)
        .margin_top(20)
        .margin_bottom(28)
        .build();
    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 16);

    let (vol_card, vol_body) = make_section_card(
        "Chuyển dữ liệu từ Windows (100% chỉ-đọc)",
        "Tự nhận phân vùng Windows NTFS, cảnh báo BitLocker và sao chép an toàn Tài liệu, Ảnh, Tệp Zalo, Phông chữ & Dấu trang mà không bao giờ sửa ổ Windows.",
    );
    let vol_actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let rescan_btn = gtk4::Button::with_label("Quét lại ổ đĩa");
    rescan_btn.add_css_class("pill-outline");
    let pick_dir_btn = gtk4::Button::with_label("Chọn thư mục thủ công...");
    pick_dir_btn.add_css_class("pill-outline");
    vol_actions.append(&rescan_btn);
    vol_actions.append(&pick_dir_btn);
    vol_body.append(&vol_actions);

    let volumes_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    vol_body.append(&volumes_box);
    vbox.append(&vol_card);

    let (cat_card, cat_body) = make_section_card(
        "Chọn hạng mục cần chuyển",
        "Chọn một tài khoản Windows ở trên để kiểm tra số tệp và dung lượng thực tế.",
    );
    let selected_lbl = gtk4::Label::new(Some("Chưa chọn tài khoản Windows nguồn."));
    selected_lbl.set_halign(gtk4::Align::Start);
    selected_lbl.add_css_class("secondary");
    cat_body.append(&selected_lbl);

    let cats_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    cat_body.append(&cats_box);

    let prog_bar = gtk4::ProgressBar::new();
    prog_bar.set_show_text(true);
    prog_bar.set_visible(false);
    cat_body.append(&prog_bar);

    let prog_lbl = gtk4::Label::new(Some(""));
    prog_lbl.set_halign(gtk4::Align::Start);
    prog_lbl.set_wrap(true);
    prog_lbl.set_xalign(0.0);
    prog_lbl.add_css_class("secondary");
    cat_body.append(&prog_lbl);

    let mig_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let start_btn = gtk4::Button::with_label("Bắt đầu chuyển dữ liệu (Chỉ đọc)");
    start_btn.add_css_class("pill");
    start_btn.add_css_class("suggested-action");
    start_btn.set_sensitive(false);
    let cancel_btn = gtk4::Button::with_label("Hủy");
    cancel_btn.add_css_class("pill-outline");
    cancel_btn.set_sensitive(false);
    mig_btns.append(&start_btn);
    mig_btns.append(&cancel_btn);
    cat_body.append(&mig_btns);
    vbox.append(&cat_card);

    type ProfileSelection = Rc<RefCell<Option<(PathBuf, PathBuf)>>>;
    type CategoryChecks = Rc<RefCell<Vec<(MigrateCategory, gtk4::CheckButton)>>>;
    type CancelSlot = Rc<RefCell<Option<Arc<AtomicBool>>>>;

    let selected_profile: ProfileSelection = Rc::new(RefCell::new(None));
    let category_checks: CategoryChecks = Rc::new(RefCell::new(Vec::new()));
    let cancel_slot: CancelSlot = Rc::new(RefCell::new(None));

    let load_profile: Rc<dyn Fn(PathBuf, PathBuf, String)> = Rc::new({
        let sel_lbl = selected_lbl.clone();
        let cats_box = cats_box.clone();
        let start_btn = start_btn.clone();
        let sel_prof = Rc::clone(&selected_profile);
        let cat_checks = Rc::clone(&category_checks);
        move |win_root: PathBuf, user_dir: PathBuf, label: String| {
            sel_lbl.set_text(&format!("Đang quét dữ liệu tài khoản \"{}\"...", label));
            start_btn.set_sensitive(false);
            while let Some(child) = cats_box.first_child() {
                cats_box.remove(&child);
            }
            cat_checks.borrow_mut().clear();
            *sel_prof.borrow_mut() = Some((win_root.clone(), user_dir.clone()));

            let (tx, rx) = async_channel::bounded::<Vec<MigrateCategorySummary>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(scan_windows_profile_categories(&win_root, &user_dir));
            });

            let sel_lbl_d = sel_lbl.clone();
            let cats_d = cats_box.clone();
            let start_d = start_btn.clone();
            let checks_d = Rc::clone(&cat_checks);
            glib::spawn_future_local(async move {
                let Ok(summaries) = rx.recv().await else {
                    return;
                };
                sel_lbl_d.set_text(&format!("Tài khoản nguồn: {}", label));
                let mut any_found = false;
                for sum in summaries {
                    let text = if sum.category == MigrateCategory::BrowserBookmarks {
                        format!("{} — {} dấu trang", sum.category.title(), sum.file_count)
                    } else {
                        format!(
                            "{} — {} tệp ({})",
                            sum.category.title(),
                            sum.file_count,
                            format_bytes(sum.total_bytes)
                        )
                    };
                    let cb = gtk4::CheckButton::with_label(&text);
                    cb.set_active(sum.file_count > 0);
                    cb.set_sensitive(sum.file_count > 0);
                    cb.set_tooltip_text(Some(sum.category.subtitle()));
                    if sum.file_count > 0 {
                        any_found = true;
                    }
                    cats_d.append(&cb);
                    checks_d.borrow_mut().push((sum.category, cb));
                }
                start_d.set_sensitive(any_found);
            });
        }
    });

    type VolumeScanSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
    let scan_volumes_slot: VolumeScanSlot = Rc::new(RefCell::new(None));
    let scan_volumes: Rc<dyn Fn()> = Rc::new({
        let vbox_vols = volumes_box.clone();
        let toast_c = toast.clone();
        let load_prof = Rc::clone(&load_profile);
        let slot_self = Rc::clone(&scan_volumes_slot);
        move || {
            while let Some(child) = vbox_vols.first_child() {
                vbox_vols.remove(&child);
            }
            vbox_vols.append(&gtk4::Label::new(Some(
                "Đang quét phân vùng NTFS / BitLocker...",
            )));
            let (tx, rx) = async_channel::bounded::<Vec<WindowsVolumeStatus>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(discover_windows_volumes());
            });
            let vbox_d = vbox_vols.clone();
            let toast_d = toast_c.clone();
            let load_d = Rc::clone(&load_prof);
            let slot_d = Rc::clone(&slot_self);
            glib::spawn_future_local(async move {
                let Ok(vols) = rx.recv().await else {
                    return;
                };
                while let Some(child) = vbox_d.first_child() {
                    vbox_d.remove(&child);
                }
                if vols.is_empty() {
                    let lbl = gtk4::Label::new(Some(
                        "Không phát hiện phân vùng Windows NTFS nào. Bạn có thể bấm \"Chọn thư mục thủ công...\" để trỏ vào ổ cứng ngoài/USB sao lưu.",
                    ));
                    lbl.set_wrap(true);
                    lbl.set_xalign(0.0);
                    lbl.add_css_class("secondary");
                    vbox_d.append(&lbl);
                    return;
                }
                for vol in vols {
                    match vol {
                        WindowsVolumeStatus::BitLockerLocked {
                            device,
                            label,
                            size_bytes,
                        } => {
                            let row = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
                            row.add_css_class("hw-card");
                            row.add_css_class("hero-card-warning");
                            let t = gtk4::Label::new(Some(&format!(
                                "Phân vùng {} ({}) đang khóa BitLocker — {}",
                                device,
                                if label.is_empty() {
                                    "Không nhãn"
                                } else {
                                    &label
                                },
                                format_bytes(size_bytes)
                            )));
                            t.set_halign(gtk4::Align::Start);
                            t.add_css_class("row-title");
                            let h = gtk4::Label::new(Some(
                                "Hãy khởi động vào Windows → Cài đặt → Quyền riêng tư & bảo mật → Mã hóa thiết bị (BitLocker) → Tắt mã hóa, sau đó quay lại CaramOS quét lại.",
                            ));
                            h.set_wrap(true);
                            h.set_xalign(0.0);
                            h.add_css_class("secondary");
                            row.append(&t);
                            row.append(&h);
                            vbox_d.append(&row);
                        }
                        WindowsVolumeStatus::UnmountedNtfs {
                            device,
                            label,
                            size_bytes,
                        } => {
                            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
                            row.add_css_class("hw-card");
                            let lbl_txt = gtk4::Label::new(Some(&format!(
                                "Ổ NTFS chưa gắn: {} ({}) — {}",
                                device,
                                if label.is_empty() { "Windows" } else { &label },
                                format_bytes(size_bytes)
                            )));
                            lbl_txt.set_hexpand(true);
                            lbl_txt.set_halign(gtk4::Align::Start);
                            let m_btn = gtk4::Button::with_label("Gắn chỉ-đọc (an toàn)");
                            m_btn.add_css_class("pill-outline");
                            let toast_m = toast_d.clone();
                            let slot_m = Rc::clone(&slot_d);
                            m_btn.connect_clicked(move |b| {
                                b.set_sensitive(false);
                                let dev = device.clone();
                                let (mtx, mrx) =
                                    async_channel::bounded::<Result<PathBuf, String>>(1);
                                thread::spawn(move || {
                                    let _ = mtx.send_blocking(mount_ntfs_readonly(&dev));
                                });
                                let toast_e = toast_m.clone();
                                let slot_e = Rc::clone(&slot_m);
                                let b_e = b.clone();
                                glib::spawn_future_local(async move {
                                    if let Ok(r) = mrx.recv().await {
                                        b_e.set_sensitive(true);
                                        match r {
                                            Ok(mp) => {
                                                add_toast(
                                                    &toast_e,
                                                    &format!("Đã gắn chỉ-đọc tại {}", mp.display()),
                                                );
                                                if let Some(f) =
                                                    slot_e.borrow().as_ref().map(Rc::clone)
                                                {
                                                    f();
                                                }
                                            }
                                            Err(e) => add_toast(
                                                &toast_e,
                                                &format!("Không gắn được NTFS: {}", e),
                                            ),
                                        }
                                    }
                                });
                            });
                            row.append(&lbl_txt);
                            row.append(&m_btn);
                            vbox_d.append(&row);
                        }
                        WindowsVolumeStatus::Ready {
                            device,
                            label,
                            mount_point,
                            users,
                            ..
                        } => {
                            let row = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
                            row.add_css_class("hw-card");
                            let head = gtk4::Label::new(Some(&format!(
                                "Sẵn sàng: {} ({}) tại {}",
                                if label.is_empty() { "Windows" } else { &label },
                                device,
                                mount_point.display()
                            )));
                            head.set_halign(gtk4::Align::Start);
                            head.add_css_class("row-title");
                            row.append(&head);
                            let ubox = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                            for u in users {
                                let ub = gtk4::Button::with_label(&format!(
                                    "Chọn tài khoản {}",
                                    u.username
                                ));
                                ub.add_css_class("pill-outline");
                                let mp_c = mount_point.clone();
                                let up_c = u.path.clone();
                                let uname = u.username.clone();
                                let load_c = Rc::clone(&load_d);
                                ub.connect_clicked(move |_| {
                                    load_c(mp_c.clone(), up_c.clone(), uname.clone());
                                });
                                ubox.append(&ub);
                            }
                            row.append(&ubox);
                            vbox_d.append(&row);
                        }
                    }
                }
            });
        }
    });
    *scan_volumes_slot.borrow_mut() = Some(Rc::clone(&scan_volumes));
    scan_volumes();

    {
        let scan_c = Rc::clone(&scan_volumes);
        rescan_btn.connect_clicked(move |_| scan_c());
    }
    {
        let win_c = window.clone();
        let load_c = Rc::clone(&load_profile);
        let toast_c = toast.clone();
        pick_dir_btn.connect_clicked(move |_| {
            let dlg = gtk4::FileDialog::builder()
                .title("Chọn thư mục gốc ổ Windows hoặc thư mục người dùng")
                .build();
            let load_d = Rc::clone(&load_c);
            let toast_d = toast_c.clone();
            dlg.select_folder(Some(&win_c), gio::Cancellable::NONE, move |res| {
                let Ok(folder) = res else {
                    return;
                };
                let Some(path) = folder.path() else {
                    return;
                };
                let users = discover_windows_users_in(&path);
                if let Some(first) = users.into_iter().next() {
                    load_d(path, first.path, first.username);
                } else {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "Windows".to_string());
                    add_toast(&toast_d, "Đang quét trực tiếp thư mục đã chọn.");
                    load_d(path.clone(), path, name);
                }
            });
        });
    }
    {
        let sel_prof = Rc::clone(&selected_profile);
        let cat_checks = Rc::clone(&category_checks);
        let cancel_s = Rc::clone(&cancel_slot);
        let prog_bar_c = prog_bar.clone();
        let prog_lbl_c = prog_lbl.clone();
        let start_c = start_btn.clone();
        let cancel_c = cancel_btn.clone();
        let toast_c = toast.clone();
        start_btn.connect_clicked(move |_| {
            let Some((win_root, user_dir)) = sel_prof.borrow().clone() else {
                return;
            };
            let chosen: Vec<MigrateCategory> = cat_checks
                .borrow()
                .iter()
                .filter(|(_, cb)| cb.is_active())
                .map(|(cat, _)| *cat)
                .collect();
            if chosen.is_empty() {
                add_toast(&toast_c, "Vui lòng chọn ít nhất một hạng mục.");
                return;
            }
            let flag = Arc::new(AtomicBool::new(false));
            *cancel_s.borrow_mut() = Some(Arc::clone(&flag));
            start_c.set_sensitive(false);
            cancel_c.set_sensitive(true);
            prog_bar_c.set_visible(true);
            prog_bar_c.set_fraction(0.0);
            prog_lbl_c.set_text("Đang bắt đầu sao chép chỉ-đọc...");

            enum MigEv {
                Progress(MigrateProgress),
                Done(MigrateResult),
            }
            let (tx, rx) = async_channel::unbounded::<MigEv>();
            thread::spawn(move || {
                let res = copy_selected_categories(
                    &win_root,
                    &user_dir,
                    &user_home(),
                    &chosen,
                    &flag,
                    |p| {
                        let _ = tx.send_blocking(MigEv::Progress(p));
                    },
                );
                let _ = tx.send_blocking(MigEv::Done(res));
            });

            let pb_d = prog_bar_c.clone();
            let pl_d = prog_lbl_c.clone();
            let st_d = start_c.clone();
            let cn_d = cancel_c.clone();
            let toast_d = toast_c.clone();
            let cs_d = Rc::clone(&cancel_s);
            glib::spawn_future_local(async move {
                while let Ok(ev) = rx.recv().await {
                    match ev {
                        MigEv::Progress(p) => {
                            let frac = if p.total_files == 0 {
                                1.0
                            } else {
                                (p.done_files as f64 / p.total_files as f64).clamp(0.0, 1.0)
                            };
                            pb_d.set_fraction(frac);
                            pb_d.set_text(Some(&format!("{}/{}", p.done_files, p.total_files)));
                            pl_d.set_text(&p.current_label);
                        }
                        MigEv::Done(r) => {
                            st_d.set_sensitive(true);
                            cn_d.set_sensitive(false);
                            *cs_d.borrow_mut() = None;
                            let msg = if r.cancelled {
                                format!(
                                    "Đã hủy — đã sao chép {} tệp trước khi dừng.",
                                    r.copied_files
                                )
                            } else {
                                format!(
                                    "Hoàn tất: sao chép {} tệp ({}), bỏ qua {}, lỗi {}.",
                                    r.copied_files,
                                    format_bytes(r.copied_bytes),
                                    r.skipped_files,
                                    r.errors.len()
                                )
                            };
                            pl_d.set_text(&msg);
                            pb_d.set_fraction(1.0);
                            add_toast(&toast_d, &msg);
                        }
                    }
                }
            });
        });
    }
    {
        let cancel_s = Rc::clone(&cancel_slot);
        cancel_btn.connect_clicked(move |_| {
            if let Some(flag) = cancel_s.borrow().as_ref() {
                flag.store(true, Ordering::Relaxed);
            }
        });
    }

    clamp.set_child(Some(&vbox));
    scroll.set_child(Some(&clamp));
    scroll
}

fn build_ui(app: &adw::Application, initial_page: &'static str) -> Rc<dyn Fn(&'static str)> {
    install_caramos_css();
    install_settings_css();

    let de = DesktopKind::detect();
    let version = read_caramos_version();

    let header = adw::HeaderBar::new();
    let logo = build_caramos_logo_image(24);
    header.pack_start(&logo);
    let title = adw::WindowTitle::new(
        "Tùy biến & Điều khiển CaramOS",
        &format!("{} · v{}", de.display_label(), version),
    );
    header.set_title_widget(Some(&title));

    let toast_overlay = adw::ToastOverlay::new();

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Tùy biến & Điều khiển CaramOS")
        .default_width(980)
        .default_height(680)
        .build();

    let stack = gtk4::Stack::new();
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
    stack.set_transition_duration(140);
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    stack.add_named(
        &build_appearance_page(&window, &toast_overlay, de),
        Some("appearance"),
    );
    stack.add_named(
        &build_looks_page(&window, &toast_overlay, de),
        Some("looks"),
    );
    stack.add_named(&build_panel_page(&toast_overlay, de), Some("panel"));
    stack.add_named(
        &build_vn_office_page(&window, &toast_overlay),
        Some("office"),
    );
    stack.add_named(
        &build_windows_migrate_page(&window, &toast_overlay),
        Some("migrate"),
    );
    stack.add_named(
        &build_performance_page(&toast_overlay, de),
        Some("performance"),
    );
    stack.add_named(
        &build_storage_page(&window, &toast_overlay),
        Some("storage"),
    );
    stack.add_named(
        &build_startup_and_about_page(&toast_overlay),
        Some("startup"),
    );

    let sidebar = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    sidebar.add_css_class("cs-sidebar");
    sidebar.set_size_request(248, -1);

    let nav_items: &[(&str, &str, &str)] = &[
        (
            "appearance",
            "preferences-desktop-theme-symbolic",
            "Giao diện & Màu sắc",
        ),
        (
            "looks",
            "applications-graphics-symbolic",
            "CaramOS Looks (Phong cách)",
        ),
        ("panel", "view-grid-symbolic", "Thanh tác vụ & Cửa sổ"),
        (
            "office",
            "x-office-document-symbolic",
            "Văn phòng & Chữ ký số VN",
        ),
        (
            "migrate",
            "drive-removable-media-symbolic",
            "Chuyển dữ liệu từ Windows",
        ),
        ("performance", "speedometer-symbolic", "Đồ họa & Hiệu năng"),
        ("storage", "drive-harddisk-symbolic", "Ổ đĩa & Dọn dẹp"),
        ("startup", "system-run-symbolic", "Khởi động & Hệ thống"),
    ];

    let mut first_btn: Option<gtk4::ToggleButton> = None;
    let mut nav_buttons: Vec<(&'static str, gtk4::ToggleButton)> = Vec::new();
    for &(page_id, icon_name, label_text) in nav_items {
        let btn = gtk4::ToggleButton::new();
        btn.add_css_class("cs-nav-btn");
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        row.append(&gtk4::Image::from_icon_name(icon_name));
        let lbl = gtk4::Label::new(Some(label_text));
        lbl.set_halign(gtk4::Align::Start);
        row.append(&lbl);
        btn.set_child(Some(&row));

        if let Some(ref group_head) = first_btn {
            btn.set_group(Some(group_head));
        } else {
            first_btn = Some(btn.clone());
        }
        if page_id == initial_page {
            btn.set_active(true);
        }

        let st = stack.clone();
        btn.connect_toggled(move |b| {
            if b.is_active() {
                st.set_visible_child_name(page_id);
            }
        });
        nav_buttons.push((page_id, btn.clone()));
        sidebar.append(&btn);
    }

    stack.set_visible_child_name(initial_page);

    let split = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    split.set_vexpand(true);
    split.append(&sidebar);
    split.append(&stack);

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&split));

    toast_overlay.set_child(Some(&toolbar_view));
    window.set_content(Some(&toast_overlay));
    window.present();

    let st_switch = stack.clone();
    let win_switch = window.clone();
    Rc::new(move |target_page: &'static str| {
        for (id, btn) in &nav_buttons {
            if *id == target_page {
                btn.set_active(true);
            }
        }
        st_switch.set_visible_child_name(target_page);
        win_switch.present();
    })
}

fn print_help() {
    println!(
        "CaramOS Settings (caramos-settings) {}\n\
         Trung tâm Tùy biến & Điều khiển thuần Rust cho CaramOS (thay gnome-tweaks & baobab).\n\n\
         CÁCH DÙNG:\n  \
           caramos-settings [--page appearance|looks|panel|office|migrate|performance|storage|startup]\n  \
           caramos-settings --storage\n  \
           caramos-settings --help | --version",
        read_caramos_version()
    );
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("caramos-settings {}", read_caramos_version());
        return ExitCode::SUCCESS;
    }

    apply_gtk_renderer_guard();

    type PageSwitchSlot = Rc<RefCell<Option<Rc<dyn Fn(&'static str)>>>>;
    let switch_slot: PageSwitchSlot = Rc::new(RefCell::new(None));
    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gtk4::gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    {
        let sw_slot = Rc::clone(&switch_slot);
        app.connect_command_line(move |application, cmdline| {
            let cli_args: Vec<String> = cmdline
                .arguments()
                .into_iter()
                .map(|a| a.to_string_lossy().to_string())
                .collect();
            let page = parse_initial_page(&cli_args);
            if application.active_window().is_some() {
                if let Some(cb) = sw_slot.borrow().as_ref() {
                    cb(page);
                } else if let Some(win) = application.active_window() {
                    win.present();
                }
            } else {
                let cb = build_ui(application, page);
                *sw_slot.borrow_mut() = Some(cb);
            }
            0
        });
    }

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    if app.run_with_args(&arg_refs) == glib::ExitCode::SUCCESS {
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
    fn cli_page_parser_handles_flags_and_aliases() {
        assert_eq!(
            parse_initial_page(&["caramos-settings".into()]),
            "appearance"
        );
        assert_eq!(
            parse_initial_page(&["caramos-settings".into(), "--storage".into()]),
            "storage"
        );
        assert_eq!(
            parse_initial_page(&[
                "caramos-settings".into(),
                "--page".into(),
                "performance".into()
            ]),
            "performance"
        );
        assert_eq!(
            parse_initial_page(&["caramos-settings".into(), "--page=panel".into()]),
            "panel"
        );
        assert_eq!(
            parse_initial_page(&["caramos-settings".into(), "--page=autostart".into()]),
            "startup"
        );
    }
}
