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

//! Góp ý & Báo lỗi CaramOS (`caramos-help`), Hướng dẫn làm quen lần đầu (`--guide` / `--first-boot-guide`)
//! và Bộ chọn màu nhấn Control Center (`--accent-picker`):
//! - Gửi báo lỗi, hỗ trợ driver và góp ý trực tiếp qua cổng Cloudflare Pages (`https://caramos-report.pages.dev/api/report`,
//!   có thể ghi đè qua `/etc/caramos-report-url` hoặc `CARAMOS_REPORT_URL`), tự động đính kèm cấu hình phần cứng
//!   & nhật ký đã ẩn danh mà không đòi người dùng có tài khoản GitHub (kể cả khi repo ở chế độ Private).
//! - Tương thích đầy đủ với applet thanh tác vụ `caramos-help@caramos` (`~/.local/state/caramos-help/requests.json`,
//!   `--refresh`, `--requests`, `--type os|driver|bug|feedback`) và `caramos-control-center@caramos` (`--accent-picker`).

use caramos_desktop::{
    apply_gtk_renderer_guard, build_caramos_logo_image, caramos_report_portal_url,
    detect_kernel_release, detect_virtual_machine, install_caramos_css, is_live_environment,
    open_external_url, read_caramos_edition, read_caramos_version, redact_sensitive_log,
    run_full_hardware_scan,
};
use gtk4::{gdk, gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::env;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::thread;
use std::time::Duration;
use tempfile::NamedTempFile;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const APP_ID: &str = "org.caramos.Help";
const GUIDE_APP_ID: &str = "org.caramos.Guide";
const ACCENT_APP_ID: &str = "org.caramos.AccentPicker";
const CC_SCHEMA: &str = "net.vietnamlinuxfamily.caramos.control-center";

const ACCENT_PRESETS: &[(&str, &str)] = &[
    ("#f59f22", "Cam khế CaramOS"),
    ("#3584e4", "Xanh dương"),
    ("#1a9aa0", "Xanh ngọc"),
    ("#2e9e57", "Xanh lá rừng"),
    ("#8c5dd8", "Tím"),
    ("#d9488b", "Hồng"),
    ("#e0353b", "Đỏ"),
    ("#66707c", "Xám đá"),
];

const MIN_MESSAGE_UTF16: usize = 10;
const MAX_MESSAGE_UTF16: usize = 5000;
const MAX_CONTACT_UTF16: usize = 200;
const HISTORY_LIMIT: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestKind {
    Driver,
    Os,
    Bug,
    Feedback,
}

impl RequestKind {
    fn from_cli(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "driver" => Self::Driver,
            "bug" => Self::Bug,
            "feedback" => Self::Feedback,
            _ => Self::Os,
        }
    }

    fn api_str(self) -> &'static str {
        match self {
            Self::Driver => "driver",
            Self::Os => "os",
            Self::Bug => "bug",
            Self::Feedback => "feedback",
        }
    }

    fn title_prefix(self) -> &'static str {
        match self {
            Self::Driver => "[Driver]",
            Self::Os => "[Hỗ trợ]",
            Self::Bug => "[Báo lỗi]",
            Self::Feedback => "[Góp ý]",
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Self::Driver => {
                "Mô tả thiết bị chưa nhận driver (ví dụ: Wi-Fi chập chờn, máy in Canon LBP2900 chưa in được, không có tiếng...)"
            }
            Self::Os => {
                "Bạn đang vướng ở đâu trên CaramOS? Hãy kể rõ thao tác bạn vừa làm để nhà phát triển dễ hướng dẫn..."
            }
            Self::Bug => {
                "Ứng dụng hoặc tính năng nào làm sai? Nêu các bước để tái hiện lỗi và kết quả bạn mong đợi..."
            }
            Self::Feedback => {
                "Ý tưởng, đề xuất hoặc góp ý của bạn để bản CaramOS Debian 13 ngày càng hoàn thiện hơn..."
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
struct CliOptions {
    guide: bool,
    first_boot_guide: bool,
    accent_picker: bool,
    refresh_only: bool,
    open_requests: bool,
    initial_kind: Option<RequestKind>,
    initial_message: Option<String>,
    log_path: Option<PathBuf>,
}

fn parse_cli_args(args: &[String]) -> CliOptions {
    let mut opts = CliOptions::default();
    let mut iter = args.iter().skip(1);
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--guide" | "--welcome" => opts.guide = true,
            "--first-boot-guide" => opts.first_boot_guide = true,
            "--accent-picker" => opts.accent_picker = true,
            "--refresh" => opts.refresh_only = true,
            "--requests" => opts.open_requests = true,
            "--type" => {
                if let Some(val) = iter.next() {
                    opts.initial_kind = Some(RequestKind::from_cli(val));
                }
            }
            "--message" => {
                if let Some(val) = iter.next() {
                    opts.initial_message = Some(val.clone());
                }
            }
            "--log" => {
                if let Some(val) = iter.next() {
                    opts.log_path = Some(PathBuf::from(val));
                }
            }
            _ => {
                if let Some(val) = arg.strip_prefix("--type=") {
                    opts.initial_kind = Some(RequestKind::from_cli(val));
                } else if let Some(val) = arg.strip_prefix("--message=") {
                    opts.initial_message = Some(val.to_string());
                } else if let Some(val) = arg.strip_prefix("--log=") {
                    opts.log_path = Some(PathBuf::from(val));
                }
            }
        }
    }
    opts
}

// ============================================================================
// 1. TIỆN ÍCH CHUỖI, TẠO LINK GITHUB ISSUES & LỊCH SỬ `requests.json`
// ============================================================================

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

fn truncate_utf16(text: &str, max_units: usize) -> String {
    let mut used = 0usize;
    let mut out = String::new();
    for ch in text.chars() {
        let units = ch.len_utf16();
        if used.saturating_add(units) > max_units {
            break;
        }
        used = used.saturating_add(units);
        out.push(ch);
    }
    out
}

fn url_encode_query_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len().saturating_mul(2));
    for &b in input.as_bytes() {
        let safe = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if safe {
            out.push(b as char);
        } else {
            out.push('%');
            let hi = b >> 4;
            let lo = b & 0x0f;
            let hex = |n: u8| -> char {
                match n {
                    0..=9 => (b'0' + n) as char,
                    _ => (b'A' + (n - 10)) as char,
                }
            };
            out.push(hex(hi));
            out.push(hex(lo));
        }
    }
    out
}

fn ui_language() -> String {
    for key in ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && trimmed != "C" && trimmed != "POSIX" {
                let code = trimmed
                    .split(['.', '_', ':', '-'])
                    .next()
                    .unwrap_or("vi")
                    .to_ascii_lowercase();
                if !code.is_empty() {
                    return code;
                }
            }
        }
    }
    "vi".to_string()
}

fn iso8601_now() -> String {
    Command::new("date")
        .arg("-Iseconds")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "2026-01-01T00:00:00+07:00".to_string())
}

fn history_file_path() -> PathBuf {
    let state_base = env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    state_base.join("caramos-help").join("requests.json")
}

fn first_boot_guide_marker_path() -> Option<PathBuf> {
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("caramos").join("first-boot-guide-done"))
}

fn consume_first_boot_guide_trigger() -> bool {
    if is_live_environment() {
        return false;
    }
    let Some(marker) = first_boot_guide_marker_path() else {
        return false;
    };
    if marker.exists() {
        return false;
    }
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&marker, b"1\n");
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredRequest {
    #[serde(default)]
    id: String,
    url: String,
    #[serde(rename = "type", default = "default_req_type")]
    kind: String,
    #[serde(default)]
    sent: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    public: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replied: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    finished: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answers: Option<u32>,
}

fn default_req_type() -> String {
    "bug".to_string()
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoredRequestsFile {
    #[serde(default)]
    requests: Vec<StoredRequest>,
}

fn load_stored_requests(path: &Path) -> Vec<StoredRequest> {
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(parsed) = serde_json::from_str::<StoredRequestsFile>(&raw) else {
        return Vec::new();
    };
    parsed
        .requests
        .into_iter()
        .filter(|item| item.url.starts_with("https://"))
        .collect()
}

fn save_stored_requests(path: &Path, items: &[StoredRequest]) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if fs::create_dir_all(parent).is_err() {
        return false;
    }
    let Ok(mut tmp) = NamedTempFile::new_in(parent) else {
        return false;
    };
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o600));
    }
    let capped: Vec<StoredRequest> = items.iter().take(HISTORY_LIMIT).cloned().collect();
    let payload = StoredRequestsFile { requests: capped };
    let Ok(json_bytes) = serde_json::to_vec_pretty(&payload) else {
        return false;
    };
    if tmp.write_all(&json_bytes).is_err() || tmp.as_file().sync_all().is_err() {
        return false;
    }
    tmp.persist(path).is_ok()
}

fn remember_submitted_report(ticket_id: &str, url: &str, kind: RequestKind, summary: &str) {
    if !url.starts_with("https://") {
        return;
    }
    let path = history_file_path();
    let existing = load_stored_requests(&path);
    let flat_msg = truncate_utf16(
        &summary.split_whitespace().collect::<Vec<_>>().join(" "),
        120,
    );
    let now = iso8601_now();
    let entry = StoredRequest {
        id: ticket_id.to_string(),
        url: url.to_string(),
        kind: kind.api_str().to_string(),
        sent: now,
        message: flat_msg,
        public: true,
        status: Some("OPEN".to_string()),
        replied: None,
        finished: None,
        public_url: Some(url.to_string()),
        answers: None,
    };

    let mut next = Vec::with_capacity(existing.len().saturating_add(1));
    next.push(entry);
    for item in existing {
        if !(item.url == url
            && item.message == next.first().map(|e| e.message.as_str()).unwrap_or(""))
        {
            next.push(item);
        }
    }
    let _ = save_stored_requests(&path, &next);
}

