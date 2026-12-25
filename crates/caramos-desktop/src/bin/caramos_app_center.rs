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

//! App Center CaramOS — giao diện cuộn 1 trang chuẩn `app-center.webp` của CaramOS gốc:
//! thanh tiêu đề xanh rừng `#1f4f32`, thẻ chào mừng, 6 nhóm đánh số (1..6) với lưới thẻ 3 cột
//! hiển thị trực tiếp ưu điểm (`✓`) / lưu ý (`−`), mục `Xem thêm ▸`, tìm kiếm tiếng Việt không dấu,
//! mở tài liệu văn phòng (`--open-document`), liên kết sâu `caramos-app://install/...` và thanh cài đặt cố định.

use caramos_desktop::deb_pkg::{
    format_kib_human, inspect_deb_file, is_protected_system_package, list_installed_packages,
    preview_apt_autoremove, sanitize_apt_search_query, search_apt_repository,
    simulate_deb_install_with_relation, stage_deb_for_pkexec, AptSearchResult, AutoremovePreview,
    DebInstallRelation, DebPackageInfo, DebSimulationResult, InstalledPkgInfo, PkgSource,
};
use caramos_desktop::{
    apply_gtk_renderer_guard, build_caramos_logo_image, detect_installed_catalog_ids,
    download_direct_deb_to_tmp, download_github_deb_to_tmp, fetch_flathub_app_meta,
    find_catalog_app_by_flathub_id, format_size_mb, install_caramos_css, install_flatpak_app,
    install_github_appimage, invoke_self_pkexec, invoke_self_pkexec_batch, is_flatpak_installed,
    is_live_environment, launch_caramos_help_bug, matches_vietnamese_query, open_external_url,
    parse_install_link, remove_flatpak_app, remove_github_appimage, run_privileged_apt_autoremove,
    run_privileged_apt_batch, run_privileged_apt_fix_broken, run_privileged_apt_install,
    run_privileged_apt_remove, run_privileged_deb_install, snapshot_installed_debs,
    split_batch_args, AppCategory, AppEntry, CaramDesktopError, FlathubAppMeta, InstallSource,
    StepSelectionMode, CARAMOS_APP_CATALOG, CARAMOS_LINK_PREFIX, VNLF_APPS_URL,
};
use gtk4::{gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::thread;

const APP_ID: &str = "org.caramos.AppCenter";
const FLATHUB_REPO_URL: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";

const SKIP_DOC_HANDLERS: &[&str] = &[
    "caramos-open-document.desktop",
    "caramos-app-center.desktop",
    "nemo.desktop",
    "org.gnome.Nautilus.desktop",
    "org.gnome.FileRoller.desktop",
    "file-roller.desktop",
    "engrampa.desktop",
    "org.kde.ark.desktop",
];

type WorkerJob = Box<dyn FnOnce(async_channel::Sender<WorkerEvent>) + Send>;
type WorkerLauncher = Rc<dyn Fn(&str, WorkerJob)>;
type RebuildSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlatpakStatus {
    Ready,
    MissingFlathubRemote,
    MissingBinary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkerActionKind {
    Install,
    Remove,
    OpenWebsite,
}

#[derive(Debug)]
enum WorkerEvent {
    Progress {
        fraction: f64,
        headline: String,
        log_line: String,
    },
    Finished {
        action: WorkerActionKind,
        succeeded: Vec<String>,
        failed: Vec<(String, String)>,
        installed_after: HashSet<String>,
        flatpak_status_after: FlatpakStatus,
    },
}

#[derive(Debug)]
enum LinkLookupResult {
    Ready {
        app_id: String,
        title: String,
        summary: String,
        developer: String,
        licence: String,
        homepage: Option<String>,
        already_installed: bool,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone)]
struct PendingDocPrompt {
    files: Vec<gio::File>,
    file_names: Vec<String>,
    kind_label: &'static str,
}

struct AppState {
    installed_ids: HashSet<String>,
    selected_ids: BTreeSet<String>,
    expanded_categories: HashSet<AppCategory>,
    flatpak_status: FlatpakStatus,
    search_query: String,
    is_busy: bool,
    hold_guard: Option<gio::ApplicationHoldGuard>,
    last_worker_log: String,
}

impl AppState {
    fn new() -> Self {
        Self {
            installed_ids: HashSet::new(),
            selected_ids: BTreeSet::new(),
            expanded_categories: HashSet::new(),
            flatpak_status: FlatpakStatus::Ready,
            search_query: String::new(),
            is_busy: false,
            hold_guard: None,
            last_worker_log: String::new(),
        }
    }

    fn apply_initial_scan(&mut self, installed: HashSet<String>, fp_status: FlatpakStatus) {
        self.installed_ids = installed;
        self.flatpak_status = fp_status;
        self.selected_ids.clear();

        let office_already_installed = CARAMOS_APP_CATALOG
            .iter()
            .any(|e| e.category == AppCategory::Office && self.installed_ids.contains(e.id));

        for entry in CARAMOS_APP_CATALOG {
            if entry.category == AppCategory::Office && office_already_installed {
                continue;
            }
            if entry.default_selected
                && !entry.is_preinstalled()
                && !self.installed_ids.contains(entry.id)
            {
                self.selected_ids.insert(entry.id.to_string());
            }
        }
    }

    fn selected_entries(&self) -> Vec<&'static AppEntry> {
        CARAMOS_APP_CATALOG
            .iter()
            .filter(|e| {
                self.selected_ids.contains(e.id)
                    && !self.installed_ids.contains(e.id)
                    && !e.is_preinstalled()
            })
            .collect()
    }
}

fn detect_flatpak_status() -> FlatpakStatus {
    let has_bin = Path::new("/usr/bin/flatpak").is_file()
        || Command::new("flatpak")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
    if !has_bin {
        return FlatpakStatus::MissingBinary;
    }

    let has_flathub = Command::new("flatpak")
        .args(["remotes", "--columns=name"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map(|o| {
            o.status.success()
                && String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .any(|line| line.trim().eq_ignore_ascii_case("flathub"))
        })
        .unwrap_or(false);

    if has_flathub {
        FlatpakStatus::Ready
    } else {
        FlatpakStatus::MissingFlathubRemote
    }
}

fn add_user_flathub_remote() -> Result<(), String> {
    let out = Command::new("flatpak")
        .args([
            "remote-add",
            "--if-not-exists",
            "--user",
            "flathub",
            FLATHUB_REPO_URL,
        ])
        .output()
        .map_err(|e| format!("Không gọi được lệnh flatpak: {}", e))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn guess_file_mime(file: &gio::File) -> String {
    if let Ok(info) = file.query_info(
        "standard::content-type,standard::fast-content-type",
        gio::FileQueryInfoFlags::NONE,
        gio::Cancellable::NONE,
    ) {
        if let Some(ct) = info.content_type() {
            if !ct.is_empty() && ct != "application/octet-stream" && ct != "application/zip" {
                return ct.to_string();
            }
        }
    }
    let name = file
        .basename()
        .map(|b| b.to_string_lossy().to_string())
        .unwrap_or_else(|| file.uri().to_string());
    let (guessed, _) = gio::content_type_guess(Some(&name), &[]);
    guessed.to_string()
}

fn classify_office_kind(mimes: &[String]) -> &'static str {
    for m in mimes {
        let low = m.to_ascii_lowercase();
        if low.contains("spreadsheet") || low.contains("excel") || low.ends_with("csv") {
            return "bảng tính (Excel / Calc)";
        }
        if low.contains("presentation") || low.contains("powerpoint") {
            return "bài trình chiếu (PowerPoint / Impress)";
        }
    }
    "văn bản (Word / Writer)"
}

fn is_valid_office_handler(app: &gio::AppInfo) -> bool {
    let Some(id) = app.id() else {
        return true;
    };
    !SKIP_DOC_HANDLERS
        .iter()
        .any(|skip| id.as_str().eq_ignore_ascii_case(skip))
}

/// Thử mở tài liệu bằng bộ văn phòng đã cài trên máy; trả về `None` nếu đã mở thành công,
/// hoặc `Some(PendingDocPrompt)` nếu máy chưa có bộ văn phòng nào để mở.
fn try_open_documents_or_prompt(
    cmdline: &gio::ApplicationCommandLine,
    raw_args: &[String],
) -> Option<PendingDocPrompt> {
    let mut left_files = Vec::new();
    let mut left_names = Vec::new();
    let mut left_mimes = Vec::new();

    for raw in raw_args {
        let file = cmdline.create_file_for_arg(raw);
        let mime = guess_file_mime(&file);
        let candidates = gio::AppInfo::recommended_for_type(&mime);
        let chosen = candidates.into_iter().find(is_valid_office_handler);

        let launched = chosen
            .and_then(|app| {
                app.launch(std::slice::from_ref(&file), gio::AppLaunchContext::NONE)
                    .ok()
            })
            .is_some();

        if !launched {
            let display = file
                .basename()
                .map(|b| b.to_string_lossy().to_string())
                .unwrap_or_else(|| raw.clone());
            left_files.push(file);
            left_names.push(display);
            left_mimes.push(mime);
        }
    }

    if left_files.is_empty() {
        None
    } else {
        Some(PendingDocPrompt {
            files: left_files,
            file_names: left_names,
            kind_label: classify_office_kind(&left_mimes),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PkgFilterMode {
    UserInstalled,
    FlatpakOnly,
    AllAptManual,
    DebianRepoSearch,
}

fn is_deb_path_arg(arg: &str) -> bool {
    let low = arg.trim().to_ascii_lowercase();
    low.ends_with(".deb")
}

fn parse_deb_path_from_arg(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("file://") {
        let gfile = gio::File::for_uri(trimmed);
        return gfile.path();
    }
    Some(PathBuf::from(trimmed))
}

fn launch_installed_desktop_id(desktop_id: &str) -> bool {
    if let Some(info) = gio::DesktopAppInfo::new(desktop_id) {
        return info.launch(&[], gio::AppLaunchContext::NONE).is_ok();
    }
    false
}

fn main() -> ExitCode {
    apply_gtk_renderer_guard();
    let args: Vec<String> = env::args().collect();

    if args.get(1).map(String::as_str) == Some("--pkexec-install") {
        let targets: Vec<String> = args.into_iter().skip(2).collect();
        return match run_privileged_apt_install(&targets) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}", e);
                ExitCode::FAILURE
            }
        };
    }
    if args.get(1).map(String::as_str) == Some("--pkexec-install-deb") {
        let mode = args.get(2).map(String::as_str).unwrap_or("install");
        let deb_path = args.get(3).map(String::as_str).unwrap_or("");
        return match run_privileged_deb_install(mode, deb_path) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}", e);
                ExitCode::FAILURE
            }
        };
    }
    if args.get(1).map(String::as_str) == Some("--pkexec-install-batch") {
        let raw_args: Vec<String> = args.into_iter().skip(2).collect();
        let groups = split_batch_args(&raw_args);
        return match run_privileged_apt_batch(&groups) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}", e);
                ExitCode::FAILURE
            }
        };
    }
    if args.get(1).map(String::as_str) == Some("--pkexec-remove") {
        let pkgs: Vec<String> = args.into_iter().skip(2).collect();
        return match run_privileged_apt_remove(&pkgs) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}", e);
                ExitCode::FAILURE
            }
        };
    }
    if args.get(1).map(String::as_str) == Some("--pkexec-autoremove") {
        return match run_privileged_apt_autoremove() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}", e);
                ExitCode::FAILURE
            }
        };
    }
    if args.get(1).map(String::as_str) == Some("--pkexec-fix-broken") {
        return match run_privileged_apt_fix_broken() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{}", e);
                ExitCode::FAILURE
            }
        };
    }
    if matches!(args.get(1).map(String::as_str), Some("--help") | Some("-h")) {
        println!(
            "caramos-app-center [--first-boot] [--install-deb TỆP.deb] [--packages] [--open-document TỆP...] [caramos-app://install/ID]"
        );
        return ExitCode::SUCCESS;
    }

    if args.iter().any(|a| a == "--first-boot") {
        if is_live_environment() {
            return ExitCode::SUCCESS;
        }
        if let Some(home) = env::var_os("HOME") {
            let marker = PathBuf::from(home).join(".config/caramos/app-center-first-boot-done");
            if marker.exists() {
                return ExitCode::SUCCESS;
            }
            if let Some(parent) = marker.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&marker, b"1\n");
        }
    }

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN | gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();

    let (link_tx, link_rx) = async_channel::unbounded::<String>();
    let (doc_tx, doc_rx) = async_channel::unbounded::<PendingDocPrompt>();
    let (deb_tx, deb_rx) = async_channel::unbounded::<PathBuf>();
    let (pkg_tab_tx, pkg_tab_rx) = async_channel::unbounded::<()>();
    let link_rx_slot = Rc::new(RefCell::new(Some(link_rx)));
    let doc_rx_slot = Rc::new(RefCell::new(Some(doc_rx)));
    let deb_rx_slot = Rc::new(RefCell::new(Some(deb_rx)));
    let pkg_tab_rx_slot = Rc::new(RefCell::new(Some(pkg_tab_rx)));
    let window_built = Rc::new(Cell::new(false));

    {
        let link_tx_open = link_tx.clone();
        let deb_tx_open = deb_tx.clone();
        app.connect_open(move |application, files, _hint| {
            for file in files {
                let uri = file.uri().to_string();
                if uri.starts_with(CARAMOS_LINK_PREFIX) {
                    let _ = link_tx_open.send_blocking(uri);
                } else if let Some(path) = file.path() {
                    if path
                        .extension()
                        .and_then(|e| e.to_str())
                        .is_some_and(|e| e.eq_ignore_ascii_case("deb"))
                    {
                        let _ = deb_tx_open.send_blocking(path);
                    }
                }
            }
            application.activate();
        });
    }

    {
        let link_tx_cmd = link_tx.clone();
        let doc_tx_cmd = doc_tx.clone();
        let deb_tx_cmd = deb_tx.clone();
        let pkg_tab_tx_cmd = pkg_tab_tx.clone();
        app.connect_command_line(move |application, cmdline| {
            let cli_args: Vec<String> = cmdline
                .arguments()
                .into_iter()
                .skip(1)
                .map(|a| a.to_string_lossy().to_string())
                .collect();

            let mut idx = 0usize;
            while let Some(arg) = cli_args.get(idx) {
                if arg == "--open-document" {
                    let file_args: Vec<String> = cli_args
                        .iter()
                        .skip(idx.saturating_add(1))
                        .cloned()
                        .collect();
                    if file_args.is_empty() {
                        return 0;
                    }
                    match try_open_documents_or_prompt(cmdline, &file_args) {
                        None => return 0,
                        Some(prompt) => {
                            let _ = doc_tx_cmd.send_blocking(prompt);
                        }
                    }
                    break;
                } else if arg == "--install-deb" {
                    if let Some(raw_path) = cli_args.get(idx.saturating_add(1)) {
                        let resolved = cmdline
                            .create_file_for_arg(raw_path)
                            .path()
                            .or_else(|| parse_deb_path_from_arg(raw_path));
                        if let Some(p) = resolved {
                            let _ = deb_tx_cmd.send_blocking(p);
                        }
                        idx = idx.saturating_add(2);
                        continue;
                    }
                } else if arg == "--packages" {
                    let _ = pkg_tab_tx_cmd.send_blocking(());
                } else if arg.starts_with(CARAMOS_LINK_PREFIX) {
                    let _ = link_tx_cmd.send_blocking(arg.clone());
                } else if !arg.starts_with("--") && is_deb_path_arg(arg) {
                    let resolved = cmdline
                        .create_file_for_arg(arg)
                        .path()
                        .or_else(|| parse_deb_path_from_arg(arg));
                    if let Some(p) = resolved {
                        let _ = deb_tx_cmd.send_blocking(p);
                    }
                }
                idx = idx.saturating_add(1);
            }

            application.activate();
            0
        });
    }

    app.connect_activate(move |application| {
        if window_built.get() {
            if let Some(win) = application.active_window() {
                win.set_visible(true);
                win.present();
            }
            return;
        }
        window_built.set(true);
        install_caramos_css();
        if let (Some(rx), Some(d_rx), Some(deb_r), Some(pt_r)) = (
            link_rx_slot.borrow_mut().take(),
            doc_rx_slot.borrow_mut().take(),
            deb_rx_slot.borrow_mut().take(),
            pkg_tab_rx_slot.borrow_mut().take(),
        ) {
            build_main_window(application, rx, d_rx, deb_r, pt_r, deb_tx.clone());
        }
    });

    let forwarded_args: Vec<String> = args
        .iter()
        .enumerate()
        .filter(|(idx, a)| *idx == 0 || *a != "--first-boot")
        .map(|(_, a)| a.clone())
        .collect();
    if app.run_with_args(&forwarded_args) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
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

