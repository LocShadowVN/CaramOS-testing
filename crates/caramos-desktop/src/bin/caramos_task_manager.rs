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

//! Trình quản lý tác vụ CaramOS (`caramos-task-manager`)
//! Giao diện lấy cảm hứng từ Windows 10/11 Task Manager, kết hợp chuẩn thiết kế
//! thực vật Việt Nam của CaramOS, 100% thuần Rust (GTK4 + libadwaita + Cairo).

use adw::prelude::*;
use caramos_desktop::journal_logs::{
    format_redacted_journal_export, query_journal_logs, JournalLogEntry, LogBootScope, LogSeverity,
};
use caramos_desktop::task_monitor::{
    build_process_rows, collect_core_services, empty_user_trash, format_bytes, format_kib,
    format_rate_bps, format_uptime, list_startup_apps, measure_user_trash_bytes,
    run_memory_compact_privileged, set_startup_app_enabled, terminate_pids, ProcessRow,
    ProcessSort, StartupAppEntry, SystemSnapshot, TelemetryCollector, HISTORY_LEN,
};
use caramos_desktop::{
    apply_gtk_renderer_guard, build_caramos_logo_image, install_caramos_css,
    launch_caramos_help_bug, read_caramos_version,
};
use gtk4::glib;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::env;
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const APP_ID: &str = "org.caramos.TaskManager";
const MAX_VISIBLE_PROCESS_ROWS: usize = 80;

const TASK_MANAGER_CSS: &str = r#"
.tm-sidebar {
    background-color: @caramos_card_bg;
    border-right: 1px solid @caramos_line_color;
    padding: 12px 10px;
}

.tm-nav-btn {
    border-radius: 11px;
    padding: 9px 12px;
    background-color: transparent;
    background-image: none;
    border: 1px solid transparent;
    color: @caramos_body_fg;
    font-weight: 600;
}

.tm-nav-btn:hover {
    background-color: rgba(47, 113, 72, 0.09);
}

.tm-nav-btn:checked {
    background-color: @caramos_selected_bg;
    border-color: @caramos_selected_ring;
    color: @caramos_forest_heading;
    font-weight: 700;
}

.tm-mini-stat-box {
    padding: 10px 12px;
    border-radius: 12px;
    background-color: @caramos_selected_bg;
    border: 1px solid @caramos_line_color;
}

.tm-perf-card {
    padding: 10px 12px;
    border-radius: 12px;
    background-color: @caramos_card_bg;
    background-image: none;
    border: 1px solid @caramos_line_color;
    color: @caramos_body_fg;
}

.tm-perf-card:hover {
    border-color: @caramos_selected_ring;
    background-color: @caramos_selected_bg;
}

.tm-perf-card:checked {
    border: 2px solid @caramos_selected_ring;
    background-color: @caramos_selected_bg;
}

.tm-chart-frame {
    border-radius: 14px;
    background-color: @caramos_card_bg;
    border: 1px solid @caramos_line_color;
    padding: 10px;
}

.tm-col-header {
    padding: 8px 14px;
    border-radius: 12px;
    background-color: @caramos_card_bg;
    border: 1px solid @caramos_line_color;
    font-weight: 700;
    font-size: 12.5px;
}

.tm-col-total {
    font-size: 16px;
    font-weight: 800;
    color: @caramos_forest_heading;
}

.tm-proc-list {
    border-radius: 14px;
    background-color: @caramos_card_bg;
    border: 1px solid @caramos_line_color;
}

.tm-proc-list > row {
    padding: 8px 14px;
    border-bottom: 1px solid rgba(128, 128, 128, 0.12);
}

.tm-proc-list > row:selected {
    background-color: rgba(47, 113, 72, 0.16);
    color: @caramos_body_fg;
}

.tm-heat-low {
    padding: 3px 9px;
    border-radius: 8px;
    background-color: rgba(47, 113, 72, 0.10);
    color: @caramos_body_fg;
    font-weight: 600;
    font-size: 12.5px;
}

.tm-heat-med {
    padding: 3px 9px;
    border-radius: 8px;
    background-color: rgba(245, 158, 33, 0.22);
    color: #7c510a;
    font-weight: 700;
    font-size: 12.5px;
}

.tm-heat-high {
    padding: 3px 9px;
    border-radius: 8px;
    background-color: rgba(208, 68, 55, 0.20);
    color: #96262b;
    font-weight: 700;
    font-size: 12.5px;
}

.tm-kpi-val {
    font-size: 20px;
    font-weight: 800;
    color: @caramos_forest_heading;
}

.tm-kpi-label {
    font-size: 11.5px;
    color: @caramos_muted_fg;
    font-weight: 600;
}

.tm-chip-header {
    padding: 3px 10px;
    border-radius: 999px;
    background-color: rgba(255, 255, 255, 0.16);
    color: #ffffff;
    font-size: 12px;
    font-weight: 700;
}
"#;

const TASK_MANAGER_DARK_CSS: &str = r#"
.tm-heat-low {
    background-color: rgba(79, 163, 109, 0.16);
    color: #d9ecdf;
}

.tm-heat-med {
    background-color: rgba(245, 158, 33, 0.25);
    color: #ffd37d;
}

.tm-heat-high {
    background-color: rgba(235, 107, 94, 0.26);
    color: #ffada4;
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PerfMetric {
    Cpu,
    Memory,
    Disk,
    Network,
    Gpu,
}

#[derive(Debug, Clone, Copy)]
struct Rgb {
    r: f64,
    g: f64,
    b: f64,
}

const CLR_CPU: Rgb = Rgb {
    r: 0.184,
    g: 0.443,
    b: 0.282,
}; // #2f7148 Forest
const CLR_MEM: Rgb = Rgb {
    r: 0.424,
    g: 0.361,
    b: 0.906,
}; // #6c5ce7 Indigo
const CLR_DISK: Rgb = Rgb {
    r: 0.051,
    g: 0.580,
    b: 0.533,
}; // #0d9488 Teal
const CLR_NET: Rgb = Rgb {
    r: 0.149,
    g: 0.612,
    b: 0.839,
}; // #269cd6 Sky
const CLR_GPU: Rgb = Rgb {
    r: 0.961,
    g: 0.620,
    b: 0.129,
}; // #f59e21 Amber

#[derive(Default)]
struct SharedUiState {
    latest: Option<SystemSnapshot>,
    per_core_history: Vec<VecDeque<f64>>,
    selected_metric: Option<PerfMetric>,
    cpu_per_core_mode: bool,
    visible_rows: Vec<ProcessRow>,
    selected_row_key: Option<String>,
    sort: Option<ProcessSort>,
    grouped: bool,
    show_kernel: bool,
    search_query: String,
}

impl SharedUiState {
    fn metric(&self) -> PerfMetric {
        self.selected_metric.unwrap_or(PerfMetric::Cpu)
    }

    fn sort(&self) -> ProcessSort {
        self.sort.unwrap_or(ProcessSort::Memory)
    }

    fn push_per_core(&mut self, per_core: &[f64]) {
        if self.per_core_history.len() != per_core.len() {
            self.per_core_history = per_core
                .iter()
                .map(|_| VecDeque::from(vec![0.0; HISTORY_LEN]))
                .collect();
        }
        for (idx, &val) in per_core.iter().enumerate() {
            if let Some(buf) = self.per_core_history.get_mut(idx) {
                if buf.len() >= HISTORY_LEN {
                    buf.pop_front();
                }
                buf.push_back(val);
            }
        }
    }
}

fn install_task_manager_css() {
    install_caramos_css();
    let Some(display) = gtk4::gdk::Display::default() else {
        return;
    };
    let tm_base = gtk4::CssProvider::new();
    tm_base.load_from_string(TASK_MANAGER_CSS);
    gtk4::style_context_add_provider_for_display(
        &display,
        &tm_base,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 2,
    );

    let tm_dark = gtk4::CssProvider::new();
    let mgr = adw::StyleManager::default();
    tm_dark.load_from_string(if mgr.is_dark() {
        TASK_MANAGER_DARK_CSS
    } else {
        ""
    });
    gtk4::style_context_add_provider_for_display(
        &display,
        &tm_dark,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 3,
    );
    mgr.connect_dark_notify(move |m| {
        tm_dark.load_from_string(if m.is_dark() {
            TASK_MANAGER_DARK_CSS
        } else {
            ""
        });
    });
}

fn print_help() {
    println!(
        "Trình quản lý tác vụ CaramOS (caramos-task-manager) v{}\n\
         Giao diện hiệu năng kiểu Windows 10/11 viết 100% bằng Rust (GTK4 + libadwaita).\n\n\
         Cách dùng:\n\
           caramos-task-manager [--tab <processes|performance|startup|services>]\n\n\
         Tùy chọn:\n\
           --tab <tên>   Mở thẳng thẻ chỉ định (mặc định: processes)\n\
           -h, --help    Hiển thị hướng dẫn này\n\
           -V, --version Hiển thị phiên bản",
        read_caramos_version()
    );
}

fn parse_initial_tab(args: &[String]) -> &'static str {
    let mut i = 1usize;
    while i < args.len() {
        if let Some(arg) = args.get(i) {
            if arg == "--tab" {
                if let Some(val) = args.get(i.saturating_add(1)) {
                    return match val.to_ascii_lowercase().as_str() {
                        "performance" | "perf" | "hieunang" => "performance",
                        "startup" | "khoidong" => "startup",
                        "services" | "optimize" | "dichvu" => "services",
                        "logs" | "log" | "journal" | "nhatky" => "logs",
                        _ => "processes",
                    };
                }
            }
        }
        i = i.saturating_add(1);
    }
    "processes"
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

fn spawn_local_tool(bin: &str, args: &[&str]) {
    let full = format!("/usr/local/bin/{}", bin);
    let target = if std::path::Path::new(&full).exists() {
        full.as_str()
    } else {
        bin
    };
    let _ = Command::new(target)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn heat_class_for_percent(pct: f64) -> &'static str {
    if pct >= 55.0 {
        "tm-heat-high"
    } else if pct >= 18.0 {
        "tm-heat-med"
    } else {
        "tm-heat-low"
    }
}

fn draw_rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi / 2.0);
    cr.arc(x + r, y + h - r, r, pi / 2.0, pi);
    cr.arc(x + r, y + r, r, pi, 1.5 * pi);
    cr.close_path();
}

