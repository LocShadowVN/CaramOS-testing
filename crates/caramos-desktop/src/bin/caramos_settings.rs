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
use caramos_desktop::bluetooth::{
    device_icon_name, probe_bluetooth_state, run_bt_device_action, scan_bluetooth_devices,
    set_bluetooth_power, BluetoothState, BtDeviceAction,
};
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
use caramos_desktop::printers::{
    add_everywhere_printer, cancel_print_job, discover_local_and_network_printers,
    load_printers_snapshot, print_test_page, remove_printer_queue, set_default_printer,
    set_printer_enabled, DiscoveredPrinter, PrintersSnapshot,
};
use caramos_desktop::task_monitor::{
    empty_user_trash, format_bytes, list_startup_apps, run_memory_compact_privileged,
    set_startup_app_enabled,
};
use caramos_desktop::{
    apply_gtk_renderer_guard, build_caramos_logo_image, install_caramos_css, read_caramos_version,
};
use gtk4::glib;
use libadwaita as adw;
use std::cell::RefCell;
use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::thread;

const APP_ID: &str = "org.caramos.Settings";

type ScanCallback = Rc<dyn Fn(PathBuf)>;
type ScanSlot = Rc<RefCell<Option<ScanCallback>>>;
type BtRenderSlot = Rc<RefCell<Option<Rc<dyn Fn(BluetoothState)>>>>;
type ReloadSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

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
        if arg == "--bluetooth" || arg == "--bt" {
            return "bluetooth";
        }
        if arg == "--printers" || arg == "--printer" {
            return "printers";
        }
        i += 1;
    }
    "appearance"
}