fn badge(text: &str, extra_class: &str) -> gtk4::Label {
    let lbl = gtk4::Label::new(Some(text));
    lbl.add_css_class("badge");
    lbl.add_css_class(extra_class);
    lbl.set_valign(gtk4::Align::Center);
    lbl
}

fn bullet_line(mark: &str, mark_class: &str, body: &str, dim: bool) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let m = gtk4::Label::new(Some(mark));
    m.add_css_class(mark_class);
    m.set_valign(gtk4::Align::Start);
    row.append(&m);

    let mut classes = vec!["pro-line"];
    if dim {
        classes.push("dim-label");
    }
    let lbl = text_label(body, &classes);
    lbl.set_hexpand(true);
    row.append(&lbl);
    row
}

fn build_three_col_flow() -> gtk4::FlowBox {
    let flow = gtk4::FlowBox::new();
    flow.set_selection_mode(gtk4::SelectionMode::None);
    flow.set_max_children_per_line(3);
    flow.set_min_children_per_line(1);
    flow.set_homogeneous(true);
    flow.set_row_spacing(12);
    flow.set_column_spacing(12);
    flow
}

fn show_open_document_dialog(window: &adw::ApplicationWindow, prompt: PendingDocPrompt) {
    let joined = prompt.file_names.join(", ");
    let body = format!(
        "Tệp \"{}\" là {}. Máy chưa cài bộ ứng dụng văn phòng nào để mở.\n\n\
         Ngay ở mục 1 bên dưới, bạn có thể chọn ONLYOFFICE (khuyên dùng cho .docx/.xlsx/.pptx), \
         WPS Office hoặc LibreOffice rồi bấm nút Cài ở góc dưới.",
        joined, prompt.kind_label
    );
    let dlg = adw::MessageDialog::new(
        Some(window),
        Some("Chọn bộ ứng dụng văn phòng để mở tệp"),
        Some(&body),
    );
    dlg.add_response("other", "Mở bằng ứng dụng khác...");
    dlg.add_response("choose", "Chọn bộ văn phòng ngay");
    dlg.set_response_appearance("choose", adw::ResponseAppearance::Suggested);
    dlg.set_default_response(Some("choose"));
    dlg.set_close_response("choose");

    let win_other = window.clone();
    let files = prompt.files;
    dlg.connect_response(None, move |_, resp| {
        if resp == "other" {
            show_other_app_chooser(&win_other, &files);
        }
    });
    dlg.present();
}

fn show_other_app_chooser(parent: &adw::ApplicationWindow, files: &[gio::File]) {
    let apps: Vec<gio::AppInfo> = gio::AppInfo::all()
        .into_iter()
        .filter(|a| a.should_show() && is_valid_office_handler(a))
        .collect();

    let dlg = adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("Chọn ứng dụng để mở")
        .default_width(440)
        .default_height(460)
        .build();

    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    vbox.append(&adw::HeaderBar::new());

    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .margin_start(16)
        .margin_end(16)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let list = gtk4::ListBox::new();
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk4::SelectionMode::Single);

    for app in &apps {
        let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        let icon = match app.icon() {
            Some(gicon) => gtk4::Image::from_gicon(&gicon),
            None => gtk4::Image::from_icon_name("application-x-executable"),
        };
        icon.set_pixel_size(24);
        row_box.append(&icon);
        row_box.append(&text_label(&app.display_name(), &["row-title"]));
        let row = gtk4::ListBoxRow::new();
        row.add_css_class("app-row");
        row.set_child(Some(&row_box));
        list.append(&row);
    }
    scroll.set_child(Some(&list));
    vbox.append(&scroll);

    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    bar.add_css_class("install-bar");
    let cancel = gtk4::Button::with_label("Hủy");
    cancel.add_css_class("pill-outline");
    let open_btn = gtk4::Button::with_label("Mở");
    open_btn.add_css_class("pill");
    open_btn.add_css_class("suggested-action");
    open_btn.set_sensitive(false);
    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bar.append(&spacer);
    bar.append(&cancel);
    bar.append(&open_btn);
    vbox.append(&bar);

    {
        let open_c = open_btn.clone();
        list.connect_row_selected(move |_, row| {
            open_c.set_sensitive(row.is_some());
        });
    }
    {
        let dlg_c = dlg.clone();
        cancel.connect_clicked(move |_| dlg_c.close());
    }
    {
        let dlg_o = dlg.clone();
        let list_o = list.clone();
        let files_vec: Vec<gio::File> = files.to_vec();
        open_btn.connect_clicked(move |_| {
            if let Some(row) = list_o.selected_row() {
                if let Ok(idx) = usize::try_from(row.index()) {
                    if let Some(chosen) = apps.get(idx) {
                        let _ = chosen.launch(&files_vec, gio::AppLaunchContext::NONE);
                        dlg_o.close();
                    }
                }
            }
        });
    }

    dlg.set_content(Some(&vbox));
    dlg.present();
}