/// Chuyển URL theo dõi phiếu trên cổng Cloudflare Pages (`https://<host>/?ticket=<num>`)
/// thành API kiểm tra trạng thái `https://<host>/api/status?id=<num>`.
fn extract_portal_status_api_endpoint(page_url: &str) -> Option<String> {
    let rest = page_url.strip_prefix("https://")?;
    let (authority_path, query) = rest.split_once('?')?;
    let host = authority_path.split('/').next()?.trim();
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':'))
    {
        return None;
    }
    let ticket_val = query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == "ticket" {
            Some(v.trim().trim_start_matches('#'))
        } else {
            None
        }
    })?;
    if ticket_val.is_empty()
        || ticket_val.len() > 7
        || !ticket_val.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(format!("https://{}/api/status?id={}", host, ticket_val))
}

/// Chuyển URL GitHub Issue cụ thể (`https://github.com/<owner>/<repo>/issues/<num>`)
/// thành API công khai `https://api.github.com/repos/<owner>/<repo>/issues/<num>` để kiểm tra trạng thái.
fn extract_github_issue_api_endpoint(page_url: &str) -> Option<String> {
    let rest = page_url.strip_prefix("https://github.com/")?;
    if rest.contains(['?', '#']) {
        return None;
    }
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo = parts.next()?;
    let issues_kw = parts.next()?;
    let num = parts.next()?;
    if parts.next().is_some() || issues_kw != "issues" {
        return None;
    }
    let valid_slug = |s: &str| {
        !s.is_empty()
            && s.len() <= 100
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    if !valid_slug(owner)
        || !valid_slug(repo)
        || num.is_empty()
        || !num.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(format!(
        "https://api.github.com/repos/{}/{}/issues/{}",
        owner, repo, num
    ))
}

#[derive(Debug, Deserialize)]
struct RemoteStatusResponse {
    #[serde(default)]
    state: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    comments: u32,
    #[serde(default)]
    closed_at: Option<String>,
}

/// Chạy ở chế độ nền (`caramos-help --refresh` từ applet thanh tác vụ):
/// kiểm tra trạng thái phiếu trên cổng Cloudflare Pages hoặc GitHub Issue trong `requests.json`.
fn run_background_refresh() -> ExitCode {
    let path = history_file_path();
    let mut items = load_stored_requests(&path);
    if items.is_empty() {
        return ExitCode::SUCCESS;
    }

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .build();
    let ua = format!("caramos-help/{}", read_caramos_version());

    let mut changed = false;
    let mut notifications: Vec<(String, String)> = Vec::new();

    for item in &mut items {
        if matches!(item.status.as_deref(), Some("CLOSED") | Some("GONE")) {
            continue;
        }
        let Some(api_url) = extract_portal_status_api_endpoint(&item.url)
            .or_else(|| extract_github_issue_api_endpoint(&item.url))
        else {
            continue;
        };
        match agent
            .get(&api_url)
            .set("Accept", "application/json")
            .set("User-Agent", &ua)
            .call()
        {
            Ok(resp) => {
                if let Ok(remote) = resp.into_json::<RemoteStatusResponse>() {
                    let raw_state = if !remote.status.is_empty() {
                        remote.status.as_str()
                    } else {
                        remote.state.as_str()
                    };
                    let next_status = if raw_state.eq_ignore_ascii_case("closed") {
                        "CLOSED"
                    } else {
                        "OPEN"
                    };
                    let prev_comments = item.answers.unwrap_or(0);
                    let had_new_comments = remote.comments > prev_comments;
                    let just_closed =
                        next_status == "CLOSED" && item.status.as_deref() != Some("CLOSED");
                    let next_answers = (remote.comments > 0).then_some(remote.comments);
                    let next_replied = Some(remote.comments > 0);

                    if item.status.as_deref() != Some(next_status)
                        || item.answers != next_answers
                        || item.replied != next_replied
                    {
                        item.status = Some(next_status.to_string());
                        item.answers = next_answers;
                        item.replied = next_replied;
                        if next_status == "CLOSED" {
                            item.finished = remote.closed_at.or_else(|| Some(iso8601_now()));
                        }
                        changed = true;
                    }

                    if just_closed {
                        notifications.push((
                            "Báo cáo CaramOS đã được xử lý".to_string(),
                            item.message.clone(),
                        ));
                    } else if had_new_comments {
                        notifications.push((
                            format!("Có {} phản hồi mới cho báo cáo của bạn", remote.comments),
                            item.message.clone(),
                        ));
                    }
                }
            }
            Err(ureq::Error::Status(404, _)) => {
                if item.status.as_deref() != Some("GONE") {
                    item.status = Some("GONE".to_string());
                    changed = true;
                }
            }
            Err(_) => {}
        }
    }

    if changed {
        let _ = save_stored_requests(&path, &items);
    }

    for (title, body) in notifications {
        let _ = Command::new("notify-send")
            .args(["--app-name=CaramOS", "--icon=caramos-logo", &title, &body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    ExitCode::SUCCESS
}

#[derive(Debug, Serialize)]
struct PortalReportPayload<'a> {
    source: &'static str,
    kind: &'a str,
    title: &'a str,
    message: &'a str,
    contact: &'a str,
    version: &'a str,
    kernel: &'a str,
    environment: &'a str,
    language: &'a str,
    diagnostics: &'a str,
}

#[derive(Debug, Deserialize)]
struct PortalReportResponse {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    id: String,
    #[serde(default)]
    tracking_url: String,
    #[serde(default)]
    error: String,
}

struct SubmittedReportOutcome {
    title: String,
    markdown_body: String,
    portal_prefill_url: String,
    portal_submit: Result<(String, String), String>,
}

fn build_issue_title(kind: RequestKind, explicit_title: &str, message: &str) -> String {
    let base = explicit_title.trim();
    let chosen = if !base.is_empty() {
        base
    } else {
        message
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("Báo cáo từ CaramOS")
    };
    let clean = truncate_utf16(chosen, 90);
    if clean.starts_with('[') {
        clean
    } else {
        format!("{} {}", kind.title_prefix(), clean)
    }
}

fn build_portal_prefill_url(portal_base: &str, kind: RequestKind, version: &str) -> String {
    let base = portal_base.trim_end_matches('/');
    format!(
        "{}/?kind={}&version={}",
        base,
        url_encode_query_component(kind.api_str()),
        url_encode_query_component(version),
    )
}

fn post_report_to_portal(
    portal_base: &str,
    payload: &PortalReportPayload<'_>,
) -> Result<(String, String), String> {
    let endpoint = format!("{}/api/report", portal_base.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(25))
        .build();
    let ua = format!("caramos-help/{}", read_caramos_version());

    let mut req = agent
        .post(&endpoint)
        .set("User-Agent", &ua)
        .set("Accept", "application/json")
        .set("X-CaramOS-Client", "caramos-help");
    let client_token = env::var("CARAMOS_REPORT_TOKEN")
        .ok()
        .or_else(|| fs::read_to_string("/etc/caramos-report-token").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(ref tok) = client_token {
        req = req.set("X-CaramOS-Token", tok);
    }
    let resp = req.send_json(payload);

    match resp {
        Ok(ok_resp) => {
            let parsed: PortalReportResponse = ok_resp
                .into_json()
                .map_err(|e| format!("Phản hồi từ cổng báo cáo không hợp lệ: {}", e))?;
            if parsed.ok && parsed.tracking_url.starts_with("https://") {
                let id = if parsed.id.is_empty() {
                    "CaramOS".to_string()
                } else {
                    parsed.id
                };
                Ok((id, parsed.tracking_url))
            } else {
                Err(if parsed.error.is_empty() {
                    "Cổng báo cáo chưa tiếp nhận được yêu cầu.".to_string()
                } else {
                    parsed.error
                })
            }
        }
        Err(ureq::Error::Status(code, err_resp)) => {
            let detail = err_resp
                .into_json::<PortalReportResponse>()
                .ok()
                .map(|r| r.error)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Cổng báo cáo trả về mã lỗi HTTP {}", code));
            Err(detail)
        }
        Err(ureq::Error::Transport(t)) => {
            Err(format!("Không thể kết nối tới {}: {}", portal_base, t))
        }
    }
}

fn prepare_and_submit_report(
    kind: RequestKind,
    explicit_title: &str,
    message: &str,
    contact: &str,
    attach_diag: bool,
    extra_log: Option<&Path>,
) -> SubmittedReportOutcome {
    let ver = read_caramos_version();
    let kernel = detect_kernel_release();
    let live = is_live_environment();
    let is_virtual = detect_virtual_machine();
    let lang = ui_language();
    let env_desc = format!(
        "{} · {}",
        if live {
            "Live USB"
        } else {
            "Đã cài trên ổ cứng"
        },
        if is_virtual {
            "Máy ảo"
        } else {
            "Máy thật"
        }
    );

    let trimmed_msg = truncate_utf16(message.trim(), MAX_MESSAGE_UTF16);
    let trimmed_contact = truncate_utf16(contact.trim(), MAX_CONTACT_UTF16);
    let title = build_issue_title(kind, explicit_title, &trimmed_msg);

    let mut md = format!(
        "### Mô tả chi tiết\n{}\n\n### Thông tin hệ thống\n- **Phiên bản:** CaramOS {} (Debian 13 Trixie)\n- **Nhân Linux:** `{}`\n- **Môi trường:** {}\n- **Ngôn ngữ:** `{}`\n",
        trimmed_msg, ver, kernel, env_desc, lang,
    );
    if !trimmed_contact.is_empty() {
        md.push_str(&format!("- **Liên hệ:** {}\n", trimmed_contact));
    }

    let mut diag_blob = String::new();
    if attach_diag {
        let hw = run_full_hardware_scan();
        let hw_issues: Vec<String> = hw
            .findings
            .iter()
            .filter(|f| f.status.is_issue())
            .map(|f| {
                format!(
                    "- **{}:** {} ({})",
                    f.category.title(),
                    f.device_name,
                    f.status.status_text()
                )
            })
            .collect();
        if !hw_issues.is_empty() {
            md.push_str("\n### Cảnh báo phần cứng phát hiện được\n");
            md.push_str(&hw_issues.join("\n"));
            md.push('\n');
        }

        let hw_diag = redact_sensitive_log(&hw.format_text_report());
        let extra_section = extra_log.and_then(|lp| {
            use std::io::{Read, Seek, SeekFrom};
            let mut f = fs::File::open(lp).ok()?;
            let len = f.metadata().ok()?.len();
            const MAX_LOG_BYTES: u64 = 48_000;
            if len > MAX_LOG_BYTES {
                let _ = f.seek(SeekFrom::Start(len.saturating_sub(MAX_LOG_BYTES)));
            }
            let mut buf = Vec::new();
            let _ = f.take(MAX_LOG_BYTES).read_to_end(&mut buf);
            let raw_log = String::from_utf8_lossy(&buf);
            let name = lp
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "app.log".to_string());
            Some(format!(
                "\n\n--- {} ---\n{}",
                name,
                redact_sensitive_log(&raw_log)
            ))
        });
        const MAX_DIAG_CHARS: usize = 24_000;
        if let Some(extra) = extra_section {
            let extra_chars: usize = extra.chars().count();
            if extra_chars >= MAX_DIAG_CHARS {
                // Giữ phần đuôi nhật ký lỗi (nơi chứa nguyên nhân gốc) thay vì bị portal cắt cụt
                let skip = extra_chars.saturating_sub(MAX_DIAG_CHARS);
                diag_blob = extra.chars().skip(skip).collect();
            } else {
                let hw_budget = MAX_DIAG_CHARS.saturating_sub(extra_chars);
                let hw_trimmed: String = hw_diag.chars().take(hw_budget).collect();
                diag_blob = format!("{}{}", hw_trimmed, extra);
            }
        } else {
            diag_blob = hw_diag.chars().take(MAX_DIAG_CHARS).collect();
        }
        md.push_str(
            "\n<details>\n<summary>Báo cáo phần cứng & Nhật ký (đã ẩn danh)</summary>\n\n```text\n",
        );
        md.push_str(diag_blob.trim());
        md.push_str("\n```\n</details>\n");
    }

    let portal_base = caramos_report_portal_url();
    let portal_prefill_url = build_portal_prefill_url(&portal_base, kind, &ver);
    let version_label = format!("CaramOS {} (Debian 13 Trixie)", ver);
    let payload = PortalReportPayload {
        source: "caramos-help",
        kind: kind.api_str(),
        title: explicit_title.trim(),
        message: &trimmed_msg,
        contact: &trimmed_contact,
        version: &version_label,
        kernel: &kernel,
        environment: &env_desc,
        language: &lang,
        diagnostics: diag_blob.trim(),
    };
    let portal_submit = post_report_to_portal(&portal_base, &payload);
    if let Ok((ref ticket_id, ref track_url)) = portal_submit {
        remember_submitted_report(ticket_id, track_url, kind, &title);
    }

    SubmittedReportOutcome {
        title,
        markdown_body: md,
        portal_prefill_url,
        portal_submit,
    }
}

// ============================================================================
// 2. BỘ CHỌN MÀU NHẤN CONTROL CENTER (`caramos-help --accent-picker`)
// ============================================================================

fn rgba_to_hex(rgba: &gdk::RGBA) -> String {
    let r = (rgba.red().clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (rgba.green().clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (rgba.blue().clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}", r, g, b)
}

fn is_valid_hex_color(raw: &str) -> bool {
    raw.strip_prefix('#')
        .map(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap_or(false)
}

fn read_current_custom_accent() -> String {
    if let Some(src) = gio::SettingsSchemaSource::default() {
        if src.lookup(CC_SCHEMA, true).is_some() {
            let settings = gio::Settings::new(CC_SCHEMA);
            let val = settings.string("custom-accent").to_string();
            if is_valid_hex_color(&val) {
                return val.to_ascii_lowercase();
            }
        }
    }
    "#f59f22".to_string()
}

fn apply_custom_accent(hex_color: &str) -> Result<(), String> {
    if !is_valid_hex_color(hex_color) {
        return Err("Mã màu phải có dạng #rrggbb (ví dụ: #f59f22)".to_string());
    }
    let normalized = hex_color.to_ascii_lowercase();
    let mut applied = false;

    if let Some(src) = gio::SettingsSchemaSource::default() {
        if src.lookup(CC_SCHEMA, true).is_some() {
            let settings = gio::Settings::new(CC_SCHEMA);
            let _ = settings.set_string("custom-accent", &normalized);
            let _ = settings.set_string("accent-color", "custom");
            gio::Settings::sync();
            applied = true;
        }
    }

    let ui_bin = if Path::new("/usr/local/bin/caramos-ui").is_file() {
        "/usr/local/bin/caramos-ui"
    } else {
        "caramos-ui"
    };
    let status = Command::new(ui_bin)
        .args(["control", "set-accent", &normalized])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if status.map(|s| s.success()).unwrap_or(false) {
        applied = true;
    }

    if applied {
        Ok(())
    } else {
        Err("Không tìm thấy lược đồ GSettings của Control Center.".to_string())
    }
}

fn run_accent_picker_app() -> ExitCode {
    let app = adw::Application::builder()
        .application_id(ACCENT_APP_ID)
        .build();

    app.connect_activate(|application| {
        if let Some(win) = application.active_window() {
            win.present();
            return;
        }
        install_caramos_css();

        let window = adw::ApplicationWindow::builder()
            .application(application)
            .title("Màu nhấn Control Center")
            .default_width(440)
            .default_height(340)
            .resizable(false)
            .icon_name("caramos-logo")
            .build();

        let toast_overlay = adw::ToastOverlay::new();
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new(
            "Chọn màu nhấn",
            "CaramOS Control Center",
        )));
        header.pack_start(&build_caramos_logo_image(22));
        root.append(&header);

        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
        body.set_margin_start(20);
        body.set_margin_end(20);
        body.set_margin_top(18);
        body.set_margin_bottom(18);
        body.set_vexpand(true);

        let current_hex = read_current_custom_accent();
        let initial_rgba =
            gdk::RGBA::parse(&current_hex).unwrap_or(gdk::RGBA::new(0.96, 0.62, 0.13, 1.0));

        let color_dialog = gtk4::ColorDialog::builder()
            .title("Bảng màu tùy chỉnh")
            .with_alpha(false)
            .build();
        let color_btn = gtk4::ColorDialogButton::new(Some(color_dialog));
        color_btn.set_rgba(&initial_rgba);
        color_btn.set_valign(gtk4::Align::Center);

        let hex_entry = gtk4::Entry::new();
        hex_entry.set_text(&current_hex);
        hex_entry.set_max_length(7);
        hex_entry.set_hexpand(true);
        hex_entry.set_placeholder_text(Some("#f59f22"));

        let picker_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        picker_row.add_css_class("hw-card");
        let lbl = gtk4::Label::new(Some("Màu đang chọn:"));
        lbl.add_css_class("row-title");
        picker_row.append(&lbl);
        picker_row.append(&color_btn);
        picker_row.append(&hex_entry);
        body.append(&picker_row);

        let preset_lbl = gtk4::Label::new(Some("Hoặc chọn nhanh bảng màu CaramOS:"));
        preset_lbl.set_xalign(0.0);
        preset_lbl.add_css_class("secondary");
        preset_lbl.add_css_class("dim-label");
        body.append(&preset_lbl);

        let preset_flow = gtk4::FlowBox::new();
        preset_flow.set_selection_mode(gtk4::SelectionMode::None);
        preset_flow.set_max_children_per_line(4);
        preset_flow.set_row_spacing(8);
        preset_flow.set_column_spacing(8);

        for &(hex_code, name) in ACCENT_PRESETS {
            let p_btn = gtk4::Button::with_label(name);
            p_btn.add_css_class("pill-outline");
            p_btn.set_tooltip_text(Some(hex_code));
            let entry_c = hex_entry.clone();
            let cbtn_c = color_btn.clone();
            p_btn.connect_clicked(move |_| {
                entry_c.set_text(hex_code);
                if let Ok(parsed) = gdk::RGBA::parse(hex_code) {
                    cbtn_c.set_rgba(&parsed);
                }
            });
            preset_flow.insert(&p_btn, -1);
        }
        body.append(&preset_flow);

        {
            let entry_sync = hex_entry.clone();
            color_btn.connect_rgba_notify(move |btn| {
                let hex_str = rgba_to_hex(&btn.rgba());
                if entry_sync.text().as_str() != hex_str {
                    entry_sync.set_text(&hex_str);
                }
            });
        }
        {
            let cbtn_sync = color_btn.clone();
            hex_entry.connect_changed(move |ent| {
                let txt = ent.text();
                if is_valid_hex_color(txt.as_str()) {
                    if let Ok(parsed) = gdk::RGBA::parse(txt.as_str()) {
                        cbtn_sync.set_rgba(&parsed);
                    }
                }
            });
        }

        root.append(&body);

        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        bar.add_css_class("install-bar");
        let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        let cancel_btn = gtk4::Button::with_label("Hủy");
        cancel_btn.add_css_class("pill-outline");
        let save_btn = gtk4::Button::with_label("Áp dụng màu");
        save_btn.add_css_class("pill");
        save_btn.add_css_class("suggested-action");
        bar.append(&spacer);
        bar.append(&cancel_btn);
        bar.append(&save_btn);
        root.append(&bar);

        {
            let win_c = window.clone();
            cancel_btn.connect_clicked(move |_| win_c.close());
        }
        {
            let win_s = window.clone();
            let entry_s = hex_entry.clone();
            let toast_s = toast_overlay.clone();
            save_btn.connect_clicked(move |_| {
                let chosen = entry_s.text().trim().to_string();
                match apply_custom_accent(&chosen) {
                    Ok(()) => win_s.close(),
                    Err(e) => toast_s.add_toast(adw::Toast::new(&e)),
                }
            });
        }

        toast_overlay.set_child(Some(&root));
        window.set_content(Some(&toast_overlay));
        window.present();
    });

    if app.run_with_args(&["caramos-accent-picker"]) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// ============================================================================
// 3. HƯỚNG DẪN LÀM QUEN LẦN ĐẦU (`caramos-help --guide` / `--first-boot-guide`)
// ============================================================================

fn spawn_local_tool(bin_name: &str, args: &[&str]) {
    let local = format!("/usr/local/bin/{}", bin_name);
    let target = if Path::new(&local).is_file() {
        local.as_str()
    } else {
        bin_name
    };
    let _ = Command::new(target)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn shortcut_row(keys: &str, title: &str, detail: &str) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    row.add_css_class("hw-card");

    let key_badge = gtk4::Label::new(Some(keys));
    key_badge.add_css_class("badge");
    key_badge.add_css_class("badge-rec");
    key_badge.set_valign(gtk4::Align::Center);
    key_badge.set_width_request(138);
    row.append(&key_badge);

    let texts = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    texts.set_hexpand(true);
    texts.append(&text_label(title, &["row-title"]));
    texts.append(&text_label(detail, &["dim-label", "secondary"]));
    row.append(&texts);
    row
}

fn resolve_guide_illustration_path(step_slug: &str, edition: &str) -> Option<PathBuf> {
    let base = Path::new("/usr/share/caramos/guide");
    let candidates = [
        format!("{}-{}.webp", step_slug, edition),
        format!("{}-{}.png", step_slug, edition),
        format!("{}-{}.jpg", step_slug, edition),
        format!("{}.webp", step_slug),
        format!("{}.png", step_slug),
        format!("{}.jpg", step_slug),
    ];
    for name in candidates {
        let p = base.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn build_guide_illustration(step_slug: &str, edition: &str, caption: &str) -> Option<gtk4::Box> {
    let path = resolve_guide_illustration_path(step_slug, edition)?;
    let frame = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    frame.add_css_class("hw-card");
    let pic = gtk4::Picture::for_filename(&path);
    pic.set_can_shrink(true);
    pic.set_content_fit(gtk4::ContentFit::Contain);
    pic.set_hexpand(true);
    pic.set_size_request(-1, 210);
    frame.append(&pic);
    let cap = text_label(caption, &["dim-label", "secondary"]);
    cap.set_halign(gtk4::Align::Center);
    frame.append(&cap);
    Some(frame)
}

fn build_guide_window(app: &adw::Application) {
    let ver = read_caramos_version();
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Hướng dẫn CaramOS")
        .default_width(780)
        .default_height(630)
        .icon_name("caramos-logo")
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "Hướng dẫn làm quen CaramOS",
        &format!("Phiên bản {} · Debian 13 Trixie", ver),
    )));
    header.pack_start(&build_caramos_logo_image(22));
    root.append(&header);

    // Thanh bước (4 bước tương tác)
    let steps_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    steps_bar.set_halign(gtk4::Align::Center);
    steps_bar.set_margin_top(12);
    steps_bar.set_margin_bottom(6);
    steps_bar.set_margin_start(16);
    steps_bar.set_margin_end(16);

    let step_titles = [
        "1. Chào mừng",
        "2. Phím tắt & Bộ gõ",
        "3. Driver & Phần cứng",
        "4. Ứng dụng & Báo lỗi",
    ];
    let step_names = ["step1", "step2", "step3", "step4"];
    let mut step_btns: Vec<gtk4::ToggleButton> = Vec::with_capacity(step_titles.len());
    let mut first_group: Option<gtk4::ToggleButton> = None;
    for label in step_titles {
        let btn = gtk4::ToggleButton::with_label(label);
        btn.add_css_class("pill-outline");
        if let Some(ref g) = first_group {
            btn.set_group(Some(g));
        } else {
            btn.set_active(true);
            first_group = Some(btn.clone());
        }
        steps_bar.append(&btn);
        step_btns.push(btn);
    }
    root.append(&steps_bar);

    let stack = gtk4::Stack::new();
    stack.set_vexpand(true);
    stack.set_transition_type(gtk4::StackTransitionType::SlideLeftRight);

    let wrap_page = |content: &gtk4::Box| -> gtk4::ScrolledWindow {
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            .build();
        let clamp = adw::Clamp::builder()
            .maximum_size(700)
            .margin_start(20)
            .margin_end(20)
            .margin_top(14)
            .margin_bottom(18)
            .build();
        clamp.set_child(Some(content));
        scroll.set_child(Some(&clamp));
        scroll
    };

    // --- Bước 1: Chào mừng + chọn nhanh Sáng / Tối ---
    let p1 = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    let hero1 = gtk4::Box::new(gtk4::Orientation::Horizontal, 16);
    hero1.add_css_class("hero-card");
    let big_logo = build_caramos_logo_image(64);
    big_logo.set_valign(gtk4::Align::Center);
    hero1.append(&big_logo);
    let hero1_txt = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    hero1_txt.set_hexpand(true);
    let edition = read_caramos_edition();
    let (edition_subtitle, edition_highlights) = if edition == "education" {
        (
            "Phiên bản CaramOS Education (XFCE 3 đảo nổi siêu nhẹ) trên nền Debian 13 (Trixie), tối ưu cho phòng máy trường học, máy RAM 2 GB và bộ công cụ hệ thống thuần Rust.",
            "• Thanh tác vụ 3 đảo nổi (XFCE): Trái là Menu ứng dụng, Giữa là ứng dụng ghim/đang mở, Phải là Đồng hồ, Bộ gõ Tiếng Việt, Control Center và nút Hỗ trợ (?).\n\
             • Sẵn bộ mẫu tài liệu Word / Excel / PowerPoint khi nhấn chuột phải vào màn hình nền hoặc trình quản lý tệp Nemo → Tạo tài liệu mới, cùng công cụ Khôi phục giao diện & Veyon.\n\
             • Terminal mặc định dùng Ghostty (tự chuyển sang xfce4-terminal mượt mà trên CPU/iGPU đời cũ), tự bảo vệ mật khẩu sudo khỏi bộ gõ Telex.",
        )
    } else {
        (
            "Hệ điều hành Linux thân thiện cho người Việt trên nền Debian 13 (Trixie) ổn định, giao diện GNOME Wayland 3 đảo nổi hiện đại và bộ công cụ hệ thống viết thuần Rust nhẹ mượt.",
            "• Thanh tác vụ 3 đảo nổi (GNOME Wayland): Trái là Menu ứng dụng, Giữa là ứng dụng ghim/đang mở, Phải là Đồng hồ, Bộ gõ Tiếng Việt, nút Hỗ trợ (?) và Khay hệ thống.\n\
             • Sẵn bộ mẫu tài liệu Word / Excel / PowerPoint khi nhấn chuột phải vào trình quản lý tệp → Tạo tài liệu mới, cùng hình nền Việt Nam mỗi ngày.\n\
             • Terminal mặc định dùng Ghostty (tự chuyển sang GNOME Console mượt mà trên CPU/iGPU đời cũ), tự bảo vệ mật khẩu sudo khỏi bộ gõ Telex.",
        )
    };
    hero1_txt.append(&text_label(
        &format!("Chào mừng bạn đến với CaramOS {}", ver),
        &["hero-title"],
    ));
    hero1_txt.append(&text_label(edition_subtitle, &["dim-label", "secondary"]));
    hero1.append(&hero1_txt);
    p1.append(&hero1);
    if let Some(illus) = build_guide_illustration(
        "step1-welcome",
        &edition,
        "Giao diện 3 cụm đảo nổi và Start Menu quả khế của CaramOS",
    ) {
        p1.append(&illus);
    }

    let theme_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    theme_card.add_css_class("hw-card");
    theme_card.append(&text_label(
        "Chọn phong cách giao diện yêu thích của bạn",
        &["card-title"],
    ));
    theme_card.append(&text_label(
        "Bạn có thể chuyển nhanh Sáng / Tối ngay tại đây hoặc bất kỳ lúc nào trong Control Center ở góc phải thanh tác vụ.",
        &["dim-label", "secondary"],
    ));
    let theme_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    theme_btns.set_homogeneous(true);
    let light_btn = gtk4::Button::with_label("Giao diện Sáng");
    light_btn.add_css_class("pill-outline");
    let dark_btn = gtk4::Button::with_label("Giao diện Tối");
    dark_btn.add_css_class("pill-outline");
    {
        let toast_l = toast_overlay.clone();
        light_btn.connect_clicked(move |_| {
            spawn_local_tool("caramos-ui", &["control", "set-dark", "light"]);
            toast_l.add_toast(adw::Toast::new("Đã chuyển sang Giao diện Sáng"));
        });
    }
    {
        let toast_d = toast_overlay.clone();
        dark_btn.connect_clicked(move |_| {
            spawn_local_tool("caramos-ui", &["control", "set-dark", "dark"]);
            toast_d.add_toast(adw::Toast::new("Đã chuyển sang Giao diện Tối"));
        });
    }
    theme_btns.append(&light_btn);
    theme_btns.append(&dark_btn);
    theme_card.append(&theme_btns);
    p1.append(&theme_card);

    let highlights = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    highlights.add_css_class("hw-card");
    highlights.append(&text_label(
        "Sẵn sàng dùng ngay sau khi cài",
        &["card-title"],
    ));
    highlights.append(&text_label(edition_highlights, &["secondary"]));
    p1.append(&highlights);
    stack.add_named(&wrap_page(&p1), Some("step1"));

    // --- Bước 2: Phím tắt, Bộ gõ Tiếng Việt & Ghostty ---
    let p2 = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    let hero2 = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    hero2.add_css_class("hero-card");
    hero2.append(&text_label(
        "Phím tắt thiết yếu & Bộ gõ Tiếng Việt",
        &["hero-title"],
    ));
    hero2.append(&text_label(
        "CaramOS tách trạng thái gõ theo từng ứng dụng: trình duyệt và soạn thảo luôn sẵn Tiếng Việt (V), còn Terminal tự dùng tiếng Anh để gõ lệnh và mật khẩu sudo không bị sai.",
        &["dim-label", "secondary"],
    ));
    p2.append(&hero2);
    if let Some(illus) = build_guide_illustration(
        "step2-shortcuts",
        &edition,
        "Phím tắt quen thuộc Windows & Trình quản lý tác vụ thuần Rust (Ctrl+Shift+Esc)",
    ) {
        p2.append(&illus);
    }

    p2.append(&shortcut_row(
        "Ctrl + Shift + Esc",
        "Mở Trình quản lý tác vụ CaramOS (thuần Rust)",
        "Theo dõi biểu đồ CPU, RAM/ZRAM, Ổ đĩa, Mạng, GPU, quản lý ứng dụng khởi động cùng máy và dồn RAM 1 chạm.",
    ));
    p2.append(&shortcut_row(
        "Ctrl + Shift",
        "Bật / tắt gõ Tiếng Việt (Fcitx5 Lotus Telex)",
        "Nhấn phím dấu huyền (`) ngay dưới phím Esc để mở nhanh menu đổi chế độ gõ.",
    ));
    p2.append(&shortcut_row(
        "Ctrl + Alt + T",
        "Mở Terminal CaramOS",
        "Chạy Ghostty trên GPU đời mới hoặc tự chuyển sang GNOME Console / xfce4-terminal trên máy đời cũ; tự tắt Telex tạm thời khi chạy sudo, su, passwd.",
    ));
    p2.append(&shortcut_row(
        "Print / Super+Shift+S",
        "Chụp ảnh màn hình nhanh",
        "Khoanh vùng hoặc chụp cửa sổ tức thì trên cả GNOME Wayland lẫn XFCE Education và sao chép vào bộ nhớ tạm.",
    ));
    p2.append(&shortcut_row(
        "Chuột phải → Tạo mới",
        "Tạo nhanh tài liệu Word, Excel, PowerPoint",
        "Bộ mẫu sẵn trong thư mục ~/Mẫu hoạt động trực tiếp trong trình quản lý tệp (Files / Nemo).",
    ));
    stack.add_named(&wrap_page(&p2), Some("step2"));

    // --- Bước 3: Kiểm tra Driver & Phần cứng ---
    let p3 = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    let hero3 = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    hero3.add_css_class("hero-card");
    hero3.append(&text_label("Kiểm tra Driver & Phần cứng", &["hero-title"]));
    hero3.append(&text_label(
        "CaramOS tự động chạy Trình kiểm tra Driver ở lần khởi động đầu tiên để rà soát Wi-Fi, mạng dây, đồ họa (NVIDIA / AMD / Intel), âm thanh, Bluetooth, webcam, máy in USB (Canon CAPT, HP, Epson, Brother, Samsung...) và đầu đọc vân tay.",
        &["dim-label", "secondary"],
    ));
    p3.append(&hero3);
    if let Some(illus) = build_guide_illustration(
        "step3-drivers",
        &edition,
        "Trình kiểm tra Driver tự động rà soát Wi-Fi, GPU, âm thanh và máy in Canon CAPT",
    ) {
        p3.append(&illus);
    }

    let drv_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    drv_card.add_css_class("hw-card");
    drv_card.append(&text_label(
        "Cài driver chỉ bằng một cú nhấp",
        &["card-title"],
    ));
    drv_card.append(&text_label(
        "• Nếu máy bạn có GPU NVIDIA, card Wi-Fi Broadcom/Realtek hoặc máy in Canon CAPT cần gói bổ sung, Trình kiểm tra Driver sẽ gợi ý gói chuẩn Debian 13 (main / contrib / non-free-firmware).\n\
         • Những lần khởi động sau, trình quét chỉ tự hiện lên khi phát hiện phần cứng mới cần cài thêm driver.",
        &["secondary"],
    ));
    let open_drv_btn = gtk4::Button::with_label("Mở Trình kiểm tra Driver ngay");
    open_drv_btn.add_css_class("pill");
    open_drv_btn.add_css_class("suggested-action");
    open_drv_btn.set_halign(gtk4::Align::Start);
    open_drv_btn.connect_clicked(|_| spawn_local_tool("caramos-driver-check", &[]));
    drv_card.append(&open_drv_btn);
    p3.append(&drv_card);
    stack.add_named(&wrap_page(&p3), Some("step3"));

    // --- Bước 4: Ứng dụng, Cập nhật & Báo lỗi GitHub Issues ---
    let p4 = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    let hero4 = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    hero4.add_css_class("hero-card");
    hero4.append(&text_label(
        "Cài ứng dụng, Cập nhật & Báo lỗi",
        &["hero-title"],
    ));
    hero4.append(&text_label(
        "Mọi công cụ thiết yếu đều nằm sẵn trong hệ thống. Bạn có thể mở lại hướng dẫn này bất cứ lúc nào từ biểu tượng dấu chấm hỏi (?) ở góc phải thanh tác vụ.",
        &["dim-label", "secondary"],
    ));
    p4.append(&hero4);
    if let Some(illus) = build_guide_illustration(
        "step4-apps",
        &edition,
        "App Center 1 chạm, Trung tâm cập nhật OTA và Cổng báo lỗi CaramOS",
    ) {
        p4.append(&illus);
    }

    let make_action_card = |title: &str, desc: &str, btn_label: &str, suggested: bool| {
        let card = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
        card.add_css_class("hw-card");
        let left = gtk4::Box::new(gtk4::Orientation::Vertical, 3);
        left.set_hexpand(true);
        left.append(&text_label(title, &["card-title"]));
        left.append(&text_label(desc, &["dim-label", "secondary"]));
        let btn = gtk4::Button::with_label(btn_label);
        btn.set_valign(gtk4::Align::Center);
        if suggested {
            btn.add_css_class("pill");
            btn.add_css_class("suggested-action");
        } else {
            btn.add_css_class("pill-outline");
        }
        card.append(&left);
        card.append(&btn);
        (card, btn)
    };

    let (ac_card, ac_btn) = make_action_card(
        "App Center CaramOS",
        "Chọn cài nhanh ONLYOFFICE, CHITUP Office, LibreOffice, Google Chrome, Zalo, Phông chữ Microsoft, Veyon và kho Flathub chỉ với 1 chạm.",
        "Mở App Center",
        true,
    );
    ac_btn.connect_clicked(|_| spawn_local_tool("caramos-app-center", &[]));
    p4.append(&ac_card);

    let (upd_card, upd_btn) = make_action_card(
        "Trung tâm cập nhật CaramOS",
        "Cập nhật đồng bộ bản vá CaramOS, Debian 13 và ứng dụng Flatpak trong một giao diện duy nhất.",
        "Mở Cập nhật",
        false,
    );
    upd_btn.connect_clicked(|_| spawn_local_tool("caramos-update-center", &[]));
    p4.append(&upd_card);

    let (tm_card, tm_btn) = make_action_card(
        "Trình quản lý tác vụ CaramOS (Ctrl+Shift+Esc)",
        "Theo dõi CPU, RAM/ZRAM, ổ đĩa, mạng, GPU theo thời gian thực kiểu Windows 10/11 và dồn RAM chỉ với 1 chạm.",
        "Mở Task Manager",
        false,
    );
    tm_btn.connect_clicked(|_| spawn_local_tool("caramos-task-manager", &[]));
    p4.append(&tm_card);

    let (iss_card, iss_btn) = make_action_card(
        "Báo lỗi & Góp ý trực tiếp tới nhà phát triển",
        "Gặp lỗi hoặc muốn đề xuất tính năng? Gửi thẳng qua Cổng báo lỗi CaramOS kèm chẩn đoán ẩn danh — không cần tài khoản GitHub.",
        "Báo lỗi / Góp ý",
        false,
    );
    iss_btn.connect_clicked(|_| spawn_local_tool("caramos-help", &["--type", "bug"]));
    p4.append(&iss_card);
    stack.add_named(&wrap_page(&p4), Some("step4"));

    root.append(&stack);

    // Thanh điều hướng dưới
    let nav_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    nav_bar.add_css_class("install-bar");
    let prev_btn = gtk4::Button::with_label("Quay lại");
    prev_btn.add_css_class("pill-outline");
    prev_btn.set_sensitive(false);
    let step_lbl = gtk4::Label::new(Some("Bước 1 / 4"));
    step_lbl.add_css_class("dim-label");
    step_lbl.add_css_class("secondary");
    step_lbl.set_hexpand(true);
    let next_btn = gtk4::Button::with_label("Tiếp tục");
    next_btn.add_css_class("pill");
    next_btn.add_css_class("suggested-action");

    nav_bar.append(&prev_btn);
    nav_bar.append(&step_lbl);
    nav_bar.append(&next_btn);
    root.append(&nav_bar);

    toast_overlay.set_child(Some(&root));
    window.set_content(Some(&toast_overlay));

    let cur_step = Rc::new(Cell::new(0usize));
    let btns_rc = Rc::new(step_btns);
    let sync_step = Rc::new({
        let stack = stack.clone();
        let prev_btn = prev_btn.clone();
        let next_btn = next_btn.clone();
        let step_lbl = step_lbl.clone();
        let btns = Rc::clone(&btns_rc);
        let cur_step = Rc::clone(&cur_step);
        move |idx: usize| {
            let clamped = idx.min(step_names.len().saturating_sub(1));
            cur_step.set(clamped);
            if let Some(&name) = step_names.get(clamped) {
                stack.set_visible_child_name(name);
            }
            if let Some(btn) = btns.get(clamped) {
                if !btn.is_active() {
                    btn.set_active(true);
                }
            }
            prev_btn.set_sensitive(clamped > 0);
            step_lbl.set_text(&format!(
                "Bước {} / {}",
                clamped.saturating_add(1),
                step_names.len()
            ));
            if clamped.saturating_add(1) >= step_names.len() {
                next_btn.set_label("Bắt đầu sử dụng CaramOS");
            } else {
                next_btn.set_label("Tiếp tục");
            }
        }
    });

    for (idx, btn) in btns_rc.iter().enumerate() {
        let sync_c = Rc::clone(&sync_step);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                sync_c(idx);
            }
        });
    }
    {
        let cur = Rc::clone(&cur_step);
        let sync_c = Rc::clone(&sync_step);
        prev_btn.connect_clicked(move |_| {
            let i = cur.get();
            if i > 0 {
                sync_c(i.saturating_sub(1));
            }
        });
    }
    {
        let cur = Rc::clone(&cur_step);
        let sync_c = Rc::clone(&sync_step);
        let win_c = window.clone();
        next_btn.connect_clicked(move |_| {
            let i = cur.get();
            if i.saturating_add(1) >= step_names.len() {
                win_c.close();
            } else {
                sync_c(i.saturating_add(1));
            }
        });
    }

    sync_step(0);
    window.present();
}

fn run_guide_app() -> ExitCode {
    let app = adw::Application::builder()
        .application_id(GUIDE_APP_ID)
        .build();
    app.connect_activate(|application| {
        if let Some(win) = application.active_window() {
            win.present();
            return;
        }
        install_caramos_css();
        build_guide_window(application);
    });
    if app.run_with_args(&["caramos-guide"]) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// ============================================================================
// 4. CỬA SỔ CHÍNH BÁO LỖI & GÓP Ý → GITHUB ISSUES (`LocShadowVN/CaramOS-debian`)
// ============================================================================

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

fn kind_display_for_stored(raw: &str) -> &'static str {
    match raw {
        "driver" => "Hỗ trợ driver",
        "bug" => "Báo lỗi",
        "feedback" => "Góp ý",
        _ => "Hỏi đáp / Hỗ trợ",
    }
}

fn status_badge_for_stored(req: &StoredRequest) -> (&'static str, &'static str) {
    match req.status.as_deref() {
        Some("GONE") => return ("Đã gỡ", "badge-absent"),
        Some("RESOLVED") => return ("Đã giải quyết", "badge-ok"),
        Some("CLOSED") => return ("Đã đóng", "badge-absent"),
        _ => {}
    }
    if req.replied == Some(true) {
        return ("Có phản hồi mới", "badge-ok");
    }
    match req.status.as_deref() {
        Some("IN_REVIEW") => ("Đang xem xét", "badge-rec"),
        _ => ("Đang mở", "badge-src"),
    }
}

fn build_help_window(app: &adw::Application, opts: CliOptions) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Báo lỗi & Góp ý CaramOS")
        .default_width(750)
        .default_height(700)
        .icon_name("caramos-logo")
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let portal_host = caramos_report_portal_url()
        .strip_prefix("https://")
        .unwrap_or("caramos-report.pages.dev")
        .to_string();
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "Báo lỗi & Góp ý",
        &format!("Cổng hỗ trợ · {}", portal_host),
    )));
    header.pack_start(&build_caramos_logo_image(22));
    let view_toggle_btn = gtk4::Button::with_label("Báo cáo đã gửi");
    view_toggle_btn.add_css_class("flat");
    header.pack_end(&view_toggle_btn);
    root.append(&header);

    let stack = gtk4::Stack::new();
    stack.set_vexpand(true);
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);

    // --- Trang 1: Biểu mẫu soạn báo cáo GitHub Issue (`form`) ---
    let form_outer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let form_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let form_clamp = adw::Clamp::builder()
        .maximum_size(680)
        .margin_start(20)
        .margin_end(20)
        .margin_top(20)
        .margin_bottom(24)
        .build();
    let form_box = gtk4::Box::new(gtk4::Orientation::Vertical, 14);

    let intro = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    intro.add_css_class("hero-card");
    intro.append(&text_label(
        "Gửi báo lỗi & góp ý trực tiếp cho CaramOS",
        &["hero-title"],
    ));
    intro.append(&text_label(
        "Gửi thẳng tới đội ngũ phát triển CaramOS mà không cần tài khoản GitHub. \
         Hệ thống sẽ tự động đính kèm cấu hình phần cứng ẩn danh, cấp mã phiếu theo dõi và thông báo ngay khi có phản hồi mới.",
        &["dim-label", "secondary"],
    ));
    form_box.append(&intro);

    // 3 thẻ chọn loại báo cáo (`.kind-card`)
    let initial_kind = opts.initial_kind.unwrap_or(RequestKind::Bug);
    let selected_kind = Rc::new(Cell::new(initial_kind));

    let kinds_grid = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    kinds_grid.set_homogeneous(true);

    let make_kind_btn = |title: &str, desc: &str, group: Option<&gtk4::ToggleButton>| {
        let btn = gtk4::ToggleButton::new();
        btn.add_css_class("kind-card");
        if let Some(g) = group {
            btn.set_group(Some(g));
        }
        let inner = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        inner.append(&text_label(title, &["card-title"]));
        inner.append(&text_label(desc, &["dim-label", "secondary"]));
        btn.set_child(Some(&inner));
        btn
    };

    let help_title = if initial_kind == RequestKind::Driver {
        "Hỗ trợ driver"
    } else {
        "Hỏi đáp / Hỗ trợ"
    };
    let btn_bug = make_kind_btn("Báo lỗi", "Tính năng hoặc ứng dụng gặp sự cố", None);
    let btn_help = make_kind_btn(
        help_title,
        "Cần trợ giúp phần cứng, driver hoặc cách dùng",
        Some(&btn_bug),
    );
    let btn_feedback = make_kind_btn(
        "Góp ý / Đề xuất",
        "Ý tưởng cải tiến cho CaramOS",
        Some(&btn_bug),
    );

    match initial_kind {
        RequestKind::Driver | RequestKind::Os => btn_help.set_active(true),
        RequestKind::Bug => btn_bug.set_active(true),
        RequestKind::Feedback => btn_feedback.set_active(true),
    }

    kinds_grid.append(&btn_bug);
    kinds_grid.append(&btn_help);
    kinds_grid.append(&btn_feedback);
    form_box.append(&kinds_grid);

    // Ô tiêu đề ngắn (không bắt buộc) + Ô nhập nội dung chi tiết
    let msg_card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    msg_card.add_css_class("hw-card");
    msg_card.append(&text_label(
        "Tiêu đề Issue (không bắt buộc)",
        &["row-title"],
    ));
    let title_entry = gtk4::Entry::new();
    title_entry.set_placeholder_text(Some(
        "Ví dụ: Không cài được ứng dụng X / Lỗi hiển thị... (để trống sẽ tự lấy dòng đầu)",
    ));
    title_entry.set_max_length(120);
    msg_card.append(&title_entry);

    let msg_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let msg_title = text_label("Mô tả chi tiết", &["row-title"]);
    msg_title.set_hexpand(true);
    let char_count_lbl = gtk4::Label::new(Some("0 / 5000"));
    char_count_lbl.add_css_class("dim-label");
    char_count_lbl.add_css_class("secondary");
    msg_hdr.append(&msg_title);
    msg_hdr.append(&char_count_lbl);
    msg_card.append(&msg_hdr);

    let placeholder_lbl = text_label(initial_kind.placeholder(), &["dim-label", "secondary"]);
    msg_card.append(&placeholder_lbl);

    let msg_buffer = gtk4::TextBuffer::new(None);
    if let Some(ref prefill) = opts.initial_message {
        msg_buffer.set_text(prefill);
    }
    let msg_view = gtk4::TextView::with_buffer(&msg_buffer);
    msg_view.set_wrap_mode(gtk4::WrapMode::WordChar);
    msg_view.set_top_margin(8);
    msg_view.set_bottom_margin(8);
    msg_view.set_left_margin(8);
    msg_view.set_right_margin(8);
    let msg_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(150)
        .child(&msg_view)
        .build();
    msg_card.append(&msg_scroll);
    form_box.append(&msg_card);

    // Liên hệ + đính kèm chẩn đoán phần cứng
    let opts_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    opts_card.add_css_class("hw-card");
    opts_card.append(&text_label(
        "Thông tin liên hệ bổ sung (không bắt buộc)",
        &["row-title"],
    ));
    let contact_entry = gtk4::Entry::new();
    contact_entry.set_placeholder_text(Some(
        "Tài khoản GitHub, Email hoặc Telegram nếu bạn muốn trao đổi thêm...",
    ));
    contact_entry.set_max_length(200);
    opts_card.append(&contact_entry);

    let diag_label = match opts.log_path {
        Some(ref p) => format!(
            "Đính kèm cấu hình phần cứng & tệp nhật ký {} (đã tự động ẩn tên người dùng và tên máy)",
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "nhật ký".to_string())
        ),
        None => {
            "Đính kèm thông tin phiên bản CaramOS & cấu hình phần cứng (không chứa tên hay tệp cá nhân)"
                .to_string()
        }
    };
    let diag_check = gtk4::CheckButton::with_label(&diag_label);
    diag_check.set_active(initial_kind != RequestKind::Feedback);
    opts_card.append(&diag_check);
    form_box.append(&opts_card);

    form_clamp.set_child(Some(&form_box));
    form_scroll.set_child(Some(&form_clamp));
    form_outer.append(&form_scroll);

    let form_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    form_bar.add_css_class("install-bar");
    let validation_lbl = text_label(
        "Nhập tối thiểu 10 ký tự để gửi báo cáo",
        &["dim-label", "secondary"],
    );
    validation_lbl.set_hexpand(true);
    let browse_issues_btn = gtk4::Button::with_label("Mở cổng web");
    browse_issues_btn.add_css_class("pill-outline");
    let send_btn = gtk4::Button::with_label("Gửi báo cáo");
    send_btn.add_css_class("pill");
    send_btn.add_css_class("suggested-action");
    send_btn.set_sensitive(false);
    form_bar.append(&validation_lbl);
    form_bar.append(&browse_issues_btn);
    form_bar.append(&send_btn);
    form_outer.append(&form_bar);
    stack.add_named(&form_outer, Some("form"));

    // --- Trang 2: Đang gom chẩn đoán & gửi báo cáo (`sending`) ---
    let sending_box = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    sending_box.set_valign(gtk4::Align::Center);
    sending_box.set_halign(gtk4::Align::Center);
    let sending_spin = gtk4::Spinner::new();
    sending_spin.set_size_request(38, 38);
    sending_spin.start();
    sending_box.append(&sending_spin);
    sending_box.append(&text_label(
        "Đang thu thập chẩn đoán ẩn danh và gửi báo cáo lên cổng CaramOS...",
        &["dim-label"],
    ));
    stack.add_named(&sending_box, Some("sending"));

    // --- Trang 3: Kết quả gửi báo cáo + xem/chép Markdown (`result`) ---
    let result_clamp = adw::Clamp::builder()
        .maximum_size(660)
        .margin_start(20)
        .margin_end(20)
        .margin_top(24)
        .margin_bottom(24)
        .build();
    let result_card = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    result_card.add_css_class("hero-card");
    let result_title = text_label("", &["hero-title"]);
    let result_desc = text_label("", &["secondary"]);
    let fallback_buffer = gtk4::TextBuffer::new(None);
    let fallback_view = gtk4::TextView::with_buffer(&fallback_buffer);
    fallback_view.set_editable(false);
    fallback_view.set_wrap_mode(gtk4::WrapMode::WordChar);
    let fallback_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(190)
        .child(&fallback_view)
        .build();
    let result_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let res_back_btn = gtk4::Button::with_label("Viết báo cáo khác");
    res_back_btn.add_css_class("pill-outline");
    let res_copy_btn = gtk4::Button::with_label("Sao chép nội dung");
    res_copy_btn.add_css_class("pill-outline");
    let res_open_url_btn = gtk4::Button::with_label("Theo dõi trên web");
    res_open_url_btn.add_css_class("pill");
    res_open_url_btn.add_css_class("suggested-action");
    result_btns.append(&res_back_btn);
    result_btns.append(&res_copy_btn);
    result_btns.append(&res_open_url_btn);
    result_card.append(&result_title);
    result_card.append(&result_desc);
    result_card.append(&fallback_scroll);
    result_card.append(&result_btns);
    result_clamp.set_child(Some(&result_card));
    stack.add_named(&result_clamp, Some("result"));

    // --- Trang 4: Danh sách báo cáo đã gửi (`requests`) ---
    let req_outer = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let req_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let req_clamp = adw::Clamp::builder()
        .maximum_size(680)
        .margin_start(20)
        .margin_end(20)
        .margin_top(20)
        .margin_bottom(24)
        .build();
    let req_list_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    req_clamp.set_child(Some(&req_list_vbox));
    req_scroll.set_child(Some(&req_clamp));
    req_outer.append(&req_scroll);

    let req_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    req_bar.add_css_class("install-bar");
    let req_refresh_btn = gtk4::Button::with_label("Mở cổng báo cáo web");
    req_refresh_btn.add_css_class("pill-outline");
    let req_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    req_spacer.set_hexpand(true);
    let req_new_btn = gtk4::Button::with_label("Tạo báo cáo mới");
    req_new_btn.add_css_class("pill");
    req_new_btn.add_css_class("suggested-action");
    req_bar.append(&req_refresh_btn);
    req_bar.append(&req_spacer);
    req_bar.append(&req_new_btn);
    req_outer.append(&req_bar);
    stack.add_named(&req_outer, Some("requests"));

    root.append(&stack);
    toast_overlay.set_child(Some(&root));
    window.set_content(Some(&toast_overlay));

    let result_target_url = Rc::new(RefCell::new(caramos_report_portal_url()));

    let sync_message_state = Rc::new({
        let msg_buffer = msg_buffer.clone();
        let char_count_lbl = char_count_lbl.clone();
        let validation_lbl = validation_lbl.clone();
        let send_btn = send_btn.clone();
        move || {
            let text = msg_buffer
                .text(&msg_buffer.start_iter(), &msg_buffer.end_iter(), false)
                .to_string();
            let count = utf16_len(text.trim());
            char_count_lbl.set_text(&format!("{} / {}", count, MAX_MESSAGE_UTF16));
            if count < MIN_MESSAGE_UTF16 {
                validation_lbl.set_text(&format!(
                    "Cần thêm ít nhất {} ký tự nữa để gửi báo cáo",
                    MIN_MESSAGE_UTF16.saturating_sub(count)
                ));
                send_btn.set_sensitive(false);
            } else if count > MAX_MESSAGE_UTF16 {
                validation_lbl.set_text("Nội dung quá dài (tối đa 5000 ký tự)");
                send_btn.set_sensitive(false);
            } else {
                validation_lbl.set_text("Sẵn sàng gửi trực tiếp lên cổng CaramOS");
                send_btn.set_sensitive(true);
            }
        }
    });
    sync_message_state();

    {
        let sync_m = Rc::clone(&sync_message_state);
        msg_buffer.connect_changed(move |_| sync_m());
    }

    let help_default_kind = if initial_kind == RequestKind::Driver {
        RequestKind::Driver
    } else {
        RequestKind::Os
    };
    {
        let sk = Rc::clone(&selected_kind);
        let ph = placeholder_lbl.clone();
        let dc = diag_check.clone();
        btn_help.connect_toggled(move |b| {
            if b.is_active() {
                sk.set(help_default_kind);
                ph.set_text(help_default_kind.placeholder());
                dc.set_active(true);
            }
        });
    }
    {
        let sk = Rc::clone(&selected_kind);
        let ph = placeholder_lbl.clone();
        let dc = diag_check.clone();
        btn_bug.connect_toggled(move |b| {
            if b.is_active() {
                sk.set(RequestKind::Bug);
                ph.set_text(RequestKind::Bug.placeholder());
                dc.set_active(true);
            }
        });
    }
    {
        let sk = Rc::clone(&selected_kind);
        let ph = placeholder_lbl.clone();
        let dc = diag_check.clone();
        btn_feedback.connect_toggled(move |b| {
            if b.is_active() {
                sk.set(RequestKind::Feedback);
                ph.set_text(RequestKind::Feedback.placeholder());
                dc.set_active(false);
            }
        });
    }

    let render_requests_list = Rc::new({
        let req_list_vbox = req_list_vbox.clone();
        let view_toggle_btn = view_toggle_btn.clone();
        move || {
            while let Some(c) = req_list_vbox.first_child() {
                req_list_vbox.remove(&c);
            }
            let items = load_stored_requests(&history_file_path());
            view_toggle_btn.set_label(&format!("Báo cáo đã gửi ({})", items.len()));

            if items.is_empty() {
                let empty = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
                empty.add_css_class("hero-card");
                empty.append(&text_label("Chưa có báo cáo nào được gửi", &["card-title"]));
                empty.append(&text_label(
                    "Khi bạn gửi báo lỗi hoặc góp ý, mã phiếu và liên kết theo dõi trạng thái sẽ được lưu tại đây và trên biểu tượng dấu chấm hỏi (?) ở thanh tác vụ.",
                    &["dim-label", "secondary"],
                ));
                req_list_vbox.append(&empty);
                return;
            }

            for item in items {
                let card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
                card.add_css_class("hw-card");

                let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                let title_str = if item.id.is_empty() {
                    kind_display_for_stored(&item.kind).to_string()
                } else {
                    format!("{} · {}", item.id, kind_display_for_stored(&item.kind))
                };
                let t_lbl = text_label(&title_str, &["card-title"]);
                t_lbl.set_hexpand(true);
                top.append(&t_lbl);

                let (badge_txt, badge_cls) = status_badge_for_stored(&item);
                let b_lbl = gtk4::Label::new(Some(badge_txt));
                b_lbl.add_css_class("badge");
                b_lbl.add_css_class(badge_cls);
                top.append(&b_lbl);
                card.append(&top);

                card.append(&text_label(&item.message, &["secondary"]));

                let bottom = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                let meta = if let Some(ans) = item.answers {
                    format!("{} · {} phản hồi", item.sent, ans)
                } else {
                    item.sent.clone()
                };
                let m_lbl = text_label(&meta, &["dim-label", "secondary"]);
                m_lbl.set_hexpand(true);
                bottom.append(&m_lbl);

                let open_btn = gtk4::Button::with_label("Xem trạng thái");
                open_btn.add_css_class("pill-outline");
                let url = item.url.clone();
                open_btn.connect_clicked(move |_| open_external_url(&url));
                bottom.append(&open_btn);
                card.append(&bottom);

                req_list_vbox.append(&card);
            }
        }
    });
    render_requests_list();

    {
        let stack_t = stack.clone();
        let render_r = Rc::clone(&render_requests_list);
        view_toggle_btn.connect_clicked(move |btn| {
            if stack_t.visible_child_name().as_deref() == Some("requests") {
                stack_t.set_visible_child_name("form");
                let count = load_stored_requests(&history_file_path()).len();
                btn.set_label(&format!("Báo cáo đã gửi ({})", count));
            } else {
                render_r();
                stack_t.set_visible_child_name("requests");
                btn.set_label("Soạn báo cáo mới");
            }
        });
    }
    {
        let stack_n = stack.clone();
        let vbtn = view_toggle_btn.clone();
        req_new_btn.connect_clicked(move |_| {
            stack_n.set_visible_child_name("form");
            let count = load_stored_requests(&history_file_path()).len();
            vbtn.set_label(&format!("Báo cáo đã gửi ({})", count));
        });
    }
    req_refresh_btn.connect_clicked(|_| {
        open_external_url(&caramos_report_portal_url());
    });
    browse_issues_btn.connect_clicked(|_| {
        open_external_url(&caramos_report_portal_url());
    });

    // Gom chẩn đoán ẩn danh và gửi thẳng qua API cổng Cloudflare Pages (`/api/report`)
    {
        let sk = Rc::clone(&selected_kind);
        let title_e = title_entry.clone();
        let msg_b = msg_buffer.clone();
        let contact_e = contact_entry.clone();
        let diag_c = diag_check.clone();
        let extra_log = opts.log_path.clone();
        let stack_s = stack.clone();
        let res_title = result_title.clone();
        let res_desc = result_desc.clone();
        let res_open_btn = res_open_url_btn.clone();
        let fb_buf = fallback_buffer.clone();
        let target_u = Rc::clone(&result_target_url);
        let render_after = Rc::clone(&render_requests_list);
        let toast_s = toast_overlay.clone();
        let toggle_s = view_toggle_btn.clone();

        send_btn.connect_clicked(move |_| {
            let kind = sk.get();
            let explicit_title = title_e.text().to_string();
            let message = msg_b
                .text(&msg_b.start_iter(), &msg_b.end_iter(), false)
                .to_string();
            let contact = contact_e.text().to_string();
            let attach_diag = diag_c.is_active();
            let log_clone = extra_log.clone();

            toggle_s.set_sensitive(false);
            stack_s.set_visible_child_name("sending");
            let (tx, rx) = async_channel::bounded::<SubmittedReportOutcome>(1);
            thread::spawn(move || {
                let outcome = prepare_and_submit_report(
                    kind,
                    &explicit_title,
                    &message,
                    &contact,
                    attach_diag,
                    log_clone.as_deref(),
                );
                let _ = tx.send_blocking(outcome);
            });

            let stack_d = stack_s.clone();
            let title_d = res_title.clone();
            let desc_d = res_desc.clone();
            let open_btn_d = res_open_btn.clone();
            let fb_b_d = fb_buf.clone();
            let url_d = Rc::clone(&target_u);
            let render_d = Rc::clone(&render_after);
            let toast_d = toast_s.clone();
            let toggle_d = toggle_s.clone();

            glib::spawn_future_local(async move {
                let Ok(rep) = rx.recv().await else {
                    toggle_d.set_sensitive(true);
                    return;
                };
                toggle_d.set_sensitive(true);
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&rep.markdown_body);
                }
                render_d();

                fb_b_d.set_text(&rep.markdown_body);
                match rep.portal_submit {
                    Ok((ticket_id, track_url)) => {
                        title_d.set_text(&format!("Đã gửi báo cáo thành công ({})", ticket_id));
                        desc_d.set_text(&format!(
                            "Tiêu đề: {}\nBáo cáo đã được chuyển trực tiếp tới nhà phát triển CaramOS. Bạn có thể bấm \"Theo dõi trên web\" hoặc kiểm tra lại ở biểu tượng ? trên thanh tác vụ.",
                            rep.title
                        ));
                        open_btn_d.set_label("Theo dõi trên web");
                        *url_d.borrow_mut() = track_url;
                        toast_d.add_toast(adw::Toast::new(&format!(
                            "Đã tiếp nhận báo cáo {}",
                            ticket_id
                        )));
                    }
                    Err(err_reason) => {
                        title_d.set_text("Chưa kết nối được cổng báo cáo");
                        desc_d.set_text(&format!(
                            "Tiêu đề: {}\nLý do: {}\nToàn bộ nội dung báo cáo (kèm chẩn đoán ẩn danh) đã được sao chép sẵn vào bộ nhớ tạm để bạn không bị mất dữ liệu. Bạn có thể mở cổng web hoặc bấm \"Viết báo cáo khác\" để thử lại khi có mạng.",
                            rep.title, err_reason
                        ));
                        open_btn_d.set_label("Mở cổng báo cáo web");
                        *url_d.borrow_mut() = rep.portal_prefill_url;
                        toast_d.add_toast(adw::Toast::new(
                            "Chưa gửi được — đã sao chép nội dung vào bộ nhớ tạm",
                        ));
                    }
                }
                stack_d.set_visible_child_name("result");
            });
        });
    }

    {
        let stack_b = stack.clone();
        res_back_btn.connect_clicked(move |_| stack_b.set_visible_child_name("form"));
    }
    {
        let fb_b = fallback_buffer.clone();
        let toast_c = toast_overlay.clone();
        res_copy_btn.connect_clicked(move |_| {
            let text = fb_b
                .text(&fb_b.start_iter(), &fb_b.end_iter(), false)
                .to_string();
            if let Some(display) = gdk::Display::default() {
                display.clipboard().set_text(&text);
                toast_c.add_toast(adw::Toast::new("Đã sao chép Markdown vào bộ nhớ tạm"));
            }
        });
    }
    {
        let url_o = Rc::clone(&result_target_url);
        res_open_url_btn.connect_clicked(move |_| {
            let target = url_o.borrow().clone();
            open_external_url(&target);
        });
    }

    if opts.open_requests {
        stack.set_visible_child_name("requests");
        view_toggle_btn.set_label("Soạn báo cáo mới");
    } else {
        stack.set_visible_child_name("form");
    }

    window.present();
}