fn normalize_page_name(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "panel" | "taskbar" | "window" => "panel",
        "performance" | "graphics" | "gpu" => "performance",
        "storage" | "disk" | "disks" | "cleaner" => "storage",
        "bluetooth" | "bt" => "bluetooth",
        "printers" | "printer" | "cups" | "mayin" => "printers",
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
    {
        let t = toast.clone();
        daily_sw.connect_state_set(move |sw, enabled| {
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
        tile.connect_clicked(move |_| match apply_wallpaper(de, &path) {
            Ok(()) => add_toast(&t, &format!("Đã đặt hình nền: {}", name)),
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
            dlg.open(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(p) = file.path() {
                        match apply_wallpaper(de, &p) {
                            Ok(()) => add_toast(&t2, "Đã cập nhật hình nền mới"),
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

fn build_bluetooth_page(toast: &adw::ToastOverlay) -> gtk4::ScrolledWindow {
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    root.set_margin_top(18);
    root.set_margin_bottom(24);
    root.set_margin_start(20);
    root.set_margin_end(20);

    let (ctrl_card, ctrl_body) = make_section_card(
        "Bluetooth thuần Rust (BlueZ)",
        "Quản lý kết nối tai nghe, loa, chuột, bàn phím Bluetooth trực tiếp — không chạy tiến trình nền tốn RAM.",
    );

    let status_lbl = gtk4::Label::new(Some("Đang kiểm tra bộ thu phát Bluetooth..."));
    status_lbl.set_halign(gtk4::Align::Start);
    status_lbl.set_wrap(true);
    status_lbl.add_css_class("secondary");

    let ctrl_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let power_lbl = gtk4::Label::new(Some("Nguồn Bluetooth"));
    power_lbl.set_halign(gtk4::Align::Start);
    power_lbl.set_hexpand(true);
    power_lbl.add_css_class("row-title");
    let power_sw = gtk4::Switch::new();
    power_sw.set_valign(gtk4::Align::Center);
    power_sw.set_sensitive(false);

    let scan_btn = gtk4::Button::with_label("Quét thiết bị (8 giây)");
    scan_btn.add_css_class("pill");
    scan_btn.add_css_class("suggested-action");
    scan_btn.set_sensitive(false);

    let refresh_btn = gtk4::Button::with_label("Làm mới");
    refresh_btn.add_css_class("pill-outline");

    ctrl_row.append(&power_lbl);
    ctrl_row.append(&power_sw);
    ctrl_row.append(&scan_btn);
    ctrl_row.append(&refresh_btn);
    ctrl_body.append(&ctrl_row);
    ctrl_body.append(&status_lbl);
    root.append(&ctrl_card);

    let (dev_card, dev_body) = make_section_card(
        "Thiết bị Bluetooth",
        "Danh sách thiết bị đã ghép đôi hoặc vừa phát hiện gần đây.",
    );
    let dev_list = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    dev_body.append(&dev_list);
    root.append(&dev_card);

    let syncing_power = Rc::new(std::cell::Cell::new(false));
    let render_slot: BtRenderSlot = Rc::new(RefCell::new(None));
    let reload_slot: ReloadSlot = Rc::new(RefCell::new(None));

    let reload_bt: Rc<dyn Fn()> = Rc::new({
        let r_slot = Rc::clone(&render_slot);
        move || {
            let (tx, rx) = async_channel::bounded::<BluetoothState>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(probe_bluetooth_state());
            });
            let r_c = Rc::clone(&r_slot);
            glib::spawn_future_local(async move {
                if let Ok(st) = rx.recv().await {
                    if let Some(cb) = r_c.borrow().as_ref() {
                        cb(st);
                    }
                }
            });
        }
    });
    *reload_slot.borrow_mut() = Some(Rc::clone(&reload_bt));

    let render_bt: Rc<dyn Fn(BluetoothState)> = Rc::new({
        let st_lbl = status_lbl.clone();
        let p_sw = power_sw.clone();
        let s_btn = scan_btn.clone();
        let list = dev_list.clone();
        let sync_p = Rc::clone(&syncing_power);
        let t = toast.clone();
        let rel_slot = Rc::clone(&reload_slot);
        move |st: BluetoothState| {
            while let Some(ch) = list.first_child() {
                list.remove(&ch);
            }
            sync_p.set(true);
            p_sw.set_active(st.powered);
            sync_p.set(false);

            if !st.bluez_available {
                st_lbl.set_text(
                    "Chưa cài đặt BlueZ (`bluetoothctl`). Hãy cài gói `bluez` để dùng Bluetooth.",
                );
                p_sw.set_sensitive(false);
                s_btn.set_sensitive(false);
                return;
            }
            if !st.adapter_present {
                st_lbl.set_text("Không phát hiện bộ thu phát Bluetooth trên máy tính này (hoặc đang tắt phần cứng).");
                p_sw.set_sensitive(false);
                s_btn.set_sensitive(false);
                return;
            }

            p_sw.set_sensitive(true);
            s_btn.set_sensitive(st.powered);
            let ctrl_info = if st.controller_name.is_empty() {
                "Bộ thu Bluetooth sẵn sàng".to_string()
            } else {
                format!(
                    "{} ({}) · {}",
                    st.controller_name,
                    st.controller_mac,
                    if st.powered {
                        "Đang bật"
                    } else if st.soft_blocked {
                        "Đang khóa mềm (rfkill)"
                    } else {
                        "Đang tắt"
                    }
                )
            };
            st_lbl.set_text(&ctrl_info);

            if st.devices.is_empty() {
                let empty = gtk4::Label::new(Some(if st.powered {
                    "Chưa có thiết bị nào. Hãy bật chế độ ghép đôi trên thiết bị rồi bấm \"Quét thiết bị\"."
                } else {
                    "Hãy bật công tắc Nguồn Bluetooth ở trên để quét và kết nối thiết bị."
                }));
                empty.set_halign(gtk4::Align::Start);
                empty.set_wrap(true);
                empty.add_css_class("secondary");
                list.append(&empty);
                return;
            }

            for dev in st.devices {
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
                row.add_css_class("hw-card");
                row.append(&gtk4::Image::from_icon_name(device_icon_name(&dev.icon)));

                let info = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
                info.set_hexpand(true);
                let title = gtk4::Label::new(Some(&dev.name));
                title.set_halign(gtk4::Align::Start);
                title.add_css_class("row-title");
                let mut meta = vec![dev.mac.clone()];
                if dev.connected {
                    meta.push("Đã kết nối".to_string());
                } else if dev.paired {
                    meta.push("Đã ghép đôi".to_string());
                } else {
                    meta.push("Chưa ghép đôi".to_string());
                }
                if let Some(pct) = dev.battery_percent {
                    meta.push(format!("Pin {}%", pct));
                }
                let sub = gtk4::Label::new(Some(&meta.join(" · ")));
                sub.set_halign(gtk4::Align::Start);
                sub.add_css_class("secondary");
                info.append(&title);
                info.append(&sub);
                row.append(&info);

                let act_btn = gtk4::Button::with_label(if dev.connected {
                    "Ngắt kết nối"
                } else if dev.paired {
                    "Kết nối"
                } else {
                    "Ghép đôi & Kết nối"
                });
                act_btn.add_css_class(if dev.connected {
                    "pill-outline"
                } else {
                    "suggested-action"
                });
                {
                    let mac = dev.mac.clone();
                    let action = if dev.connected {
                        BtDeviceAction::Disconnect
                    } else if dev.paired {
                        BtDeviceAction::Connect
                    } else {
                        BtDeviceAction::PairAndConnect
                    };
                    let t_c = t.clone();
                    let rel_c = Rc::clone(&rel_slot);
                    act_btn.connect_clicked(move |btn| {
                        btn.set_sensitive(false);
                        let mac_bg = mac.clone();
                        let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
                        thread::spawn(move || {
                            let _ = tx.send_blocking(run_bt_device_action(&mac_bg, action));
                        });
                        let t_a = t_c.clone();
                        let rel_a = Rc::clone(&rel_c);
                        let btn_a = btn.clone();
                        glib::spawn_future_local(async move {
                            match rx.recv().await {
                                Ok(Ok(msg)) => add_toast(&t_a, &msg),
                                Ok(Err(e)) => add_toast(&t_a, &format!("Bluetooth: {}", e)),
                                Err(_) => {}
                            }
                            btn_a.set_sensitive(true);
                            if let Some(cb) = rel_a.borrow().as_ref() {
                                cb();
                            }
                        });
                    });
                }
                row.append(&act_btn);

                if dev.paired {
                    let forget_btn = gtk4::Button::with_label("Quên");
                    forget_btn.add_css_class("destructive-action");
                    let mac = dev.mac.clone();
                    let t_c = t.clone();
                    let rel_c = Rc::clone(&rel_slot);
                    forget_btn.connect_clicked(move |btn| {
                        btn.set_sensitive(false);
                        let mac_bg = mac.clone();
                        let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
                        thread::spawn(move || {
                            let _ = tx.send_blocking(run_bt_device_action(
                                &mac_bg,
                                BtDeviceAction::Remove,
                            ));
                        });
                        let t_a = t_c.clone();
                        let rel_a = Rc::clone(&rel_c);
                        glib::spawn_future_local(async move {
                            match rx.recv().await {
                                Ok(Ok(msg)) => add_toast(&t_a, &msg),
                                Ok(Err(e)) => add_toast(&t_a, &format!("Lỗi: {}", e)),
                                Err(_) => {}
                            }
                            if let Some(cb) = rel_a.borrow().as_ref() {
                                cb();
                            }
                        });
                    });
                    row.append(&forget_btn);
                }

                list.append(&row);
            }
        }
    });
    *render_slot.borrow_mut() = Some(Rc::clone(&render_bt));

    {
        let sync_p = Rc::clone(&syncing_power);
        let t = toast.clone();
        let rel = Rc::clone(&reload_bt);
        power_sw.connect_state_set(move |sw, enabled| {
            if sync_p.get() {
                return glib::Propagation::Proceed;
            }
            sw.set_sensitive(false);
            let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(set_bluetooth_power(enabled));
            });
            let t_a = t.clone();
            let rel_a = Rc::clone(&rel);
            let sw_a = sw.clone();
            glib::spawn_future_local(async move {
                match rx.recv().await {
                    Ok(Ok(())) => add_toast(
                        &t_a,
                        if enabled {
                            "Đã bật Bluetooth"
                        } else {
                            "Đã tắt Bluetooth"
                        },
                    ),
                    Ok(Err(e)) => {
                        add_toast(&t_a, &format!("Không đổi được nguồn Bluetooth: {}", e))
                    }
                    Err(_) => {}
                }
                sw_a.set_sensitive(true);
                rel_a();
            });
            glib::Propagation::Proceed
        });
    }
    {
        let r_slot = Rc::clone(&render_slot);
        let t = toast.clone();
        scan_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            btn.set_label("Đang quét (8s)...");
            let (tx, rx) = async_channel::bounded::<Result<BluetoothState, String>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(scan_bluetooth_devices(8));
            });
            let r_a = Rc::clone(&r_slot);
            let t_a = t.clone();
            let btn_a = btn.clone();
            glib::spawn_future_local(async move {
                match rx.recv().await {
                    Ok(Ok(st)) => {
                        let count = st.devices.len();
                        if let Some(cb) = r_a.borrow().as_ref() {
                            cb(st);
                        }
                        add_toast(
                            &t_a,
                            &format!("Quét xong — thấy {} thiết bị Bluetooth", count),
                        );
                    }
                    Ok(Err(e)) => add_toast(&t_a, &format!("Lỗi quét Bluetooth: {}", e)),
                    Err(_) => {}
                }
                btn_a.set_label("Quét thiết bị (8 giây)");
                btn_a.set_sensitive(true);
            });
        });
    }
    {
        let rel = Rc::clone(&reload_bt);
        refresh_btn.connect_clicked(move |_| rel());
    }
    reload_bt();

    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&root)
        .build()
}