fn build_main_window(
    app: &adw::Application,
    link_rx: async_channel::Receiver<String>,
    doc_rx: async_channel::Receiver<PendingDocPrompt>,
    deb_rx: async_channel::Receiver<PathBuf>,
    pkg_tab_rx: async_channel::Receiver<()>,
    deb_tx: async_channel::Sender<PathBuf>,
) {
    let state = Rc::new(RefCell::new(AppState::new()));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("App Center & Quản lý gói CaramOS")
        .default_width(980)
        .default_height(740)
        .icon_name("caramos-logo")
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let header = adw::HeaderBar::new();
    header.pack_start(&build_caramos_logo_image(24));

    let hdr_tabs = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let tab_discover_btn = gtk4::ToggleButton::with_label("Khám phá");
    tab_discover_btn.add_css_class("caramos-hdr-tab");
    tab_discover_btn.set_active(true);
    let tab_packages_btn = gtk4::ToggleButton::with_label("Quản lý gói");
    tab_packages_btn.add_css_class("caramos-hdr-tab");
    tab_packages_btn.set_group(Some(&tab_discover_btn));
    hdr_tabs.append(&tab_discover_btn);
    hdr_tabs.append(&tab_packages_btn);
    header.set_title_widget(Some(&hdr_tabs));

    let header_deb_btn = gtk4::Button::with_label("Cài tệp .deb");
    header_deb_btn.add_css_class("flat");
    header_deb_btn.set_tooltip_text(Some("Chọn tệp cài đặt Debian (.deb) từ máy tính"));
    let header_later_btn = gtk4::Button::with_label("Để sau");
    header_later_btn.add_css_class("flat");
    header.pack_end(&header_later_btn);
    header.pack_end(&header_deb_btn);
    root_vbox.append(&header);

    let main_stack = gtk4::Stack::new();
    main_stack.set_vexpand(true);
    main_stack.set_transition_type(gtk4::StackTransitionType::Crossfade);

    // Trang 1: Đang kiểm tra ứng dụng đã cài
    let loading_box = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    loading_box.set_valign(gtk4::Align::Center);
    loading_box.set_halign(gtk4::Align::Center);
    let loading_spinner = gtk4::Spinner::new();
    loading_spinner.set_size_request(38, 38);
    loading_spinner.start();
    loading_box.append(&loading_spinner);
    loading_box.append(&text_label(
        "Đang kiểm tra các ứng dụng đã có trên máy...",
        &["dim-label"],
    ));
    main_stack.add_named(&loading_box, Some("loading"));

    // Trang 2: Giao diện chính 1 trang cuộn (chuẩn `app-center.webp`)
    let browse_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    browse_vbox.add_css_class("welcome-surface");
    let browse_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let browse_clamp = adw::Clamp::builder()
        .maximum_size(960)
        .margin_start(20)
        .margin_end(20)
        .margin_top(20)
        .margin_bottom(28)
        .build();
    let browse_inner = gtk4::Box::new(gtk4::Orientation::Vertical, 18);

    // Thẻ chào mừng
    let hero = gtk4::Box::new(gtk4::Orientation::Horizontal, 18);
    hero.add_css_class("hero-card");
    hero.append(&build_caramos_logo_image(56));
    let hero_texts = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    hero_texts.set_hexpand(true);
    hero_texts.append(&text_label("Chào mừng đến với CaramOS", &["hero-title"]));
    hero_texts.append(&text_label(
        "Đánh dấu các phần mềm bạn cần dùng hằng ngày rồi bấm nút Cài một lần ở dưới. \
         CaramOS tự tải từ kho chính thức và chỉ hỏi mật khẩu quản trị đúng một lần.",
        &["hero-subtitle", "dim-label"],
    ));
    let search_entry = gtk4::SearchEntry::new();
    search_entry.set_placeholder_text(Some(
        "Tìm nhanh ứng dụng (hỗ trợ cả tiếng Việt không dấu: coc coc, van phong, zalo, scratch...)",
    ));
    search_entry.set_margin_top(6);
    hero_texts.append(&search_entry);
    hero.append(&hero_texts);
    browse_inner.append(&hero);

    // Cảnh báo ngoại tuyến (vẫn cho phép xem danh mục & gỡ ứng dụng đã cài)
    let offline_banner = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    offline_banner.add_css_class("hw-card");
    offline_banner.add_css_class("hero-card-warning");
    offline_banner.set_visible(false);
    offline_banner.append(&gtk4::Image::from_icon_name("network-offline-symbolic"));
    offline_banner.append(&text_label(
        "Máy chưa kết nối Internet. Hãy kết nối Wi-Fi hoặc dây mạng trước khi bấm Cài ứng dụng.",
        &["secondary"],
    ));
    browse_inner.append(&offline_banner);

    // Khung tự động hiện khi chưa có Flatpak hoặc chưa bật Flathub
    let flatpak_banner = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    flatpak_banner.add_css_class("hw-card");
    flatpak_banner.set_visible(false);
    let fp_text_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    fp_text_vbox.set_hexpand(true);
    let fp_title_lbl = text_label("Chưa kích hoạt kho ứng dụng Flathub", &["row-title"]);
    let fp_desc_lbl = text_label(
        "CaramOS sẽ tự động bật Flathub ngay khi bạn bấm Cài ứng dụng, hoặc bạn có thể bật trước tại đây.",
        &["dim-label", "secondary"],
    );
    fp_text_vbox.append(&fp_title_lbl);
    fp_text_vbox.append(&fp_desc_lbl);
    let fp_setup_btn = gtk4::Button::with_label("Bật Flathub ngay");
    fp_setup_btn.add_css_class("pill-outline");
    fp_setup_btn.set_valign(gtk4::Align::Center);
    flatpak_banner.append(&fp_text_vbox);
    flatpak_banner.append(&fp_setup_btn);
    browse_inner.append(&flatpak_banner);

    // Vùng chứa thẻ gợi ý Hành chính – Văn phòng VN 1 chạm
    let vn_admin_card = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    vn_admin_card.add_css_class("hw-card");
    let vn_admin_txt = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    vn_admin_txt.set_hexpand(true);
    vn_admin_txt.append(&text_label(
        "Gói Hành chính – Văn phòng Việt Nam (1 chạm)",
        &["row-title"],
    ));
    vn_admin_txt.append(&text_label(
        "Tự chọn Chữ ký số & USB Token VN (pcscd/OpenSC PKCS#11 + cấu hình Firefox ESR), Phông chữ Microsoft chuẩn và LibreOffice (nếu chưa có bộ văn phòng).",
        &["dim-label", "secondary"],
    ));
    let vn_admin_btn = gtk4::Button::with_label("Chọn gói Hành chính VN");
    vn_admin_btn.add_css_class("pill-outline");
    vn_admin_btn.set_valign(gtk4::Align::Center);
    vn_admin_card.append(&vn_admin_txt);
    vn_admin_card.append(&vn_admin_btn);
    browse_inner.append(&vn_admin_card);

    // Vùng chứa toàn bộ 6 nhóm ứng dụng trên 1 trang
    let sections_box = gtk4::Box::new(gtk4::Orientation::Vertical, 22);
    browse_inner.append(&sections_box);

    // Thanh mở kho ứng dụng web VNLF
    let more_btn = gtk4::Button::new();
    more_btn.add_css_class("flat");
    more_btn.add_css_class("more-apps-bar");
    let more_hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let more_lbl = text_label(
        "Cần ứng dụng khác? Duyệt thêm hàng nghìn phần mềm Linux trên apps.vietnamlinuxfamily.net",
        &["row-title", "secondary"],
    );
    more_lbl.set_hexpand(true);
    more_hbox.append(&more_lbl);
    more_hbox.append(&gtk4::Image::from_icon_name("adw-external-link-symbolic"));
    more_btn.set_child(Some(&more_hbox));
    more_btn.connect_clicked(|_| open_external_url(VNLF_APPS_URL));
    browse_inner.append(&more_btn);

    browse_clamp.set_child(Some(&browse_inner));
    browse_scroll.set_child(Some(&browse_clamp));
    browse_vbox.append(&browse_scroll);

    // Thanh cài đặt cố định ở đáy
    let footer_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    footer_bar.add_css_class("install-bar");
    let summary_lbl = text_label("Chưa chọn ứng dụng nào", &["bar-total"]);
    summary_lbl.set_hexpand(true);
    let footer_later_btn = gtk4::Button::with_label("Để sau");
    footer_later_btn.add_css_class("pill-outline");
    let install_btn = gtk4::Button::with_label("Cài ứng dụng");
    install_btn.add_css_class("pill");
    install_btn.add_css_class("suggested-action");
    footer_bar.append(&summary_lbl);
    footer_bar.append(&footer_later_btn);
    footer_bar.append(&install_btn);
    browse_vbox.append(&footer_bar);
    main_stack.add_named(&browse_vbox, Some("browse"));

    // Trang 3: Tiến trình cài đặt / gỡ
    let prog_clamp = adw::Clamp::builder()
        .maximum_size(680)
        .margin_start(20)
        .margin_end(20)
        .margin_top(32)
        .margin_bottom(24)
        .build();
    let prog_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    let prog_title = text_label("Đang cài đặt ứng dụng", &["page-title"]);
    let prog_status = text_label("Đang chuẩn bị...", &[]);
    let prog_bar = gtk4::ProgressBar::new();
    prog_bar.set_show_text(true);
    let bg_hint = text_label(
        "Bạn có thể đóng cửa sổ này để làm việc khác; CaramOS vẫn tiếp tục cài ở nền và báo khi xong.",
        &["dim-label", "secondary"],
    );
    let log_buffer = gtk4::TextBuffer::new(None);
    let log_view = gtk4::TextView::with_buffer(&log_buffer);
    log_view.set_editable(false);
    log_view.set_monospace(true);
    log_view.set_wrap_mode(gtk4::WrapMode::WordChar);
    let log_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(180)
        .child(&log_view)
        .build();
    let log_expander = gtk4::Expander::new(Some("Xem chi tiết nhật ký"));
    log_expander.set_child(Some(&log_scroll));
    prog_vbox.append(&prog_title);
    prog_vbox.append(&prog_status);
    prog_vbox.append(&prog_bar);
    prog_vbox.append(&bg_hint);
    prog_vbox.append(&log_expander);
    prog_clamp.set_child(Some(&prog_vbox));
    main_stack.add_named(&prog_clamp, Some("progress"));

    // Trang 4: Hoàn tất
    let done_page = adw::StatusPage::builder()
        .icon_name("emblem-ok-symbolic")
        .title("Hoàn tất")
        .build();
    let done_actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    done_actions.set_halign(gtk4::Align::Center);
    let done_help_btn = gtk4::Button::with_label("Nhờ giúp đỡ");
    done_help_btn.add_css_class("pill-outline");
    done_help_btn.set_visible(false);
    let done_launch_btn = gtk4::Button::with_label("Mở ứng dụng ngay");
    done_launch_btn.add_css_class("pill-outline");
    done_launch_btn.set_visible(false);
    let back_to_list_btn = gtk4::Button::with_label("Quay lại App Center");
    back_to_list_btn.add_css_class("pill-outline");
    let close_done_btn = gtk4::Button::with_label("Đóng");
    close_done_btn.add_css_class("pill");
    close_done_btn.add_css_class("suggested-action");
    done_actions.append(&done_help_btn);
    done_actions.append(&done_launch_btn);
    done_actions.append(&back_to_list_btn);
    done_actions.append(&close_done_btn);
    done_page.set_child(Some(&done_actions));
    main_stack.add_named(&done_page, Some("done"));

    // Trang 5: Xác nhận liên kết sâu `caramos-app://install/<Flathub-id>`
    let link_clamp = adw::Clamp::builder()
        .maximum_size(620)
        .margin_start(20)
        .margin_end(20)
        .margin_top(32)
        .margin_bottom(24)
        .build();
    let link_card = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    link_card.add_css_class("hero-card");
    let link_title = text_label("Đang tra cứu ứng dụng trên Flathub...", &["page-title"]);
    let link_desc = text_label("", &[]);
    let link_meta = text_label("", &["dim-label", "secondary"]);
    let link_btn_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let link_back_btn = gtk4::Button::with_label("Quay lại App Center");
    link_back_btn.add_css_class("pill-outline");
    let link_install_btn = gtk4::Button::with_label("Cài đặt từ Flathub");
    link_install_btn.add_css_class("pill");
    link_install_btn.add_css_class("suggested-action");
    link_install_btn.set_sensitive(false);
    link_btn_box.append(&link_back_btn);
    link_btn_box.append(&link_install_btn);
    link_card.append(&link_title);
    link_card.append(&link_desc);
    link_card.append(&link_meta);
    link_card.append(&link_btn_box);
    link_clamp.set_child(Some(&link_card));
    main_stack.add_named(&link_clamp, Some("link-confirm"));

    // Trang 6: Trình cài đặt gói `.deb` trực quan (mở ngay khi nhấp đúp tệp `.deb` hoặc bấm "Cài tệp .deb")
    let deb_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let deb_clamp = adw::Clamp::builder()
        .maximum_size(760)
        .margin_start(20)
        .margin_end(20)
        .margin_top(24)
        .margin_bottom(28)
        .build();
    let deb_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 16);

    let deb_hero = gtk4::Box::new(gtk4::Orientation::Horizontal, 16);
    deb_hero.add_css_class("hero-card");
    let deb_icon = gtk4::Image::from_icon_name("package-x-generic");
    deb_icon.set_pixel_size(56);
    deb_icon.set_valign(gtk4::Align::Start);
    let deb_hero_txt = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    deb_hero_txt.set_hexpand(true);
    let deb_title_lbl = text_label("Đang đọc thông tin gói .deb...", &["hero-title"]);
    let deb_summary_lbl = text_label("", &["secondary", "dim-label"]);
    let deb_badges_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    deb_hero_txt.append(&deb_title_lbl);
    deb_hero_txt.append(&deb_summary_lbl);
    deb_hero_txt.append(&deb_badges_row);
    deb_hero.append(&deb_icon);
    deb_hero.append(&deb_hero_txt);
    deb_vbox.append(&deb_hero);

    let deb_sim_card = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    deb_sim_card.add_css_class("hw-card");
    let deb_sim_title = text_label(
        "Kiểm tra gói phụ thuộc (không cần mật khẩu)",
        &["row-title"],
    );
    let deb_sim_detail = text_label(
        "Đang kiểm tra khả năng tương thích trên Debian 13...",
        &["secondary", "dim-label"],
    );
    deb_sim_card.append(&deb_sim_title);
    deb_sim_card.append(&deb_sim_detail);
    deb_vbox.append(&deb_sim_card);

    let deb_meta_card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    deb_meta_card.add_css_class("hw-card");
    let deb_meta_lbl = text_label("", &["secondary"]);
    let deb_desc_lbl = text_label("", &["dim-label", "secondary"]);
    let deb_homepage_btn = gtk4::Button::with_label("Mở trang chủ dự án");
    deb_homepage_btn.add_css_class("pill-outline");
    deb_homepage_btn.set_halign(gtk4::Align::Start);
    deb_homepage_btn.set_visible(false);

    let deb_files_buf = gtk4::TextBuffer::new(None);
    let deb_files_view = gtk4::TextView::with_buffer(&deb_files_buf);
    deb_files_view.set_editable(false);
    deb_files_view.set_monospace(true);
    let deb_files_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(140)
        .child(&deb_files_view)
        .build();
    let deb_files_expander = gtk4::Expander::new(Some("Xem trước các tệp sẽ cài vào hệ thống"));
    deb_files_expander.set_child(Some(&deb_files_scroll));

    deb_meta_card.append(&deb_meta_lbl);
    deb_meta_card.append(&deb_desc_lbl);
    deb_meta_card.append(&deb_homepage_btn);
    deb_meta_card.append(&deb_files_expander);
    deb_vbox.append(&deb_meta_card);

    let deb_actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let deb_back_btn = gtk4::Button::with_label("Quay lại App Center");
    deb_back_btn.add_css_class("pill-outline");
    let deb_choose_other_btn = gtk4::Button::with_label("Chọn tệp .deb khác");
    deb_choose_other_btn.add_css_class("pill-outline");
    let deb_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    deb_spacer.set_hexpand(true);
    let deb_launch_btn = gtk4::Button::with_label("Mở ứng dụng");
    deb_launch_btn.add_css_class("pill-outline");
    deb_launch_btn.set_visible(false);
    let deb_remove_btn = gtk4::Button::with_label("Gỡ cài đặt");
    deb_remove_btn.add_css_class("pill");
    deb_remove_btn.add_css_class("destructive-action");
    deb_remove_btn.set_visible(false);
    let deb_install_btn = gtk4::Button::with_label("Cài đặt gói .deb");
    deb_install_btn.add_css_class("pill");
    deb_install_btn.add_css_class("suggested-action");
    deb_install_btn.set_sensitive(false);
    deb_actions.append(&deb_back_btn);
    deb_actions.append(&deb_choose_other_btn);
    deb_actions.append(&deb_spacer);
    deb_actions.append(&deb_launch_btn);
    deb_actions.append(&deb_remove_btn);
    deb_actions.append(&deb_install_btn);
    deb_vbox.append(&deb_actions);

    deb_clamp.set_child(Some(&deb_vbox));
    deb_scroll.set_child(Some(&deb_clamp));
    main_stack.add_named(&deb_scroll, Some("deb-install"));

    // Trang 7: Trình quản lý gói đồ họa APT & Flatpak (thay thế hoàn toàn thao tác dòng lệnh Terminal)
    let pkg_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let pkg_clamp = adw::Clamp::builder()
        .maximum_size(960)
        .margin_start(20)
        .margin_end(20)
        .margin_top(20)
        .margin_bottom(28)
        .build();
    let pkg_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 16);

    let pkg_hero = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    pkg_hero.add_css_class("hero-card");
    pkg_hero.append(&text_label(
        "Quản lý gói phần mềm (APT, Flatpak & .deb)",
        &["hero-title"],
    ));
    pkg_hero.append(&text_label(
        "Cài tệp .deb tải về bằng đồ họa, tìm & cài bất kỳ phần mềm nào từ kho Debian 13, \
         gỡ ứng dụng an toàn (khóa bảo vệ gói lõi hệ thống) và dọn gói thừa không cần mở Terminal.",
        &["hero-subtitle", "dim-label"],
    ));
    let pkg_tools_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let pkg_open_deb_btn = gtk4::Button::with_label("Cài tệp .deb...");
    pkg_open_deb_btn.add_css_class("pill");
    pkg_open_deb_btn.add_css_class("suggested-action");
    let pkg_autoremove_btn = gtk4::Button::with_label("Dọn gói thừa");
    pkg_autoremove_btn.add_css_class("pill-outline");
    let pkg_fix_broken_btn = gtk4::Button::with_label("Sửa gói lỗi (--fix-broken)");
    pkg_fix_broken_btn.add_css_class("pill-outline");
    let pkg_refresh_btn = gtk4::Button::with_label("Làm mới");
    pkg_refresh_btn.add_css_class("pill-outline");
    pkg_tools_row.append(&pkg_open_deb_btn);
    pkg_tools_row.append(&pkg_autoremove_btn);
    pkg_tools_row.append(&pkg_fix_broken_btn);
    pkg_tools_row.append(&pkg_refresh_btn);
    pkg_hero.append(&pkg_tools_row);

    let pkg_search_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let pkg_search_entry = gtk4::SearchEntry::new();
    pkg_search_entry.set_hexpand(true);
    pkg_search_entry.set_placeholder_text(Some(
        "Lọc gói đã cài hoặc gõ tên gói rồi bấm Tìm kho Debian (vd: vlc, htop, gimp, audacity...)",
    ));
    let pkg_repo_search_btn = gtk4::Button::with_label("Tìm kho Debian");
    pkg_repo_search_btn.add_css_class("pill-outline");
    pkg_search_row.append(&pkg_search_entry);
    pkg_search_row.append(&pkg_repo_search_btn);
    pkg_hero.append(&pkg_search_row);

    let pkg_filter_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let flt_user_btn = gtk4::ToggleButton::with_label("Ứng dụng người dùng");
    flt_user_btn.add_css_class("pill-outline");
    flt_user_btn.set_active(true);
    let flt_flatpak_btn = gtk4::ToggleButton::with_label("Flatpak");
    flt_flatpak_btn.add_css_class("pill-outline");
    flt_flatpak_btn.set_group(Some(&flt_user_btn));
    let flt_all_apt_btn = gtk4::ToggleButton::with_label("Tất cả APT thủ công");
    flt_all_apt_btn.add_css_class("pill-outline");
    flt_all_apt_btn.set_group(Some(&flt_user_btn));
    let flt_repo_btn = gtk4::ToggleButton::with_label("Kho Debian 13 (APT)");
    flt_repo_btn.add_css_class("pill-outline");
    flt_repo_btn.set_group(Some(&flt_user_btn));
    pkg_filter_row.append(&flt_user_btn);
    pkg_filter_row.append(&flt_flatpak_btn);
    pkg_filter_row.append(&flt_all_apt_btn);
    pkg_filter_row.append(&flt_repo_btn);
    pkg_hero.append(&pkg_filter_row);
    pkg_vbox.append(&pkg_hero);

    let pkg_status_lbl = text_label(
        "Chọn tab để tải danh sách gói đã cài...",
        &["dim-label", "secondary"],
    );
    pkg_vbox.append(&pkg_status_lbl);

    let pkg_list_box = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    pkg_vbox.append(&pkg_list_box);

    pkg_clamp.set_child(Some(&pkg_vbox));
    pkg_scroll.set_child(Some(&pkg_clamp));
    main_stack.add_named(&pkg_scroll, Some("packages"));

    let pending_deb_info: Rc<RefCell<Option<DebPackageInfo>>> = Rc::new(RefCell::new(None));
    let pending_done_desktop_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));
    let installed_pkgs_cache: Rc<RefCell<Vec<InstalledPkgInfo>>> =
        Rc::new(RefCell::new(Vec::new()));
    let repo_search_cache: Rc<RefCell<Vec<AptSearchResult>>> = Rc::new(RefCell::new(Vec::new()));
    let autoremove_cache: Rc<RefCell<AutoremovePreview>> =
        Rc::new(RefCell::new(AutoremovePreview::default()));
    let pkg_filter_mode: Rc<Cell<PkgFilterMode>> = Rc::new(Cell::new(PkgFilterMode::UserInstalled));
    let pkg_loaded_once: Rc<Cell<bool>> = Rc::new(Cell::new(false));

    root_vbox.append(&main_stack);
    toast_overlay.set_child(Some(&root_vbox));
    window.set_content(Some(&toast_overlay));

    let pending_link_flathub_id: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    let sync_flatpak_banner = Rc::new({
        let state = Rc::clone(&state);
        let banner = flatpak_banner.clone();
        let title_lbl = fp_title_lbl.clone();
        let desc_lbl = fp_desc_lbl.clone();
        let setup_btn = fp_setup_btn.clone();
        move || match state.borrow().flatpak_status {
            FlatpakStatus::Ready => banner.set_visible(false),
            FlatpakStatus::MissingBinary => {
                title_lbl.set_text("Chưa cài đặt Flatpak & kho Flathub");
                desc_lbl.set_text(
                    "Khi bạn cài ONLYOFFICE, WPS, Telegram hay Scratch 3, CaramOS sẽ tự động cài Flatpak cùng lúc.",
                );
                setup_btn.set_label("Cài Flatpak & Flathub trước");
                banner.set_visible(true);
            }
            FlatpakStatus::MissingFlathubRemote => {
                title_lbl.set_text("Kho ứng dụng Flathub sẽ được bật tự động");
                desc_lbl.set_text(
                    "Flatpak đã có sẵn — bạn có thể bấm nút bên cạnh để bật kho Flathub ngay (không cần mật khẩu).",
                );
                setup_btn.set_label("Bật Flathub ngay");
                banner.set_visible(true);
            }
        }
    });

    let refresh_footer = Rc::new({
        let state = Rc::clone(&state);
        let summary_lbl = summary_lbl.clone();
        let install_btn = install_btn.clone();
        move || {
            let st = state.borrow();
            let selected = st.selected_entries();
            let count = selected.len();
            let total_mb: u32 = selected.iter().map(|e| e.size_mb).sum();
            let online = gio::NetworkMonitor::default().is_network_available();
            if count == 0 {
                summary_lbl.set_text("Chưa chọn ứng dụng nào để cài thêm");
                install_btn.set_label("Cài ứng dụng");
                install_btn.set_sensitive(false);
            } else {
                summary_lbl.set_text(&format!(
                    "{} ứng dụng · Khoảng {}",
                    count,
                    format_size_mb(total_mb)
                ));
                install_btn.set_label(&format!("Cài {} ứng dụng", count));
                install_btn.set_sensitive(online);
            }
        }
    });

    let rebuild_slot: RebuildSlot = Rc::new(RefCell::new(None));

    {
        let state_vn = Rc::clone(&state);
        let refresh_vn = Rc::clone(&refresh_footer);
        let rebuild_vn = Rc::clone(&rebuild_slot);
        let toast_vn = toast_overlay.clone();
        vn_admin_btn.connect_clicked(move |_| {
            let added = {
                let mut st = state_vn.borrow_mut();
                let mut count = 0usize;
                for id in ["vn-digital-signature", "ms-fonts"] {
                    if !st.installed_ids.contains(id) && st.selected_ids.insert(id.to_string()) {
                        count += 1;
                    }
                }
                let has_office = CARAMOS_APP_CATALOG.iter().any(|e| {
                    e.category == AppCategory::Office
                        && (st.installed_ids.contains(e.id) || st.selected_ids.contains(e.id))
                });
                if !has_office && st.selected_ids.insert("libreoffice".to_string()) {
                    count += 1;
                }
                count
            };
            refresh_vn();
            if let Some(f) = rebuild_vn.borrow().as_ref().map(Rc::clone) {
                f();
            }
            if added > 0 {
                toast_vn.add_toast(adw::Toast::new(&format!(
                    "Đã chọn {} thành phần Hành chính VN — bấm nút Cài ở đáy để cài 1 lần.",
                    added
                )));
            } else {
                toast_vn.add_toast(adw::Toast::new(
                    "Máy đã có sẵn hoặc đã chọn đủ gói Hành chính – Văn phòng VN.",
                ));
            }
        });
    }

    let start_worker: WorkerLauncher = Rc::new({
        let app = app.clone();
        let state = Rc::clone(&state);
        let main_stack = main_stack.clone();
        let prog_title = prog_title.clone();
        let prog_status = prog_status.clone();
        let prog_bar = prog_bar.clone();
        let log_buffer = log_buffer.clone();
        let done_page = done_page.clone();
        let done_help_btn = done_help_btn.clone();
        let done_launch_btn = done_launch_btn.clone();
        let pending_done_desktop = Rc::clone(&pending_done_desktop_id);
        let window = window.clone();
        let sync_banner = Rc::clone(&sync_flatpak_banner);
        let pkg_loaded_w = Rc::clone(&pkg_loaded_once);
        let tab_disc_w = tab_discover_btn.clone();
        let tab_pkg_w = tab_packages_btn.clone();
        let hdr_deb_w = header_deb_btn.clone();
        move |headline: &str, job: WorkerJob| {
            {
                let mut st = state.borrow_mut();
                if st.is_busy {
                    return;
                }
                st.is_busy = true;
                st.last_worker_log.clear();
                st.hold_guard = Some(app.hold());
            }
            tab_disc_w.set_sensitive(false);
            tab_pkg_w.set_sensitive(false);
            hdr_deb_w.set_sensitive(false);
            prog_title.set_text(headline);
            prog_status.set_text("Đang chuẩn bị...");
            prog_bar.set_fraction(0.0);
            prog_bar.set_text(Some("0%"));
            log_buffer.set_text("");
            main_stack.set_visible_child_name("progress");

            let (tx, rx) = async_channel::unbounded::<WorkerEvent>();
            thread::spawn(move || job(tx));

            let app_done = app.clone();
            let state_done = Rc::clone(&state);
            let main_stack_done = main_stack.clone();
            let prog_status_done = prog_status.clone();
            let prog_bar_done = prog_bar.clone();
            let log_buffer_done = log_buffer.clone();
            let done_page_done = done_page.clone();
            let done_help_done = done_help_btn.clone();
            let done_launch_done = done_launch_btn.clone();
            let pending_done_desktop_done = Rc::clone(&pending_done_desktop);
            let window_done = window.clone();
            let sync_banner_done = Rc::clone(&sync_banner);
            let pkg_loaded_done = Rc::clone(&pkg_loaded_w);
            let tab_disc_done = tab_disc_w.clone();
            let tab_pkg_done = tab_pkg_w.clone();
            let hdr_deb_done = hdr_deb_w.clone();

            glib::spawn_future_local(async move {
                while let Ok(ev) = rx.recv().await {
                    match ev {
                        WorkerEvent::Progress {
                            fraction,
                            headline,
                            log_line,
                        } => {
                            prog_status_done.set_text(&headline);
                            let clamped = fraction.clamp(0.0, 1.0);
                            prog_bar_done.set_fraction(clamped);
                            prog_bar_done
                                .set_text(Some(&format!("{}%", (clamped * 100.0).round() as u32)));
                            let line = format!("{}\n", log_line);
                            let mut end = log_buffer_done.end_iter();
                            log_buffer_done.insert(&mut end, &line);
                            state_done.borrow_mut().last_worker_log.push_str(&line);
                        }
                        WorkerEvent::Finished {
                            action,
                            succeeded,
                            failed,
                            installed_after,
                            flatpak_status_after,
                        } => {
                            let has_failures = !failed.is_empty();
                            let (icon, title, desc) = if !has_failures {
                                match action {
                                    WorkerActionKind::Remove => (
                                        "emblem-ok-symbolic",
                                        "Đã gỡ cài đặt xong".to_string(),
                                        if succeeded.is_empty() {
                                            "Đã gỡ ứng dụng khỏi máy.".to_string()
                                        } else {
                                            format!(
                                                "Đã gỡ khỏi hệ thống: {} (dữ liệu cá nhân được giữ nguyên).",
                                                succeeded.join(", ")
                                            )
                                        },
                                    ),
                                    WorkerActionKind::OpenWebsite => (
                                        "web-browser-symbolic",
                                        "Đã mở trang tải chính thức".to_string(),
                                        format!(
                                            "Đã mở trình duyệt tới trang phát hành chính thức của: {}",
                                            succeeded.join(", ")
                                        ),
                                    ),
                                    WorkerActionKind::Install => (
                                        "emblem-ok-symbolic",
                                        "Đã cài đặt xong".to_string(),
                                        if succeeded.is_empty() {
                                            "Hoàn tất thao tác.".to_string()
                                        } else {
                                            format!(
                                                "Sẵn sàng mở trong Trình đơn CaramOS: {}",
                                                succeeded.join(", ")
                                            )
                                        },
                                    ),
                                }
                            } else {
                                let err_lines: Vec<String> = failed
                                    .iter()
                                    .map(|(n, e)| format!("• {}: {}", n, e))
                                    .collect();
                                (
                                    "dialog-warning-symbolic",
                                    "Chưa hoàn tất một số mục".to_string(),
                                    err_lines.join("\n"),
                                )
                            };

                            {
                                let st = &mut *state_done.borrow_mut();
                                st.is_busy = false;
                                st.hold_guard = None;
                                st.installed_ids = installed_after;
                                st.flatpak_status = flatpak_status_after;
                                let installed_ref = &st.installed_ids;
                                st.selected_ids.retain(|id| !installed_ref.contains(id));
                                if has_failures {
                                    st.last_worker_log.push_str(&format!("\n{}\n", desc));
                                }
                            }
                            sync_banner_done();

                            done_help_done.set_visible(has_failures);
                            let can_launch_installed = !has_failures
                                && action == WorkerActionKind::Install
                                && pending_done_desktop_done.borrow().is_some();
                            done_launch_done.set_visible(can_launch_installed);
                            if !can_launch_installed {
                                *pending_done_desktop_done.borrow_mut() = None;
                            }
                            done_page_done.set_icon_name(Some(icon));
                            done_page_done.set_title(&title);
                            done_page_done.set_description(Some(&desc));
                            pkg_loaded_done.set(false);
                            tab_disc_done.set_sensitive(true);
                            tab_pkg_done.set_sensitive(true);
                            hdr_deb_done.set_sensitive(true);
                            main_stack_done.set_visible_child_name("done");

                            if !window_done.is_visible() {
                                let notif = gio::Notification::new(&title);
                                notif.set_body(Some(&desc));
                                app_done.send_notification(Some("caramos-app-center-done"), &notif);
                                window_done.destroy();
                            }
                            break;
                        }
                    }
                }
            });
        }
    });

    let build_app_card = Rc::new({
        let state = Rc::clone(&state);
        let refresh_footer = Rc::clone(&refresh_footer);
        let window = window.clone();
        let start_worker = Rc::clone(&start_worker);
        let rebuild_slot = Rc::clone(&rebuild_slot);
        move |entry: &'static AppEntry,
              is_installed: bool,
              is_selected: bool,
              radio_group: Option<&gtk4::CheckButton>|
              -> (gtk4::Box, Option<gtk4::CheckButton>) {
            let card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
            card.add_css_class("app-card");
            if is_selected && !is_installed {
                card.add_css_class("app-card-selected");
            }

            // Hàng trên cùng: Icon + Tên + Nút thông tin + Gỡ / Hộp kiểm chọn
            let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
            top.set_valign(gtk4::Align::Center);
            top.append(&build_app_icon_widget(entry));

            let title_lbl = text_label(entry.name, &["card-title"]);
            title_lbl.set_hexpand(true);
            top.append(&title_lbl);

            let info_btn = gtk4::Button::from_icon_name("help-about-symbolic");
            info_btn.add_css_class("flat");
            info_btn.add_css_class("circular");
            info_btn.set_tooltip_text(Some("Xem chi tiết giấy phép và trang chủ"));
            let win_i = window.clone();
            info_btn.connect_clicked(move |_| show_app_info_dialog(&win_i, entry));
            top.append(&info_btn);

            let mut created_check: Option<gtk4::CheckButton> = None;
            if entry.is_preinstalled() {
                top.append(&badge("Có sẵn", "badge-ok"));
            } else if is_installed {
                top.append(&badge("Đã cài", "badge-ok"));
                let remove_btn = gtk4::Button::with_label("Gỡ");
                remove_btn.add_css_class("flat");
                remove_btn.add_css_class("destructive-action");
                let win_u = window.clone();
                let worker_u = Rc::clone(&start_worker);
                remove_btn.connect_clicked(move |_| {
                    show_confirm_uninstall_dialog(&win_u, entry, Rc::clone(&worker_u));
                });
                top.append(&remove_btn);
            } else {
                let check = gtk4::CheckButton::new();
                if let Some(anchor) = radio_group {
                    check.set_group(Some(anchor));
                }
                check.set_active(is_selected);

                let state_c = Rc::clone(&state);
                let refresh_c = Rc::clone(&refresh_footer);
                let card_c = card.clone();
                let rebuild_c = Rc::clone(&rebuild_slot);
                let is_single =
                    entry.category.selection_mode() == StepSelectionMode::SingleOptional;
                let cat = entry.category;
                let id_str = entry.id.to_string();

                check.connect_toggled(move |btn| {
                    let active = btn.is_active();
                    if active {
                        card_c.add_css_class("app-card-selected");
                    } else {
                        card_c.remove_css_class("app-card-selected");
                    }
                    {
                        let mut st = state_c.borrow_mut();
                        if active {
                            if is_single {
                                for other in
                                    CARAMOS_APP_CATALOG.iter().filter(|o| o.category == cat)
                                {
                                    st.selected_ids.remove(other.id);
                                }
                            }
                            st.selected_ids.insert(id_str.clone());
                        } else {
                            st.selected_ids.remove(&id_str);
                        }
                    }
                    refresh_c();
                    if is_single && active {
                        if let Some(f) = rebuild_c.borrow().as_ref().map(Rc::clone) {
                            glib::idle_add_local_once(move || f());
                        }
                    }
                });
                top.append(&check);
                created_check = Some(check);
            }
            card.append(&top);

            // Tóm tắt ngắn
            card.append(&text_label(entry.summary, &["secondary", "dim-label"]));

            // Ưu điểm (`✓`) & Lưu ý (`−`) hiển thị ngay trên thẻ như `app-center.webp`
            let points = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
            points.set_vexpand(true);
            for pro in entry.pros {
                points.append(&bullet_line("✓", "pro-mark", pro, false));
            }
            for con in entry.cons {
                points.append(&bullet_line("−", "con-mark", con, true));
            }
            card.append(&points);

            // Nhãn nguồn & dung lượng dưới đáy thẻ
            let badges = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            badges.set_margin_top(4);
            if entry.recommended {
                badges.append(&badge("Đề xuất", "badge-rec"));
            }
            badges.append(&badge(entry.source.badge_label(), "badge-src"));
            if !entry.is_preinstalled() {
                badges.append(&badge(&format_size_mb(entry.size_mb), "badge-absent"));
            }
            card.append(&badges);

            (card, created_check)
        }
    });

    let rebuild_sections: Rc<dyn Fn()> = Rc::new({
        let state = Rc::clone(&state);
        let sections_box = sections_box.clone();
        let build_card = Rc::clone(&build_app_card);
        let refresh_footer = Rc::clone(&refresh_footer);
        move || {
            while let Some(child) = sections_box.first_child() {
                sections_box.remove(&child);
            }

            let (query, installed_snap, selected_snap, expanded_snap) = {
                let st = state.borrow();
                (
                    st.search_query.trim().to_string(),
                    st.installed_ids.clone(),
                    st.selected_ids.clone(),
                    st.expanded_categories.clone(),
                )
            };
            let searching = !query.is_empty();
            let mut total_matches = 0usize;

            for cat in AppCategory::ALL {
                let entries: Vec<&'static AppEntry> = CARAMOS_APP_CATALOG
                    .iter()
                    .filter(|e| e.category == cat)
                    .filter(|e| {
                        !searching
                            || matches_vietnamese_query(e.name, &query)
                            || matches_vietnamese_query(e.summary, &query)
                            || matches_vietnamese_query(cat.title(), &query)
                    })
                    .collect();

                if entries.is_empty() {
                    continue;
                }
                total_matches += entries.len();

                let sec_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 10);

                // Tiêu đề nhóm đánh số 1..6 + nhãn gợi ý (`Chọn một` / `Chọn tùy ý`)
                let hdr_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
                let num = gtk4::Label::new(Some(&cat.number().to_string()));
                num.add_css_class("section-number");
                num.set_valign(gtk4::Align::Center);
                let title = text_label(cat.title(), &["section-title"]);
                let hint = gtk4::Label::new(Some(cat.hint_badge()));
                hint.add_css_class("section-hint");
                hint.set_valign(gtk4::Align::Center);
                hdr_row.append(&num);
                hdr_row.append(&title);
                hdr_row.append(&hint);
                sec_vbox.append(&hdr_row);

                sec_vbox.append(&text_label(cat.subtitle(), &["dim-label", "secondary"]));

                let any_office_installed = cat.selection_mode()
                    == StepSelectionMode::SingleOptional
                    && CARAMOS_APP_CATALOG
                        .iter()
                        .any(|e| e.category == cat && installed_snap.contains(e.id));
                let use_radio = !searching
                    && cat.selection_mode() == StepSelectionMode::SingleOptional
                    && !any_office_installed;
                let mut radio_anchor: Option<gtk4::CheckButton> = None;

                let (primary, extra): (Vec<&'static AppEntry>, Vec<&'static AppEntry>) =
                    if searching {
                        (entries, Vec::new())
                    } else {
                        entries.into_iter().partition(|e| e.featured)
                    };

                let primary_flow = build_three_col_flow();
                for entry in primary {
                    let is_inst = installed_snap.contains(entry.id) || entry.is_preinstalled();
                    let is_sel = selected_snap.contains(entry.id);
                    let group = if use_radio {
                        radio_anchor.as_ref()
                    } else {
                        None
                    };
                    let (card, chk) = build_card(entry, is_inst, is_sel, group);
                    if use_radio && radio_anchor.is_none() {
                        radio_anchor = chk;
                    }
                    primary_flow.insert(&card, -1);
                }
                sec_vbox.append(&primary_flow);

                // Tùy chọn "Chưa cần, tôi sẽ chọn sau" cho mục Văn phòng (Chọn một)
                if use_radio {
                    let any_office_selected = CARAMOS_APP_CATALOG
                        .iter()
                        .any(|e| e.category == cat && selected_snap.contains(e.id));
                    let skip_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
                    skip_row.add_css_class("more-apps-bar");
                    let none_radio = gtk4::CheckButton::new();
                    if let Some(ref anchor) = radio_anchor {
                        none_radio.set_group(Some(anchor));
                    }
                    none_radio.set_active(!any_office_selected);
                    let state_n = Rc::clone(&state);
                    let refresh_n = Rc::clone(&refresh_footer);
                    none_radio.connect_toggled(move |btn| {
                        if btn.is_active() {
                            {
                                let mut st = state_n.borrow_mut();
                                for other in
                                    CARAMOS_APP_CATALOG.iter().filter(|o| o.category == cat)
                                {
                                    st.selected_ids.remove(other.id);
                                }
                            }
                            refresh_n();
                        }
                    });
                    skip_row.append(&none_radio);
                    skip_row.append(&text_label(
                        "Chưa cần lúc này, tôi sẽ chọn bộ văn phòng sau",
                        &["secondary", "dim-label"],
                    ));
                    sec_vbox.append(&skip_row);
                }

                // Khối "Xem thêm ▸" cho các ứng dụng bổ sung trong nhóm
                if !extra.is_empty() {
                    let is_open = expanded_snap.contains(&cat);
                    let extra_count = extra.len();
                    let toggle_btn = gtk4::Button::with_label(&if is_open {
                        format!("Thu gọn ({}) ▴", extra_count)
                    } else {
                        format!("Xem thêm {} ứng dụng khác ▸", extra_count)
                    });
                    toggle_btn.add_css_class("flat");
                    toggle_btn.add_css_class("see-more");
                    toggle_btn.set_halign(gtk4::Align::Start);

                    let revealer = gtk4::Revealer::builder()
                        .transition_type(gtk4::RevealerTransitionType::SlideDown)
                        .reveal_child(is_open)
                        .build();
                    let extra_flow = build_three_col_flow();
                    extra_flow.set_margin_top(6);
                    for entry in extra {
                        let is_inst = installed_snap.contains(entry.id) || entry.is_preinstalled();
                        let is_sel = selected_snap.contains(entry.id);
                        let (card, _) = build_card(entry, is_inst, is_sel, None);
                        extra_flow.insert(&card, -1);
                    }
                    revealer.set_child(Some(&extra_flow));

                    let rev_c = revealer.clone();
                    let state_e = Rc::clone(&state);
                    toggle_btn.connect_clicked(move |btn| {
                        let next = !rev_c.reveals_child();
                        rev_c.set_reveal_child(next);
                        if next {
                            state_e.borrow_mut().expanded_categories.insert(cat);
                            btn.set_label(&format!("Thu gọn ({}) ▴", extra_count));
                        } else {
                            state_e.borrow_mut().expanded_categories.remove(&cat);
                            btn.set_label(&format!("Xem thêm {} ứng dụng khác ▸", extra_count));
                        }
                    });

                    sec_vbox.append(&toggle_btn);
                    sec_vbox.append(&revealer);
                }

                sections_box.append(&sec_vbox);
            }

            if total_matches == 0 {
                sections_box.append(&text_label(
                    "Không tìm thấy ứng dụng phù hợp trong danh mục chọn sẵn. Bạn có thể bấm thanh dưới để tìm trên apps.vietnamlinuxfamily.net.",
                    &["dim-label"],
                ));
            }

            refresh_footer();
        }
    });
    *rebuild_slot.borrow_mut() = Some(Rc::clone(&rebuild_sections));

    // Nút bật Flatpak & Flathub 1 chạm
    {
        let state_fp = Rc::clone(&state);
        let worker_fp = Rc::clone(&start_worker);
        fp_setup_btn.connect_clicked(move |_| {
            let status_now = state_fp.borrow().flatpak_status;
            worker_fp(
                "Đang thiết lập Flatpak & Flathub",
                Box::new(move |tx| {
                    let mut ok = Vec::new();
                    let mut err = Vec::new();
                    if status_now == FlatpakStatus::MissingBinary {
                        let _ = tx.send_blocking(WorkerEvent::Progress {
                            fraction: 0.3,
                            headline: "Đang cài đặt gói flatpak qua APT...".to_string(),
                            log_line: "pkexec apt-get install -y flatpak".to_string(),
                        });
                        match invoke_self_pkexec("--pkexec-install", &["flatpak".to_string()]) {
                            Ok(()) => ok.push("Flatpak".to_string()),
                            Err(e) => {
                                err.push(("Flatpak".to_string(), e.to_string()));
                                let _ = tx.send_blocking(WorkerEvent::Finished {
                                    action: WorkerActionKind::Install,
                                    succeeded: ok,
                                    failed: err,
                                    installed_after: detect_installed_catalog_ids(),
                                    flatpak_status_after: detect_flatpak_status(),
                                });
                                return;
                            }
                        }
                    }

                    let _ = tx.send_blocking(WorkerEvent::Progress {
                        fraction: 0.75,
                        headline: "Đang thêm kho ứng dụng Flathub...".to_string(),
                        log_line: format!(
                            "flatpak remote-add --if-not-exists --user flathub {}",
                            FLATHUB_REPO_URL
                        ),
                    });
                    match add_user_flathub_remote() {
                        Ok(()) => ok.push("Kho Flathub".to_string()),
                        Err(e) => err.push(("Kho Flathub".to_string(), e)),
                    }
                    let _ = tx.send_blocking(WorkerEvent::Finished {
                        action: WorkerActionKind::Install,
                        succeeded: ok,
                        failed: err,
                        installed_after: detect_installed_catalog_ids(),
                        flatpak_status_after: detect_flatpak_status(),
                    });
                }),
            );
        });
    }

    // Tìm kiếm tiếng Việt có dấu / không dấu
    {
        let state_s = Rc::clone(&state);
        let rebuild_s = Rc::clone(&rebuild_sections);
        search_entry.connect_search_changed(move |entry| {
            state_s.borrow_mut().search_query = entry.text().to_string();
            rebuild_s();
        });
    }

    // Nút Cài N ứng dụng
    {
        let state_i = Rc::clone(&state);
        let worker_i = Rc::clone(&start_worker);
        install_btn.connect_clicked(move |_| {
            let entries = state_i.borrow().selected_entries();
            if entries.is_empty() {
                return;
            }
            worker_i(
                "Đang cài đặt các ứng dụng đã chọn",
                Box::new(move |tx| execute_batch_install(entries, tx)),
            );
        });
    }

    // Các nút đóng / quay lại / nhờ giúp đỡ
    {
        let win_h = window.clone();
        header_later_btn.connect_clicked(move |_| win_h.close());
    }
    {
        let win_f = window.clone();
        footer_later_btn.connect_clicked(move |_| win_f.close());
    }
    {
        let win_d = window.clone();
        close_done_btn.connect_clicked(move |_| win_d.close());
    }
    {
        let main_stack_b = main_stack.clone();
        let rebuild_b = Rc::clone(&rebuild_sections);
        let tab_d = tab_discover_btn.clone();
        back_to_list_btn.connect_clicked(move |_| {
            rebuild_b();
            tab_d.set_active(true);
            main_stack_b.set_visible_child_name("browse");
        });
    }
    {
        let pending_done = Rc::clone(&pending_done_desktop_id);
        let toast_l = toast_overlay.clone();
        done_launch_btn.connect_clicked(move |_| {
            if let Some(desktop_id) = pending_done.borrow().clone() {
                if !launch_installed_desktop_id(&desktop_id) {
                    toast_l.add_toast(adw::Toast::new(
                        "Đã cài xong — hãy mở ứng dụng từ Trình đơn CaramOS.",
                    ));
                }
            }
        });
    }
    {
        let state_h = Rc::clone(&state);
        done_help_btn.connect_clicked(move |_| {
            let log_text = state_h.borrow().last_worker_log.clone();
            launch_caramos_help_bug(
                "App Center gặp lỗi khi cài hoặc gỡ ứng dụng.",
                "app-center.log",
                &log_text,
            );
        });
    }
    {
        let main_stack_lb = main_stack.clone();
        let rebuild_lb = Rc::clone(&rebuild_sections);
        link_back_btn.connect_clicked(move |_| {
            rebuild_lb();
            main_stack_lb.set_visible_child_name("browse");
        });
    }
    {
        let pending_id = Rc::clone(&pending_link_flathub_id);
        let worker_l = Rc::clone(&start_worker);
        link_install_btn.connect_clicked(move |_| {
            let Some(app_id) = pending_id.borrow().clone() else {
                return;
            };
            worker_l(
                "Đang cài đặt ứng dụng từ Flathub",
                Box::new(move |tx| {
                    let mut ok = Vec::new();
                    let mut err = Vec::new();
                    if detect_flatpak_status() == FlatpakStatus::MissingBinary {
                        let _ = tx.send_blocking(WorkerEvent::Progress {
                            fraction: 0.15,
                            headline: "Đang cài Flatpak trước khi cài ứng dụng Flathub..."
                                .to_string(),
                            log_line: "pkexec apt-get install -y flatpak".to_string(),
                        });
                        if let Err(e) =
                            invoke_self_pkexec("--pkexec-install", &["flatpak".to_string()])
                        {
                            err.push(("Flatpak".to_string(), e.to_string()));
                            let _ = tx.send_blocking(WorkerEvent::Finished {
                                action: WorkerActionKind::Install,
                                succeeded: ok,
                                failed: err,
                                installed_after: detect_installed_catalog_ids(),
                                flatpak_status_after: detect_flatpak_status(),
                            });
                            return;
                        }
                    }
                    let _ = tx.send_blocking(WorkerEvent::Progress {
                        fraction: 0.35,
                        headline: format!("Đang tải và cài {} từ Flathub...", app_id),
                        log_line: format!("flatpak install --user flathub {}", app_id),
                    });
                    match install_flatpak_app(&app_id) {
                        Ok(()) => ok.push(app_id),
                        Err(e) => err.push((app_id, e.to_string())),
                    }
                    let _ = tx.send_blocking(WorkerEvent::Finished {
                        action: WorkerActionKind::Install,
                        succeeded: ok,
                        failed: err,
                        installed_after: detect_installed_catalog_ids(),
                        flatpak_status_after: detect_flatpak_status(),
                    });
                }),
            );
        });
    }
    {
        let state_close = Rc::clone(&state);
        let app_close = app.clone();
        window.connect_close_request(move |win| {
            if state_close.borrow().is_busy {
                win.set_visible(false);
                let notif = gio::Notification::new("Trung tâm Ứng dụng CaramOS");
                notif.set_body(Some(
                    "Đang tiếp tục cài đặt ở chế độ nền và sẽ báo khi hoàn tất.",
                ));
                app_close.send_notification(Some("caramos-app-center-bg"), &notif);
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }

    let net_mon = gio::NetworkMonitor::default();
    {
        let offline_b = offline_banner.clone();
        let refresh_n = Rc::clone(&refresh_footer);
        offline_b.set_visible(!net_mon.is_network_available());
        net_mon.connect_network_changed(move |mon, _| {
            offline_b.set_visible(!mon.is_network_available());
            refresh_n();
        });
    }

    // Quét danh mục đã cài + kiểm tra Flatpak/Flathub trên luồng nền
    {
        let (scan_tx, scan_rx) = async_channel::bounded::<(HashSet<String>, FlatpakStatus)>(1);
        thread::spawn(move || {
            let installed = detect_installed_catalog_ids();
            let fp_status = detect_flatpak_status();
            let _ = scan_tx.send_blocking((installed, fp_status));
        });
        let state_init = Rc::clone(&state);
        let rebuild_init = Rc::clone(&rebuild_sections);
        let sync_banner_init = Rc::clone(&sync_flatpak_banner);
        let stack_init = main_stack.clone();
        glib::spawn_future_local(async move {
            if let Ok((installed, fp_status)) = scan_rx.recv().await {
                state_init
                    .borrow_mut()
                    .apply_initial_scan(installed, fp_status);
                sync_banner_init();
                rebuild_init();
                if stack_init.visible_child_name().as_deref() == Some("loading") {
                    stack_init.set_visible_child_name("browse");
                }
            }
        });
    }

    // Hàm mở hộp thoại chọn tệp `.deb` gốc của GTK4
    let open_deb_picker: Rc<dyn Fn()> = Rc::new({
        let win_p = window.clone();
        let deb_tx_p = deb_tx.clone();
        move || {
            let filter = gtk4::FileFilter::new();
            filter.set_name(Some("Gói cài đặt Debian (*.deb)"));
            filter.add_pattern("*.deb");
            filter.add_mime_type("application/vnd.debian.binary-package");
            let filters = gio::ListStore::new::<gtk4::FileFilter>();
            filters.append(&filter);
            let dialog = gtk4::FileDialog::builder()
                .title("Chọn tệp cài đặt Debian (.deb)")
                .modal(true)
                .filters(&filters)
                .build();
            let tx_c = deb_tx_p.clone();
            dialog.open(Some(&win_p), gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(path) = file.path() {
                        let _ = tx_c.send_blocking(path);
                    }
                }
            });
        }
    });

    {
        let picker = Rc::clone(&open_deb_picker);
        header_deb_btn.connect_clicked(move |_| picker());
    }
    {
        let picker = Rc::clone(&open_deb_picker);
        deb_choose_other_btn.connect_clicked(move |_| picker());
    }
    {
        let picker = Rc::clone(&open_deb_picker);
        pkg_open_deb_btn.connect_clicked(move |_| picker());
    }

    // Dựng lại danh sách gói trong tab "Quản lý gói"
    let rebuild_pkg_list: Rc<dyn Fn()> = Rc::new({
        let pkg_list_box = pkg_list_box.clone();
        let pkg_status_lbl = pkg_status_lbl.clone();
        let pkg_search_entry = pkg_search_entry.clone();
        let installed_cache = Rc::clone(&installed_pkgs_cache);
        let repo_cache = Rc::clone(&repo_search_cache);
        let filter_mode = Rc::clone(&pkg_filter_mode);
        let win_p = window.clone();
        let worker_p = Rc::clone(&start_worker);
        let pending_done_p = Rc::clone(&pending_done_desktop_id);
        move || {
            while let Some(child) = pkg_list_box.first_child() {
                pkg_list_box.remove(&child);
            }
            let mode = filter_mode.get();
            let query = pkg_search_entry.text().trim().to_string();

            if mode == PkgFilterMode::DebianRepoSearch {
                let items = repo_cache.borrow().clone();
                if items.is_empty() {
                    pkg_status_lbl.set_text(
                        "Nhập ít nhất 2 ký tự (vd: vlc, htop, gimp, blender) rồi nhấn Enter hoặc bấm \"Tìm kho Debian\".",
                    );
                    return;
                }
                pkg_status_lbl.set_text(&format!(
                    "Tìm thấy {} gói trong kho Debian 13 (hiển thị tối đa 60 kết quả phù hợp nhất):",
                    items.len()
                ));
                for item in items {
                    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
                    row.add_css_class("hw-card");
                    let info_col = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
                    info_col.set_hexpand(true);
                    let top_r = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                    top_r.append(&text_label(&item.package, &["row-title"]));
                    top_r.append(&badge("Debian APT", "badge-src"));
                    if item.installed {
                        top_r.append(&badge("Đã cài", "badge-ok"));
                    }
                    if item.protected {
                        top_r.append(&badge("Lõi hệ thống", "badge-absent"));
                    }
                    info_col.append(&top_r);
                    info_col.append(&text_label(&item.summary, &["secondary", "dim-label"]));
                    row.append(&info_col);

                    if item.installed {
                        let rm_btn = gtk4::Button::with_label(if item.protected {
                            "Được bảo vệ"
                        } else {
                            "Gỡ bỏ"
                        });
                        rm_btn.add_css_class("pill");
                        if item.protected {
                            rm_btn.set_sensitive(false);
                            rm_btn.set_tooltip_text(Some(
                                "Gói lõi hệ thống được CaramOS bảo vệ để tránh hỏng máy",
                            ));
                        } else {
                            rm_btn.add_css_class("destructive-action");
                            let pkg_name = item.package.clone();
                            let win_c = win_p.clone();
                            let worker_c = Rc::clone(&worker_p);
                            rm_btn.connect_clicked(move |_| {
                                confirm_and_remove_pkg(
                                    &win_c,
                                    &pkg_name,
                                    &pkg_name,
                                    PkgSource::AptManual,
                                    Rc::clone(&worker_c),
                                );
                            });
                        }
                        rm_btn.set_valign(gtk4::Align::Center);
                        row.append(&rm_btn);
                    } else {
                        let ins_btn = gtk4::Button::with_label("Cài đặt");
                        ins_btn.add_css_class("pill");
                        ins_btn.add_css_class("suggested-action");
                        ins_btn.set_valign(gtk4::Align::Center);
                        let pkg_name = item.package.clone();
                        let worker_c = Rc::clone(&worker_p);
                        let done_d = Rc::clone(&pending_done_p);
                        ins_btn.connect_clicked(move |_| {
                            *done_d.borrow_mut() = None;
                            let target = pkg_name.clone();
                            worker_c(
                                &format!("Đang cài gói {}", target),
                                Box::new(move |tx| {
                                    let _ = tx.send_blocking(WorkerEvent::Progress {
                                        fraction: 0.3,
                                        headline: format!(
                                            "Đang tải và cài đặt {} từ kho Debian 13...",
                                            target
                                        ),
                                        log_line: format!("pkexec apt-get install -y {}", target),
                                    });
                                    let (ok, err) = match invoke_self_pkexec(
                                        "--pkexec-install",
                                        std::slice::from_ref(&target),
                                    ) {
                                        Ok(()) => (vec![target], Vec::new()),
                                        Err(e) => (Vec::new(), vec![(target, e.to_string())]),
                                    };
                                    let _ = tx.send_blocking(WorkerEvent::Finished {
                                        action: WorkerActionKind::Install,
                                        succeeded: ok,
                                        failed: err,
                                        installed_after: detect_installed_catalog_ids(),
                                        flatpak_status_after: detect_flatpak_status(),
                                    });
                                }),
                            );
                        });
                        row.append(&ins_btn);
                    }
                    pkg_list_box.append(&row);
                }
                return;
            }

            let all = installed_cache.borrow();
            let filtered: Vec<&InstalledPkgInfo> = all
                .iter()
                .filter(|p| match mode {
                    PkgFilterMode::UserInstalled => !p.protected,
                    PkgFilterMode::FlatpakOnly => p.source == PkgSource::Flatpak,
                    PkgFilterMode::AllAptManual => p.source == PkgSource::AptManual,
                    PkgFilterMode::DebianRepoSearch => true,
                })
                .filter(|p| {
                    query.is_empty()
                        || matches_vietnamese_query(&p.display_name, &query)
                        || matches_vietnamese_query(&p.id, &query)
                        || matches_vietnamese_query(&p.summary, &query)
                })
                .collect();

            let total_matched = filtered.len();
            if total_matched == 0 {
                pkg_status_lbl.set_text(if query.is_empty() {
                    "Chưa có gói nào trong bộ lọc này."
                } else {
                    "Không thấy trong gói đã cài — bấm \"Tìm kho Debian\" để tìm và cài mới từ kho chính thức."
                });
                return;
            }

            let shown = total_matched.min(120);
            pkg_status_lbl.set_text(&format!(
                "Đang hiển thị {}/{} gói (các gói lõi hệ thống được tự động khóa bảo vệ):",
                shown, total_matched
            ));
            for pkg in filtered.into_iter().take(120) {
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
                row.add_css_class("hw-card");
                let info_col = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
                info_col.set_hexpand(true);
                let top_r = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                top_r.append(&text_label(&pkg.display_name, &["row-title"]));
                if !pkg.version.is_empty() {
                    top_r.append(&badge(&pkg.version, "badge-absent"));
                }
                top_r.append(&badge(
                    match pkg.source {
                        PkgSource::AptManual => "APT",
                        PkgSource::Flatpak => "Flatpak",
                    },
                    "badge-src",
                ));
                if pkg.size_kib > 0 {
                    top_r.append(&badge(&format_kib_human(pkg.size_kib), "badge-absent"));
                }
                if pkg.protected {
                    top_r.append(&badge("Lõi hệ thống", "badge-rec"));
                }
                info_col.append(&top_r);
                if !pkg.summary.is_empty() {
                    info_col.append(&text_label(&pkg.summary, &["secondary", "dim-label"]));
                }
                row.append(&info_col);

                let rm_btn = gtk4::Button::with_label(if pkg.protected {
                    "Được bảo vệ"
                } else {
                    "Gỡ bỏ"
                });
                rm_btn.add_css_class("pill");
                rm_btn.set_valign(gtk4::Align::Center);
                if pkg.protected {
                    rm_btn.set_sensitive(false);
                    rm_btn.set_tooltip_text(Some(
                        "Gói hệ thống cốt lõi được CaramOS khóa bảo vệ khỏi gỡ nhầm",
                    ));
                } else {
                    rm_btn.add_css_class("destructive-action");
                    let id_c = pkg.id.clone();
                    let name_c = pkg.display_name.clone();
                    let src_c = pkg.source;
                    let win_c = win_p.clone();
                    let worker_c = Rc::clone(&worker_p);
                    rm_btn.connect_clicked(move |_| {
                        confirm_and_remove_pkg(&win_c, &id_c, &name_c, src_c, Rc::clone(&worker_c));
                    });
                }
                row.append(&rm_btn);
                pkg_list_box.append(&row);
            }
        }
    });

    // Tải lại danh sách gói đã cài + xem trước gói thừa trên luồng nền
    let reload_pkg_inventory: Rc<dyn Fn()> = Rc::new({
        let installed_cache = Rc::clone(&installed_pkgs_cache);
        let auto_cache = Rc::clone(&autoremove_cache);
        let pkg_status_lbl = pkg_status_lbl.clone();
        let pkg_autoremove_btn = pkg_autoremove_btn.clone();
        let rebuild_p = Rc::clone(&rebuild_pkg_list);
        let loaded_once = Rc::clone(&pkg_loaded_once);
        move || {
            loaded_once.set(true);
            pkg_status_lbl.set_text("Đang quét danh sách gói APT & Flatpak trên máy...");
            let (tx, rx) = async_channel::bounded::<(Vec<InstalledPkgInfo>, AutoremovePreview)>(1);
            thread::spawn(move || {
                let pkgs = list_installed_packages();
                let auto = preview_apt_autoremove();
                let _ = tx.send_blocking((pkgs, auto));
            });
            let ic = Rc::clone(&installed_cache);
            let ac = Rc::clone(&auto_cache);
            let auto_btn = pkg_autoremove_btn.clone();
            let rb = Rc::clone(&rebuild_p);
            glib::spawn_future_local(async move {
                if let Ok((pkgs, auto)) = rx.recv().await {
                    let count = auto.packages.len();
                    if count > 0 {
                        auto_btn.set_label(&format!("Dọn {} gói thừa", count));
                        auto_btn.set_sensitive(true);
                    } else {
                        auto_btn.set_label("Không có gói thừa");
                        auto_btn.set_sensitive(false);
                    }
                    *ic.borrow_mut() = pkgs;
                    *ac.borrow_mut() = auto;
                    rb();
                }
            });
        }
    });

    // Chuyển tab HeaderBar giữa Khám phá ↔ Quản lý gói
    {
        let stack_t = main_stack.clone();
        let rebuild_s = Rc::clone(&rebuild_sections);
        tab_discover_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                rebuild_s();
                stack_t.set_visible_child_name("browse");
            }
        });
    }
    {
        let stack_t = main_stack.clone();
        let reload_t = Rc::clone(&reload_pkg_inventory);
        let loaded_t = Rc::clone(&pkg_loaded_once);
        tab_packages_btn.connect_toggled(move |btn| {
            if btn.is_active() {
                stack_t.set_visible_child_name("packages");
                if !loaded_t.get() {
                    reload_t();
                }
            }
        });
    }
    {
        let reload_r = Rc::clone(&reload_pkg_inventory);
        pkg_refresh_btn.connect_clicked(move |_| reload_r());
    }

    // Các nút lọc trong Quản lý gói
    for (btn, mode) in [
        (&flt_user_btn, PkgFilterMode::UserInstalled),
        (&flt_flatpak_btn, PkgFilterMode::FlatpakOnly),
        (&flt_all_apt_btn, PkgFilterMode::AllAptManual),
        (&flt_repo_btn, PkgFilterMode::DebianRepoSearch),
    ] {
        let fm = Rc::clone(&pkg_filter_mode);
        let rb = Rc::clone(&rebuild_pkg_list);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                fm.set(mode);
                rb();
            }
        });
    }

    // Chạy tìm kiếm kho Debian 13 (APT)
    let trigger_repo_search: Rc<dyn Fn()> = Rc::new({
        let search_e = pkg_search_entry.clone();
        let flt_repo = flt_repo_btn.clone();
        let fm = Rc::clone(&pkg_filter_mode);
        let status_l = pkg_status_lbl.clone();
        let repo_c = Rc::clone(&repo_search_cache);
        let rb = Rc::clone(&rebuild_pkg_list);
        move || {
            let raw = search_e.text().to_string();
            let Some(clean_q) = sanitize_apt_search_query(&raw) else {
                status_l
                    .set_text("Vui lòng nhập ít nhất 2 ký tự hợp lệ để tìm trong kho Debian 13.");
                return;
            };
            fm.set(PkgFilterMode::DebianRepoSearch);
            flt_repo.set_active(true);
            status_l.set_text(&format!("Đang tìm \"{}\" trong kho Debian 13...", clean_q));
            let (tx, rx) = async_channel::bounded::<Vec<AptSearchResult>>(1);
            thread::spawn(move || {
                let installed = snapshot_installed_debs();
                let found = search_apt_repository(&clean_q, &installed);
                let _ = tx.send_blocking(found);
            });
            let rc = Rc::clone(&repo_c);
            let rb_c = Rc::clone(&rb);
            glib::spawn_future_local(async move {
                if let Ok(found) = rx.recv().await {
                    *rc.borrow_mut() = found;
                    rb_c();
                }
            });
        }
    });
    {
        let ts = Rc::clone(&trigger_repo_search);
        pkg_repo_search_btn.connect_clicked(move |_| ts());
    }
    {
        let ts = Rc::clone(&trigger_repo_search);
        pkg_search_entry.connect_activate(move |_| ts());
    }
    {
        let fm = Rc::clone(&pkg_filter_mode);
        let rb = Rc::clone(&rebuild_pkg_list);
        pkg_search_entry.connect_search_changed(move |_| {
            if fm.get() != PkgFilterMode::DebianRepoSearch {
                rb();
            }
        });
    }

    // Dọn gói thừa (autoremove) & Sửa gói lỗi (--fix-broken)
    {
        let auto_c = Rc::clone(&autoremove_cache);
        let win_a = window.clone();
        let worker_a = Rc::clone(&start_worker);
        let loaded_a = Rc::clone(&pkg_loaded_once);
        pkg_autoremove_btn.connect_clicked(move |_| {
            let preview = auto_c.borrow().clone();
            if preview.packages.is_empty() {
                return;
            }
            let sample: Vec<String> = preview.packages.iter().take(12).cloned().collect();
            let body = format!(
                "Sẽ gỡ {} gói thư viện không còn phần mềm nào sử dụng:\n{}{}",
                preview.packages.len(),
                sample.join(", "),
                if preview.packages.len() > 12 {
                    "..."
                } else {
                    ""
                }
            );
            let dlg = adw::MessageDialog::new(
                Some(&win_a),
                Some("Dọn các gói thừa không còn dùng?"),
                Some(&body),
            );
            dlg.add_response("cancel", "Hủy");
            dlg.add_response("clean", "Dọn ngay");
            dlg.set_response_appearance("clean", adw::ResponseAppearance::Suggested);
            dlg.set_close_response("cancel");
            let w_c = Rc::clone(&worker_a);
            let l_c = Rc::clone(&loaded_a);
            dlg.connect_response(None, move |_, resp| {
                if resp != "clean" {
                    return;
                }
                l_c.set(false);
                w_c(
                    "Đang dọn các gói thư viện thừa",
                    Box::new(move |tx| {
                        let _ = tx.send_blocking(WorkerEvent::Progress {
                            fraction: 0.35,
                            headline: "Đang chạy apt-get autoremove -y...".to_string(),
                            log_line: "pkexec apt-get autoremove -y".to_string(),
                        });
                        let (ok, err) = match invoke_self_pkexec("--pkexec-autoremove", &[]) {
                            Ok(()) => (vec!["Đã dọn sạch gói thừa".to_string()], Vec::new()),
                            Err(e) => (
                                Vec::new(),
                                vec![("Dọn gói thừa".to_string(), e.to_string())],
                            ),
                        };
                        let _ = tx.send_blocking(WorkerEvent::Finished {
                            action: WorkerActionKind::Remove,
                            succeeded: ok,
                            failed: err,
                            installed_after: detect_installed_catalog_ids(),
                            flatpak_status_after: detect_flatpak_status(),
                        });
                    }),
                );
            });
            dlg.present();
        });
    }
    {
        let worker_f = Rc::clone(&start_worker);
        let loaded_f = Rc::clone(&pkg_loaded_once);
        pkg_fix_broken_btn.connect_clicked(move |_| {
            loaded_f.set(false);
            worker_f(
                "Đang sửa lỗi phụ thuộc & cấu hình gói",
                Box::new(move |tx| {
                    let _ = tx.send_blocking(WorkerEvent::Progress {
                        fraction: 0.35,
                        headline: "Đang chạy dpkg --configure -a và apt-get install -f..."
                            .to_string(),
                        log_line: "pkexec caramos-app-center --pkexec-fix-broken".to_string(),
                    });
                    let (ok, err) = match invoke_self_pkexec("--pkexec-fix-broken", &[]) {
                        Ok(()) => (vec!["Hệ thống gói APT đã ổn định".to_string()], Vec::new()),
                        Err(e) => (Vec::new(), vec![("Sửa gói lỗi".to_string(), e.to_string())]),
                    };
                    let _ = tx.send_blocking(WorkerEvent::Finished {
                        action: WorkerActionKind::Install,
                        succeeded: ok,
                        failed: err,
                        installed_after: detect_installed_catalog_ids(),
                        flatpak_status_after: detect_flatpak_status(),
                    });
                }),
            );
        });
    }

    // Các nút trên trang Trình cài đặt `.deb`
    {
        let stack_db = main_stack.clone();
        let rebuild_db = Rc::clone(&rebuild_sections);
        let tab_d = tab_discover_btn.clone();
        deb_back_btn.connect_clicked(move |_| {
            rebuild_db();
            tab_d.set_active(true);
            stack_db.set_visible_child_name("browse");
        });
    }
    {
        let info_hp = Rc::clone(&pending_deb_info);
        deb_homepage_btn.connect_clicked(move |_| {
            if let Some(ref hp) = info_hp.borrow().as_ref().and_then(|d| d.homepage.clone()) {
                open_external_url(hp);
            }
        });
    }
    {
        let info_ln = Rc::clone(&pending_deb_info);
        let toast_ln = toast_overlay.clone();
        deb_launch_btn.connect_clicked(move |_| {
            if let Some(desktop_id) = info_ln
                .borrow()
                .as_ref()
                .and_then(|d| d.desktop_ids.first().cloned())
            {
                if !launch_installed_desktop_id(&desktop_id) {
                    toast_ln.add_toast(adw::Toast::new(
                        "Không mở trực tiếp được — hãy mở từ Trình đơn ứng dụng CaramOS.",
                    ));
                }
            }
        });
    }
    {
        let info_rm = Rc::clone(&pending_deb_info);
        let win_rm = window.clone();
        let worker_rm = Rc::clone(&start_worker);
        deb_remove_btn.connect_clicked(move |_| {
            let Some(info) = info_rm.borrow().clone() else {
                return;
            };
            confirm_and_remove_pkg(
                &win_rm,
                &info.package,
                &info.package,
                PkgSource::AptManual,
                Rc::clone(&worker_rm),
            );
        });
    }
    {
        let info_ins = Rc::clone(&pending_deb_info);
        let worker_ins = Rc::clone(&start_worker);
        let done_desk = Rc::clone(&pending_done_desktop_id);
        let loaded_ins = Rc::clone(&pkg_loaded_once);
        deb_install_btn.connect_clicked(move |_| {
            let Some(info) = info_ins.borrow().clone() else {
                return;
            };
            *done_desk.borrow_mut() = info.desktop_ids.first().cloned();
            loaded_ins.set(false);
            let pkg_title = format!("{} ({})", info.package, info.version);
            let src_path = info.source_path.clone();
            worker_ins(
                &format!("Đang cài đặt gói {}", pkg_title),
                Box::new(move |tx| {
                    let _ = tx.send_blocking(WorkerEvent::Progress {
                        fraction: 0.18,
                        headline: format!(
                            "Đang kiểm tra & sao chép {} vào vùng đệm an toàn...",
                            pkg_title
                        ),
                        log_line: format!("Tệp nguồn: {}", src_path.display()),
                    });
                    let staged = match stage_deb_for_pkexec(&src_path) {
                        Ok(s) => s,
                        Err(e) => {
                            let _ = tx.send_blocking(WorkerEvent::Finished {
                                action: WorkerActionKind::Install,
                                succeeded: Vec::new(),
                                failed: vec![(pkg_title, e)],
                                installed_after: detect_installed_catalog_ids(),
                                flatpak_status_after: detect_flatpak_status(),
                            });
                            return;
                        }
                    };
                    let mode_arg = match info.relation {
                        DebInstallRelation::SameVersion => "reinstall",
                        DebInstallRelation::Downgrade { .. } => "downgrade",
                        _ => "install",
                    };
                    let staged_str = staged.path().to_string_lossy().to_string();
                    let _ = tx.send_blocking(WorkerEvent::Progress {
                        fraction: 0.45,
                        headline: format!(
                            "Đang cài đặt {} và các gói phụ thuộc qua APT...",
                            pkg_title
                        ),
                        log_line: format!(
                            "pkexec caramos-app-center --pkexec-install-deb {} {}",
                            mode_arg, staged_str
                        ),
                    });
                    let (ok, err) = match invoke_self_pkexec(
                        "--pkexec-install-deb",
                        &[mode_arg.to_string(), staged_str],
                    ) {
                        Ok(()) => (vec![pkg_title], Vec::new()),
                        Err(e) => (Vec::new(), vec![(pkg_title, e.to_string())]),
                    };
                    drop(staged);
                    let _ = tx.send_blocking(WorkerEvent::Finished {
                        action: WorkerActionKind::Install,
                        succeeded: ok,
                        failed: err,
                        installed_after: detect_installed_catalog_ids(),
                        flatpak_status_after: detect_flatpak_status(),
                    });
                }),
            );
        });
    }

    // Lắng nghe yêu cầu mở tab Quản lý gói (`--packages`)
    {
        let tab_p = tab_packages_btn.clone();
        let win_p = window.clone();
        glib::spawn_future_local(async move {
            while pkg_tab_rx.recv().await.is_ok() {
                win_p.set_visible(true);
                win_p.present();
                tab_p.set_active(true);
            }
        });
    }

    // Lắng nghe yêu cầu cài tệp `.deb` (nhấp đúp từ Nautilus/Nemo hoặc chọn từ nút "Cài tệp .deb")
    {
        let win_d = window.clone();
        let stack_d = main_stack.clone();
        let info_slot = Rc::clone(&pending_deb_info);
        let title_l = deb_title_lbl.clone();
        let summary_l = deb_summary_lbl.clone();
        let badges_r = deb_badges_row.clone();
        let sim_card = deb_sim_card.clone();
        let sim_title = deb_sim_title.clone();
        let sim_detail = deb_sim_detail.clone();
        let meta_l = deb_meta_lbl.clone();
        let desc_l = deb_desc_lbl.clone();
        let hp_btn = deb_homepage_btn.clone();
        let files_buf = deb_files_buf.clone();
        let files_exp = deb_files_expander.clone();
        let launch_btn = deb_launch_btn.clone();
        let rm_btn = deb_remove_btn.clone();
        let ins_btn = deb_install_btn.clone();

        glib::spawn_future_local(async move {
            while let Ok(deb_path) = deb_rx.recv().await {
                win_d.set_visible(true);
                win_d.present();
                stack_d.set_visible_child_name("deb-install");

                *info_slot.borrow_mut() = None;
                title_l.set_text("Đang phân tích gói .deb...");
                summary_l.set_text(&deb_path.display().to_string());
                while let Some(ch) = badges_r.first_child() {
                    badges_r.remove(&ch);
                }
                sim_card.remove_css_class("hero-card-warning");
                sim_card.remove_css_class("hero-card-critical");
                sim_title.set_text("Đang kiểm tra gói phụ thuộc...");
                sim_detail
                    .set_text("Đang đọc siêu dữ liệu và chạy mô phỏng APT không cần mật khẩu...");
                meta_l.set_text("");
                desc_l.set_text("");
                hp_btn.set_visible(false);
                files_buf.set_text("");
                files_exp.set_expanded(false);
                launch_btn.set_visible(false);
                rm_btn.set_visible(false);
                ins_btn.set_sensitive(false);

                let (tx, rx) = async_channel::bounded::<
                    Result<(DebPackageInfo, DebSimulationResult), String>,
                >(1);
                let path_bg = deb_path.clone();
                thread::spawn(move || {
                    let res = inspect_deb_file(&path_bg).map(|info| {
                        let sim = if info.arch_compatible {
                            simulate_deb_install_with_relation(
                                &path_bg,
                                &info.package,
                                &info.relation,
                            )
                        } else {
                            DebSimulationResult {
                                ok: false,
                                extra_install_packages: Vec::new(),
                                upgraded_packages: Vec::new(),
                                removed_packages: Vec::new(),
                                error_detail: Some(format!(
                                    "Kiến trúc gói ({}) không khớp với máy tính này ({}). Hãy tải đúng bản {}.",
                                    info.architecture, info.host_architecture, info.host_architecture
                                )),
                            }
                        };
                        (info, sim)
                    });
                    let _ = tx.send_blocking(res);
                });

                if let Ok(result) = rx.recv().await {
                    match result {
                        Err(err_msg) => {
                            title_l.set_text("Không thể đọc tệp .deb");
                            summary_l.set_text(&deb_path.display().to_string());
                            sim_card.add_css_class("hero-card-critical");
                            sim_title.set_text("Tệp cài đặt không hợp lệ");
                            sim_detail.set_text(&err_msg);
                            ins_btn.set_label("Không thể cài");
                            ins_btn.set_sensitive(false);
                        }
                        Ok((info, sim)) => {
                            title_l.set_text(&info.package);
                            summary_l.set_text(if info.summary.is_empty() {
                                "Gói phần mềm Debian (.deb)"
                            } else {
                                &info.summary
                            });
                            badges_r.append(&badge(&format!("v{}", info.version), "badge-src"));
                            badges_r.append(&badge(
                                &info.architecture,
                                if info.arch_compatible {
                                    "badge-absent"
                                } else {
                                    "badge-rec"
                                },
                            ));
                            if info.installed_size_kib > 0 {
                                badges_r.append(&badge(
                                    &format!(
                                        "Cài đặt ~{}",
                                        format_kib_human(info.installed_size_kib)
                                    ),
                                    "badge-absent",
                                ));
                            }
                            let (status_badge_txt, status_badge_cls, cta_label, is_installed_now) =
                                match &info.relation {
                                    DebInstallRelation::NotInstalled => {
                                        ("Chưa cài", "badge-absent", "Cài đặt gói .deb", false)
                                    }
                                    DebInstallRelation::SameVersion => (
                                        "Đã cài đúng phiên bản này",
                                        "badge-ok",
                                        "Cài đặt lại",
                                        true,
                                    ),
                                    DebInstallRelation::Upgrade { installed_version } => (
                                        if installed_version.is_empty() {
                                            "Bản nâng cấp"
                                        } else {
                                            "Có thể nâng cấp"
                                        },
                                        "badge-rec",
                                        "Cập nhật lên bản mới",
                                        true,
                                    ),
                                    DebInstallRelation::Downgrade { .. } => (
                                        "Phiên bản cũ hơn máy",
                                        "badge-rec",
                                        "Hạ cấp phiên bản",
                                        true,
                                    ),
                                };
                            badges_r.append(&badge(status_badge_txt, status_badge_cls));

                            let mut meta_lines = vec![format!(
                                "Tệp nguồn: {} ({})",
                                info.source_path.display(),
                                format_kib_human(info.file_size_bytes / 1024)
                            )];
                            match &info.relation {
                                DebInstallRelation::Upgrade { installed_version }
                                | DebInstallRelation::Downgrade { installed_version } => {
                                    meta_lines.push(format!(
                                        "Phiên bản đang cài trên máy: {}",
                                        installed_version
                                    ));
                                }
                                _ => {}
                            }
                            if !info.maintainer.is_empty() {
                                meta_lines.push(format!("Nhà phát triển: {}", info.maintainer));
                            }
                            if !info.section.is_empty() {
                                meta_lines.push(format!("Nhóm phần mềm: {}", info.section));
                            }
                            meta_l.set_text(&meta_lines.join("\n"));
                            desc_l.set_text(&info.long_description);
                            desc_l.set_visible(!info.long_description.is_empty());
                            hp_btn.set_visible(info.homepage.is_some());

                            files_exp.set_label(Some(&format!(
                                "Xem trước {} tệp tin sẽ cài vào hệ thống",
                                info.total_files
                            )));
                            let mut files_txt = info.files.join("\n");
                            if info.total_files > info.files.len() {
                                files_txt.push_str(&format!(
                                    "\n... (+{} tệp khác)",
                                    info.total_files.saturating_sub(info.files.len())
                                ));
                            }
                            files_buf.set_text(&files_txt);

                            if sim.ok {
                                if !sim.removed_packages.is_empty() {
                                    sim_card.add_css_class("hero-card-warning");
                                    sim_title.set_text(
                                        "Cảnh báo: gói này yêu cầu gỡ một số gói đang cài",
                                    );
                                    sim_detail.set_text(&format!(
                                        "Gói sẽ bị gỡ: {}. Phụ thuộc cài thêm: {}.",
                                        sim.removed_packages.join(", "),
                                        if sim.extra_install_packages.is_empty() {
                                            "không có".to_string()
                                        } else {
                                            sim.extra_install_packages.join(", ")
                                        }
                                    ));
                                } else if sim.extra_install_packages.is_empty()
                                    && sim.upgraded_packages.is_empty()
                                {
                                    sim_title.set_text("✓ Sẵn sàng cài đặt ngay");
                                    sim_detail.set_text(
                                        "Đầy đủ gói phụ thuộc trên máy — không cần tải thêm thư viện phụ trợ.",
                                    );
                                } else {
                                    sim_title.set_text(&format!(
                                        "✓ Sẵn sàng cài đặt (tự động tải thêm {} gói phụ thuộc)",
                                        sim.extra_install_packages.len()
                                    ));
                                    let sample: Vec<String> = sim
                                        .extra_install_packages
                                        .iter()
                                        .take(10)
                                        .cloned()
                                        .collect();
                                    sim_detail.set_text(&format!(
                                        "APT sẽ tự động giải quyết phụ thuộc: {}{}",
                                        sample.join(", "),
                                        if sim.extra_install_packages.len() > 10 {
                                            "..."
                                        } else {
                                            ""
                                        }
                                    ));
                                }
                                ins_btn.set_sensitive(info.arch_compatible);
                            } else {
                                sim_card.add_css_class("hero-card-critical");
                                sim_title.set_text("Không thỏa mãn điều kiện cài đặt");
                                sim_detail.set_text(
                                    sim.error_detail
                                        .as_deref()
                                        .unwrap_or("Gói có xung đột phụ thuộc với Debian 13."),
                                );
                                ins_btn.set_sensitive(false);
                            }

                            ins_btn.set_label(cta_label);
                            launch_btn
                                .set_visible(is_installed_now && !info.desktop_ids.is_empty());
                            let protected = is_protected_system_package(&info.package);
                            rm_btn.set_visible(is_installed_now && !protected);
                            *info_slot.borrow_mut() = Some(info);
                        }
                    }
                }
            }
        });
    }

    // Lắng nghe yêu cầu mở tài liệu văn phòng (`--open-document`) kể cả khi cửa sổ đã mở sẵn
    {
        let win_doc = window.clone();
        glib::spawn_future_local(async move {
            while let Ok(prompt) = doc_rx.recv().await {
                win_doc.set_visible(true);
                win_doc.present();
                show_open_document_dialog(&win_doc, prompt);
            }
        });
    }

    // Lắng nghe liên kết sâu `caramos-app://install/<Flathub-id>`
    {
        let stack_l = main_stack.clone();
        let title_l = link_title.clone();
        let desc_l = link_desc.clone();
        let meta_l = link_meta.clone();
        let btn_l = link_install_btn.clone();
        let pending_l = Rc::clone(&pending_link_flathub_id);
        glib::spawn_future_local(async move {
            while let Ok(raw_uri) = link_rx.recv().await {
                let app_id = match parse_install_link(&raw_uri) {
                    Ok(id) => id,
                    Err(e) => {
                        title_l.set_text("Liên kết cài đặt không hợp lệ");
                        desc_l.set_text(&e.to_string());
                        meta_l.set_text("");
                        btn_l.set_sensitive(false);
                        stack_l.set_visible_child_name("link-confirm");
                        continue;
                    }
                };

                title_l.set_text("Đang tra cứu thông tin từ Flathub...");
                desc_l.set_text(&app_id);
                meta_l.set_text("");
                btn_l.set_sensitive(false);
                stack_l.set_visible_child_name("link-confirm");

                let (lu_tx, lu_rx) = async_channel::bounded::<LinkLookupResult>(1);
                let id_bg = app_id.clone();
                thread::spawn(move || {
                    let result = if let Some(entry) = find_catalog_app_by_flathub_id(&id_bg) {
                        LinkLookupResult::Ready {
                            app_id: id_bg.clone(),
                            title: entry.name.to_string(),
                            summary: entry.summary.to_string(),
                            developer: "Danh mục CaramOS".to_string(),
                            licence: entry.licence_note.to_string(),
                            homepage: Some(entry.website.to_string()),
                            already_installed: is_flatpak_installed(&id_bg),
                        }
                    } else {
                        match fetch_flathub_app_meta(&id_bg) {
                            Ok(FlathubAppMeta {
                                id,
                                name,
                                summary,
                                developer_name,
                                project_license,
                                urls,
                            }) => LinkLookupResult::Ready {
                                already_installed: is_flatpak_installed(&id),
                                app_id: id,
                                title: name,
                                summary,
                                developer: developer_name
                                    .unwrap_or_else(|| "Cộng đồng Flathub".to_string()),
                                licence: project_license
                                    .unwrap_or_else(|| "Theo trang Flathub".to_string()),
                                homepage: urls.get("homepage").cloned(),
                            },
                            Err(e) => LinkLookupResult::Error {
                                message: e.to_string(),
                            },
                        }
                    };
                    let _ = lu_tx.send_blocking(result);
                });

                if let Ok(res) = lu_rx.recv().await {
                    match res {
                        LinkLookupResult::Ready {
                            app_id,
                            title,
                            summary,
                            developer,
                            licence,
                            homepage,
                            already_installed,
                        } => {
                            title_l.set_text(&title);
                            desc_l.set_text(&summary);
                            let mut info = format!(
                                "Mã Flathub: {}\nNhà phát triển: {}\nGiấy phép: {}",
                                app_id, developer, licence
                            );
                            if let Some(hp) = homepage {
                                info.push_str(&format!("\nTrang chủ: {}", hp));
                            }
                            meta_l.set_text(&info);
                            *pending_l.borrow_mut() = Some(app_id);
                            if already_installed {
                                btn_l.set_label("Đã được cài trên máy");
                                btn_l.set_sensitive(false);
                            } else {
                                btn_l.set_label("Cài đặt từ Flathub");
                                btn_l.set_sensitive(true);
                            }
                        }
                        LinkLookupResult::Error { message } => {
                            title_l.set_text("Không tải được thông tin ứng dụng");
                            desc_l.set_text(&message);
                            meta_l.set_text("");
                            btn_l.set_sensitive(false);
                        }
                    }
                }
            }
        });
    }

    window.present();
}