fn draw_sparkline_mini(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    data: &VecDeque<f64>,
    max_val: f64,
    color: Rgb,
) {
    let w = width as f64;
    let h = height as f64;
    if w <= 2.0 || h <= 2.0 {
        return;
    }
    let is_dark = adw::StyleManager::default().is_dark();

    draw_rounded_rect(cr, 0.5, 0.5, w - 1.0, h - 1.0, 6.0);
    if is_dark {
        cr.set_source_rgba(0.11, 0.15, 0.12, 1.0);
    } else {
        cr.set_source_rgba(0.97, 0.96, 0.93, 1.0);
    }
    let _ = cr.fill_preserve();
    cr.set_source_rgba(color.r, color.g, color.b, 0.45);
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    draw_rounded_rect(cr, 1.0, 1.0, w - 2.0, h - 2.0, 5.5);
    cr.clip();

    if data.len() < 2 {
        return;
    }
    let denom = (data.len() - 1) as f64;
    let ceil = max_val.max(1.0);

    // Fill area
    cr.move_to(0.0, h);
    for (idx, &val) in data.iter().enumerate() {
        let x = (idx as f64 / denom) * w;
        let norm = (val / ceil).clamp(0.0, 1.0);
        let y = h - norm * (h - 4.0) - 2.0;
        cr.line_to(x, y);
    }
    cr.line_to(w, h);
    cr.close_path();
    cr.set_source_rgba(color.r, color.g, color.b, 0.22);
    let _ = cr.fill();

    // Stroke line
    for (idx, &val) in data.iter().enumerate() {
        let x = (idx as f64 / denom) * w;
        let norm = (val / ceil).clamp(0.0, 1.0);
        let y = h - norm * (h - 4.0) - 2.0;
        if idx == 0 {
            cr.move_to(x, y);
        } else {
            cr.line_to(x, y);
        }
    }
    cr.set_source_rgba(color.r, color.g, color.b, 0.95);
    cr.set_line_width(1.6);
    let _ = cr.stroke();
}

#[allow(clippy::too_many_arguments)]
fn draw_main_series_chart(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    primary: &VecDeque<f64>,
    secondary: Option<&VecDeque<f64>>,
    max_val: f64,
    color: Rgb,
    top_label: &str,
    bottom_left: &str,
) {
    let w = width as f64;
    let h = height as f64;
    if w <= 16.0 || h <= 16.0 {
        return;
    }
    let is_dark = adw::StyleManager::default().is_dark();
    let pad_top = 20.0;
    let pad_bottom = 22.0;
    let pad_x = 8.0;
    let gw = (w - pad_x * 2.0).max(10.0);
    let gh = (h - pad_top - pad_bottom).max(10.0);

    // Chart inner box
    draw_rounded_rect(cr, pad_x, pad_top, gw, gh, 8.0);
    if is_dark {
        cr.set_source_rgba(0.09, 0.13, 0.10, 1.0);
    } else {
        cr.set_source_rgba(0.985, 0.980, 0.955, 1.0);
    }
    let _ = cr.fill_preserve();
    cr.set_source_rgba(color.r, color.g, color.b, 0.42);
    cr.set_line_width(1.2);
    let _ = cr.stroke();

    // Gridlines (4 horizontal x 10 vertical — Win 10/11 look)
    let _ = cr.save();
    draw_rounded_rect(cr, pad_x + 0.5, pad_top + 0.5, gw - 1.0, gh - 1.0, 7.5);
    cr.clip();

    cr.set_source_rgba(color.r, color.g, color.b, if is_dark { 0.18 } else { 0.14 });
    cr.set_line_width(0.8);
    for i in 1..4 {
        let y = pad_top + gh * (i as f64 / 4.0);
        cr.move_to(pad_x, y);
        cr.line_to(pad_x + gw, y);
        let _ = cr.stroke();
    }
    for i in 1..10 {
        let x = pad_x + gw * (i as f64 / 10.0);
        cr.move_to(x, pad_top);
        cr.line_to(x, pad_top + gh);
        let _ = cr.stroke();
    }

    let ceil = max_val.max(1.0);
    if primary.len() >= 2 {
        let denom = (primary.len() - 1) as f64;
        // Gradient area fill
        cr.move_to(pad_x, pad_top + gh);
        for (idx, &val) in primary.iter().enumerate() {
            let x = pad_x + (idx as f64 / denom) * gw;
            let norm = (val / ceil).clamp(0.0, 1.0);
            let y = pad_top + gh - norm * (gh - 4.0) - 1.5;
            cr.line_to(x, y);
        }
        cr.line_to(pad_x + gw, pad_top + gh);
        cr.close_path();
        let grad = gtk4::cairo::LinearGradient::new(0.0, pad_top, 0.0, pad_top + gh);
        grad.add_color_stop_rgba(0.0, color.r, color.g, color.b, 0.34);
        grad.add_color_stop_rgba(1.0, color.r, color.g, color.b, 0.04);
        let _ = cr.set_source(&grad);
        let _ = cr.fill();

        // Crisp stroke
        for (idx, &val) in primary.iter().enumerate() {
            let x = pad_x + (idx as f64 / denom) * gw;
            let norm = (val / ceil).clamp(0.0, 1.0);
            let y = pad_top + gh - norm * (gh - 4.0) - 1.5;
            if idx == 0 {
                cr.move_to(x, y);
            } else {
                cr.line_to(x, y);
            }
        }
        cr.set_source_rgba(color.r, color.g, color.b, 0.96);
        cr.set_line_width(2.1);
        let _ = cr.stroke();
    }

    // Optional secondary dashed line (e.g. Network TX)
    if let Some(sec) = secondary {
        if sec.len() >= 2 {
            let denom = (sec.len() - 1) as f64;
            for (idx, &val) in sec.iter().enumerate() {
                let x = pad_x + (idx as f64 / denom) * gw;
                let norm = (val / ceil).clamp(0.0, 1.0);
                let y = pad_top + gh - norm * (gh - 4.0) - 1.5;
                if idx == 0 {
                    cr.move_to(x, y);
                } else {
                    cr.line_to(x, y);
                }
            }
            cr.set_dash(&[5.0, 4.0], 0.0);
            cr.set_source_rgba(CLR_GPU.r, CLR_GPU.g, CLR_GPU.b, 0.92);
            cr.set_line_width(1.8);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }
    }
    let _ = cr.restore();

    // Axis labels
    if is_dark {
        cr.set_source_rgba(0.75, 0.80, 0.75, 0.9);
    } else {
        cr.set_source_rgba(0.36, 0.40, 0.36, 0.9);
    }
    cr.select_font_face(
        "Be Vietnam Pro",
        gtk4::cairo::FontSlant::Normal,
        gtk4::cairo::FontWeight::Normal,
    );
    cr.set_font_size(11.0);
    cr.move_to(pad_x + 2.0, 13.0);
    let _ = cr.show_text(top_label);

    cr.move_to(pad_x + 2.0, h - 5.0);
    let _ = cr.show_text(bottom_left);

    let right_lbl = "0";
    if let Ok(ext) = cr.text_extents(right_lbl) {
        cr.move_to(pad_x + gw - ext.width() - 4.0, h - 5.0);
        let _ = cr.show_text(right_lbl);
    }
}

fn draw_per_core_grid(
    cr: &gtk4::cairo::Context,
    width: i32,
    height: i32,
    histories: &[VecDeque<f64>],
) {
    let n = histories.len().max(1);
    let cols = if n <= 2 {
        n
    } else if n <= 4 {
        2
    } else {
        4
    };
    let rows = n.div_ceil(cols);
    let gap = 8.0;
    let w = width as f64;
    let h = height as f64;
    let cell_w = ((w - gap * (cols.saturating_add(1) as f64)) / (cols as f64)).max(24.0);
    let cell_h = ((h - gap * (rows.saturating_add(1) as f64)) / (rows as f64)).max(24.0);
    let is_dark = adw::StyleManager::default().is_dark();

    for (idx, hist) in histories.iter().enumerate() {
        let r_idx = idx / cols;
        let c_idx = idx % cols;
        let x = gap + (c_idx as f64) * (cell_w + gap);
        let y = gap + (r_idx as f64) * (cell_h + gap);

        let _ = cr.save();
        cr.translate(x, y);
        draw_sparkline_mini(cr, cell_w as i32, cell_h as i32, hist, 100.0, CLR_CPU);

        let last = hist.back().copied().unwrap_or(0.0);
        if is_dark {
            cr.set_source_rgba(0.90, 0.94, 0.90, 0.92);
        } else {
            cr.set_source_rgba(0.14, 0.25, 0.17, 0.92);
        }
        cr.select_font_face(
            "Be Vietnam Pro",
            gtk4::cairo::FontSlant::Normal,
            gtk4::cairo::FontWeight::Bold,
        );
        cr.set_font_size(10.5);
        cr.move_to(6.0, 14.0);
        let _ = cr.show_text(&format!("CPU {} · {:.0}%", idx, last));
        let _ = cr.restore();
    }
}

fn make_kpi_tile(title: &str) -> (gtk4::Box, gtk4::Label) {
    let box_v = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    box_v.add_css_class("hw-card");
    box_v.set_hexpand(true);
    let lbl_title = text_label(title, &["tm-kpi-label"]);
    let lbl_val = text_label("—", &["tm-kpi-val"]);
    box_v.append(&lbl_title);
    box_v.append(&lbl_val);
    (box_v, lbl_val)
}

fn make_nav_button(
    icon_name: &str,
    label_text: &str,
    group: Option<&gtk4::ToggleButton>,
) -> gtk4::ToggleButton {
    let btn = gtk4::ToggleButton::new();
    btn.add_css_class("tm-nav-btn");
    if let Some(g) = group {
        btn.set_group(Some(g));
    }
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let icon = gtk4::Image::from_icon_name(icon_name);
    icon.set_pixel_size(18);
    let lbl = gtk4::Label::new(Some(label_text));
    lbl.set_xalign(0.0);
    lbl.set_hexpand(true);
    row.append(&icon);
    row.append(&lbl);
    btn.set_child(Some(&row));
    btn
}

fn make_perf_selector_card(
    title: &str,
    group: Option<&gtk4::ToggleButton>,
) -> (
    gtk4::ToggleButton,
    gtk4::DrawingArea,
    gtk4::Label,
    gtk4::Label,
) {
    let btn = gtk4::ToggleButton::new();
    btn.add_css_class("tm-perf-card");
    if let Some(g) = group {
        btn.set_group(Some(g));
    }
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let spark = gtk4::DrawingArea::new();
    spark.set_content_width(54);
    spark.set_content_height(38);
    spark.set_valign(gtk4::Align::Center);

    let txt = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    txt.set_hexpand(true);
    let t_lbl = text_label(title, &["card-title"]);
    let v_lbl = text_label("Đang đọc...", &["secondary"]);
    let s_lbl = text_label("", &["dim-label", "tm-kpi-label"]);
    txt.append(&t_lbl);
    txt.append(&v_lbl);
    txt.append(&s_lbl);

    row.append(&spark);
    row.append(&txt);
    btn.set_child(Some(&row));
    (btn, spark, v_lbl, s_lbl)
}

