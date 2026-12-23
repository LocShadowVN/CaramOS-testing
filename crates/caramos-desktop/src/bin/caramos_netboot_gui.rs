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

//! CaramOS LAN PXE/iPXE GUI (`caramos-netboot-gui`) — 100% Rust GTK4/libadwaita.
//!
//! Giao diện chuẩn CaramOS dành cho giáo viên phòng máy Education:
//! Chọn tệp ISO (hoặc dùng ngay USB Live đang chạy), chọn card mạng LAN, nhấn 1 nút để
//! phát cài đặt đồng loạt cho cả phòng máy qua PXE/iPXE Proxy-DHCP không cần cắm USB từng máy.

use caramos_desktop::{
    apply_gtk_renderer_guard, build_caramos_logo_image, install_caramos_css, is_live_environment,
};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde::Deserialize;
use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, ExitCode, Stdio};
use std::rc::Rc;
use std::thread;

const APP_ID: &str = "org.caramos.Netboot";
const NETBOOT_BIN: &str = "/usr/local/bin/caramos-netboot";
const LIVE_SQUASHFS: &str = "/run/live/medium/live/filesystem.squashfs";

#[derive(Debug, Clone, Deserialize)]
struct LanIface {
    name: String,
    ipv4: String,
    prefix_len: u8,
    is_wireless: bool,
}

fn find_netboot_bin() -> String {
    if Path::new(NETBOOT_BIN).is_file() {
        NETBOOT_BIN.to_string()
    } else {
        "caramos-netboot".to_string()
    }
}