fn build_app_icon_widget(entry: &AppEntry) -> gtk4::Image {
    let icon_dir = Path::new("/usr/share/caramos-app-center/icons");
    let stems: &[&str] = match entry.id {
        "onlyoffice" => &["onlyoffice", "onlyoffice-desktopeditors"],
        "wps-office" => &["wps-office", "wps"],
        "libreoffice" => &["libreoffice", "libreoffice-writer"],
        "google-chrome" => &["google-chrome", "chrome"],
        "coccoc" => &["coccoc", "coc-coc"],
        "microsoft-edge" => &["microsoft-edge", "edge"],
        "brave" => &["brave", "brave-browser"],
        "firefox" => &["firefox", "firefox-esr"],
        "zalo-full" => &["zalo-full", "zalo"],
        "telegram" => &["telegram", "telegram-desktop"],
        "zoom" => &["zoom"],
        "teams" => &["teams", "teams-for-linux"],
        "discord" => &["discord"],
        "ms-fonts" => &["ms-fonts", "fonts"],
        "thunderbird" => &["thunderbird"],
        "obsidian" => &["obsidian"],
        "rustdesk" => &["rustdesk"],
        "openconnect" => &["openconnect", "vpn"],
        "vlc" => &["vlc"],
        "spotify" => &["spotify"],
        "obs-studio" => &["obs-studio", "obs"],
        "kdenlive" => &["kdenlive"],
        "gimp" => &["gimp"],
        "inkscape" => &["inkscape"],
        "gcompris" => &["gcompris"],
        "tuxpaint" => &["tuxpaint"],
        "kolourpaint" => &["kolourpaint"],
        "kturtle" => &["kturtle"],
        "klavaro" => &["klavaro"],
        "turbowarp" => &["turbowarp", "scratch"],
        "thonny" => &["thonny"],
        "geogebra" => &["geogebra"],
        "stellarium" => &["stellarium"],
        _ => &[entry.id],
    };
    for stem in stems {
        for ext in ["png", "svg"] {
            let candidate = icon_dir.join(format!("{}.{}", stem, ext));
            if candidate.is_file() {
                let img = gtk4::Image::from_file(&candidate);
                img.set_pixel_size(36);
                return img;
            }
        }
    }
    let img = gtk4::Image::from_icon_name(entry.icon_name);
    img.set_pixel_size(36);
    img
}

