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

//! Kiểm tra driver CaramOS: giao diện 1 trang giống `driver-check.webp` của CaramOS gốc
//! (thẻ tổng quan, lưới 2 cột 6 nhóm phần cứng chính, máy in Canon CAPT / vân tay, thanh dưới cố định).

use caramos_desktop::{
    apply_gtk_renderer_guard, build_caramos_logo_image, install_caramos_css, invoke_self_pkexec,
    is_live_environment, launch_caramos_help_bug, load_saved_fingerprint, read_caramos_version,
    redact_sensitive_log, register_connected_canon_capt_v271_queues, run_full_hardware_scan,
    run_privileged_apt_install, run_privileged_install_canon_capt_v271, save_fingerprint,
    user_xdg_desktop_dir, CanonCaptAction, CaramDesktopError, DriverScanReport, DriverStatus,
    HardwareCategory, HardwareFinding,
};
use gtk4::{gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::thread;
use std::time::Duration;

const APP_ID: &str = "org.caramos.DriverCheck";

#[derive(Debug, Clone)]
enum InstallJob {
    Packages(Vec<String>),
    CanonCaptV271,
}

impl InstallJob {
    fn describe(&self) -> String {
        match self {
            Self::Packages(pkgs) => format!("Gói đang cài: {}", pkgs.join(", ")),
            Self::CanonCaptV271 => {
                "Đang tải, kiểm tra SHA-256 và cài trình điều khiển chính hãng Canon CAPT v2.71..."
                    .to_string()
            }
        }
    }
}

type Launcher = Rc<dyn Fn(InstallJob)>;
type ScanSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type ReportSlot = Rc<RefCell<Option<DriverScanReport>>>;

fn exit_from(res: Result<(), CaramDesktopError>) -> ExitCode {
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", e);
            ExitCode::FAILURE
        }
    }
}

fn print_usage() {
    println!(
        "caramos-driver-check [--autostart | --check-changes | --hotplug]\n\
         \n\
         Kiểm tra Wi-Fi, mạng dây, đồ họa, âm thanh, Bluetooth, webcam, máy in Canon CAPT và đầu đọc vân tay.\n\
         --autostart / --check-changes  Luôn mở ở lần khởi động đầu tiên sau khi cài; các lần sau chỉ mở khi phần cứng đổi và có lỗi\n\
         --hotplug                      Chỉ mở cửa sổ khi máy in vừa cắm còn thiếu driver"
    );
}

fn first_boot_marker_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("caramos").join("driver-check-first-boot-done"))
}

fn should_force_first_boot_scan(is_live: bool, marker_exists: bool) -> bool {
    !is_live && !marker_exists
}

fn consume_first_boot_driver_scan() -> bool {
    if is_live_environment() {
        return false;
    }
    let Some(marker) = first_boot_marker_path() else {
        return false;
    };
    if !should_force_first_boot_scan(false, marker.exists()) {
        return false;
    }
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&marker, b"1\n");
    true
}

fn main() -> ExitCode {
    apply_gtk_renderer_guard();
    let args: Vec<String> = env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--pkexec-install") => {
            let targets: Vec<String> = args.iter().skip(2).cloned().collect();
            return exit_from(run_privileged_apt_install(&targets));
        }
        Some("--pkexec-canon-capt") => return exit_from(run_privileged_install_canon_capt_v271()),
        Some("--setup-canon-capt") => {
            register_connected_canon_capt_v271_queues();
            return ExitCode::SUCCESS;
        }
        Some("--help") | Some("-h") => {
            print_usage();
            return ExitCode::SUCCESS;
        }
        _ => {}
    }

    let hotplug = args.iter().any(|a| a == "--hotplug");
    let autostart = args
        .iter()
        .any(|a| a == "--autostart" || a == "--check-changes");

    let pre_scanned = if hotplug {
        let report = run_full_hardware_scan();
        let printer_issue = report
            .findings
            .iter()
            .any(|f| f.category == HardwareCategory::Printer && f.status.is_issue());
        if !printer_issue {
            return ExitCode::SUCCESS;
        }
        Some(report)
    } else if autostart {
        if is_live_environment() {
            return ExitCode::SUCCESS;
        }
        let first_boot = consume_first_boot_driver_scan();
        let report = run_full_hardware_scan();
        let fp = report.fingerprint();
        if first_boot {
            let _ = save_fingerprint(&fp);
            Some(report)
        } else {
            if report.issue_count() == 0 {
                let _ = save_fingerprint(&fp);
                return ExitCode::SUCCESS;
            }
            if load_saved_fingerprint().as_deref() == Some(fp.as_str()) {
                return ExitCode::SUCCESS;
            }
            let _ = save_fingerprint(&fp);
            Some(report)
        }
    } else {
        None
    };

    let pre_slot = Rc::new(RefCell::new(pre_scanned));
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(move |application| {
        if let Some(win) = application.active_window() {
            win.present();
            return;
        }
        install_caramos_css();
        build_window(application, pre_slot.borrow_mut().take());
    });

    if app.run_with_args(&["caramos-driver-check"]) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn help_binary() -> &'static str {
    if Path::new("/usr/local/bin/caramos-help").is_file() {
        "/usr/local/bin/caramos-help"
    } else {
        "caramos-help"
    }
}