fn build_printers_page(toast: &adw::ToastOverlay) -> gtk4::ScrolledWindow {
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    root.set_margin_top(18);
    root.set_margin_bottom(24);
    root.set_margin_start(20);
    root.set_margin_end(20);

    let (top_card, top_body) = make_section_card(
        "Máy in & Hàng đợi CUPS thuần Rust",
        "Quản lý máy in mặc định, in trang thử, tạm dừng/hủy lệnh in và thêm máy in IPP/USB (thay thế system-config-printer).",
    );
    let top_actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let refresh_btn = gtk4::Button::with_label("Làm mới danh sách");
    refresh_btn.add_css_class("pill-outline");
    let scan_btn = gtk4::Button::with_label("Dò máy in USB / Mạng");
    scan_btn.add_css_class("pill");
    scan_btn.add_css_class("suggested-action");
    let driver_btn = gtk4::Button::with_label("Cài driver Canon CAPT / USB...");
    driver_btn.add_css_class("pill-outline");
    driver_btn.connect_clicked(|_| spawn_detached("/usr/local/bin/caramos-driver-check", &[]));
    top_actions.append(&refresh_btn);
    top_actions.append(&scan_btn);
    top_actions.append(&driver_btn);
    top_body.append(&top_actions);
    root.append(&top_card);

    let (queues_card, queues_body) = make_section_card(
        "Máy in đã cài đặt",
        "Đặt máy in mặc định, in thử nghiệm, tạm dừng hoặc gỡ hàng đợi.",
    );
    let queues_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    queues_body.append(&queues_box);
    root.append(&queues_card);

    let (jobs_card, jobs_body) = make_section_card(
        "Hàng đợi lệnh in đang chờ",
        "Theo dõi và hủy nhanh các lệnh in bị kẹt.",
    );
    let jobs_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    jobs_body.append(&jobs_box);
    root.append(&jobs_card);

    let (add_card, add_body) = make_section_card(
        "Thêm máy in IPP Everywhere / USB nhanh",
        "Nhập tên máy in và địa chỉ URI (hoặc bấm \"Dò máy in USB / Mạng\" để điền nhanh).",
    );
    let disc_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    add_body.append(&disc_box);
    let add_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let name_entry = gtk4::Entry::builder()
        .placeholder_text("Tên máy in (vd: VanPhong_HP)")
        .width_chars(20)
        .build();
    let uri_entry = gtk4::Entry::builder()
        .placeholder_text("URI (vd: ipp://192.168.1.50/ipp/print)")
        .hexpand(true)
        .build();
    let add_btn = gtk4::Button::with_label("Thêm máy in");
    add_btn.add_css_class("suggested-action");
    add_row.append(&name_entry);
    add_row.append(&uri_entry);
    add_row.append(&add_btn);
    add_body.append(&add_row);
    root.append(&add_card);

    let reload_slot: ReloadSlot = Rc::new(RefCell::new(None));
    let reload_printers: Rc<dyn Fn()> = Rc::new({
        let q_box = queues_box.clone();
        let j_box = jobs_box.clone();
        let t = toast.clone();
        let rel_slot = Rc::clone(&reload_slot);
        move || {
            let (tx, rx) = async_channel::bounded::<PrintersSnapshot>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(load_printers_snapshot());
            });
            let q_b = q_box.clone();
            let j_b = j_box.clone();
            let t_a = t.clone();
            let rel_a = Rc::clone(&rel_slot);
            glib::spawn_future_local(async move {
                let Ok(snap) = rx.recv().await else {
                    return;
                };
                while let Some(ch) = q_b.first_child() {
                    q_b.remove(&ch);
                }
                while let Some(ch) = j_b.first_child() {
                    j_b.remove(&ch);
                }
                if !snap.cups_available {
                    let lbl = gtk4::Label::new(Some("Hệ thống chưa cài CUPS (`lpstat`)."));
                    lbl.set_halign(gtk4::Align::Start);
                    lbl.add_css_class("secondary");
                    q_b.append(&lbl);
                    return;
                }
                if snap.queues.is_empty() {
                    let lbl = gtk4::Label::new(Some(
                        "Chưa có máy in nào được thiết lập. Hãy cắm máy in USB (tự nhận Canon CAPT/IPP) hoặc thêm máy in mạng ở dưới.",
                    ));
                    lbl.set_halign(gtk4::Align::Start);
                    lbl.set_wrap(true);
                    lbl.add_css_class("secondary");
                    q_b.append(&lbl);
                } else {
                    for q in snap.queues {
                        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                        row.add_css_class("hw-card");
                        row.append(&gtk4::Image::from_icon_name("printer-symbolic"));

                        let info = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
                        info.set_hexpand(true);
                        let title_txt = if q.is_default {
                            format!("{} (Mặc định)", q.name)
                        } else {
                            q.name.clone()
                        };
                        let title = gtk4::Label::new(Some(&title_txt));
                        title.set_halign(gtk4::Align::Start);
                        title.add_css_class("row-title");
                        let sub = gtk4::Label::new(Some(&format!(
                            "{} · {}",
                            q.state_summary,
                            if q.uri.is_empty() {
                                "CUPS"
                            } else {
                                q.uri.as_str()
                            }
                        )));
                        sub.set_halign(gtk4::Align::Start);
                        sub.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                        sub.add_css_class("secondary");
                        info.append(&title);
                        info.append(&sub);
                        row.append(&info);

                        let test_btn = gtk4::Button::with_label("In thử");
                        test_btn.add_css_class("pill-outline");
                        {
                            let qn = q.name.clone();
                            let t_c = t_a.clone();
                            test_btn.connect_clicked(move |_| match print_test_page(&qn) {
                                Ok(_) => {
                                    add_toast(&t_c, &format!("Đã gửi trang in thử tới {}", qn))
                                }
                                Err(e) => add_toast(&t_c, &format!("Lỗi in thử: {}", e)),
                            });
                        }
                        row.append(&test_btn);

                        if !q.is_default {
                            let def_btn = gtk4::Button::with_label("Đặt mặc định");
                            def_btn.add_css_class("pill-outline");
                            let qn = q.name.clone();
                            let t_c = t_a.clone();
                            let r_c = Rc::clone(&rel_a);
                            def_btn.connect_clicked(move |_| match set_default_printer(&qn) {
                                Ok(()) => {
                                    add_toast(&t_c, &format!("Đã đặt {} làm máy in mặc định", qn));
                                    if let Some(cb) = r_c.borrow().as_ref() {
                                        cb();
                                    }
                                }
                                Err(e) => add_toast(&t_c, &format!("Lỗi: {}", e)),
                            });
                            row.append(&def_btn);
                        }

                        let pause_btn = gtk4::Button::with_label(if q.enabled {
                            "Tạm dừng"
                        } else {
                            "Tiếp tục"
                        });
                        pause_btn.add_css_class("pill-outline");
                        {
                            let qn = q.name.clone();
                            let next_en = !q.enabled;
                            let t_c = t_a.clone();
                            let r_c = Rc::clone(&rel_a);
                            pause_btn.connect_clicked(move |_| {
                                match set_printer_enabled(&qn, next_en) {
                                    Ok(()) => {
                                        add_toast(
                                            &t_c,
                                            if next_en {
                                                "Đã tiếp tục nhận lệnh in"
                                            } else {
                                                "Đã tạm dừng máy in"
                                            },
                                        );
                                        if let Some(cb) = r_c.borrow().as_ref() {
                                            cb();
                                        }
                                    }
                                    Err(e) => add_toast(&t_c, &format!("Lỗi: {}", e)),
                                }
                            });
                        }
                        row.append(&pause_btn);

                        let del_btn = gtk4::Button::with_label("Gỡ");
                        del_btn.add_css_class("destructive-action");
                        {
                            let qn = q.name.clone();
                            let t_c = t_a.clone();
                            let r_c = Rc::clone(&rel_a);
                            del_btn.connect_clicked(move |_| match remove_printer_queue(&qn) {
                                Ok(()) => {
                                    add_toast(&t_c, &format!("Đã gỡ máy in {}", qn));
                                    if let Some(cb) = r_c.borrow().as_ref() {
                                        cb();
                                    }
                                }
                                Err(e) => add_toast(&t_c, &format!("Lỗi gỡ máy in: {}", e)),
                            });
                        }
                        row.append(&del_btn);

                        q_b.append(&row);
                    }
                }

                if snap.jobs.is_empty() {
                    let lbl = gtk4::Label::new(Some("Không có lệnh in nào đang chờ."));
                    lbl.set_halign(gtk4::Align::Start);
                    lbl.add_css_class("secondary");
                    j_b.append(&lbl);
                } else {
                    for job in snap.jobs {
                        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                        let lbl = gtk4::Label::new(Some(&format!(
                            "{} · người dùng {} · {}",
                            job.job_id,
                            job.owner,
                            format_bytes(job.size_bytes)
                        )));
                        lbl.set_halign(gtk4::Align::Start);
                        lbl.set_hexpand(true);
                        row.append(&lbl);
                        let cancel_btn = gtk4::Button::with_label("Hủy lệnh");
                        cancel_btn.add_css_class("destructive-action");
                        let jid = job.job_id.clone();
                        let t_c = t_a.clone();
                        let r_c = Rc::clone(&rel_a);
                        cancel_btn.connect_clicked(move |_| match cancel_print_job(&jid) {
                            Ok(()) => {
                                add_toast(&t_c, &format!("Đã hủy lệnh in {}", jid));
                                if let Some(cb) = r_c.borrow().as_ref() {
                                    cb();
                                }
                            }
                            Err(e) => add_toast(&t_c, &format!("Lỗi hủy lệnh: {}", e)),
                        });
                        row.append(&cancel_btn);
                        j_b.append(&row);
                    }
                }
            });
        }
    });
    *reload_slot.borrow_mut() = Some(Rc::clone(&reload_printers));

    {
        let rel = Rc::clone(&reload_printers);
        refresh_btn.connect_clicked(move |_| rel());
    }
    {
        let d_box = disc_box.clone();
        let u_ent = uri_entry.clone();
        let n_ent = name_entry.clone();
        let t = toast.clone();
        scan_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let (tx, rx) = async_channel::bounded::<Vec<DiscoveredPrinter>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(discover_local_and_network_printers());
            });
            let d_b = d_box.clone();
            let u_e = u_ent.clone();
            let n_e = n_ent.clone();
            let t_a = t.clone();
            let b_a = btn.clone();
            glib::spawn_future_local(async move {
                while let Some(ch) = d_b.first_child() {
                    d_b.remove(&ch);
                }
                if let Ok(list) = rx.recv().await {
                    if list.is_empty() {
                        add_toast(&t_a, "Không tìm thấy thiết bị máy in mới qua lpinfo.");
                    } else {
                        for (idx, item) in list.iter().take(6).enumerate() {
                            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                            let lbl =
                                gtk4::Label::new(Some(&format!("[{}] {}", item.scheme, item.uri)));
                            lbl.set_halign(gtk4::Align::Start);
                            lbl.set_hexpand(true);
                            lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                            lbl.add_css_class("secondary");
                            let use_btn = gtk4::Button::with_label("Chọn URI");
                            use_btn.add_css_class("pill-outline");
                            let uri_val = item.uri.clone();
                            let u_c = u_e.clone();
                            let n_c = n_e.clone();
                            use_btn.connect_clicked(move |_| {
                                u_c.set_text(&uri_val);
                                if n_c.text().trim().is_empty() {
                                    n_c.set_text(&format!("CaramOS_Printer_{}", idx + 1));
                                }
                            });
                            row.append(&lbl);
                            row.append(&use_btn);
                            d_b.append(&row);
                        }
                        add_toast(&t_a, &format!("Đã dò thấy {} máy in khả dụng", list.len()));
                    }
                }
                b_a.set_sensitive(true);
            });
        });
    }
    {
        let n_e = name_entry.clone();
        let u_e = uri_entry.clone();
        let t = toast.clone();
        let rel = Rc::clone(&reload_printers);
        add_btn.connect_clicked(move |_| {
            let name = n_e.text().trim().to_string();
            let uri = u_e.text().trim().to_string();
            match add_everywhere_printer(&name, &uri) {
                Ok(()) => {
                    add_toast(&t, &format!("Đã thêm máy in {}", name));
                    n_e.set_text("");
                    u_e.set_text("");
                    rel();
                }
                Err(e) => add_toast(&t, &format!("Không thêm được máy in: {}", e)),
            }
        });
    }
    reload_printers();

    gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .child(&root)
        .build()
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
    stack.add_named(&build_panel_page(&toast_overlay, de), Some("panel"));
    stack.add_named(
        &build_performance_page(&toast_overlay, de),
        Some("performance"),
    );
    stack.add_named(
        &build_storage_page(&window, &toast_overlay),
        Some("storage"),
    );
    stack.add_named(&build_bluetooth_page(&toast_overlay), Some("bluetooth"));
    stack.add_named(&build_printers_page(&toast_overlay), Some("printers"));
    stack.add_named(
        &build_startup_and_about_page(&toast_overlay),
        Some("startup"),
    );

    let sidebar = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    sidebar.add_css_class("cs-sidebar");
    sidebar.set_size_request(230, -1);

    let nav_items: &[(&str, &str, &str)] = &[
        (
            "appearance",
            "preferences-desktop-theme-symbolic",
            "Giao diện & Màu sắc",
        ),
        ("panel", "view-grid-symbolic", "Thanh tác vụ & Cửa sổ"),
        ("performance", "speedometer-symbolic", "Đồ họa & Hiệu năng"),
        ("storage", "drive-harddisk-symbolic", "Ổ đĩa & Dọn dẹp"),
        ("bluetooth", "bluetooth-active-symbolic", "Bluetooth"),
        ("printers", "printer-symbolic", "Máy in & Hàng đợi"),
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
           caramos-settings [--page appearance|panel|performance|storage|startup]\n  \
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
        assert_eq!(
            parse_initial_page(&["caramos-settings".into(), "--page=bluetooth".into()]),
            "bluetooth"
        );
        assert_eq!(
            parse_initial_page(&["caramos-settings".into(), "--printers".into()]),
            "printers"
        );
    }
}