fn execute_batch_install(entries: Vec<&'static AppEntry>, tx: async_channel::Sender<WorkerEvent>) {
    let total = entries.len().max(1) as f64;
    let mut succeeded: Vec<String> = Vec::new();
    let mut failed: Vec<(String, String)> = Vec::new();
    let mut apt_groups: Vec<(String, Vec<String>)> = Vec::new();
    let mut temp_debs: Vec<PathBuf> = Vec::new();
    let mut appimage_entries: Vec<&'static AppEntry> = Vec::new();
    let mut flatpak_entries: Vec<&'static AppEntry> = Vec::new();

    for (idx, entry) in entries.iter().enumerate() {
        let base_frac = (idx as f64 / total) * 0.45;
        match entry.source {
            InstallSource::Preinstalled { .. } => {}
            InstallSource::Apt { packages, .. } => {
                let pkgs: Vec<String> = packages.iter().map(|p| (*p).to_string()).collect();
                if !pkgs.is_empty() {
                    apt_groups.push((entry.name.to_string(), pkgs));
                }
            }
            InstallSource::GithubDeb { repo, .. } => {
                let _ = tx.send_blocking(WorkerEvent::Progress {
                    fraction: base_frac,
                    headline: format!("Đang tải gói cài đặt {}...", entry.name),
                    log_line: format!("Tải GitHub release: {}", repo),
                });
                match download_github_deb_to_tmp(repo, entry.id) {
                    Ok(path) => {
                        apt_groups.push((entry.name.to_string(), vec![path.display().to_string()]));
                        temp_debs.push(path);
                    }
                    Err(e) => failed.push((entry.name.to_string(), e.to_string())),
                }
            }
            InstallSource::DirectDeb { url, .. } => {
                let _ = tx.send_blocking(WorkerEvent::Progress {
                    fraction: base_frac,
                    headline: format!("Đang tải gói cài đặt {}...", entry.name),
                    log_line: format!("Tải trực tiếp: {}", url),
                });
                match download_direct_deb_to_tmp(url, entry.id) {
                    Ok(path) => {
                        apt_groups.push((entry.name.to_string(), vec![path.display().to_string()]));
                        temp_debs.push(path);
                    }
                    Err(e) => failed.push((entry.name.to_string(), e.to_string())),
                }
            }
            InstallSource::GithubAppImage { .. } => appimage_entries.push(entry),
            InstallSource::Flatpak { .. } => flatpak_entries.push(entry),
            InstallSource::ExternalWebsite { url } => {
                let _ = Command::new("xdg-open").arg(url).spawn();
                succeeded.push(entry.name.to_string());
            }
        }
    }

    if !flatpak_entries.is_empty() && detect_flatpak_status() == FlatpakStatus::MissingBinary {
        apt_groups.push(("Flatpak".to_string(), vec!["flatpak".to_string()]));
    }

    if !apt_groups.is_empty() {
        let apt_names: Vec<String> = apt_groups.iter().map(|(n, _)| n.clone()).collect();
        let group_targets: Vec<Vec<String>> = apt_groups.iter().map(|(_, t)| t.clone()).collect();
        let flat_targets: Vec<String> = group_targets.iter().flatten().cloned().collect();
        let _ = tx.send_blocking(WorkerEvent::Progress {
            fraction: 0.5,
            headline: format!(
                "Đang cài {} (chỉ hỏi mật khẩu quản trị một lần)...",
                apt_names.join(", ")
            ),
            log_line: format!("pkexec apt-get install {}", flat_targets.join(" ")),
        });
        if apt_groups.len() == 1 {
            match invoke_self_pkexec("--pkexec-install", &flat_targets) {
                Ok(()) => succeeded.extend(apt_names),
                Err(CaramDesktopError::AuthCancelled) => {
                    for name in apt_names {
                        failed.push((name, "Đã hủy xác thực quyền quản trị".to_string()));
                    }
                }
                Err(e) => {
                    for name in apt_names {
                        failed.push((name, e.to_string()));
                    }
                }
            }
        } else {
            match invoke_self_pkexec_batch(&group_targets) {
                Ok(outcomes) => {
                    for (name, res) in apt_names.into_iter().zip(outcomes) {
                        match res {
                            Ok(()) => succeeded.push(name),
                            Err(msg) => failed.push((name, msg)),
                        }
                    }
                }
                Err(CaramDesktopError::AuthCancelled) => {
                    for name in apt_names {
                        failed.push((name, "Đã hủy xác thực quyền quản trị".to_string()));
                    }
                }
                Err(e) => {
                    for name in apt_names {
                        failed.push((name, e.to_string()));
                    }
                }
            }
        }
    }

    for deb in temp_debs {
        let _ = fs::remove_file(deb);
    }

    if succeeded
        .iter()
        .any(|name| name == "Chữ ký số & USB Token VN")
    {
        if let Some(home) = env::var_os("HOME").map(PathBuf::from) {
            let report = caramos_desktop::vn_office::register_opensc_in_firefox_profiles(&home);
            let msg = format!(
                "PKCS#11 Firefox ESR: đăng ký mới {}, đã có sẵn {}, lỗi {}",
                report.registered.len(),
                report.already_present.len(),
                report.failed.len()
            );
            let _ = tx.send_blocking(WorkerEvent::Progress {
                fraction: 0.54,
                headline: "Đang cấu hình USB Token cho Firefox ESR...".to_string(),
                log_line: msg,
            });
        }
    }

    let ai_total = appimage_entries.len().max(1) as f64;
    for (idx, entry) in appimage_entries.iter().enumerate() {
        if let InstallSource::GithubAppImage {
            repo,
            binary_name,
            desktop_name,
            categories,
        } = entry.source
        {
            let frac = 0.50 + ((idx as f64) / ai_total) * 0.12;
            let _ = tx.send_blocking(WorkerEvent::Progress {
                fraction: frac,
                headline: format!("Đang tải và cài {}...", entry.name),
                log_line: format!("Tải GitHub AppImage: {}", repo),
            });
            match install_github_appimage(
                repo,
                entry.id,
                binary_name,
                desktop_name,
                entry.icon_name,
                categories,
            ) {
                Ok(()) => succeeded.push(entry.name.to_string()),
                Err(e) => failed.push((entry.name.to_string(), e.to_string())),
            }
        }
    }

    if !flatpak_entries.is_empty() {
        if let Err(e) = add_user_flathub_remote() {
            let _ = tx.send_blocking(WorkerEvent::Progress {
                fraction: 0.54,
                headline: "Đang kiểm tra kho ứng dụng Flathub...".to_string(),
                log_line: e,
            });
        }
    }

    let fp_total = flatpak_entries.len().max(1) as f64;
    for (idx, entry) in flatpak_entries.iter().enumerate() {
        if let InstallSource::Flatpak { app_id } = entry.source {
            let frac = 0.55 + ((idx as f64) / fp_total) * 0.42;
            let _ = tx.send_blocking(WorkerEvent::Progress {
                fraction: frac,
                headline: format!("Đang cài {} từ Flathub...", entry.name),
                log_line: format!("flatpak install --user flathub {}", app_id),
            });
            match install_flatpak_app(app_id) {
                Ok(()) => succeeded.push(entry.name.to_string()),
                Err(e) => failed.push((entry.name.to_string(), e.to_string())),
            }
        }
    }

    let only_external = !entries.is_empty()
        && entries
            .iter()
            .all(|e| matches!(e.source, InstallSource::ExternalWebsite { .. }));
    let _ = tx.send_blocking(WorkerEvent::Finished {
        action: if only_external {
            WorkerActionKind::OpenWebsite
        } else {
            WorkerActionKind::Install
        },
        succeeded,
        failed,
        installed_after: detect_installed_catalog_ids(),
        flatpak_status_after: detect_flatpak_status(),
    });
}