fn log_cache_dir() -> PathBuf {
    env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("caramos-logs")
}

/// Mở "Góp ý & hỗ trợ" ở mục Nhờ giúp đỡ về driver, kèm báo cáo phần cứng đã ẩn danh.
fn open_driver_help(report_text: Option<String>) {
    let mut cmd = Command::new(help_binary());
    cmd.args(["--type", "driver"]);
    if let Some(text) = report_text {
        let dir = log_cache_dir();
        let path = dir.join("driver-check-report.txt");
        if fs::create_dir_all(&dir).is_ok()
            && fs::write(&path, redact_sensitive_log(&text).as_bytes()).is_ok()
        {
            cmd.arg("--log").arg(&path);
        }
    }
    let _ = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn text_label(text: &str, classes: &[&str]) -> gtk4::Label {
    let lbl = gtk4::Label::new(Some(text));
    lbl.set_xalign(0.0);
    lbl.set_wrap(true);
    lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    for class in classes {
        lbl.add_css_class(class);
    }
    lbl
}

fn badge(text: &str, class: &str) -> gtk4::Label {
    let lbl = gtk4::Label::new(Some(text));
    lbl.add_css_class("badge");
    lbl.add_css_class(class);
    lbl.set_valign(gtk4::Align::Center);
    lbl.set_halign(gtk4::Align::End);
    lbl
}

fn section_header(number: u8, title: &str, hint: Option<&str>) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    row.set_margin_top(8);
    let num = gtk4::Label::new(Some(&number.to_string()));
    num.add_css_class("section-number");
    num.set_valign(gtk4::Align::Center);
    let title_lbl = gtk4::Label::new(Some(title));
    title_lbl.add_css_class("section-title");
    title_lbl.set_xalign(0.0);
    row.append(&num);
    row.append(&title_lbl);
    if let Some(h) = hint {
        let hint_lbl = gtk4::Label::new(Some(h));
        hint_lbl.add_css_class("section-hint");
        hint_lbl.set_valign(gtk4::Align::Center);
        row.append(&hint_lbl);
    }
    row
}

fn two_column_flow() -> gtk4::FlowBox {
    let flow = gtk4::FlowBox::new();
    flow.set_selection_mode(gtk4::SelectionMode::None);
    flow.set_max_children_per_line(2);
    flow.set_min_children_per_line(1);
    flow.set_homogeneous(true);
    flow.set_row_spacing(12);
    flow.set_column_spacing(12);
    flow
}

fn absent_text(cat: HardwareCategory) -> &'static str {
    match cat {
        HardwareCategory::Wifi => "Không thấy card Wi-Fi (máy bàn thường chỉ dùng mạng dây).",
        HardwareCategory::Ethernet => "Không thấy cổng mạng dây trên máy này.",
        HardwareCategory::Graphics => "Không đọc được thông tin card đồ họa.",
        HardwareCategory::Audio => "Không thấy bộ điều khiển âm thanh.",
        HardwareCategory::Bluetooth => "Máy không có Bluetooth hoặc Bluetooth đang tắt trong BIOS.",
        HardwareCategory::Webcam => "Không thấy webcam. Cắm webcam USB rồi bấm Quét lại.",
        HardwareCategory::Fingerprint => "Không thấy đầu đọc vân tay.",
        HardwareCategory::Printer => "Chưa cắm máy in USB.",
        HardwareCategory::SmartCard => "Chưa cắm USB Token chữ ký số.",
    }
}