fn main() -> ExitCode {
    apply_gtk_renderer_guard();
    let args: Vec<String> = env::args().collect();
    if matches!(args.get(1).map(String::as_str), Some("--help") | Some("-h")) {
        println!(
            "caramos-help [--type driver|os|bug|feedback] [--message TEXT] [--log PATH]\n\
             caramos-help --guide            Mở hướng dẫn làm quen CaramOS\n\
             caramos-help --first-boot-guide Tự mở hướng dẫn ở lần đăng nhập đầu tiên sau khi cài\n\
             caramos-help --requests         Mở danh sách báo cáo đã tạo\n\
             caramos-help --refresh          Cập nhật trạng thái GitHub Issues ở chế độ nền\n\
             caramos-help --accent-picker    Chọn màu nhấn tùy chỉnh cho Control Center"
        );
        return ExitCode::SUCCESS;
    }

    let opts = parse_cli_args(&args);
    if opts.first_boot_guide {
        if !consume_first_boot_guide_trigger() {
            return ExitCode::SUCCESS;
        }
        return run_guide_app();
    }
    if opts.guide {
        return run_guide_app();
    }
    if opts.refresh_only {
        return run_background_refresh();
    }
    if opts.accent_picker {
        return run_accent_picker_app();
    }

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gtk4::gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.connect_command_line(move |application, cmdline| {
        let cli_args: Vec<String> = cmdline
            .arguments()
            .into_iter()
            .map(|a| a.to_string_lossy().to_string())
            .collect();
        let incoming = parse_cli_args(&cli_args);
        let has_payload = incoming.open_requests
            || incoming.initial_kind.is_some()
            || incoming.initial_message.is_some()
            || incoming.log_path.is_some();
        if let Some(win) = application.active_window() {
            if !has_payload {
                win.present();
                return 0;
            }
            win.close();
        }
        install_caramos_css();
        build_help_window(application, incoming);
        0
    });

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
    fn github_issue_api_extractor_validates_repo_and_number() {
        assert_eq!(
            extract_github_issue_api_endpoint(
                "https://github.com/LocShadowVN/CaramOS-debian/issues/42"
            )
            .as_deref(),
            Some("https://api.github.com/repos/LocShadowVN/CaramOS-debian/issues/42")
        );
        assert!(extract_github_issue_api_endpoint(
            "https://github.com/LocShadowVN/CaramOS-debian/issues"
        )
        .is_none());
        assert!(extract_github_issue_api_endpoint(
            "https://github.com/LocShadowVN/CaramOS-debian/issues/new?title=hi"
        )
        .is_none());
    }

    #[test]
    fn portal_status_and_prefill_url_builders_work() {
        assert_eq!(
            extract_portal_status_api_endpoint("https://caramos-report.pages.dev/?ticket=42")
                .as_deref(),
            Some("https://caramos-report.pages.dev/api/status?id=42")
        );
        assert_eq!(
            extract_portal_status_api_endpoint("https://caramos-report.pages.dev/?foo=1&ticket=#7")
                .as_deref(),
            Some("https://caramos-report.pages.dev/api/status?id=7")
        );
        assert!(extract_portal_status_api_endpoint("https://caramos-report.pages.dev/").is_none());
        assert!(
            extract_portal_status_api_endpoint("https://caramos-report.pages.dev/?ticket=abc")
                .is_none()
        );

        let prefill = build_portal_prefill_url(
            "https://caramos-report.pages.dev/",
            RequestKind::Bug,
            "0.1.0-testing.9",
        );
        assert_eq!(
            prefill,
            "https://caramos-report.pages.dev/?kind=bug&version=0.1.0-testing.9"
        );
    }

    #[test]
    fn utf16_truncation_preserves_vietnamese_and_surrogate_pairs() {
        let s = "Xin chào CaramOS 🇻🇳";
        let cut = truncate_utf16(s, 16);
        assert_eq!(cut, "Xin chào CaramOS");
        assert!(is_valid_hex_color("#f59f22"));
        assert!(!is_valid_hex_color("f59f22"));
    }
}