fn show_app_info_dialog(parent: &adw::ApplicationWindow, entry: &'static AppEntry) {
    let dialog = adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(entry.name)
        .default_width(500)
        .build();

    let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    vbox.append(&adw::HeaderBar::new());

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    body.set_margin_start(20);
    body.set_margin_end(20);
    body.set_margin_top(16);
    body.set_margin_bottom(20);

    body.append(&text_label(entry.summary, &[]));
    body.append(&text_label("Ưu điểm", &["section-heading"]));
    for p in entry.pros {
        body.append(&bullet_line("✓", "pro-mark", p, false));
    }

    if !entry.cons.is_empty() {
        body.append(&text_label("Lưu ý", &["section-heading"]));
        for c in entry.cons {
            body.append(&bullet_line("−", "con-mark", c, true));
        }
    }

    body.append(&text_label(
        &format!(
            "Nguồn cài đặt: {}\nGiấy phép: {}\nDung lượng ước tính: {}",
            entry.source.badge_label(),
            entry.licence_note,
            format_size_mb(entry.size_mb)
        ),
        &["dim-label", "secondary"],
    ));

    let btn_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    btn_row.set_halign(gtk4::Align::End);
    let web_btn = gtk4::Button::with_label("Trang chủ");
    web_btn.add_css_class("pill-outline");
    let url = entry.website;
    web_btn.connect_clicked(move |_| open_external_url(url));
    let close_btn = gtk4::Button::with_label("Đóng");
    close_btn.add_css_class("pill");
    close_btn.add_css_class("suggested-action");
    let dlg_close = dialog.clone();
    close_btn.connect_clicked(move |_| dlg_close.close());
    btn_row.append(&web_btn);
    btn_row.append(&close_btn);
    body.append(&btn_row);

    vbox.append(&body);
    dialog.set_content(Some(&vbox));
    dialog.present();
}