fn status_badge_class(status: DriverStatus) -> &'static str {
    match status {
        DriverStatus::Working => "badge-ok",
        DriverStatus::MissingFirmware | DriverStatus::NeedsReboot => "badge-warn",
        DriverStatus::MissingDriver | DriverStatus::Blocked => "badge-err",
    }
}

fn confirm_canon_capt(window: &adw::ApplicationWindow, launcher: &Launcher) {
    let dlg = adw::MessageDialog::new(
        Some(window),
        Some("Cài trình điều khiển Canon CAPT v2.71?"),
        Some(
            "Dòng máy in này cần bộ driver chính hãng của Canon. CaramOS sẽ tải gói từ máy chủ Canon \
             (khoảng 40 MB), kiểm tra SHA-256, thêm thư viện 32-bit cần thiết và bật dịch vụ ccpd.\n\n\
             Bấm \"Đồng ý và cài\" nghĩa là bạn chấp nhận điều khoản cấp phép phần mềm của Canon.",
        ),
    );
    dlg.add_response("cancel", "Để sau");
    dlg.add_response("install", "Đồng ý và cài");
    dlg.set_response_appearance("install", adw::ResponseAppearance::Suggested);
    dlg.set_default_response(Some("install"));
    dlg.set_close_response("cancel");
    let launcher = Rc::clone(launcher);
    dlg.connect_response(None, move |_, resp| {
        if resp == "install" {
            launcher(InstallJob::CanonCaptV271);
        }
    });
    dlg.present();
}

fn show_failure_dialog(window: &adw::ApplicationWindow, detail: &str, report_text: String) {
    let body = format!(
        "{}\n\nBạn có thể gửi nhật ký (đã ẩn tên người dùng và tên máy) qua Cổng hỗ trợ CaramOS để nhà phát triển kiểm tra và sửa lỗi.",
        detail
    );
    let dlg = adw::MessageDialog::new(Some(window), Some("Chưa cài được driver"), Some(&body));
    dlg.add_response("close", "Đóng");
    dlg.add_response("help", "Nhờ giúp đỡ");
    dlg.set_response_appearance("help", adw::ResponseAppearance::Suggested);
    dlg.set_close_response("close");
    let detail_owned = detail.to_string();
    dlg.connect_response(None, move |_, resp| {
        if resp == "help" {
            launch_caramos_help_bug(
                "Kiểm tra driver không cài được driver cho máy của tôi.",
                "driver-check.log",
                &format!("{}\n\n{}", detail_owned, report_text),
            );
        }
    });
    dlg.present();
}

fn build_finding_block(
    finding: &HardwareFinding,
    can_download: bool,
    disk_ok: bool,
    launcher: &Launcher,
    window: &adw::ApplicationWindow,
) -> gtk4::Box {
    let block = gtk4::Box::new(gtk4::Orientation::Vertical, 3);
    block.append(&text_label(
        &finding.device_name,
        &["row-title", "secondary"],
    ));
    block.append(&text_label(
        &format!(
            "Driver: {}",
            finding.driver_in_use.as_deref().unwrap_or("chưa nạp")
        ),
        &["dim-label", "secondary"],
    ));

    if !finding.status.is_issue() {
        return block;
    }
    block.append(&text_label(&finding.explanation, &["secondary"]));

    let local_only = !finding.recommended_packages.is_empty()
        && finding
            .recommended_packages
            .iter()
            .all(|p| p.starts_with('/'));

    let button = if finding.canon_capt_action == CanonCaptAction::OfficialCanonV271 {
        let btn = gtk4::Button::with_label("Cài driver Canon chính hãng");
        btn.set_sensitive(can_download && disk_ok);
        let launcher = Rc::clone(launcher);
        let window = window.clone();
        btn.connect_clicked(move |_| confirm_canon_capt(&window, &launcher));
        Some(btn)
    } else {
        let pkgs = finding.recommended_packages.clone();
        if pkgs.is_empty() {
            None
        } else {
            let btn = gtk4::Button::with_label("Cài driver");
            btn.set_tooltip_text(Some(&pkgs.join(", ")));
            btn.set_sensitive(disk_ok && (can_download || local_only));
            let launcher = Rc::clone(launcher);
            btn.connect_clicked(move |_| launcher(InstallJob::Packages(pkgs.clone())));
            Some(btn)
        }
    };

    if let Some(btn) = button {
        btn.add_css_class("pill");
        btn.add_css_class("suggested-action");
        btn.set_halign(gtk4::Align::Start);
        btn.set_margin_top(6);
        block.append(&btn);
    }
    block
}