fn build_window(app: &adw::Application, initial_tab: &'static str) {
    let ver = read_caramos_version();
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Trình quản lý tác vụ")
        .default_width(1060)
        .default_height(690)
        .icon_name("utilities-system-monitor")
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    // HeaderBar
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "Trình quản lý tác vụ",
        &format!("CaramOS {} · Giám sát phần cứng thuần Rust", ver),
    )));
    header.pack_start(&build_caramos_logo_image(22));

    let hdr_cpu_chip = gtk4::Label::new(Some("CPU --%"));
    hdr_cpu_chip.add_css_class("tm-chip-header");
    let hdr_ram_chip = gtk4::Label::new(Some("RAM --%"));
    hdr_ram_chip.add_css_class("tm-chip-header");

    // 1 = 1s, 2 = 2s, 0 = paused
    let poll_mode = Arc::new(AtomicU8::new(1));
    let rate_btn = gtk4::Button::with_label("1 giây");
    rate_btn.set_tooltip_text(Some("Đổi tốc độ cập nhật (1 giây / 2 giây / Tạm dừng)"));
    {
        let pm = Arc::clone(&poll_mode);
        let btn_c = rate_btn.clone();
        rate_btn.connect_clicked(move |_| {
            let next = match pm.load(Ordering::Relaxed) {
                1 => 2,
                2 => 0,
                _ => 1,
            };
            pm.store(next, Ordering::Relaxed);
            btn_c.set_label(match next {
                1 => "1 giây",
                2 => "2 giây",
                _ => "Tạm dừng",
            });
        });
    }

    header.pack_end(&rate_btn);
    header.pack_end(&hdr_ram_chip);
    header.pack_end(&hdr_cpu_chip);
    root.append(&header);

    // Main horizontal split: Left Sidebar + Right Content Stack
    let body = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    body.set_vexpand(true);

    let sidebar = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    sidebar.add_css_class("tm-sidebar");
    sidebar.set_size_request(210, -1);

    let nav_proc = make_nav_button("view-list-symbolic", "Tiến trình", None);
    let nav_perf = make_nav_button(
        "utilities-system-monitor-symbolic",
        "Hiệu năng",
        Some(&nav_proc),
    );
    let nav_start = make_nav_button("system-run-symbolic", "Khởi động cùng máy", Some(&nav_proc));
    let nav_svc = make_nav_button(
        "emblem-system-symbolic",
        "Dịch vụ & Tối ưu",
        Some(&nav_proc),
    );
    let nav_logs = make_nav_button(
        "utilities-terminal-symbolic",
        "Nhật ký hệ thống",
        Some(&nav_proc),
    );

    sidebar.append(&nav_proc);
    sidebar.append(&nav_perf);
    sidebar.append(&nav_start);
    sidebar.append(&nav_svc);
    sidebar.append(&nav_logs);

    let sidebar_spacer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    sidebar_spacer.set_vexpand(true);
    sidebar.append(&sidebar_spacer);

    let side_summary = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    side_summary.add_css_class("tm-mini-stat-box");
    side_summary.append(&text_label("Tổng quan nhanh", &["tm-kpi-label"]));
    let side_cpu_lbl = text_label("CPU: --%", &["row-title"]);
    let side_ram_lbl = text_label("RAM: -- / --", &["secondary"]);
    let side_temp_lbl = text_label("Nhiệt độ: --", &["secondary"]);
    let side_up_lbl = text_label("Thời gian chạy: --", &["tm-kpi-label"]);
    side_summary.append(&side_cpu_lbl);
    side_summary.append(&side_ram_lbl);
    side_summary.append(&side_temp_lbl);
    side_summary.append(&side_up_lbl);
    sidebar.append(&side_summary);

    body.append(&sidebar);

    let stack = gtk4::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);
    stack.set_transition_duration(120);

    let state = Rc::new(RefCell::new(SharedUiState {
        grouped: true,
        selected_metric: Some(PerfMetric::Cpu),
        sort: Some(ProcessSort::Memory),
        ..SharedUiState::default()
    }));

    // ========================================================================
    // TAB 1: TIẾN TRÌNH (PROCESSES)
    // ========================================================================
    let proc_page = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let proc_inner = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    proc_inner.set_margin_start(16);
    proc_inner.set_margin_end(16);
    proc_inner.set_margin_top(14);
    proc_inner.set_margin_bottom(10);
    proc_inner.set_vexpand(true);

    // Search + sort toolbar
    let proc_toolbar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let search_entry = gtk4::SearchEntry::new();
    search_entry.set_placeholder_text(Some("Tìm ứng dụng, tên tiến trình hoặc PID..."));
    search_entry.set_hexpand(true);

    let sort_cpu_btn = gtk4::ToggleButton::with_label("Sắp: CPU");
    sort_cpu_btn.add_css_class("pill-outline");
    let sort_mem_btn = gtk4::ToggleButton::with_label("Sắp: RAM");
    sort_mem_btn.add_css_class("pill-outline");
    sort_mem_btn.set_group(Some(&sort_cpu_btn));
    sort_mem_btn.set_active(true);
    let sort_name_btn = gtk4::ToggleButton::with_label("Tên A–Z");
    sort_name_btn.add_css_class("pill-outline");
    sort_name_btn.set_group(Some(&sort_cpu_btn));

    let group_check = gtk4::CheckButton::with_label("Nhóm ứng dụng");
    group_check.set_active(true);
    let kernel_check = gtk4::CheckButton::with_label("Luồng nhân");

    proc_toolbar.append(&search_entry);
    proc_toolbar.append(&sort_mem_btn);
    proc_toolbar.append(&sort_cpu_btn);
    proc_toolbar.append(&sort_name_btn);
    proc_toolbar.append(&group_check);
    proc_toolbar.append(&kernel_check);
    proc_inner.append(&proc_toolbar);

    // Win 10/11-style column summary header
    let col_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    col_hdr.add_css_class("tm-col-header");
    let hdr_name_box = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
    hdr_name_box.set_hexpand(true);
    let hdr_proc_count = text_label("— tiến trình", &["tm-col-total"]);
    hdr_name_box.append(&hdr_proc_count);
    hdr_name_box.append(&text_label("Ứng dụng / Tiến trình", &["tm-kpi-label"]));

    let hdr_state_box = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
    hdr_state_box.set_size_request(92, -1);
    hdr_state_box.append(&text_label(" ", &["tm-col-total"]));
    hdr_state_box.append(&text_label("Trạng thái", &["tm-kpi-label"]));

    let hdr_cpu_box = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
    hdr_cpu_box.set_size_request(96, -1);
    let hdr_cpu_total = text_label("0%", &["tm-col-total"]);
    hdr_cpu_box.append(&hdr_cpu_total);
    hdr_cpu_box.append(&text_label("CPU", &["tm-kpi-label"]));

    let hdr_mem_box = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
    hdr_mem_box.set_size_request(130, -1);
    let hdr_mem_total = text_label("0%", &["tm-col-total"]);
    hdr_mem_box.append(&hdr_mem_total);
    hdr_mem_box.append(&text_label("Bộ nhớ thực", &["tm-kpi-label"]));

    col_hdr.append(&hdr_name_box);
    col_hdr.append(&hdr_state_box);
    col_hdr.append(&hdr_cpu_box);
    col_hdr.append(&hdr_mem_box);
    proc_inner.append(&col_hdr);

    // Scrollable process list
    let proc_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let proc_list = gtk4::ListBox::new();
    proc_list.add_css_class("tm-proc-list");
    proc_list.set_selection_mode(gtk4::SelectionMode::Single);
    proc_scroll.set_child(Some(&proc_list));
    proc_inner.append(&proc_scroll);

    proc_page.append(&proc_inner);

    // Bottom action bar
    let proc_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    proc_bar.add_css_class("install-bar");
    let sel_info_lbl = text_label(
        "Chọn một tiến trình để xem chi tiết hoặc kết thúc tác vụ.",
        &["secondary"],
    );
    sel_info_lbl.set_hexpand(true);
    let end_task_btn = gtk4::Button::with_label("Kết thúc tác vụ");
    end_task_btn.add_css_class("pill-outline");
    end_task_btn.set_sensitive(false);
    let force_kill_btn = gtk4::Button::with_label("Buộc dừng");
    force_kill_btn.add_css_class("destructive-action");
    force_kill_btn.set_sensitive(false);

    proc_bar.append(&sel_info_lbl);
    proc_bar.append(&end_task_btn);
    proc_bar.append(&force_kill_btn);
    proc_page.append(&proc_bar);

    stack.add_named(&proc_page, Some("processes"));

    // ========================================================================
    // TAB 2: HIỆU NĂNG (PERFORMANCE — WINDOWS 10/11 SPLIT VIEW)
    // ========================================================================
    let perf_page = gtk4::Box::new(gtk4::Orientation::Horizontal, 14);
    perf_page.set_margin_start(16);
    perf_page.set_margin_end(16);
    perf_page.set_margin_top(14);
    perf_page.set_margin_bottom(14);

    // Left selector rail with live sparklines
    let perf_left = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    perf_left.set_size_request(238, -1);

    let (btn_m_cpu, sp_cpu, lbl_m_cpu_v, lbl_m_cpu_s) = make_perf_selector_card("CPU", None);
    btn_m_cpu.set_active(true);
    let (btn_m_mem, sp_mem, lbl_m_mem_v, lbl_m_mem_s) =
        make_perf_selector_card("Bộ nhớ & ZRAM", Some(&btn_m_cpu));
    let (btn_m_disk, sp_disk, lbl_m_disk_v, lbl_m_disk_s) =
        make_perf_selector_card("Ổ đĩa", Some(&btn_m_cpu));
    let (btn_m_net, sp_net, lbl_m_net_v, lbl_m_net_s) =
        make_perf_selector_card("Mạng", Some(&btn_m_cpu));
    let (btn_m_gpu, sp_gpu, lbl_m_gpu_v, lbl_m_gpu_s) =
        make_perf_selector_card("GPU", Some(&btn_m_cpu));

    perf_left.append(&btn_m_cpu);
    perf_left.append(&btn_m_mem);
    perf_left.append(&btn_m_disk);
    perf_left.append(&btn_m_net);
    perf_left.append(&btn_m_gpu);
    perf_page.append(&perf_left);

    // Right live chart + hardware specs
    let perf_right_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .hexpand(true)
        .vexpand(true)
        .build();
    let perf_right = gtk4::Box::new(gtk4::Orientation::Vertical, 12);

    let perf_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let perf_hdr_txt = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    perf_hdr_txt.set_hexpand(true);
    let perf_title_lbl = text_label("CPU", &["hero-title"]);
    let perf_hw_lbl = text_label("Đang nhận diện phần cứng...", &["secondary"]);
    perf_hdr_txt.append(&perf_title_lbl);
    perf_hdr_txt.append(&perf_hw_lbl);

    let per_core_toggle = gtk4::ToggleButton::with_label("Xem từng nhân");
    per_core_toggle.add_css_class("pill-outline");
    per_core_toggle.set_valign(gtk4::Align::Center);

    let compact_ram_btn = gtk4::Button::with_label("Dồn RAM ngay");
    compact_ram_btn.add_css_class("pill");
    compact_ram_btn.add_css_class("suggested-action");
    compact_ram_btn.set_valign(gtk4::Align::Center);
    compact_ram_btn.set_visible(false);

    perf_hdr.append(&perf_hdr_txt);
    perf_hdr.append(&per_core_toggle);
    perf_hdr.append(&compact_ram_btn);
    perf_right.append(&perf_hdr);

    // Main live Cairo graph
    let chart_frame = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    chart_frame.add_css_class("tm-chart-frame");
    let main_chart = gtk4::DrawingArea::new();
    main_chart.set_content_height(235);
    main_chart.set_hexpand(true);
    chart_frame.append(&main_chart);
    perf_right.append(&chart_frame);

    // 2x3 KPI telemetry grid
    let kpi_row1 = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    kpi_row1.set_homogeneous(true);
    let (k1_box, k1_val) = make_kpi_tile("Mức sử dụng");
    let (k2_box, k2_val) = make_kpi_tile("Tốc độ / Thông lượng");
    let (k3_box, k3_val) = make_kpi_tile("Nhiệt độ / Tỉ lệ");
    kpi_row1.append(&k1_box);
    kpi_row1.append(&k2_box);
    kpi_row1.append(&k3_box);
    perf_right.append(&kpi_row1);

    let kpi_row2 = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    kpi_row2.set_homogeneous(true);
    let (k4_box, k4_val) = make_kpi_tile("Chi tiết 1");
    let (k5_box, k5_val) = make_kpi_tile("Chi tiết 2");
    let (k6_box, k6_val) = make_kpi_tile("Chi tiết 3");
    kpi_row2.append(&k4_box);
    kpi_row2.append(&k5_box);
    kpi_row2.append(&k6_box);
    perf_right.append(&kpi_row2);

    // Keep handles to KPI titles so we can relabel them per selected metric
    let kpi_titles: Vec<gtk4::Label> = [&k1_box, &k2_box, &k3_box, &k4_box, &k5_box, &k6_box]
        .iter()
        .filter_map(|b| b.first_child()?.downcast::<gtk4::Label>().ok())
        .collect();
    let kpi_vals = [k1_val, k2_val, k3_val, k4_val, k5_val, k6_val];

    // Extra detail / notes / mounts box
    let perf_extra_card = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    perf_extra_card.add_css_class("hw-card");
    let perf_extra_title = text_label("Thông tin chi tiết", &["card-title"]);
    let perf_extra_body = text_label("Đang thu thập dữ liệu...", &["secondary"]);
    perf_extra_card.append(&perf_extra_title);
    perf_extra_card.append(&perf_extra_body);
    perf_right.append(&perf_extra_card);

    perf_right_scroll.set_child(Some(&perf_right));
    perf_page.append(&perf_right_scroll);
    stack.add_named(&perf_page, Some("performance"));

    // ========================================================================
    // TAB 3: KHỞI ĐỘNG CÙNG MÁY (STARTUP APPS)
    // ========================================================================
    let startup_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let startup_box = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    startup_box.set_margin_start(18);
    startup_box.set_margin_end(18);
    startup_box.set_margin_top(14);
    startup_box.set_margin_bottom(18);

    let start_hero = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    start_hero.add_css_class("hero-card");
    let start_hero_txt = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    start_hero_txt.set_hexpand(true);
    start_hero_txt.append(&text_label("Ứng dụng khởi động cùng máy", &["hero-title"]));
    start_hero_txt.append(&text_label(
        "Tắt bớt các mục không cần thiết để giảm thời gian đăng nhập và tiết kiệm RAM ngay khi mở máy.",
        &["secondary"],
    ));
    let show_sys_start_chk = gtk4::CheckButton::with_label("Hiện mục hệ thống");
    show_sys_start_chk.set_valign(gtk4::Align::Center);
    let reload_start_btn = gtk4::Button::with_label("Làm mới");
    reload_start_btn.add_css_class("pill-outline");
    reload_start_btn.set_valign(gtk4::Align::Center);
    start_hero.append(&start_hero_txt);
    start_hero.append(&show_sys_start_chk);
    start_hero.append(&reload_start_btn);
    startup_box.append(&start_hero);

    let startup_list = gtk4::ListBox::new();
    startup_list.add_css_class("boxed-list");
    startup_list.set_selection_mode(gtk4::SelectionMode::None);
    startup_box.append(&startup_list);

    startup_scroll.set_child(Some(&startup_box));
    stack.add_named(&startup_scroll, Some("startup"));

    // ========================================================================
    // TAB 4: DỊCH VỤ & TỐI ƯU HỆ THỐNG (SERVICES & OPTIMIZE)
    // ========================================================================
    let svc_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let svc_box = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    svc_box.set_margin_start(18);
    svc_box.set_margin_end(18);
    svc_box.set_margin_top(14);
    svc_box.set_margin_bottom(18);

    let opt_hero = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    opt_hero.add_css_class("hero-card");
    opt_hero.append(&text_label(
        "Dịch vụ cốt lõi & Tối ưu nhanh",
        &["hero-title"],
    ));
    opt_hero.append(&text_label(
        "Kiểm tra trạng thái ZRAM, earlyoom, âm thanh PipeWire, máy in CUPS và giải phóng bộ nhớ an toàn chỉ bằng 1 chạm.",
        &["secondary"],
    ));
    svc_box.append(&opt_hero);

    // Quick Optimization action row
    let opt_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    opt_row.set_homogeneous(true);

    // Card A: Compact RAM
    let opt_ram_card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    opt_ram_card.add_css_class("hw-card");
    opt_ram_card.append(&text_label("Dồn bộ nhớ RAM & nhật ký", &["card-title"]));
    opt_ram_card.append(&text_label(
        "Chống phân mảnh bộ nhớ kernel và thu gọn nhật ký journald xuống ≤ 16 MiB mà không đóng ứng dụng của bạn.",
        &["secondary"],
    ));
    let opt_ram_btn = gtk4::Button::with_label("Tối ưu RAM ngay");
    opt_ram_btn.add_css_class("pill");
    opt_ram_btn.add_css_class("suggested-action");
    opt_ram_btn.set_halign(gtk4::Align::Start);
    opt_ram_card.append(&opt_ram_btn);

    // Card B: Clean User Trash
    let opt_trash_card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    opt_trash_card.add_css_class("hw-card");
    opt_trash_card.append(&text_label("Dọn thùng rác người dùng", &["card-title"]));
    let trash_size_lbl = text_label("Đang kiểm tra dung lượng thùng rác...", &["secondary"]);
    opt_trash_card.append(&trash_size_lbl);
    let opt_trash_btn = gtk4::Button::with_label("Dọn sạch thùng rác");
    opt_trash_btn.add_css_class("pill-outline");
    opt_trash_btn.set_halign(gtk4::Align::Start);
    opt_trash_card.append(&opt_trash_btn);

    // Card C: Hardware & Driver tools
    let opt_tools_card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    opt_tools_card.add_css_class("hw-card");
    opt_tools_card.append(&text_label("Công cụ CaramOS liên quan", &["card-title"]));
    opt_tools_card.append(&text_label(
        "Mở nhanh trình kiểm tra Driver phần cứng hoặc Trung tâm cập nhật khi cần bảo trì máy.",
        &["secondary"],
    ));
    let tools_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let open_drv_btn = gtk4::Button::with_label("Kiểm tra Driver");
    open_drv_btn.add_css_class("pill-outline");
    open_drv_btn.connect_clicked(|_| spawn_local_tool("caramos-driver-check", &[]));
    let open_upd_btn = gtk4::Button::with_label("Cập nhật");
    open_upd_btn.add_css_class("pill-outline");
    open_upd_btn.connect_clicked(|_| spawn_local_tool("caramos-update-center", &[]));
    tools_btns.append(&open_drv_btn);
    tools_btns.append(&open_upd_btn);
    opt_tools_card.append(&tools_btns);

    opt_row.append(&opt_ram_card);
    opt_row.append(&opt_trash_card);
    opt_row.append(&opt_tools_card);
    svc_box.append(&opt_row);

    let svc_hdr_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let svc_heading = text_label("Dịch vụ nền CaramOS & Debian 13", &["section-title"]);
    svc_heading.set_hexpand(true);
    let reload_svc_btn = gtk4::Button::with_label("Quét lại trạng thái");
    reload_svc_btn.add_css_class("pill-outline");
    svc_hdr_row.append(&svc_heading);
    svc_hdr_row.append(&reload_svc_btn);
    svc_box.append(&svc_hdr_row);

    let svc_list = gtk4::ListBox::new();
    svc_list.add_css_class("boxed-list");
    svc_list.set_selection_mode(gtk4::SelectionMode::None);
    svc_box.append(&svc_list);

    svc_scroll.set_child(Some(&svc_box));
    stack.add_named(&svc_scroll, Some("services"));

    // ========================================================================
    // TAB 5: NHẬT KÝ HỆ THỐNG (JOURNALCTL THUẦN RUST — THAY GNOME-LOGS)
    // ========================================================================
    let logs_page = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    logs_page.set_margin_top(14);
    logs_page.set_margin_bottom(14);
    logs_page.set_margin_start(16);
    logs_page.set_margin_end(16);

    let logs_toolbar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let log_boot_dd = gtk4::DropDown::from_strings(&["Phiên hiện tại", "Lần khởi động trước"]);
    let log_sev_dd = gtk4::DropDown::from_strings(&["Chỉ lỗi", "Cảnh báo trở lên", "Tất cả"]);
    log_sev_dd.set_selected(1);
    let log_kernel_chk = gtk4::CheckButton::with_label("Chỉ nhân Linux");
    let log_search = gtk4::SearchEntry::new();
    log_search.set_placeholder_text(Some("Lọc theo dịch vụ hoặc từ khóa..."));
    log_search.set_hexpand(true);
    let log_reload_btn = gtk4::Button::with_label("Tải lại");
    log_reload_btn.add_css_class("pill-outline");
    let log_copy_btn = gtk4::Button::with_label("Sao chép ẩn danh");
    log_copy_btn.add_css_class("pill-outline");
    let log_bug_btn = gtk4::Button::with_label("Gửi báo lỗi");
    log_bug_btn.add_css_class("suggested-action");

    logs_toolbar.append(&log_boot_dd);
    logs_toolbar.append(&log_sev_dd);
    logs_toolbar.append(&log_kernel_chk);
    logs_toolbar.append(&log_search);
    logs_toolbar.append(&log_reload_btn);
    logs_toolbar.append(&log_copy_btn);
    logs_toolbar.append(&log_bug_btn);
    logs_page.append(&logs_toolbar);

    let logs_status_lbl = text_label(
        "Đang chờ tải nhật ký systemd (journalctl)...",
        &["secondary"],
    );
    logs_page.append(&logs_status_lbl);

    let logs_buf = gtk4::TextBuffer::new(None);
    let logs_view = gtk4::TextView::with_buffer(&logs_buf);
    logs_view.set_editable(false);
    logs_view.set_monospace(true);
    logs_view.set_wrap_mode(gtk4::WrapMode::WordChar);
    let logs_scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .child(&logs_view)
        .build();
    logs_page.append(&logs_scroll);
    stack.add_named(&logs_page, Some("logs"));

    let last_log_entries: Rc<RefCell<Vec<JournalLogEntry>>> = Rc::new(RefCell::new(Vec::new()));
    let populate_logs: Rc<dyn Fn()> = Rc::new({
        let boot_dd = log_boot_dd.clone();
        let sev_dd = log_sev_dd.clone();
        let kern_chk = log_kernel_chk.clone();
        let search_e = log_search.clone();
        let buf = logs_buf.clone();
        let st_lbl = logs_status_lbl.clone();
        let store = Rc::clone(&last_log_entries);
        move || {
            let boot = if boot_dd.selected() == 1 {
                LogBootScope::Previous
            } else {
                LogBootScope::Current
            };
            let sev = match sev_dd.selected() {
                0 => LogSeverity::ErrorsOnly,
                2 => LogSeverity::All,
                _ => LogSeverity::WarningsAndUp,
            };
            let kernel_only = kern_chk.is_active();
            let q = search_e.text().to_string();
            st_lbl.set_text("Đang đọc nhật ký hệ thống...");
            let (tx, rx) = async_channel::bounded::<Result<Vec<JournalLogEntry>, String>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(query_journal_logs(boot, sev, kernel_only, &q, 250));
            });
            let buf_c = buf.clone();
            let st_c = st_lbl.clone();
            let store_c = Rc::clone(&store);
            glib::spawn_future_local(async move {
                match rx.recv().await {
                    Ok(Ok(entries)) => {
                        let count = entries.len();
                        let text: String = entries
                            .iter()
                            .map(JournalLogEntry::format_line)
                            .collect::<Vec<_>>()
                            .join("\n");
                        buf_c.set_text(if text.is_empty() {
                            "(Không có dòng nhật ký nào khớp bộ lọc hiện tại)"
                        } else {
                            &text
                        });
                        st_c.set_text(&format!("Hiển thị {} dòng nhật ký mới nhất.", count));
                        *store_c.borrow_mut() = entries;
                    }
                    Ok(Err(err)) => {
                        buf_c.set_text(&err);
                        st_c.set_text("Không tải được nhật ký.");
                        store_c.borrow_mut().clear();
                    }
                    Err(_) => {}
                }
            });
        }
    });
    {
        let p = Rc::clone(&populate_logs);
        log_reload_btn.connect_clicked(move |_| p());
        let p2 = Rc::clone(&populate_logs);
        log_boot_dd.connect_selected_notify(move |_| p2());
        let p3 = Rc::clone(&populate_logs);
        log_sev_dd.connect_selected_notify(move |_| p3());
        let p4 = Rc::clone(&populate_logs);
        log_kernel_chk.connect_toggled(move |_| p4());
        let p5 = Rc::clone(&populate_logs);
        log_search.connect_activate(move |_| p5());
    }
    {
        let store = Rc::clone(&last_log_entries);
        let toast = toast_overlay.clone();
        log_copy_btn.connect_clicked(move |_| {
            let safe = format_redacted_journal_export(&store.borrow());
            if let Some(display) = gtk4::gdk::Display::default() {
                display.clipboard().set_text(&safe);
                toast.add_toast(adw::Toast::new(
                    "Đã sao chép nhật ký hệ thống (đã ẩn danh thông tin cá nhân)",
                ));
            }
        });
    }
    {
        let store = Rc::clone(&last_log_entries);
        log_bug_btn.connect_clicked(move |_| {
            let safe = format_redacted_journal_export(&store.borrow());
            launch_caramos_help_bug(
                "Báo lỗi đính kèm nhật ký hệ thống từ Trình quản lý tác vụ CaramOS.",
                "system-journal.log",
                &safe,
            );
        });
    }

    body.append(&stack);
    root.append(&body);
    toast_overlay.set_child(Some(&root));
    window.set_content(Some(&toast_overlay));

    // ========================================================================
    // POPULATE STARTUP APPS & SERVICES HELPERS
    // ========================================================================
    let populate_startup: Rc<dyn Fn(bool)> = Rc::new({
        let list = startup_list.clone();
        let toast = toast_overlay.clone();
        move |include_sys: bool| {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let entries: Vec<StartupAppEntry> = list_startup_apps(include_sys);
            if entries.is_empty() {
                let empty_lbl = text_label(
                    "Không có ứng dụng khởi động nào trong danh sách hiện tại.",
                    &["secondary"],
                );
                empty_lbl.set_margin_top(14);
                empty_lbl.set_margin_bottom(14);
                empty_lbl.set_margin_start(16);
                list.append(&empty_lbl);
                return;
            }
            for entry in entries {
                let row = gtk4::ListBoxRow::new();
                row.add_css_class("app-row");
                let h = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
                let icon_name = if entry.icon.is_empty() {
                    "application-x-executable"
                } else {
                    entry.icon.as_str()
                };
                let icon = gtk4::Image::from_icon_name(icon_name);
                icon.set_pixel_size(28);
                icon.set_valign(gtk4::Align::Center);

                let txt = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
                txt.set_hexpand(true);
                txt.append(&text_label(&entry.name, &["row-title"]));
                txt.append(&text_label(&entry.comment, &["dim-label", "secondary"]));

                let badge = gtk4::Label::new(Some(if entry.enabled {
                    "Đang bật"
                } else {
                    "Đã tắt"
                }));
                badge.add_css_class("badge");
                badge.add_css_class(if entry.enabled {
                    "badge-ok"
                } else {
                    "badge-absent"
                });
                badge.set_valign(gtk4::Align::Center);

                let sw = gtk4::Switch::new();
                sw.set_active(entry.enabled);
                sw.set_valign(gtk4::Align::Center);
                {
                    let entry_c = entry.clone();
                    let badge_c = badge.clone();
                    let toast_c = toast.clone();
                    sw.connect_state_set(move |_s, active| {
                        match set_startup_app_enabled(&entry_c, active) {
                            Ok(()) => {
                                badge_c.set_text(if active { "Đang bật" } else { "Đã tắt" });
                                badge_c.remove_css_class("badge-ok");
                                badge_c.remove_css_class("badge-absent");
                                badge_c.add_css_class(if active {
                                    "badge-ok"
                                } else {
                                    "badge-absent"
                                });
                                let msg = if active {
                                    format!("Đã bật khởi động cùng máy: {}", entry_c.name)
                                } else {
                                    format!("Đã tắt khởi động cùng máy: {}", entry_c.name)
                                };
                                toast_c.add_toast(adw::Toast::new(&msg));
                                glib::Propagation::Proceed
                            }
                            Err(err) => {
                                toast_c.add_toast(adw::Toast::new(&err));
                                glib::Propagation::Stop
                            }
                        }
                    });
                }

                h.append(&icon);
                h.append(&txt);
                h.append(&badge);
                h.append(&sw);
                row.set_child(Some(&h));
                list.append(&row);
            }
        }
    });

    let populate_services: Rc<dyn Fn()> = Rc::new({
        let list = svc_list.clone();
        let trash_lbl = trash_size_lbl.clone();
        move || {
            let trash_bytes = measure_user_trash_bytes();
            trash_lbl.set_text(&format!(
                "Dung lượng thùng rác hiện tại: {} (xóa an toàn tệp đã bỏ vào Thùng rác).",
                format_bytes(trash_bytes)
            ));
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            for svc in collect_core_services() {
                let row = gtk4::ListBoxRow::new();
                row.add_css_class("app-row");
                let h = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
                let txt = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
                txt.set_hexpand(true);
                txt.append(&text_label(svc.label, &["row-title"]));
                txt.append(&text_label(svc.description, &["dim-label", "secondary"]));

                let scope_lbl = gtk4::Label::new(Some(if svc.user_scope {
                    "Phiên người dùng"
                } else {
                    "Hệ thống"
                }));
                scope_lbl.add_css_class("section-hint");
                scope_lbl.set_valign(gtk4::Align::Center);

                let status_pill = gtk4::Label::new(Some(if svc.is_active {
                    "Đang chạy"
                } else {
                    svc.active_state.as_str()
                }));
                status_pill.add_css_class("badge");
                status_pill.add_css_class(if svc.is_active {
                    "badge-ok"
                } else {
                    "badge-absent"
                });
                status_pill.set_valign(gtk4::Align::Center);

                h.append(&txt);
                h.append(&scope_lbl);
                h.append(&status_pill);
                row.set_child(Some(&h));
                list.append(&row);
            }
        }
    });

    // Wire startup & services buttons
    {
        let pop = Rc::clone(&populate_startup);
        let chk = show_sys_start_chk.clone();
        show_sys_start_chk.connect_toggled(move |c| pop(c.is_active()));
        let pop2 = Rc::clone(&populate_startup);
        reload_start_btn.connect_clicked(move |_| pop2(chk.is_active()));
    }
    {
        let pop = Rc::clone(&populate_services);
        reload_svc_btn.connect_clicked(move |_| pop());
    }

    // Wire RAM compact buttons (both Performance tab & Services tab)
    let trigger_compact_ram: Rc<dyn Fn()> = Rc::new({
        let toast = toast_overlay.clone();
        let b1 = compact_ram_btn.clone();
        let b2 = opt_ram_btn.clone();
        move || {
            b1.set_sensitive(false);
            b2.set_sensitive(false);
            let (tx, rx) = async_channel::bounded::<Result<String, String>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(run_memory_compact_privileged());
            });
            let toast_c = toast.clone();
            let b1_c = b1.clone();
            let b2_c = b2.clone();
            glib::spawn_future_local(async move {
                if let Ok(res) = rx.recv().await {
                    match res {
                        Ok(msg) => toast_c.add_toast(adw::Toast::new(&msg)),
                        Err(err) => toast_c.add_toast(adw::Toast::new(&err)),
                    }
                }
                b1_c.set_sensitive(true);
                b2_c.set_sensitive(true);
            });
        }
    });
    {
        let f = Rc::clone(&trigger_compact_ram);
        compact_ram_btn.connect_clicked(move |_| f());
        let f2 = Rc::clone(&trigger_compact_ram);
        opt_ram_btn.connect_clicked(move |_| f2());
    }
    {
        let toast = toast_overlay.clone();
        let pop_svc = Rc::clone(&populate_services);
        opt_trash_btn.connect_clicked(move |_| match empty_user_trash() {
            Ok(freed) => {
                toast.add_toast(adw::Toast::new(&format!(
                    "Đã dọn thùng rác, giải phóng {}.",
                    format_bytes(freed)
                )));
                pop_svc();
            }
            Err(err) => toast.add_toast(adw::Toast::new(&err)),
        });
    }

    // ========================================================================
    // CAIRO DRAWING HANDLERS (SPARKLINES + MAIN 60s CHART)
    // ========================================================================
    {
        let st = Rc::clone(&state);
        sp_cpu.set_draw_func(move |_, cr, w, h| {
            let guard = st.borrow();
            if let Some(ref snap) = guard.latest {
                draw_sparkline_mini(cr, w, h, &snap.cpu_history, 100.0, CLR_CPU);
            }
        });
    }
    {
        let st = Rc::clone(&state);
        sp_mem.set_draw_func(move |_, cr, w, h| {
            let guard = st.borrow();
            if let Some(ref snap) = guard.latest {
                draw_sparkline_mini(cr, w, h, &snap.mem_history, 100.0, CLR_MEM);
            }
        });
    }
    {
        let st = Rc::clone(&state);
        sp_disk.set_draw_func(move |_, cr, w, h| {
            let guard = st.borrow();
            if let Some(ref snap) = guard.latest {
                draw_sparkline_mini(cr, w, h, &snap.disk_history, 100.0, CLR_DISK);
            }
        });
    }
    {
        let st = Rc::clone(&state);
        sp_net.set_draw_func(move |_, cr, w, h| {
            let guard = st.borrow();
            if let Some(ref snap) = guard.latest {
                let peak = snap
                    .net_rx_history
                    .iter()
                    .chain(snap.net_tx_history.iter())
                    .copied()
                    .fold(64.0f64, f64::max);
                draw_sparkline_mini(cr, w, h, &snap.net_rx_history, peak, CLR_NET);
            }
        });
    }
    {
        let st = Rc::clone(&state);
        sp_gpu.set_draw_func(move |_, cr, w, h| {
            let guard = st.borrow();
            if let Some(ref snap) = guard.latest {
                draw_sparkline_mini(cr, w, h, &snap.gpu_history, 100.0, CLR_GPU);
            }
        });
    }
    {
        let st = Rc::clone(&state);
        main_chart.set_draw_func(move |_, cr, w, h| {
            let guard = st.borrow();
            let Some(ref snap) = guard.latest else {
                return;
            };
            match guard.metric() {
                PerfMetric::Cpu => {
                    if guard.cpu_per_core_mode && !guard.per_core_history.is_empty() {
                        draw_per_core_grid(cr, w, h, &guard.per_core_history);
                    } else {
                        draw_main_series_chart(
                            cr,
                            w,
                            h,
                            &snap.cpu_history,
                            None,
                            100.0,
                            CLR_CPU,
                            "% Mức sử dụng CPU (100%)",
                            "60 giây",
                        );
                    }
                }
                PerfMetric::Memory => {
                    draw_main_series_chart(
                        cr,
                        w,
                        h,
                        &snap.mem_history,
                        None,
                        100.0,
                        CLR_MEM,
                        &format!("Bộ nhớ vật lý ({})", format_kib(snap.mem.total_kib)),
                        "60 giây",
                    );
                }
                PerfMetric::Disk => {
                    draw_main_series_chart(
                        cr,
                        w,
                        h,
                        &snap.disk_history,
                        None,
                        100.0,
                        CLR_DISK,
                        "% Thời gian hoạt động ổ đĩa (100%)",
                        "60 giây",
                    );
                }
                PerfMetric::Network => {
                    let peak_kib = snap
                        .net_rx_history
                        .iter()
                        .chain(snap.net_tx_history.iter())
                        .copied()
                        .fold(64.0f64, f64::max)
                        * 1.15;
                    let top_lbl = format!(
                        "Băng thông tối đa {} (liền: Tải xuống · đứt: Tải lên)",
                        format_rate_bps(peak_kib * 1024.0)
                    );
                    draw_main_series_chart(
                        cr,
                        w,
                        h,
                        &snap.net_rx_history,
                        Some(&snap.net_tx_history),
                        peak_kib,
                        CLR_NET,
                        &top_lbl,
                        "60 giây",
                    );
                }
                PerfMetric::Gpu => {
                    draw_main_series_chart(
                        cr,
                        w,
                        h,
                        &snap.gpu_history,
                        None,
                        100.0,
                        CLR_GPU,
                        "% Mức sử dụng GPU (100%)",
                        "60 giây",
                    );
                }
            }
        });
    }

    // ========================================================================
    // RENDER FUNCTIONS FOR PROCESSES & PERFORMANCE DETAILS
    // ========================================================================
    let sync_selection_bar: Rc<dyn Fn()> = Rc::new({
        let st = Rc::clone(&state);
        let sel_lbl = sel_info_lbl.clone();
        let end_btn = end_task_btn.clone();
        let kill_btn = force_kill_btn.clone();
        move || {
            let guard = st.borrow();
            let chosen = guard
                .selected_row_key
                .as_ref()
                .and_then(|key| guard.visible_rows.iter().find(|r| &r.key == key));
            if let Some(row) = chosen {
                sel_lbl.set_text(&format!(
                    "Đang chọn: {} ({} · CPU {:.1}% · RAM {})",
                    row.display_name,
                    row.subtitle,
                    row.cpu_percent,
                    format_kib(row.mem_kib)
                ));
                let can_kill = !row.is_kernel && row.primary_pid > 1;
                end_btn.set_sensitive(can_kill);
                kill_btn.set_sensitive(can_kill);
            } else {
                sel_lbl.set_text("Chọn một tiến trình để xem chi tiết hoặc kết thúc tác vụ.");
                end_btn.set_sensitive(false);
                kill_btn.set_sensitive(false);
            }
        }
    });

    let suppress_select = Rc::new(Cell::new(false));
    let render_process_list: Rc<dyn Fn()> = Rc::new({
        let st = Rc::clone(&state);
        let list = proc_list.clone();
        let hdr_cnt = hdr_proc_count.clone();
        let hdr_cpu = hdr_cpu_total.clone();
        let hdr_mem = hdr_mem_total.clone();
        let sync_bar = Rc::clone(&sync_selection_bar);
        let sup = Rc::clone(&suppress_select);
        move || {
            let (rows, total_mem_kib, cpu_tot, mem_pct, total_procs, selected_key) = {
                let mut guard = st.borrow_mut();
                let Some(ref snap) = guard.latest else {
                    return;
                };
                let mut built = build_process_rows(
                    &snap.processes,
                    guard.grouped,
                    guard.show_kernel,
                    &guard.search_query,
                    guard.sort(),
                );
                let total_matching = built.len();
                built.truncate(MAX_VISIBLE_PROCESS_ROWS);
                let mem_tot = snap.mem.total_kib.max(1);
                let c_pct = snap.cpu.total_percent;
                let m_pct = snap.mem.used_percent();
                guard.visible_rows = built.clone();
                (
                    built,
                    mem_tot,
                    c_pct,
                    m_pct,
                    total_matching,
                    guard.selected_row_key.clone(),
                )
            };

            hdr_cnt.set_text(&format!("{} mục", total_procs));
            hdr_cpu.set_text(&format!("{:.1}%", cpu_tot));
            hdr_mem.set_text(&format!("{:.1}%", mem_pct));

            sup.set(true);
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }

            let mut row_to_select: Option<gtk4::ListBoxRow> = None;
            for item in &rows {
                let row = gtk4::ListBoxRow::new();
                let h = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);

                let left = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
                left.set_hexpand(true);
                let title = if item.count > 1 {
                    format!("{} ({})", item.display_name, item.count)
                } else {
                    item.display_name.clone()
                };
                let t_lbl = gtk4::Label::new(Some(&title));
                t_lbl.set_xalign(0.0);
                t_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                t_lbl.add_css_class("row-title");
                let s_lbl = gtk4::Label::new(Some(&item.subtitle));
                s_lbl.set_xalign(0.0);
                s_lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                s_lbl.add_css_class("dim-label");
                s_lbl.add_css_class("tm-kpi-label");
                left.append(&t_lbl);
                left.append(&s_lbl);

                let st_lbl = gtk4::Label::new(Some(item.state_label));
                st_lbl.set_size_request(92, -1);
                st_lbl.set_xalign(0.0);
                st_lbl.add_css_class("secondary");

                let cpu_pill = gtk4::Label::new(Some(&format!("{:.1}%", item.cpu_percent)));
                cpu_pill.set_size_request(86, -1);
                cpu_pill.set_valign(gtk4::Align::Center);
                cpu_pill.add_css_class(heat_class_for_percent(item.cpu_percent));

                let mem_share = (item.mem_kib as f64) * 100.0 / (total_mem_kib as f64);
                let mem_pill = gtk4::Label::new(Some(&format_kib(item.mem_kib)));
                mem_pill.set_size_request(120, -1);
                mem_pill.set_valign(gtk4::Align::Center);
                mem_pill.add_css_class(heat_class_for_percent(mem_share * 2.2));

                h.append(&left);
                h.append(&st_lbl);
                h.append(&cpu_pill);
                h.append(&mem_pill);
                row.set_child(Some(&h));
                list.append(&row);

                if selected_key.as_deref() == Some(item.key.as_str()) {
                    row_to_select = Some(row);
                }
            }
            if let Some(ref sel_row) = row_to_select {
                list.select_row(Some(sel_row));
            }
            sup.set(false);
            sync_bar();
        }
    });

    let render_perf_details: Rc<dyn Fn()> = Rc::new({
        let st = Rc::clone(&state);
        let title_lbl = perf_title_lbl.clone();
        let hw_lbl = perf_hw_lbl.clone();
        let pc_btn = per_core_toggle.clone();
        let ram_btn = compact_ram_btn.clone();
        let k_titles = kpi_titles.clone();
        let k_vals = kpi_vals.clone();
        let extra_title = perf_extra_title.clone();
        let extra_body = perf_extra_body.clone();
        let chart = main_chart.clone();
        move || {
            let guard = st.borrow();
            let Some(ref snap) = guard.latest else {
                return;
            };
            let set_kpi = |idx: usize, title: &str, val: &str| {
                if let Some(tl) = k_titles.get(idx) {
                    tl.set_text(title);
                }
                if let Some(vl) = k_vals.get(idx) {
                    vl.set_text(val);
                }
            };

            match guard.metric() {
                PerfMetric::Cpu => {
                    title_lbl.set_text("CPU");
                    hw_lbl.set_text(&snap.cpu.model_name);
                    pc_btn.set_visible(true);
                    ram_btn.set_visible(false);
                    set_kpi(0, "Mức sử dụng", &format!("{:.1}%", snap.cpu.total_percent));
                    set_kpi(
                        1,
                        "Xung nhịp trung bình",
                        &snap
                            .cpu
                            .avg_freq_mhz
                            .map(|m| format!("{:.2} GHz", m / 1000.0))
                            .unwrap_or_else(|| "Đang tự động".to_string()),
                    );
                    set_kpi(
                        2,
                        "Nhiệt độ CPU",
                        &snap
                            .cpu
                            .temp_celsius
                            .map(|c| format!("{:.0} °C", c))
                            .unwrap_or_else(|| "Không có cảm biến".to_string()),
                    );
                    set_kpi(
                        3,
                        "Nhân logic",
                        &format!("{} luồng", snap.cpu.logical_cores),
                    );
                    set_kpi(
                        4,
                        "Tiến trình / Luồng",
                        &format!("{} / {}", snap.cpu.process_count, snap.cpu.thread_count),
                    );
                    set_kpi(5, "Thời gian chạy", &format_uptime(snap.cpu.uptime_secs));
                    extra_title.set_text("Tải hệ thống & từng nhân logic");
                    let cores_str: String = snap
                        .cpu
                        .per_core_percent
                        .iter()
                        .enumerate()
                        .map(|(i, p)| format!("CPU{}: {:.0}%", i, p))
                        .collect::<Vec<_>>()
                        .join("   ·   ");
                    extra_body.set_text(&format!(
                        "Tải trung bình (1 / 5 / 15 phút): {:.2} / {:.2} / {:.2}\n{}",
                        snap.cpu.load_avg.0, snap.cpu.load_avg.1, snap.cpu.load_avg.2, cores_str
                    ));
                }
                PerfMetric::Memory => {
                    title_lbl.set_text("Bộ nhớ & ZRAM");
                    hw_lbl.set_text(&format!(
                        "Tổng {} · {}",
                        format_kib(snap.mem.total_kib),
                        if snap.mem.has_zram {
                            "ZRAM nén zstd đang bật"
                        } else {
                            "RAM hệ thống"
                        }
                    ));
                    pc_btn.set_visible(false);
                    ram_btn.set_visible(true);
                    set_kpi(
                        0,
                        "Đang dùng thực",
                        &format!(
                            "{} ({:.1}%)",
                            format_kib(snap.mem.used_kib),
                            snap.mem.used_percent()
                        ),
                    );
                    set_kpi(
                        1,
                        "Khả dụng (Available)",
                        &format_kib(snap.mem.available_kib),
                    );
                    set_kpi(2, "Nhớ đệm đĩa (Cache)", &format_kib(snap.mem.cached_kib));
                    set_kpi(3, "Shmem / tmpfs", &format_kib(snap.mem.shmem_kib));
                    set_kpi(
                        4,
                        "Tráo đổi Swap / ZRAM",
                        &format!(
                            "{} / {}",
                            format_kib(snap.mem.swap_used_kib),
                            format_kib(snap.mem.swap_total_kib)
                        ),
                    );
                    set_kpi(
                        5,
                        "Tỉ lệ nén ZRAM",
                        &if snap.mem.has_zram && snap.mem.zram_compr_bytes > 0 {
                            format!("{:.2}x", snap.mem.zram_ratio())
                        } else if snap.mem.has_zram {
                            "Sẵn sàng (0 B)".to_string()
                        } else {
                            "Không bật".to_string()
                        },
                    );
                    extra_title.set_text("Ghi chú tối ưu bộ nhớ CaramOS");
                    let mut note = String::from(
                        "• Nhớ đệm đĩa (Cache) sẽ tự động trả lại ngay khi ứng dụng cần thêm RAM.\n\
                         • CaramOS bật sẵn ZRAM zstd + earlyoom để giữ máy mượt trên cấu hình 2–8 GB RAM.",
                    );
                    if snap.mem.is_live_session {
                        note.push_str(
                            "\n• Bạn đang chạy phiên dùng thử Live USB: mục Shmem/tmpfs bao gồm lớp overlay RAM (~250–350 MiB). Sau khi cài lên ổ cứng, mức RAM trống sẽ nhẹ hơn rõ rệt.",
                        );
                    }
                    extra_body.set_text(&note);
                }
                PerfMetric::Disk => {
                    title_lbl.set_text("Ổ đĩa & Lưu trữ");
                    let dev_disp = if !snap.disk.primary_device.contains(' ')
                        && std::path::Path::new("/dev")
                            .join(&snap.disk.primary_device)
                            .exists()
                    {
                        format!("/dev/{}", snap.disk.primary_device)
                    } else {
                        snap.disk.primary_device.clone()
                    };
                    hw_lbl.set_text(&format!("Thiết bị chính: {}", dev_disp));
                    pc_btn.set_visible(false);
                    ram_btn.set_visible(false);
                    set_kpi(
                        0,
                        "Thời gian hoạt động",
                        &format!("{:.1}%", snap.disk.active_percent),
                    );
                    set_kpi(1, "Tốc độ đọc", &format_rate_bps(snap.disk.read_bps));
                    set_kpi(2, "Tốc độ ghi", &format_rate_bps(snap.disk.write_bps));
                    set_kpi(
                        3,
                        "Nhiệt độ ổ đĩa",
                        &snap
                            .disk
                            .temp_celsius
                            .map(|c| format!("{:.0} °C", c))
                            .unwrap_or_else(|| "Không hỗ trợ".to_string()),
                    );
                    set_kpi(
                        4,
                        "Sức khỏe SMART",
                        snap.disk
                            .smart_status
                            .as_deref()
                            .unwrap_or("Cần quyền quản trị / không khả dụng"),
                    );
                    set_kpi(
                        5,
                        "Số phân vùng gắn",
                        &format!("{}", snap.disk.mounts.len()),
                    );
                    extra_title.set_text("Dung lượng các phân vùng đang gắn");
                    if snap.disk.mounts.is_empty() {
                        extra_body.set_text("Không tìm thấy phân vùng ổ cứng cục bộ.");
                    } else {
                        let lines: Vec<String> = snap
                            .disk
                            .mounts
                            .iter()
                            .map(|m| {
                                format!(
                                    "• {} ({}) — Đã dùng {} / {} ({:.1}%)",
                                    m.mount_point,
                                    m.fs_type,
                                    format_bytes(m.used_bytes),
                                    format_bytes(m.total_bytes),
                                    m.used_percent()
                                )
                            })
                            .collect();
                        extra_body.set_text(&lines.join("\n"));
                    }
                }
                PerfMetric::Network => {
                    title_lbl.set_text("Mạng");
                    hw_lbl.set_text(&format!(
                        "{} · {}",
                        snap.net.interface,
                        if snap.net.is_wifi {
                            "Wi-Fi không dây"
                        } else {
                            "Mạng dây Ethernet"
                        }
                    ));
                    pc_btn.set_visible(false);
                    ram_btn.set_visible(false);
                    set_kpi(0, "Tải xuống (RX)", &format_rate_bps(snap.net.rx_bps));
                    set_kpi(1, "Tải lên (TX)", &format_rate_bps(snap.net.tx_bps));
                    set_kpi(2, "Địa chỉ IPv4", &snap.net.ipv4);
                    set_kpi(3, "Tổng đã nhận", &format_bytes(snap.net.rx_total_bytes));
                    set_kpi(4, "Tổng đã gửi", &format_bytes(snap.net.tx_total_bytes));
                    set_kpi(
                        5,
                        "Tốc độ liên kết",
                        &snap
                            .net
                            .link_speed_mbps
                            .map(|s| format!("{} Mbps", s))
                            .unwrap_or_else(|| "Tự động".to_string()),
                    );
                    extra_title.set_text("Ghi chú biểu đồ mạng");
                    extra_body.set_text(
                        "• Đường nét liền màu xanh dương: tốc độ tải xuống (RX).\n\
                         • Đường nét đứt màu vàng cam: tốc độ tải lên (TX).\n\
                         • Biểu đồ tự co giãn theo băng thông thực tế trong 60 giây gần nhất.",
                    );
                }
                PerfMetric::Gpu => {
                    title_lbl.set_text("Đồ họa (GPU)");
                    hw_lbl.set_text(&snap.gpu.name);
                    pc_btn.set_visible(false);
                    ram_btn.set_visible(false);
                    set_kpi(
                        0,
                        "Mức sử dụng GPU",
                        &snap
                            .gpu
                            .busy_percent
                            .map(|p| format!("{:.0}%", p))
                            .unwrap_or_else(|| "Không báo cáo".to_string()),
                    );
                    set_kpi(1, "Trình điều khiển", &snap.gpu.driver);
                    set_kpi(
                        2,
                        "Nhiệt độ GPU",
                        &snap
                            .gpu
                            .temp_celsius
                            .map(|c| format!("{:.0} °C", c))
                            .unwrap_or_else(|| "—".to_string()),
                    );
                    set_kpi(
                        3,
                        "VRAM đang dùng",
                        &snap
                            .gpu
                            .vram_used_bytes
                            .map(format_bytes)
                            .unwrap_or_else(|| "Dùng chung RAM".to_string()),
                    );
                    set_kpi(
                        4,
                        "Tổng VRAM",
                        &snap
                            .gpu
                            .vram_total_bytes
                            .map(format_bytes)
                            .unwrap_or_else(|| "—".to_string()),
                    );
                    let renderer_label = env::var("GSK_RENDERER")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "Mặc định".to_string());
                    let session_label = env::var("XDG_SESSION_TYPE")
                        .ok()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "Linux".to_string());
                    set_kpi(
                        5,
                        "Bộ dựng GTK4",
                        &format!("{} / {}", renderer_label, session_label),
                    );
                    extra_title.set_text("Hỗ trợ cảm biến GPU trên Linux");
                    extra_body.set_text(
                        "• Hỗ trợ đọc trực tiếp tải % GPU, VRAM và nhiệt độ trên card AMD (amdgpu) và NVIDIA (nvidia-smi).\n\
                         • Trên máy ảo QEMU/VirtIO hoặc iGPU đời cũ không xuất thanh ghi tải %, trình quản lý vẫn hiển thị đầy đủ tên GPU và driver đang chạy.",
                    );
                }
            }
            chart.queue_draw();
        }
    });

    // ========================================================================
    // WIRE EVENTS (NAV, SORT, SEARCH, PROCESS SELECTION & KILL, PERF CARDS)
    // ========================================================================
    {
        let st_k = stack.clone();
        nav_proc.connect_toggled(move |b| {
            if b.is_active() {
                st_k.set_visible_child_name("processes");
            }
        });
    }
    {
        let st_k = stack.clone();
        let rend = Rc::clone(&render_perf_details);
        nav_perf.connect_toggled(move |b| {
            if b.is_active() {
                st_k.set_visible_child_name("performance");
                rend();
            }
        });
    }
    {
        let st_k = stack.clone();
        let pop = Rc::clone(&populate_startup);
        let chk = show_sys_start_chk.clone();
        nav_start.connect_toggled(move |b| {
            if b.is_active() {
                st_k.set_visible_child_name("startup");
                pop(chk.is_active());
            }
        });
    }
    {
        let st_k = stack.clone();
        let pop = Rc::clone(&populate_services);
        nav_svc.connect_toggled(move |b| {
            if b.is_active() {
                st_k.set_visible_child_name("services");
                pop();
            }
        });
    }
    {
        let st_k = stack.clone();
        let pop = Rc::clone(&populate_logs);
        nav_logs.connect_toggled(move |b| {
            if b.is_active() {
                st_k.set_visible_child_name("logs");
                pop();
            }
        });
    }

    // Search & sort & grouping
    {
        let st = Rc::clone(&state);
        let rend = Rc::clone(&render_process_list);
        search_entry.connect_search_changed(move |e| {
            st.borrow_mut().search_query = e.text().to_string();
            rend();
        });
    }
    for (btn, mode) in [
        (&sort_mem_btn, ProcessSort::Memory),
        (&sort_cpu_btn, ProcessSort::Cpu),
        (&sort_name_btn, ProcessSort::Name),
    ] {
        let st = Rc::clone(&state);
        let rend = Rc::clone(&render_process_list);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                st.borrow_mut().sort = Some(mode);
                rend();
            }
        });
    }
    {
        let st = Rc::clone(&state);
        let rend = Rc::clone(&render_process_list);
        group_check.connect_toggled(move |c| {
            st.borrow_mut().grouped = c.is_active();
            rend();
        });
    }
    {
        let st = Rc::clone(&state);
        let rend = Rc::clone(&render_process_list);
        kernel_check.connect_toggled(move |c| {
            st.borrow_mut().show_kernel = c.is_active();
            rend();
        });
    }

    // Process list selection
    {
        let st = Rc::clone(&state);
        let sup = Rc::clone(&suppress_select);
        let sync_bar = Rc::clone(&sync_selection_bar);
        proc_list.connect_row_selected(move |_, opt_row| {
            if sup.get() {
                return;
            }
            let next_key = opt_row.and_then(|r| {
                let idx = usize::try_from(r.index()).ok()?;
                st.borrow()
                    .visible_rows
                    .get(idx)
                    .map(|item| item.key.clone())
            });
            st.borrow_mut().selected_row_key = next_key;
            sync_bar();
        });
    }

    // Kill / End Task confirmation helper
    let confirm_terminate = Rc::new({
        let st = Rc::clone(&state);
        let win = window.clone();
        let toast = toast_overlay.clone();
        move |force: bool| {
            let target = {
                let guard = st.borrow();
                guard
                    .selected_row_key
                    .as_ref()
                    .and_then(|k| guard.visible_rows.iter().find(|r| &r.key == k))
                    .cloned()
            };
            let Some(row) = target else {
                return;
            };
            let heading = if force {
                format!("Buộc dừng \"{}\"?", row.display_name)
            } else {
                format!("Kết thúc tác vụ \"{}\"?", row.display_name)
            };
            let body = if force {
                format!(
                    "Sẽ gửi tín hiệu SIGKILL tới {} tiến trình ({}). Dữ liệu chưa lưu trong ứng dụng này có thể bị mất.",
                    row.pids.len(),
                    row.subtitle
                )
            } else {
                format!(
                    "Sẽ gửi yêu cầu đóng an toàn (SIGTERM) tới {} tiến trình ({}).",
                    row.pids.len(),
                    row.subtitle
                )
            };

            let dlg = adw::MessageDialog::new(Some(&win), Some(&heading), Some(&body));
            dlg.add_response("cancel", "Hủy");
            dlg.add_response(
                "ok",
                if force {
                    "Buộc dừng"
                } else {
                    "Kết thúc tác vụ"
                },
            );
            dlg.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
            dlg.set_default_response(Some("cancel"));
            dlg.set_close_response("cancel");

            let toast_c = toast.clone();
            dlg.connect_response(None, move |_, resp| {
                if resp == "ok" {
                    let pids = row.pids.clone();
                    let is_kernel = row.is_kernel;
                    let display_name = row.display_name.clone();
                    let (tx, rx) = async_channel::bounded::<Result<usize, String>>(1);
                    thread::spawn(move || {
                        let _ = tx.send_blocking(terminate_pids(&pids, force, is_kernel));
                    });
                    let toast_async = toast_c.clone();
                    glib::spawn_future_local(async move {
                        match rx.recv().await {
                            Ok(Ok(n)) => {
                                let msg = format!(
                                    "Đã gửi tín hiệu {} tới {} tiến trình của {}.",
                                    if force { "buộc dừng" } else { "đóng" },
                                    n,
                                    display_name
                                );
                                toast_async.add_toast(adw::Toast::new(&msg));
                            }
                            Ok(Err(err)) => toast_async.add_toast(adw::Toast::new(&err)),
                            Err(_) => {}
                        }
                    });
                }
            });
            dlg.present();
        }
    });
    {
        let f = Rc::clone(&confirm_terminate);
        end_task_btn.connect_clicked(move |_| f(false));
        let f2 = Rc::clone(&confirm_terminate);
        force_kill_btn.connect_clicked(move |_| f2(true));
    }

    // Performance card selector buttons
    for (btn, metric) in [
        (&btn_m_cpu, PerfMetric::Cpu),
        (&btn_m_mem, PerfMetric::Memory),
        (&btn_m_disk, PerfMetric::Disk),
        (&btn_m_net, PerfMetric::Network),
        (&btn_m_gpu, PerfMetric::Gpu),
    ] {
        let st = Rc::clone(&state);
        let rend = Rc::clone(&render_perf_details);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                st.borrow_mut().selected_metric = Some(metric);
                rend();
            }
        });
    }
    {
        let st = Rc::clone(&state);
        let chart = main_chart.clone();
        per_core_toggle.connect_toggled(move |b| {
            st.borrow_mut().cpu_per_core_mode = b.is_active();
            b.set_label(if b.is_active() {
                "Biểu đồ tổng"
            } else {
                "Xem từng nhân"
            });
            chart.queue_draw();
        });
    }

    // Set initial tab
    match initial_tab {
        "performance" => nav_perf.set_active(true),
        "startup" => nav_start.set_active(true),
        "services" => nav_svc.set_active(true),
        "logs" => nav_logs.set_active(true),
        _ => nav_proc.set_active(true),
    }

    // ========================================================================
    // BACKGROUND TELEMETRY THREAD -> ASYNC CHANNEL -> UI UPDATE LOOP
    // ========================================================================
    let stop_flag = Arc::new(AtomicBool::new(false));
    let (tx, rx) = async_channel::bounded::<SystemSnapshot>(2);
    {
        let stop_bg = Arc::clone(&stop_flag);
        let pm_bg = Arc::clone(&poll_mode);
        thread::spawn(move || {
            let mut collector = TelemetryCollector::new();
            // Brief warm-up interval so initial CPU delta is accurate right away
            thread::sleep(Duration::from_millis(220));
            while !stop_bg.load(Ordering::Relaxed) {
                let mode = pm_bg.load(Ordering::Relaxed);
                if mode == 0 {
                    thread::sleep(Duration::from_millis(250));
                    continue;
                }
                let snap = collector.sample();
                if tx.send_blocking(snap).is_err() {
                    break;
                }
                let sleep_ms = if mode == 2 { 2000u64 } else { 1000u64 };
                let mut elapsed = 0u64;
                while elapsed < sleep_ms && !stop_bg.load(Ordering::Relaxed) {
                    thread::sleep(Duration::from_millis(100));
                    elapsed = elapsed.saturating_add(100);
                }
            }
        });
    }

    {
        let stop_close = Arc::clone(&stop_flag);
        window.connect_close_request(move |_| {
            stop_close.store(true, Ordering::Relaxed);
            glib::Propagation::Proceed
        });
    }

    {
        let st = Rc::clone(&state);
        let stack_c = stack.clone();
        let rend_proc = Rc::clone(&render_process_list);
        let rend_perf = Rc::clone(&render_perf_details);

        let hdr_cpu = hdr_cpu_chip.clone();
        let hdr_ram = hdr_ram_chip.clone();
        let side_cpu = side_cpu_lbl.clone();
        let side_ram = side_ram_lbl.clone();
        let side_temp = side_temp_lbl.clone();
        let side_up = side_up_lbl.clone();

        let sp_widgets = [sp_cpu, sp_mem, sp_disk, sp_net, sp_gpu];
        let m_cpu_v = lbl_m_cpu_v.clone();
        let m_cpu_s = lbl_m_cpu_s.clone();
        let m_mem_v = lbl_m_mem_v.clone();
        let m_mem_s = lbl_m_mem_s.clone();
        let m_disk_v = lbl_m_disk_v.clone();
        let m_disk_s = lbl_m_disk_s.clone();
        let m_net_v = lbl_m_net_v.clone();
        let m_net_s = lbl_m_net_s.clone();
        let m_gpu_v = lbl_m_gpu_v.clone();
        let m_gpu_s = lbl_m_gpu_s.clone();

        glib::spawn_future_local(async move {
            while let Ok(snap) = rx.recv().await {
                // Header & sidebar live summaries
                hdr_cpu.set_text(&format!("CPU {:.0}%", snap.cpu.total_percent));
                hdr_ram.set_text(&format!(
                    "RAM {} ({:.0}%)",
                    format_kib(snap.mem.used_kib),
                    snap.mem.used_percent()
                ));
                side_cpu.set_text(&format!(
                    "CPU: {:.1}% ({} luồng)",
                    snap.cpu.total_percent, snap.cpu.logical_cores
                ));
                side_ram.set_text(&format!(
                    "RAM: {} / {}",
                    format_kib(snap.mem.used_kib),
                    format_kib(snap.mem.total_kib)
                ));
                side_temp.set_text(&format!(
                    "Nhiệt độ: {}",
                    snap.cpu
                        .temp_celsius
                        .map(|c| format!("{:.0} °C", c))
                        .unwrap_or_else(|| "—".to_string())
                ));
                side_up.set_text(&format!(
                    "Hoạt động: {}",
                    format_uptime(snap.cpu.uptime_secs)
                ));

                // Performance left rail readouts
                m_cpu_v.set_text(&format!(
                    "{:.0}% · {}",
                    snap.cpu.total_percent,
                    snap.cpu
                        .avg_freq_mhz
                        .map(|m| format!("{:.2} GHz", m / 1000.0))
                        .unwrap_or_else(|| format!("{} nhân", snap.cpu.logical_cores))
                ));
                m_cpu_s.set_text(
                    &snap
                        .cpu
                        .temp_celsius
                        .map(|c| format!("{:.0} °C", c))
                        .unwrap_or_else(|| format!("{} tiến trình", snap.cpu.process_count)),
                );

                m_mem_v.set_text(&format!(
                    "{} / {}",
                    format_kib(snap.mem.used_kib),
                    format_kib(snap.mem.total_kib)
                ));
                m_mem_s.set_text(&format!(
                    "{:.0}%{}",
                    snap.mem.used_percent(),
                    if snap.mem.has_zram {
                        " · ZRAM zstd"
                    } else {
                        ""
                    }
                ));

                m_disk_v.set_text(&format!("Hoạt động {:.0}%", snap.disk.active_percent));
                m_disk_s.set_text(&format!(
                    "R {} · W {}",
                    format_rate_bps(snap.disk.read_bps),
                    format_rate_bps(snap.disk.write_bps)
                ));

                m_net_v.set_text(&format!("↓ {}", format_rate_bps(snap.net.rx_bps)));
                m_net_s.set_text(&format!(
                    "↑ {} · {}",
                    format_rate_bps(snap.net.tx_bps),
                    snap.net.interface
                ));

                m_gpu_v.set_text(
                    &snap
                        .gpu
                        .busy_percent
                        .map(|p| format!("{:.0}%", p))
                        .unwrap_or_else(|| snap.gpu.driver.clone()),
                );
                m_gpu_s.set_text(
                    &snap
                        .gpu
                        .temp_celsius
                        .map(|c| format!("{:.0} °C", c))
                        .unwrap_or_else(|| "Đồ họa".to_string()),
                );

                {
                    let mut guard = st.borrow_mut();
                    guard.push_per_core(&snap.cpu.per_core_percent);
                    guard.latest = Some(snap);
                }

                // Only redraw/rebuild widgets on the currently visible tab
                let active = stack_c.visible_child_name();
                match active.as_deref() {
                    Some("performance") => {
                        for sp in &sp_widgets {
                            sp.queue_draw();
                        }
                        rend_perf();
                    }
                    Some("processes") => {
                        rend_proc();
                    }
                    _ => {}
                }
            }
        });
    }

    window.present();
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_help();
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("caramos-task-manager {}", read_caramos_version());
        return ExitCode::SUCCESS;
    }

    let initial_tab = parse_initial_tab(&args);
    apply_gtk_renderer_guard();

    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(move |application| {
        if let Some(win) = application.active_window() {
            win.present();
            return;
        }
        install_task_manager_css();
        build_window(application, initial_tab);
    });

    if app.run_with_args(&["caramos-task-manager"]) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