fn confirm_and_remove_pkg(
    parent: &adw::ApplicationWindow,
    pkg_id: &str,
    display_name: &str,
    source: PkgSource,
    start_worker: WorkerLauncher,
) {
    if source == PkgSource::AptManual && is_protected_system_package(pkg_id) {
        return;
    }
    let body = format!(
        "Gói {} sẽ được gỡ khỏi hệ thống. Tệp tài liệu cá nhân trong thư mục Home vẫn được giữ nguyên.",
        display_name
    );
    let dlg = adw::MessageDialog::new(
        Some(parent),
        Some(&format!("Gỡ {}?", display_name)),
        Some(&body),
    );
    dlg.add_response("cancel", "Hủy");
    dlg.add_response("remove", "Gỡ cài đặt");
    dlg.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    dlg.set_close_response("cancel");

    let id_owned = pkg_id.to_string();
    let name_owned = display_name.to_string();
    dlg.connect_response(None, move |_, resp| {
        if resp != "remove" {
            return;
        }
        let id_bg = id_owned.clone();
        let name_bg = name_owned.clone();
        start_worker(
            &format!("Đang gỡ {}", name_bg),
            Box::new(move |tx| {
                let _ = tx.send_blocking(WorkerEvent::Progress {
                    fraction: 0.35,
                    headline: format!("Đang gỡ cài đặt {}...", name_bg),
                    log_line: format!("Gỡ gói {}", id_bg),
                });
                let result = match source {
                    PkgSource::Flatpak => remove_flatpak_app(&id_bg),
                    PkgSource::AptManual => {
                        invoke_self_pkexec("--pkexec-remove", std::slice::from_ref(&id_bg))
                    }
                };
                let (ok, err) = match result {
                    Ok(()) => (vec![name_bg], Vec::new()),
                    Err(e) => (Vec::new(), vec![(name_bg, e.to_string())]),
                };
                let _ = tx.send_blocking(WorkerEvent::Finished {
                    action: WorkerActionKind::Remove,
                    succeeded: ok,
                    failed: err,
                    installed_after: detect_installed_catalog_ids(),
                    flatpak_status_after: detect_flatpak_status(),
                });
            }),
        );
    });
    dlg.present();
}