fn build_hw_card(
    cat: HardwareCategory,
    report: &DriverScanReport,
    can_download: bool,
    disk_ok: bool,
    launcher: &Launcher,
    window: &adw::ApplicationWindow,
) -> gtk4::Box {
    let items: Vec<&HardwareFinding> = report
        .findings
        .iter()
        .filter(|f| f.category == cat)
        .collect();
    let vm_graphics = cat == HardwareCategory::Graphics && report.is_virtual_machine;

    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    card.add_css_class("hw-card");

    let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let icon = gtk4::Image::from_icon_name(cat.icon_name());
    icon.set_pixel_size(22);
    let title = gtk4::Label::new(Some(cat.title()));
    title.add_css_class("card-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    top.append(&icon);
    top.append(&title);

    let (badge_text, badge_class) = if items.is_empty() {
        ("Không có", "badge-absent")
    } else if vm_graphics {
        ("Máy ảo", "badge-absent")
    } else if let Some(issue) = items.iter().find(|f| f.status.is_issue()) {
        (issue.status.status_text(), status_badge_class(issue.status))
    } else {
        ("Hoạt động", "badge-ok")
    };
    top.append(&badge(badge_text, badge_class));
    card.append(&top);

    if items.is_empty() {
        card.append(&text_label(absent_text(cat), &["dim-label", "secondary"]));
    } else if vm_graphics {
        card.append(&text_label(
            "Đây là máy ảo: không kiểm tra card đồ họa.",
            &["dim-label", "secondary"],
        ));
    } else {
        for finding in items {
            card.append(&build_finding_block(
                finding,
                can_download,
                disk_ok,
                launcher,
                window,
            ));
        }
        if cat == HardwareCategory::Printer && Path::new("/usr/bin/system-config-printer").is_file()
        {
            let mgr_btn = gtk4::Button::with_label("Mở Cài đặt Máy in");
            mgr_btn.add_css_class("pill-outline");
            mgr_btn.set_halign(gtk4::Align::Start);
            mgr_btn.set_margin_top(6);
            mgr_btn.connect_clicked(|_| {
                let _ = Command::new("/usr/bin/system-config-printer")
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            });
            card.append(&mgr_btn);
        }
    }
    card
}

fn build_alert_card(title: &str, body: &str) -> gtk4::Box {
    let card = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    card.add_css_class("hw-card");
    card.add_css_class("hero-card-warning");
    card.append(&text_label(title, &["row-title"]));
    card.append(&text_label(body, &["dim-label", "secondary"]));
    card
}

fn build_hero_card(report: &DriverScanReport) -> gtk4::Box {
    let issues = report.issue_count();
    let card = gtk4::Box::new(gtk4::Orientation::Horizontal, 18);
    card.add_css_class("hero-card");
    if issues > 0 {
        card.add_css_class("hero-card-warning");
    }

    let bubble = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    bubble.add_css_class("status-bubble");
    bubble.add_css_class(if issues == 0 {
        "bubble-ok"
    } else {
        "bubble-warn"
    });
    bubble.set_valign(gtk4::Align::Center);
    let bubble_icon = gtk4::Image::from_icon_name(if issues == 0 {
        "emblem-ok-symbolic"
    } else {
        "dialog-warning-symbolic"
    });
    bubble_icon.set_pixel_size(30);
    bubble_icon.set_vexpand(true);
    bubble_icon.set_valign(gtk4::Align::Center);
    bubble.append(&bubble_icon);
    card.append(&bubble);

    let texts = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    texts.set_hexpand(true);
    let title = if issues == 0 {
        "Máy này chạy tốt với CaramOS".to_string()
    } else {
        format!("Phát hiện {} thiết bị cần xử lý", issues)
    };
    texts.append(&text_label(&title, &["hero-title"]));
    let checked = report.present_core_group_count();
    let subtitle = if issues == 0 {
        format!(
            "Đã kiểm tra {}/6 nhóm phần cứng chính: tất cả đều có driver. CaramOS {}.",
            checked,
            read_caramos_version()
        )
    } else {
        format!(
            "Đã kiểm tra {}/6 nhóm phần cứng chính. Bấm \"Cài driver\" ở từng thiết bị bên dưới.",
            checked
        )
    };
    texts.append(&text_label(&subtitle, &["hero-subtitle", "dim-label"]));
    if report.is_live_usb {
        texts.append(&text_label(
            "Bạn đang chạy thử từ USB: driver cài lúc này sẽ mất khi khởi động lại. Hãy cài CaramOS lên máy rồi kiểm tra lại.",
            &["secondary", "status-warn"],
        ));
    }
    if report.is_virtual_machine {
        texts.append(&text_label(
            "Đây là máy ảo: không kiểm tra card đồ họa.",
            &["secondary", "dim-label"],
        ));
    }
    card.append(&texts);
    card
}

fn build_window(app: &adw::Application, initial_report: Option<DriverScanReport>) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Kiểm tra driver")
        .default_width(820)
        .default_height(720)
        .icon_name("caramos-logo")
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new("Kiểm tra driver", "CaramOS")));
    let rescan_btn = gtk4::Button::from_icon_name("view-refresh-symbolic");
    rescan_btn.set_tooltip_text(Some("Quét lại phần cứng"));
    let save_btn = gtk4::Button::from_icon_name("document-save-symbolic");
    save_btn.set_tooltip_text(Some("Lưu báo cáo ra Màn hình nền"));
    let copy_btn = gtk4::Button::from_icon_name("edit-copy-symbolic");
    copy_btn.set_tooltip_text(Some("Sao chép báo cáo phần cứng"));
    header.pack_start(&build_caramos_logo_image(22));
    header.pack_end(&rescan_btn);
    header.pack_end(&save_btn);
    header.pack_end(&copy_btn);
    root.append(&header);

    let stack = gtk4::Stack::new();
    stack.set_vexpand(true);
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);

    let scan_box = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    scan_box.set_valign(gtk4::Align::Center);
    scan_box.set_halign(gtk4::Align::Center);
    let scan_spin = gtk4::Spinner::new();
    scan_spin.set_size_request(40, 40);
    scan_spin.start();
    scan_box.append(&scan_spin);
    scan_box.append(&text_label(
        "Đang kiểm tra Wi-Fi, đồ họa, âm thanh, máy in và nhật ký firmware...",
        &["dim-label"],
    ));
    stack.add_named(&scan_box, Some("scanning"));

    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(820)
        .margin_start(20)
        .margin_end(20)
        .margin_top(20)
        .margin_bottom(24)
        .build();
    let report_box = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    clamp.set_child(Some(&report_box));
    scroll.set_child(Some(&clamp));
    stack.add_named(&scroll, Some("report"));

    let inst_box = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    inst_box.set_valign(gtk4::Align::Center);
    inst_box.set_margin_start(48);
    inst_box.set_margin_end(48);
    let inst_title = text_label("Đang cài driver...", &["page-title"]);
    let inst_sub = text_label("", &["dim-label"]);
    let inst_hint = text_label(
        "Vui lòng không tắt máy. Cửa sổ sẽ tự kiểm tra lại khi cài xong.",
        &["secondary", "dim-label"],
    );
    let inst_bar = gtk4::ProgressBar::new();
    inst_box.append(&inst_title);
    inst_box.append(&inst_sub);
    inst_box.append(&inst_bar);
    inst_box.append(&inst_hint);
    stack.add_named(&inst_box, Some("installing"));
    root.append(&stack);

    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    bar.add_css_class("install-bar");
    let bar_hint = text_label(
        "Báo cáo phần cứng không chứa tên, mật khẩu hay tệp cá nhân.",
        &["dim-label", "secondary"],
    );
    bar_hint.set_hexpand(true);
    let help_btn = gtk4::Button::with_label("Nhờ giúp đỡ");
    help_btn.add_css_class("pill-outline");
    let close_btn = gtk4::Button::with_label("Đóng");
    close_btn.add_css_class("pill");
    close_btn.add_css_class("suggested-action");
    bar.append(&bar_hint);
    bar.append(&help_btn);
    bar.append(&close_btn);
    root.append(&bar);

    toast_overlay.set_child(Some(&root));
    window.set_content(Some(&toast_overlay));

    let latest_report: ReportSlot = Rc::new(RefCell::new(None));
    let is_installing = Rc::new(Cell::new(false));
    let scan_slot: ScanSlot = Rc::new(RefCell::new(None));

    let launcher: Launcher = Rc::new({
        let stack = stack.clone();
        let inst_sub = inst_sub.clone();
        let inst_bar = inst_bar.clone();
        let rescan_btn = rescan_btn.clone();
        let toast = toast_overlay.clone();
        let window = window.clone();
        let is_installing = Rc::clone(&is_installing);
        let scan_slot = Rc::clone(&scan_slot);
        let latest = Rc::clone(&latest_report);
        move |job: InstallJob| {
            if is_installing.get() {
                return;
            }
            is_installing.set(true);
            rescan_btn.set_sensitive(false);
            inst_sub.set_text(&job.describe());
            stack.set_visible_child_name("installing");

            let pulse_flag = Rc::clone(&is_installing);
            let pulse_bar = inst_bar.clone();
            glib::timeout_add_local(Duration::from_millis(120), move || {
                if pulse_flag.get() {
                    pulse_bar.pulse();
                    glib::ControlFlow::Continue
                } else {
                    glib::ControlFlow::Break
                }
            });

            let (tx, rx) = async_channel::bounded::<Result<(), CaramDesktopError>>(1);
            thread::spawn(move || {
                let res = match job {
                    InstallJob::Packages(pkgs) => invoke_self_pkexec("--pkexec-install", &pkgs),
                    InstallJob::CanonCaptV271 => invoke_self_pkexec("--pkexec-canon-capt", &[]),
                };
                let _ = tx.send_blocking(res);
            });

            let flag_done = Rc::clone(&is_installing);
            let rescan_done = rescan_btn.clone();
            let toast_done = toast.clone();
            let window_done = window.clone();
            let slot_done = Rc::clone(&scan_slot);
            let latest_done = Rc::clone(&latest);
            glib::spawn_future_local(async move {
                let Ok(res) = rx.recv().await else {
                    return;
                };
                flag_done.set(false);
                rescan_done.set_sensitive(true);
                match res {
                    Ok(()) => toast_done.add_toast(adw::Toast::new(
                        "Đã cài driver xong. Khởi động lại máy để áp dụng đầy đủ.",
                    )),
                    Err(CaramDesktopError::AuthCancelled) => {
                        toast_done.add_toast(adw::Toast::new("Đã hủy xác thực quản trị."))
                    }
                    Err(e) => {
                        let report_text = latest_done
                            .borrow()
                            .as_ref()
                            .map(DriverScanReport::format_text_report)
                            .unwrap_or_default();
                        show_failure_dialog(&window_done, &e.to_string(), report_text);
                    }
                }
                let scan_fn = slot_done.borrow().as_ref().map(Rc::clone);
                if let Some(scan_fn) = scan_fn {
                    scan_fn();
                }
            });
        }
    });

    let render_report = Rc::new({
        let report_box = report_box.clone();
        let launcher = Rc::clone(&launcher);
        let window = window.clone();
        move |report: &DriverScanReport| {
            while let Some(child) = report_box.first_child() {
                report_box.remove(&child);
            }
            let online = gio::NetworkMonitor::default().is_network_available();
            let disk_ok = report.has_enough_disk_for_fix();
            let all_pkgs = report.all_recommended_packages();

            report_box.append(&build_hero_card(report));

            if !all_pkgs.is_empty() {
                let fix_all = gtk4::Button::with_label(&format!(
                    "Cài tất cả driver đề xuất ({} gói)",
                    all_pkgs.len()
                ));
                fix_all.add_css_class("pill");
                fix_all.add_css_class("suggested-action");
                fix_all.set_halign(gtk4::Align::End);
                let all_local = all_pkgs.iter().all(|p| p.starts_with('/'));
                fix_all.set_sensitive(disk_ok && (online || all_local));
                let launcher = Rc::clone(&launcher);
                let pkgs = all_pkgs.clone();
                fix_all.connect_clicked(move |_| launcher(InstallJob::Packages(pkgs.clone())));
                report_box.append(&fix_all);
            }

            if !online {
                report_box.append(&build_alert_card(
                    "Chưa có Internet",
                    "Cắm dây mạng LAN, hoặc cắm cáp USB từ điện thoại rồi bật \"Chia sẻ kết nối USB\" (USB tethering), sau đó bấm Quét lại.",
                ));
            } else if report.has_wifi_issue() {
                report_box.append(&build_alert_card(
                    "Wi-Fi chưa chạy",
                    "Trong lúc chờ, bạn có thể dùng dây mạng LAN hoặc chia sẻ Internet qua cáp USB từ điện thoại.",
                ));
            }
            if report.secure_boot_enabled && report.requires_large_disk_space() {
                report_box.append(&build_alert_card(
                    "Secure Boot đang bật",
                    "Driver NVIDIA cần ký mô-đun nhân (MOK). Khi khởi động lại, chọn \"Enroll MOK\" và nhập mật khẩu vừa đặt, hoặc tắt Secure Boot trong BIOS/UEFI.",
                ));
            }
            if report.nomodeset_active {
                report_box.append(&build_alert_card(
                    "Máy đang khởi động ở chế độ đồ họa an toàn (nomodeset)",
                    "Tăng tốc đồ họa đang tắt. Sau khi cài driver, hãy khởi động lại bình thường (không chọn chế độ an toàn).",
                ));
            }
            if !disk_ok && !all_pkgs.is_empty() {
                let need_label = if report.requires_large_disk_space() {
                    "2,5 GB trước khi cài driver đồ họa"
                } else {
                    "300 MB trước khi cài driver thiết bị"
                };
                report_box.append(&build_alert_card(
                    "Ổ đĩa hệ thống sắp đầy",
                    &format!(
                        "Phân vùng / chỉ còn {} MB trống. Hãy giải phóng ít nhất {}.",
                        report.root_free_mb.unwrap_or(0),
                        need_label
                    ),
                ));
            }

            let kernel_hint = format!("Linux {}", report.kernel_release);
            report_box.append(&section_header(1, "Phần cứng của máy", Some(&kernel_hint)));
            let core_flow = two_column_flow();
            for cat in HardwareCategory::CORE_SIX {
                core_flow.insert(
                    &build_hw_card(cat, report, online, disk_ok, &launcher, &window),
                    -1,
                );
            }
            report_box.append(&core_flow);

            report_box.append(&section_header(
                2,
                "Máy in, USB Token chữ ký số & vân tay",
                None,
            ));
            let has_extra = report.findings.iter().any(|f| {
                matches!(
                    f.category,
                    HardwareCategory::Printer
                        | HardwareCategory::SmartCard
                        | HardwareCategory::Fingerprint
                )
            });
            if has_extra {
                let extra_flow = two_column_flow();
                for cat in [
                    HardwareCategory::Printer,
                    HardwareCategory::SmartCard,
                    HardwareCategory::Fingerprint,
                ] {
                    if report.findings.iter().any(|f| f.category == cat) {
                        extra_flow.insert(
                            &build_hw_card(cat, report, online, disk_ok, &launcher, &window),
                            -1,
                        );
                    }
                }
                report_box.append(&extra_flow);
            } else {
                report_box.append(&text_label(
                    "Chưa thấy máy in USB, USB Token chữ ký số hay đầu đọc vân tay. Hãy cắm thiết bị (Canon, HP, Epson, Brother, Xprinter/POS, ePass2003/VNPT-CA/Viettel-CA...) rồi bấm Quét lại (↻) ở góc trên.",
                    &["dim-label", "secondary"],
                ));
            }

            if !report.firmware_errors.is_empty() {
                let exp = gtk4::Expander::new(Some(&format!(
                    "Nhân Linux báo thiếu firmware ({} dòng)",
                    report.firmware_errors.len()
                )));
                let tv = gtk4::TextView::new();
                tv.set_editable(false);
                tv.set_monospace(true);
                tv.set_wrap_mode(gtk4::WrapMode::WordChar);
                tv.buffer().set_text(&report.firmware_errors.join("\n"));
                exp.set_child(Some(&tv));
                report_box.append(&exp);
            }
        }
    });

    let trigger_scan: Rc<dyn Fn()> = Rc::new({
        let stack = stack.clone();
        let rescan_btn = rescan_btn.clone();
        let latest = Rc::clone(&latest_report);
        let render = Rc::clone(&render_report);
        move || {
            stack.set_visible_child_name("scanning");
            rescan_btn.set_sensitive(false);
            let (tx, rx) = async_channel::bounded::<DriverScanReport>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(run_full_hardware_scan());
            });
            let stack_d = stack.clone();
            let btn_d = rescan_btn.clone();
            let latest_d = Rc::clone(&latest);
            let render_d = Rc::clone(&render);
            glib::spawn_future_local(async move {
                if let Ok(rep) = rx.recv().await {
                    let _ = save_fingerprint(&rep.fingerprint());
                    render_d(&rep);
                    *latest_d.borrow_mut() = Some(rep);
                    btn_d.set_sensitive(true);
                    stack_d.set_visible_child_name("report");
                }
            });
        }
    });
    *scan_slot.borrow_mut() = Some(Rc::clone(&trigger_scan));

    {
        let scan = Rc::clone(&trigger_scan);
        rescan_btn.connect_clicked(move |_| scan());
    }
    {
        let latest = Rc::clone(&latest_report);
        let toast = toast_overlay.clone();
        copy_btn.connect_clicked(move |_| {
            if let (Some(rep), Some(display)) =
                (latest.borrow().as_ref(), gtk4::gdk::Display::default())
            {
                let safe = caramos_desktop::redact_sensitive_log(&rep.format_text_report());
                display.clipboard().set_text(&safe);
                toast.add_toast(adw::Toast::new(
                    "Đã sao chép báo cáo phần cứng (đã ẩn danh)",
                ));
            }
        });
    }
    {
        let latest = Rc::clone(&latest_report);
        let toast = toast_overlay.clone();
        save_btn.connect_clicked(move |_| {
            let Some(text) = latest
                .borrow()
                .as_ref()
                .map(|r| caramos_desktop::redact_sensitive_log(&r.format_text_report()))
            else {
                return;
            };
            let path = user_xdg_desktop_dir().join("caramos-hardware-report.txt");
            let msg = match fs::write(&path, text.as_bytes()) {
                Ok(()) => format!("Đã lưu báo cáo: {}", path.display()),
                Err(e) => format!("Không lưu được báo cáo: {}", e),
            };
            toast.add_toast(adw::Toast::new(&msg));
        });
    }
    {
        let latest = Rc::clone(&latest_report);
        help_btn.connect_clicked(move |_| {
            open_driver_help(
                latest
                    .borrow()
                    .as_ref()
                    .map(DriverScanReport::format_text_report),
            );
        });
    }
    {
        let window = window.clone();
        close_btn.connect_clicked(move |_| window.close());
    }
    {
        let installing = Rc::clone(&is_installing);
        let toast = toast_overlay.clone();
        window.connect_close_request(move |_| {
            if installing.get() {
                toast.add_toast(adw::Toast::new(
                    "Đang cài driver, vui lòng chờ cài xong rồi đóng cửa sổ.",
                ));
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }

    if let Some(rep) = initial_report {
        render_report(&rep);
        *latest_report.borrow_mut() = Some(rep);
        stack.set_visible_child_name("report");
    } else {
        trigger_scan();
    }

    window.present();
}