fn query_lan_interfaces() -> Vec<LanIface> {
    let bin = find_netboot_bin();
    let Ok(out) = Command::new(&bin)
        .args(["detect-interfaces", "--json"])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    serde_json::from_slice(&out.stdout).unwrap_or_default()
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

struct RunningServe {
    stdin: Option<ChildStdin>,
    child: Child,
}

impl RunningServe {
    /// Đóng stdin pipe để `caramos-netboot serve --stop-on-stdin-eof` tự dọn `dnsmasq` và thoát sạch
    /// mà không gây lỗi EPERM hay treo luồng GTK4 main.
    fn stop_async(mut self) {
        drop(self.stdin.take());
        thread::spawn(move || {
            let _ = self.child.wait();
        });
    }
}

fn format_iface_labels(list: &[LanIface]) -> Vec<String> {
    if list.is_empty() {
        vec!["Chưa phát hiện card mạng LAN (hãy cắm dây mạng)".to_string()]
    } else {
        list.iter()
            .map(|i| {
                format!(
                    "{} — {}/{} ({})",
                    i.name,
                    i.ipv4,
                    i.prefix_len,
                    if i.is_wireless { "Wi-Fi" } else { "LAN dây" }
                )
            })
            .collect()
    }
}

fn build_gui(app: &adw::Application) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Cài đặt qua mạng LAN (PXE)")
        .default_width(760)
        .default_height(680)
        .icon_name("caramos-logo")
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "Cài đặt qua mạng LAN (PXE/iPXE)",
        "CaramOS Education · Triển khai phòng máy không cần USB",
    )));
    header.pack_start(&build_caramos_logo_image(22));
    root.append(&header);

    let running_child: Rc<RefCell<Option<RunningServe>>> = Rc::new(RefCell::new(None));
    let selected_iso: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let interfaces = Rc::new(RefCell::new(query_lan_interfaces()));

    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(720)
        .margin_start(24)
        .margin_end(24)
        .margin_top(20)
        .margin_bottom(24)
        .build();
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 16);

    // Hero card
    let hero = gtk4::Box::new(gtk4::Orientation::Horizontal, 16);
    hero.add_css_class("hero-card");
    let bubble = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    bubble.add_css_class("status-bubble");
    bubble.add_css_class("bubble-ok");
    let net_icon = gtk4::Image::from_icon_name("network-wired-symbolic");
    net_icon.set_pixel_size(28);
    net_icon.set_halign(gtk4::Align::Center);
    net_icon.set_valign(gtk4::Align::Center);
    net_icon.set_vexpand(true);
    bubble.append(&net_icon);
    hero.append(&bubble);

    let hero_txt = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    hero_txt.set_hexpand(true);
    hero_txt.append(&text_label(
        "Cài đồng loạt phòng máy qua dây mạng LAN",
        &["hero-title"],
    ));
    hero_txt.append(&text_label(
        "Sử dụng chế độ Proxy-DHCP (không xung đột với router nhà trường) và máy chủ HTTP thuần Rust. Hỗ trợ cả máy cũ (BIOS PXE) và máy mới (UEFI iPXE).",
        &["secondary"],
    ));
    hero.append(&hero_txt);
    body.append(&hero);

    // Section 1: Nguồn ảnh hệ điều hành
    let sec1 = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let num1 = gtk4::Label::new(Some("1"));
    num1.add_css_class("section-number");
    sec1.append(&num1);
    sec1.append(&text_label(
        "Chọn ảnh CaramOS để phát qua LAN",
        &["section-title"],
    ));
    body.append(&sec1);

    let src_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    src_card.add_css_class("hw-card");
    let has_live_sq = is_live_environment() && Path::new(LIVE_SQUASHFS).is_file();
    let use_live_chk =
        gtk4::CheckButton::with_label("Dùng trực tiếp ảnh CaramOS Live đang khởi động từ USB này");
    use_live_chk.set_sensitive(has_live_sq);
    use_live_chk.set_active(has_live_sq);
    src_card.append(&use_live_chk);

    let iso_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let iso_entry = gtk4::Entry::builder()
        .placeholder_text("Đường dẫn tệp CaramOS-*.iso trên máy...")
        .hexpand(true)
        .sensitive(!has_live_sq)
        .build();
    let pick_iso_btn = gtk4::Button::with_label("Chọn tệp ISO...");
    pick_iso_btn.add_css_class("pill-outline");
    pick_iso_btn.set_sensitive(!has_live_sq);
    iso_row.append(&iso_entry);
    iso_row.append(&pick_iso_btn);
    src_card.append(&iso_row);

    {
        let ie = iso_entry.clone();
        let pb = pick_iso_btn.clone();
        use_live_chk.connect_toggled(move |chk| {
            let from_live = chk.is_active();
            ie.set_sensitive(!from_live);
            pb.set_sensitive(!from_live);
        });
    }
    {
        let parent = window.clone();
        let ie = iso_entry.clone();
        let iso_slot = Rc::clone(&selected_iso);
        pick_iso_btn.connect_clicked(move |_| {
            let filter = gtk4::FileFilter::new();
            filter.set_name(Some("Ảnh ISO CaramOS (*.iso)"));
            filter.add_pattern("*.iso");
            let filters = gtk4::gio::ListStore::new::<gtk4::FileFilter>();
            filters.append(&filter);
            let dlg = gtk4::FileDialog::builder()
                .title("Chọn tệp ISO CaramOS")
                .filters(&filters)
                .build();
            let ie2 = ie.clone();
            let iso2 = Rc::clone(&iso_slot);
            dlg.open(Some(&parent), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(path) = file.path() {
                        let s = path.to_string_lossy().to_string();
                        ie2.set_text(&s);
                        *iso2.borrow_mut() = Some(s);
                    }
                }
            });
        });
    }
    body.append(&src_card);

    // Section 2: Card mạng & cấu hình phòng máy
    let sec2 = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let num2 = gtk4::Label::new(Some("2"));
    num2.add_css_class("section-number");
    sec2.append(&num2);
    sec2.append(&text_label(
        "Card mạng LAN & Tùy chọn phòng máy",
        &["section-title"],
    ));
    body.append(&sec2);

    let cfg_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    cfg_card.add_css_class("hw-card");

    let iface_labels = format_iface_labels(&interfaces.borrow());
    let iface_strs: Vec<&str> = iface_labels.iter().map(String::as_str).collect();
    let iface_dropdown = gtk4::DropDown::from_strings(&iface_strs);
    iface_dropdown.set_hexpand(true);
    let refresh_iface_btn = gtk4::Button::with_label("Làm mới");
    refresh_iface_btn.set_tooltip_text(Some("Quét lại card mạng LAN vừa cắm vào máy"));
    {
        let ifaces_ref = Rc::clone(&interfaces);
        let dd_ref = iface_dropdown.clone();
        let toast_ref = toast_overlay.clone();
        refresh_iface_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let (tx, rx) = async_channel::bounded::<Vec<LanIface>>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(query_lan_interfaces());
            });
            let ifaces_async = Rc::clone(&ifaces_ref);
            let dd_async = dd_ref.clone();
            let toast_async = toast_ref.clone();
            let btn_async = btn.clone();
            glib::spawn_future_local(async move {
                if let Ok(fresh) = rx.recv().await {
                    let count = fresh.len();
                    let labels = format_iface_labels(&fresh);
                    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
                    dd_async.set_model(Some(&gtk4::StringList::new(&refs)));
                    dd_async.set_selected(0);
                    *ifaces_async.borrow_mut() = fresh;
                    toast_async.add_toast(adw::Toast::new(&if count == 0 {
                        "Chưa phát hiện card mạng LAN IPv4.".to_string()
                    } else {
                        format!("Đã tìm thấy {} card mạng sẵn sàng.", count)
                    }));
                }
                btn_async.set_sensitive(true);
            });
        });
    }
    let iface_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    iface_row.append(&iface_dropdown);
    iface_row.append(&refresh_iface_btn);
    cfg_card.append(&text_label("Card mạng phát PXE:", &["row-title"]));
    cfg_card.append(&iface_row);

    let prefix_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    prefix_row.append(&text_label("Tiền tố tên máy học sinh:", &["row-title"]));
    let prefix_entry = gtk4::Entry::builder()
        .text("phongmay-")
        .hexpand(true)
        .build();
    prefix_row.append(&prefix_entry);
    cfg_card.append(&prefix_row);

    let autofreeze_chk = gtk4::CheckButton::with_label(
        "Gợi ý bật sẵn chế độ Đóng băng ổ đĩa cho máy học sinh sau khi cài đặt",
    );
    cfg_card.append(&autofreeze_chk);
    body.append(&cfg_card);

    // Section 3: Hướng dẫn thao tác trên máy học sinh & Nhật ký trực tiếp
    let guide_card = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    guide_card.add_css_class("hw-card");
    guide_card.append(&text_label(
        "Thao tác trên từng máy học sinh (cắm chung switch/router LAN):",
        &["card-title"],
    ));
    guide_card.append(&text_label(
        "1. Bật nguồn máy học sinh và nhấn phím Boot Menu (thường là F12, F8, F11 hoặc Esc).\n\
         2. Chọn mục Network Boot / PXE IPv4 (UEFI hoặc Legacy đều được hỗ trợ).\n\
         3. Máy tự tải CaramOS qua mạng LAN Gigabit trong ~20–40 giây và mở trình cài đặt mà không cần USB.",
        &["secondary"],
    ));
    body.append(&guide_card);

    let log_buf = gtk4::TextBuffer::new(None);
    let log_view = gtk4::TextView::with_buffer(&log_buf);
    log_view.set_editable(false);
    log_view.set_monospace(true);
    log_view.set_wrap_mode(gtk4::WrapMode::WordChar);
    let log_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(150)
        .child(&log_view)
        .build();
    body.append(&log_scroll);

    clamp.set_child(Some(&body));
    scroll.set_child(Some(&clamp));
    root.append(&scroll);

    // Sticky Footer
    let footer = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    footer.add_css_class("install-bar");
    let status_lbl = text_label("Trạng thái: Chưa phát", &["bar-total"]);
    status_lbl.set_hexpand(true);
    footer.append(&status_lbl);

    let stop_btn = gtk4::Button::with_label("Dừng phát LAN");
    stop_btn.add_css_class("destructive-action");
    stop_btn.set_sensitive(false);
    footer.append(&stop_btn);

    let start_btn = gtk4::Button::with_label("Bắt đầu phát cài qua LAN");
    start_btn.add_css_class("pill");
    start_btn.add_css_class("suggested-action");
    footer.append(&start_btn);
    root.append(&footer);

    // Start button handler
    {
        let child_slot = Rc::clone(&running_child);
        let ifaces_ref = Rc::clone(&interfaces);
        let iso_e = iso_entry.clone();
        let live_c = use_live_chk.clone();
        let dd = iface_dropdown.clone();
        let pe = prefix_entry.clone();
        let af = autofreeze_chk.clone();
        let lb = log_buf.clone();
        let sl = status_lbl.clone();
        let st_btn = stop_btn.clone();
        let toast = toast_overlay.clone();

        start_btn.connect_clicked(move |btn| {
            let from_live = live_c.is_active();
            let iso_text = iso_e.text().trim().to_string();
            if !from_live && iso_text.is_empty() {
                toast.add_toast(adw::Toast::new("Hãy chọn tệp ISO CaramOS trước khi phát."));
                return;
            }
            let selected_idx = dd.selected() as usize;
            let iface_name = ifaces_ref
                .borrow()
                .get(selected_idx)
                .map(|i| i.name.clone());
            let Some(iface) = iface_name else {
                toast.add_toast(adw::Toast::new(
                    "Chưa có card mạng LAN IPv4 đang hoạt động.",
                ));
                return;
            };

            let mut cmd_args: Vec<String> = vec![
                find_netboot_bin(),
                "serve".to_string(),
                "--iface".to_string(),
                iface.clone(),
                "--lab-prefix".to_string(),
                pe.text().trim().to_string(),
            ];
            if from_live {
                cmd_args.push("--from-live".to_string());
            } else {
                cmd_args.push("--iso".to_string());
                cmd_args.push(iso_text);
            }
            if af.is_active() {
                cmd_args.push("--auto-freeze".to_string());
            }
            cmd_args.push("--stop-on-stdin-eof".to_string());

            let spawn_res = Command::new("pkexec")
                .args(&cmd_args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();
            match spawn_res {
                Ok(mut child) => {
                    lb.set_text("");
                    let (tx, rx) = async_channel::unbounded::<String>();
                    if let Some(stdout) = child.stdout.take() {
                        let tx1 = tx.clone();
                        thread::spawn(move || {
                            let reader = BufReader::new(stdout);
                            for line in reader.lines().map_while(Result::ok) {
                                let _ = tx1.send_blocking(line);
                            }
                        });
                    }
                    if let Some(stderr) = child.stderr.take() {
                        let tx2 = tx.clone();
                        thread::spawn(move || {
                            let reader = BufReader::new(stderr);
                            for line in reader.lines().map_while(Result::ok) {
                                let _ = tx2.send_blocking(line);
                            }
                        });
                    }
                    drop(tx);
                    let stdin_pipe = child.stdin.take();
                    *child_slot.borrow_mut() = Some(RunningServe {
                        stdin: stdin_pipe,
                        child,
                    });
                    btn.set_sensitive(false);
                    st_btn.set_sensitive(true);
                    sl.set_text(&format!("Đang phát LAN PXE trên {}...", iface));

                    let lb_async = lb.clone();
                    let sl_async = sl.clone();
                    let start_async = btn.clone();
                    let stop_async = st_btn.clone();
                    let slot_async = Rc::clone(&child_slot);
                    glib::spawn_future_local(async move {
                        while let Ok(line) = rx.recv().await {
                            let mut end = lb_async.end_iter();
                            lb_async.insert(&mut end, &format!("{}\n", line));
                        }
                        if let Some(running) = slot_async.borrow_mut().take() {
                            running.stop_async();
                        }
                        start_async.set_sensitive(true);
                        stop_async.set_sensitive(false);
                        sl_async.set_text("Trạng thái: Đã dừng phát LAN");
                    });
                }
                Err(e) => {
                    toast.add_toast(adw::Toast::new(&format!(
                        "Không khởi chạy được pkexec: {}",
                        e
                    )));
                }
            }
        });
    }

    // Stop button handler
    {
        let child_slot = Rc::clone(&running_child);
        let sl = status_lbl.clone();
        let sb = start_btn.clone();
        stop_btn.connect_clicked(move |btn| {
            if let Some(running) = child_slot.borrow_mut().take() {
                running.stop_async();
            }
            btn.set_sensitive(false);
            sb.set_sensitive(true);
            sl.set_text("Trạng thái: Đang dừng máy chủ LAN...");
        });
    }

    // Cleanup on window close
    {
        let child_slot = Rc::clone(&running_child);
        window.connect_close_request(move |_| {
            if let Some(running) = child_slot.borrow_mut().take() {
                running.stop_async();
            }
            glib::Propagation::Proceed
        });
    }

    toast_overlay.set_child(Some(&root));
    window.set_content(Some(&toast_overlay));
    window.present();
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "caramos-netboot-gui {} — Giao diện phát cài đặt CaramOS qua mạng LAN (PXE/iPXE)",
            env!("CARGO_PKG_VERSION")
        );
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("caramos-netboot-gui {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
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
    if app.run_with_args(&["caramos-netboot-gui"]) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