fn show_confirm_uninstall_dialog(
    parent: &adw::ApplicationWindow,
    entry: &'static AppEntry,
    start_worker: WorkerLauncher,
) {
    let body = format!(
        "Ứng dụng {} sẽ được gỡ khỏi máy. Các tệp tài liệu và dữ liệu cá nhân của bạn vẫn được giữ nguyên.",
        entry.name
    );
    let dlg = adw::MessageDialog::new(
        Some(parent),
        Some(&format!("Gỡ {}?", entry.name)),
        Some(&body),
    );
    dlg.add_response("cancel", "Hủy");
    dlg.add_response("remove", "Gỡ cài đặt");
    dlg.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    dlg.set_close_response("cancel");

    dlg.connect_response(None, move |_, resp| {
        if resp != "remove" {
            return;
        }
        start_worker(
            &format!("Đang gỡ {}", entry.name),
            Box::new(move |tx| {
                let _ = tx.send_blocking(WorkerEvent::Progress {
                    fraction: 0.35,
                    headline: format!("Đang gỡ cài đặt {}...", entry.name),
                    log_line: format!("Gỡ ứng dụng {}", entry.id),
                });
                let result = match entry.source {
                    InstallSource::Preinstalled { .. } | InstallSource::ExternalWebsite { .. } => {
                        Ok(())
                    }
                    InstallSource::Flatpak { app_id } => remove_flatpak_app(app_id),
                    InstallSource::Apt { packages, .. } => {
                        let pkgs: Vec<String> = packages.iter().map(|s| (*s).to_string()).collect();
                        invoke_self_pkexec("--pkexec-remove", &pkgs)
                    }
                    InstallSource::GithubAppImage { binary_name, .. } => {
                        remove_github_appimage(entry.id, binary_name)
                    }
                    InstallSource::GithubDeb { remove_pkgs, .. }
                    | InstallSource::DirectDeb { remove_pkgs, .. } => {
                        let pkgs: Vec<String> =
                            remove_pkgs.iter().map(|s| (*s).to_string()).collect();
                        invoke_self_pkexec("--pkexec-remove", &pkgs)
                    }
                };
                let (ok, err) = match result {
                    Ok(()) => (vec![entry.name.to_string()], Vec::new()),
                    Err(e) => (Vec::new(), vec![(entry.name.to_string(), e.to_string())]),
                };
                let _ = tx.send_blocking(WorkerEvent::Finished {
                    action: WorkerActionKind::Remove,
                    succeeded: ok,
                    failed: err,
                    installed_after: detect_installed_catalog_ids(),
                    flatpak_status_after: detect_flatpak_status(),
                });
            }),
        );
    });
    dlg.present();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn initial_scan_skips_default_office_when_any_office_installed() {
        let mut st = AppState::new();
        let mut installed = HashSet::new();
        installed.insert("libreoffice".to_string());
        st.apply_initial_scan(installed, FlatpakStatus::Ready);

        assert!(!st.selected_ids.contains("onlyoffice"));
        assert!(st.selected_ids.contains("google-chrome"));
        assert!(st.selected_ids.contains("zalo-full"));
    }

    #[test]
    fn classify_office_kind_distinguishes_sheets_slides_and_docs() {
        assert_eq!(
            classify_office_kind(&[
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet".to_string()
            ]),
            "bảng tính (Excel / Calc)"
        );
        assert_eq!(
            classify_office_kind(&[
                "application/vnd.openxmlformats-officedocument.presentationml.presentation"
                    .to_string()
            ]),
            "bài trình chiếu (PowerPoint / Impress)"
        );
        assert_eq!(
            classify_office_kind(&["application/msword".to_string()]),
            "văn bản (Word / Writer)"
        );
    }
}
