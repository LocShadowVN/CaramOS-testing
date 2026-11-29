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

//! Góp ý & hỗ trợ CaramOS (`caramos-help`) + Bộ chọn màu nhấn Control Center (`--accent-picker`):
//! - Tương thích 100% với applet thanh tác vụ `caramos-help@caramos` (`~/.local/state/caramos-help/requests.json`,
//!   `--refresh`, `--requests`, `--type os|driver|bug|feedback`) và `caramos-control-center@caramos` (`--accent-picker`).
//! - Gửi yêu cầu trực tiếp tới API Vietnam Linux Family (schema 1) kèm báo cáo phần cứng đã ẩn danh,
//!   hoặc cho phép sao chép bài viết định dạng sẵn khi chưa có mạng.

use caramos_desktop::{
    build_caramos_logo_image, detect_kernel_release, detect_virtual_machine, install_caramos_css,
    is_live_environment, open_external_url, read_caramos_version, redact_sensitive_log,
    run_full_hardware_scan,
};
use gtk4::{gdk, gio, glib};
use libadwaita as adw;
use libadwaita::prelude::*;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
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
const ACCENT_APP_ID: &str = "org.caramos.AccentPicker";
const DEFAULT_HELP_URL: &str = "https://vietnamlinuxfamily.net/api/caramos/help/v1";
const VNLF_COMMUNITY_URL: &str = "https://vietnamlinuxfamily.net/";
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

const SCHEMA_VERSION: u32 = 1;
const MIN_MESSAGE_UTF16: usize = 10;
const MAX_MESSAGE_UTF16: usize = 5000;
const MAX_CONTACT_UTF16: usize = 200;
const MAX_REPORT_UTF16: usize = 64 * 1024;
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

    fn placeholder(self) -> &'static str {
        match self {
            Self::Driver => {
                "Mô tả thiết bị chưa nhận driver (ví dụ: Wi-Fi chập chờn, máy in Canon LBP2900 chưa in được, không có tiếng...)"
            }
            Self::Os => {
                "Bạn đang vướng ở đâu trên CaramOS? Hãy kể rõ thao tác bạn vừa làm để cộng đồng VNLF dễ hướng dẫn..."
            }
            Self::Bug => {
                "Ứng dụng hoặc tính năng nào làm sai? Nêu các bước để tái hiện lỗi và điều bạn mong đợi..."
            }
            Self::Feedback => {
                "Ý tưởng, mong muốn hoặc góp ý của bạn để CaramOS ngày càng thân thiện hơn với người Việt..."
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
struct CliOptions {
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
// 1. TIỆN ÍCH CHUỖI UTF-16, LỊCH SỬ `requests.json` & GIAO TIẾP API VNLF
// ============================================================================

fn help_api_url() -> String {
    env::var("CARAMOS_DRIVER_CHECK_HELP_URL")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_HELP_URL.to_string())
}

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
    "os".to_string()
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

fn remember_accepted_request(
    req_id: &str,
    url: &str,
    kind: RequestKind,
    message: &str,
    public: bool,
) {
    if !url.starts_with("https://") {
        return;
    }
    let path = history_file_path();
    let existing = load_stored_requests(&path);
    let flat_msg = truncate_utf16(
        &message.split_whitespace().collect::<Vec<_>>().join(" "),
        120,
    );
    let prev = existing.iter().find(|i| i.url == url);

    let entry = StoredRequest {
        id: req_id.to_string(),
        url: url.to_string(),
        kind: kind.api_str().to_string(),
        sent: iso8601_now(),
        message: flat_msg,
        public: prev.map(|p| p.public).unwrap_or(public),
        status: prev.and_then(|p| p.status.clone()),
        replied: prev.and_then(|p| p.replied),
        finished: prev.and_then(|p| p.finished.clone()),
        public_url: prev.and_then(|p| p.public_url.clone()),
        answers: prev.and_then(|p| p.answers),
    };

    let mut next = Vec::with_capacity(existing.len().saturating_add(1));
    next.push(entry);
    for item in existing {
        if item.url != url {
            next.push(item);
        }
    }
    let _ = save_stored_requests(&path, &next);
}

/// Trích xuất URL kiểm tra trạng thái từ trang yêu cầu `https://<host>/caramos/help/<token>`.
fn extract_status_endpoint(page_url: &str, api_base: &str) -> Option<String> {
    let rest = page_url.strip_prefix("https://")?;
    if rest.contains(['?', '#']) {
        return None;
    }
    let (host, path) = rest.split_once('/')?;
    if host.is_empty() {
        return None;
    }
    let token = path.strip_prefix("caramos/help/")?;
    let valid_token = (20..=64).contains(&token.len())
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
    if !valid_token {
        return None;
    }
    Some(format!(
        "{}/requests/{}",
        api_base.trim_end_matches('/'),
        token
    ))
}

#[derive(Debug, Deserialize)]
struct ApiPublicState {
    #[serde(default)]
    consent: Option<bool>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ApiStatusResponse {
    #[serde(default)]
    status: String,
    #[serde(default)]
    reply: Option<String>,
    #[serde(default)]
    public: Option<ApiPublicState>,
    #[serde(rename = "resolvedAt", default)]
    resolved_at: Option<String>,
    #[serde(rename = "updatedAt", default)]
    updated_at: Option<String>,
    #[serde(default)]
    answers: Vec<serde_json::Value>,
}

#[derive(Debug, Deserialize)]
struct ApiErrorBody {
    #[serde(default)]
    error: String,
}

enum PollOutcome {
    Updated {
        status: String,
        replied: bool,
        public: Option<bool>,
        public_url: Option<String>,
        finished: Option<String>,
        answers: u32,
    },
    Gone,
    Unreachable,
}

fn poll_single_request(agent: &ureq::Agent, page_url: &str, api_base: &str) -> PollOutcome {
    let Some(endpoint) = extract_status_endpoint(page_url, api_base) else {
        return PollOutcome::Unreachable;
    };
    let ua = format!("caramos-help/{}", read_caramos_version());
    match agent
        .get(&endpoint)
        .set("Accept", "application/json")
        .set("User-Agent", &ua)
        .call()
    {
        Ok(resp) => {
            let Ok(parsed) = resp.into_json::<ApiStatusResponse>() else {
                return PollOutcome::Unreachable;
            };
            if !matches!(
                parsed.status.as_str(),
                "OPEN" | "IN_REVIEW" | "RESOLVED" | "CLOSED"
            ) {
                return PollOutcome::Unreachable;
            }
            let replied = parsed
                .reply
                .as_deref()
                .map(|r| !r.trim().is_empty())
                .unwrap_or(false);
            let public_consent = parsed.public.as_ref().and_then(|p| p.consent);
            let public_url = parsed
                .public
                .as_ref()
                .and_then(|p| p.url.clone())
                .filter(|u| u.starts_with("https://"));
            let finished = if matches!(parsed.status.as_str(), "RESOLVED" | "CLOSED") {
                parsed.resolved_at.or(parsed.updated_at)
            } else {
                None
            };
            let answers =
                u32::try_from(parsed.answers.iter().filter(|v| v.is_object()).count()).unwrap_or(0);
            PollOutcome::Updated {
                status: parsed.status,
                replied,
                public: public_consent,
                public_url,
                finished,
                answers,
            }
        }
        Err(ureq::Error::Status(404, resp)) => {
            let is_gone = resp
                .into_json::<ApiErrorBody>()
                .map(|b| b.error == "not_found")
                .unwrap_or(false);
            if is_gone {
                PollOutcome::Gone
            } else {
                PollOutcome::Unreachable
            }
        }
        Err(_) => PollOutcome::Unreachable,
    }
}

/// Chạy ở chế độ nền (`caramos-help --refresh` từ applet thanh tác vụ):
/// hỏi máy chủ VNLF về các yêu cầu chưa đóng, cập nhật `requests.json` và gửi thông báo khi có phản hồi mới.
fn run_background_refresh() -> ExitCode {
    let path = history_file_path();
    let mut items = load_stored_requests(&path);
    if items.is_empty() {
        return ExitCode::SUCCESS;
    }

    let api_base = help_api_url();
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(10))
        .timeout_read(Duration::from_secs(15))
        .build();

    let mut changed = false;
    let mut notifications: Vec<(String, String)> = Vec::new();
    let now_iso = iso8601_now();

    for item in &mut items {
        if matches!(item.status.as_deref(), Some("CLOSED") | Some("GONE")) {
            continue;
        }
        match poll_single_request(&agent, &item.url, &api_base) {
            PollOutcome::Unreachable => {}
            PollOutcome::Gone => {
                item.status = Some("GONE".to_string());
                if item.finished.is_none() {
                    item.finished = Some(now_iso.clone());
                }
                changed = true;
            }
            PollOutcome::Updated {
                status,
                replied,
                public,
                public_url,
                finished,
                answers,
            } => {
                let new_vnlf_reply = replied && item.replied != Some(true);
                let prev_answers = item.answers.unwrap_or(0);
                let new_community_answers = answers > prev_answers;

                item.status = Some(status);
                item.replied = Some(replied);
                if let Some(p) = public {
                    item.public = p;
                }
                item.public_url = public_url;
                item.finished = finished;
                item.answers = (answers > 0).then_some(answers);
                changed = true;

                if new_vnlf_reply {
                    notifications.push((
                        "Vietnam Linux Family đã trả lời yêu cầu của bạn".to_string(),
                        item.message.clone(),
                    ));
                } else if new_community_answers {
                    notifications.push((
                        format!("Có {} câu trả lời từ cộng đồng VNLF", answers),
                        item.message.clone(),
                    ));
                }
            }
        }
    }

    if changed {
        let _ = save_stored_requests(&path, &items);
    }

    for (title, body) in notifications {
        let _ = Command::new("notify-send")
            .args([
                "--app-name=CaramOS",
                "--icon=dialog-question",
                &title,
                &body,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    ExitCode::SUCCESS
}

#[derive(Debug, Serialize)]
struct HelpSystemInfo {
    caramos: String,
    kernel: String,
    live: bool,
    #[serde(rename = "virtual")]
    is_virtual: bool,
    language: String,
}

#[derive(Debug, Serialize)]
struct HelpClientInfo {
    app: &'static str,
    version: String,
}

#[derive(Debug, Serialize)]
struct HelpFindingDto {
    category: &'static str,
    title: String,
    device: String,
    level: &'static str,
}

#[derive(Debug, Serialize)]
struct HelpReportDto {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    findings: Vec<HelpFindingDto>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    logs: BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
struct HelpRequestPayload {
    schema: u32,
    #[serde(rename = "type")]
    kind: &'static str,
    message: String,
    contact: String,
    public: bool,
    system: HelpSystemInfo,
    client: HelpClientInfo,
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<HelpReportDto>,
}

#[derive(Debug, Deserialize)]
struct HelpSendApiResponse {
    #[serde(default)]
    id: String,
    #[serde(default)]
    url: String,
}

enum SubmitOutcome {
    Accepted {
        request_id: String,
        url: String,
    },
    Fallback {
        reason: String,
        formatted_post: String,
    },
}

fn build_payload_and_fallback_text(
    kind: RequestKind,
    message: &str,
    contact: &str,
    public: bool,
    attach_diag: bool,
    extra_log: Option<&Path>,
) -> (HelpRequestPayload, String) {
    let ver = read_caramos_version();
    let kernel = detect_kernel_release();
    let live = is_live_environment();
    let is_virtual = detect_virtual_machine();

    let mut report_opt: Option<HelpReportDto> = None;
    let mut text_findings: Vec<String> = Vec::new();

    if attach_diag {
        let hw = run_full_hardware_scan();
        let mut findings = Vec::new();
        for f in &hw.findings {
            let level = if f.status.is_issue() { "warning" } else { "ok" };
            if f.status.is_issue() {
                text_findings.push(format!(
                    "- {}: {} ({})",
                    f.category.title(),
                    f.device_name,
                    f.status.status_text()
                ));
            }
            findings.push(HelpFindingDto {
                category: f.category.title(),
                title: format!("{}: {}", f.category.title(), f.status.status_text()),
                device: f.device_name.clone(),
                level,
            });
        }

        let mut logs = BTreeMap::new();
        logs.insert(
            "hardware-summary".to_string(),
            redact_sensitive_log(&hw.format_text_report()),
        );
        if let Some(lp) = extra_log {
            if let Ok(raw_log) = fs::read_to_string(lp) {
                let name = lp
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "app.log".to_string());
                logs.insert(name, redact_sensitive_log(&raw_log));
            }
        }

        let candidate = HelpReportDto { findings, logs };
        if let Ok(serialized) = serde_json::to_string(&candidate) {
            if utf16_len(&serialized) <= MAX_REPORT_UTF16 {
                report_opt = Some(candidate);
            }
        }
    }

    let trimmed_msg = truncate_utf16(message.trim(), MAX_MESSAGE_UTF16);
    let trimmed_contact = truncate_utf16(contact.trim(), MAX_CONTACT_UTF16);

    let mut fallback = format!("{}\n\nCaramOS {} · Linux {}", trimmed_msg, ver, kernel);
    if !text_findings.is_empty() {
        fallback.push('\n');
        fallback.push_str(&text_findings.join("\n"));
    }
    if !trimmed_contact.is_empty() {
        fallback.push_str(&format!("\n\nLiên hệ: {}", trimmed_contact));
    }

    let payload = HelpRequestPayload {
        schema: SCHEMA_VERSION,
        kind: kind.api_str(),
        message: trimmed_msg,
        contact: trimmed_contact,
        public,
        system: HelpSystemInfo {
            caramos: ver.clone(),
            kernel,
            live,
            is_virtual,
            language: ui_language(),
        },
        client: HelpClientInfo {
            app: "caramos-help",
            version: ver,
        },
        report: report_opt,
    };

    (payload, fallback)
}

fn submit_help_request(
    kind: RequestKind,
    message: String,
    contact: String,
    public: bool,
    attach_diag: bool,
    extra_log: Option<PathBuf>,
) -> SubmitOutcome {
    let (payload, fallback_post) = build_payload_and_fallback_text(
        kind,
        &message,
        &contact,
        public,
        attach_diag,
        extra_log.as_deref(),
    );

    let url = help_api_url();
    let ua = format!("caramos-help/{}", payload.client.version);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(20))
        .build();

    let body_str = match serde_json::to_string(&payload) {
        Ok(s) => s,
        Err(e) => {
            return SubmitOutcome::Fallback {
                reason: format!("Không tạo được gói JSON: {}", e),
                formatted_post: fallback_post,
            };
        }
    };

    match agent
        .post(&url)
        .set("Content-Type", "application/json; charset=utf-8")
        .set("Accept", "application/json")
        .set("User-Agent", &ua)
        .send_string(&body_str)
    {
        Ok(resp) => match resp.into_json::<HelpSendApiResponse>() {
            Ok(ans) if ans.url.starts_with("https://") || !ans.id.is_empty() => {
                remember_accepted_request(&ans.id, &ans.url, kind, &payload.message, public);
                SubmitOutcome::Accepted {
                    request_id: ans.id,
                    url: ans.url,
                }
            }
            _ => SubmitOutcome::Fallback {
                reason: "Máy chủ VNLF trả về phản hồi chưa đầy đủ.".to_string(),
                formatted_post: fallback_post,
            },
        },
        Err(ureq::Error::Status(429, _)) => SubmitOutcome::Fallback {
            reason: "Bạn vừa gửi nhiều yêu cầu liên tiếp (429). Vui lòng đợi ít phút hoặc sao chép nội dung bên dưới."
                .to_string(),
            formatted_post: fallback_post,
        },
        Err(ureq::Error::Status(code, _)) => SubmitOutcome::Fallback {
            reason: format!(
                "Máy chủ hỗ trợ VNLF hiện bận (mã HTTP {}). Bạn có thể sao chép nội dung dưới đây để gửi trực tiếp lên cộng đồng.",
                code
            ),
            formatted_post: fallback_post,
        },
        Err(_) => SubmitOutcome::Fallback {
            reason: "Không thể kết nối tới máy chủ Vietnam Linux Family. Hãy kiểm tra mạng hoặc sao chép nội dung bên dưới."
                .to_string(),
            formatted_post: fallback_post,
        },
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
            .icon_name("preferences-desktop-theme")
            .build();

        let toast_overlay = adw::ToastOverlay::new();
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

        let header = adw::HeaderBar::new();
        header.set_title_widget(Some(&adw::WindowTitle::new(
            "Chọn màu nhấn",
            "CaramOS Control Center",
        )));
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
// 3. CỬA SỔ CHÍNH GÓP Ý & HỖ TRỢ (`help-form.webp` & `help-requests.webp`)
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
        _ => "Nhờ giúp đỡ",
    }
}

fn status_badge_for_stored(req: &StoredRequest) -> (&'static str, &'static str) {
    if req.status.as_deref() == Some("GONE") {
        return ("Đã gỡ trên VNLF", "badge-absent");
    }
    if req.replied == Some(true) {
        return ("VNLF đã trả lời", "badge-ok");
    }
    match req.status.as_deref() {
        Some("IN_REVIEW") => ("Đang xem xét", "badge-rec"),
        Some("RESOLVED") => ("Đã giải quyết", "badge-ok"),
        Some("CLOSED") => ("Đã đóng", "badge-absent"),
        _ => ("Đang mở", "badge-src"),
    }
}

fn build_help_window(app: &adw::Application, opts: CliOptions) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Góp ý & hỗ trợ")
        .default_width(740)
        .default_height(680)
        .icon_name("dialog-question")
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "Góp ý & hỗ trợ",
        "Vietnam Linux Family",
    )));
    header.pack_start(&build_caramos_logo_image(22));
    let view_toggle_btn = gtk4::Button::with_label("Yêu cầu của bạn");
    view_toggle_btn.add_css_class("flat");
    header.pack_end(&view_toggle_btn);
    root.append(&header);

    let stack = gtk4::Stack::new();
    stack.set_vexpand(true);
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);

    // --- Trang 1: Biểu mẫu gửi yêu cầu (`form`) ---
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
        "Gửi tới cộng đồng Vietnam Linux Family",
        &["hero-title"],
    ));
    intro.append(&text_label(
        "Bạn có thể hỏi cách dùng, nhờ cài driver, báo lỗi hoặc gửi ý tưởng. \
         Mỗi yêu cầu được cấp một trang riêng để bạn theo dõi phản hồi ngay trên thanh tác vụ.",
        &["dim-label", "secondary"],
    ));
    form_box.append(&intro);

    // 3 thẻ chọn loại yêu cầu (`.kind-card`)
    let initial_kind = opts.initial_kind.unwrap_or(RequestKind::Os);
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
        "Nhờ giúp đỡ"
    };
    let btn_help = make_kind_btn(help_title, "Có thứ chưa chạy hoặc cần chỉ dẫn", None);
    let btn_bug = make_kind_btn("Báo lỗi", "CaramOS hoặc ứng dụng làm sai", Some(&btn_help));
    let btn_feedback = make_kind_btn(
        "Góp ý",
        "Ý tưởng hoặc mong muốn cho CaramOS",
        Some(&btn_help),
    );

    match initial_kind {
        RequestKind::Driver | RequestKind::Os => btn_help.set_active(true),
        RequestKind::Bug => btn_bug.set_active(true),
        RequestKind::Feedback => btn_feedback.set_active(true),
    }

    kinds_grid.append(&btn_help);
    kinds_grid.append(&btn_bug);
    kinds_grid.append(&btn_feedback);
    form_box.append(&kinds_grid);

    // Ô nhập nội dung
    let msg_card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    msg_card.add_css_class("hw-card");
    let msg_hdr = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let msg_title = text_label("Nội dung chi tiết", &["row-title"]);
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

    // Tùy chọn liên hệ + chia sẻ cộng đồng + đính kèm chẩn đoán phần cứng
    let opts_card = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    opts_card.add_css_class("hw-card");
    opts_card.append(&text_label(
        "Cách liên hệ lại (không bắt buộc)",
        &["row-title"],
    ));
    let contact_entry = gtk4::Entry::new();
    contact_entry.set_placeholder_text(Some(
        "Email, Telegram, Zalo hoặc Facebook nếu bạn muốn nhận tin nhắn riêng...",
    ));
    contact_entry.set_max_length(200);
    opts_card.append(&contact_entry);

    let public_check = gtk4::CheckButton::with_label(
        "Cho cộng đồng Vietnam Linux Family cùng xem và giúp đỡ (sau khi quản trị viên duyệt)",
    );
    public_check.set_active(true);
    opts_card.append(&public_check);

    let diag_label = match opts.log_path {
        Some(ref p) => format!(
            "Đính kèm cấu hình phần cứng & tệp nhật ký {} (đã tự động ẩn tên người dùng và tên máy)",
            p.file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "nhật ký".to_string())
        ),
        None => {
            "Đính kèm thông tin phiên bản CaramOS & phần cứng (không chứa tên hay tệp cá nhân)"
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
        "Nhập tối thiểu 10 ký tự để gửi",
        &["dim-label", "secondary"],
    );
    validation_lbl.set_hexpand(true);
    let cancel_form_btn = gtk4::Button::with_label("Đóng");
    cancel_form_btn.add_css_class("pill-outline");
    let send_btn = gtk4::Button::with_label("Gửi tới VNLF");
    send_btn.add_css_class("pill");
    send_btn.add_css_class("suggested-action");
    send_btn.set_sensitive(false);
    form_bar.append(&validation_lbl);
    form_bar.append(&cancel_form_btn);
    form_bar.append(&send_btn);
    form_outer.append(&form_bar);
    stack.add_named(&form_outer, Some("form"));

    // --- Trang 2: Đang gửi (`sending`) ---
    let sending_box = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    sending_box.set_valign(gtk4::Align::Center);
    sending_box.set_halign(gtk4::Align::Center);
    let sending_spin = gtk4::Spinner::new();
    sending_spin.set_size_request(38, 38);
    sending_spin.start();
    sending_box.append(&sending_spin);
    sending_box.append(&text_label(
        "Đang thu thập thông tin và gửi yêu cầu tới Vietnam Linux Family...",
        &["dim-label"],
    ));
    stack.add_named(&sending_box, Some("sending"));

    // --- Trang 3: Đã gửi thành công / Dự phòng ngoại tuyến (`result`) ---
    let result_clamp = adw::Clamp::builder()
        .maximum_size(640)
        .margin_start(20)
        .margin_end(20)
        .margin_top(28)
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
        .min_content_height(150)
        .child(&fallback_view)
        .visible(false)
        .build();
    let result_btns = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    let res_back_btn = gtk4::Button::with_label("Viết yêu cầu khác");
    res_back_btn.add_css_class("pill-outline");
    let res_copy_btn = gtk4::Button::with_label("Sao chép nội dung");
    res_copy_btn.add_css_class("pill-outline");
    res_copy_btn.set_visible(false);
    let res_open_url_btn = gtk4::Button::with_label("Mở trang theo dõi");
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

    // --- Trang 4: Danh sách yêu cầu đã gửi (`requests`) ---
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
    let req_refresh_btn = gtk4::Button::with_label("Kiểm tra phản hồi mới");
    req_refresh_btn.add_css_class("pill-outline");
    let req_spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    req_spacer.set_hexpand(true);
    let req_new_btn = gtk4::Button::with_label("Gửi yêu cầu mới");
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

    let result_target_url = Rc::new(RefCell::new(VNLF_COMMUNITY_URL.to_string()));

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
                    "Cần thêm ít nhất {} ký tự nữa để gửi",
                    MIN_MESSAGE_UTF16.saturating_sub(count)
                ));
                send_btn.set_sensitive(false);
            } else if count > MAX_MESSAGE_UTF16 {
                validation_lbl.set_text("Nội dung quá dài (tối đa 5000 ký tự)");
                send_btn.set_sensitive(false);
            } else {
                validation_lbl.set_text("Sẵn sàng gửi tới Vietnam Linux Family");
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
            view_toggle_btn.set_label(&format!("Yêu cầu của bạn ({})", items.len()));

            if items.is_empty() {
                let empty = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
                empty.add_css_class("hero-card");
                empty.append(&text_label("Chưa có yêu cầu nào được gửi", &["card-title"]));
                empty.append(&text_label(
                    "Khi bạn gửi câu hỏi, báo lỗi hoặc góp ý, đường dẫn theo dõi phản hồi của VNLF sẽ được lưu tại đây và trên biểu tượng dấu chấm hỏi ở thanh tác vụ.",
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
                    format!("{} · {} câu trả lời cộng đồng", item.sent, ans)
                } else {
                    item.sent.clone()
                };
                let m_lbl = text_label(&meta, &["dim-label", "secondary"]);
                m_lbl.set_hexpand(true);
                bottom.append(&m_lbl);

                let open_btn = gtk4::Button::with_label("Mở trang VNLF");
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

    // Nút chuyển đổi giữa biểu mẫu và danh sách yêu cầu
    {
        let stack_t = stack.clone();
        let render_r = Rc::clone(&render_requests_list);
        view_toggle_btn.connect_clicked(move |btn| {
            if stack_t.visible_child_name().as_deref() == Some("requests") {
                stack_t.set_visible_child_name("form");
                let count = load_stored_requests(&history_file_path()).len();
                btn.set_label(&format!("Yêu cầu của bạn ({})", count));
            } else {
                render_r();
                stack_t.set_visible_child_name("requests");
                btn.set_label("Viết yêu cầu mới");
            }
        });
    }
    {
        let stack_n = stack.clone();
        let vbtn = view_toggle_btn.clone();
        req_new_btn.connect_clicked(move |_| {
            stack_n.set_visible_child_name("form");
            let count = load_stored_requests(&history_file_path()).len();
            vbtn.set_label(&format!("Yêu cầu của bạn ({})", count));
        });
    }
    {
        let render_ref = Rc::clone(&render_requests_list);
        let toast_ref = toast_overlay.clone();
        req_refresh_btn.connect_clicked(move |btn| {
            btn.set_sensitive(false);
            let (tx, rx) = async_channel::bounded::<()>(1);
            thread::spawn(move || {
                let _ = run_background_refresh();
                let _ = tx.send_blocking(());
            });
            let btn_d = btn.clone();
            let render_d = Rc::clone(&render_ref);
            let toast_d = toast_ref.clone();
            glib::spawn_future_local(async move {
                let _ = rx.recv().await;
                render_d();
                btn_d.set_sensitive(true);
                toast_d.add_toast(adw::Toast::new("Đã cập nhật trạng thái từ VNLF"));
            });
        });
    }

    // Gửi yêu cầu
    {
        let sk = Rc::clone(&selected_kind);
        let msg_b = msg_buffer.clone();
        let contact_e = contact_entry.clone();
        let pub_c = public_check.clone();
        let diag_c = diag_check.clone();
        let extra_log = opts.log_path.clone();
        let stack_s = stack.clone();
        let res_title = result_title.clone();
        let res_desc = result_desc.clone();
        let fb_scroll = fallback_scroll.clone();
        let fb_buf = fallback_buffer.clone();
        let copy_b = res_copy_btn.clone();
        let open_b = res_open_url_btn.clone();
        let target_u = Rc::clone(&result_target_url);
        let render_after = Rc::clone(&render_requests_list);

        send_btn.connect_clicked(move |_| {
            let kind = sk.get();
            let message = msg_b
                .text(&msg_b.start_iter(), &msg_b.end_iter(), false)
                .to_string();
            let contact = contact_e.text().to_string();
            let public = pub_c.is_active();
            let attach_diag = diag_c.is_active();
            let log_clone = extra_log.clone();

            stack_s.set_visible_child_name("sending");
            let (tx, rx) = async_channel::bounded::<SubmitOutcome>(1);
            thread::spawn(move || {
                let out =
                    submit_help_request(kind, message, contact, public, attach_diag, log_clone);
                let _ = tx.send_blocking(out);
            });

            let stack_d = stack_s.clone();
            let title_d = res_title.clone();
            let desc_d = res_desc.clone();
            let fb_s_d = fb_scroll.clone();
            let fb_b_d = fb_buf.clone();
            let copy_d = copy_b.clone();
            let open_d = open_b.clone();
            let url_d = Rc::clone(&target_u);
            let render_d = Rc::clone(&render_after);
            let msg_clear = msg_b.clone();

            glib::spawn_future_local(async move {
                let Ok(outcome) = rx.recv().await else {
                    return;
                };
                match outcome {
                    SubmitOutcome::Accepted { request_id, url } => {
                        msg_clear.set_text("");
                        render_d();
                        title_d.set_text("Đã gửi tới Vietnam Linux Family");
                        let id_note = if request_id.is_empty() {
                            String::new()
                        } else {
                            format!("Mã yêu cầu: {}\n", request_id)
                        };
                        desc_d.set_text(&format!(
                            "{}Đường dẫn theo dõi đã được lưu vào biểu tượng dấu chấm hỏi (?) ở góc phải thanh tác vụ. Khi VNLF trả lời, CaramOS sẽ tự thông báo cho bạn.",
                            id_note
                        ));
                        fb_s_d.set_visible(false);
                        copy_d.set_visible(false);
                        let dest = if url.starts_with("https://") {
                            url
                        } else {
                            VNLF_COMMUNITY_URL.to_string()
                        };
                        *url_d.borrow_mut() = dest;
                        open_d.set_label("Mở trang yêu cầu");
                    }
                    SubmitOutcome::Fallback {
                        reason,
                        formatted_post,
                    } => {
                        title_d.set_text("Chưa gửi trực tiếp được — đã chuẩn bị sẵn nội dung");
                        desc_d.set_text(&reason);
                        fb_b_d.set_text(&formatted_post);
                        fb_s_d.set_visible(true);
                        copy_d.set_visible(true);
                        *url_d.borrow_mut() = VNLF_COMMUNITY_URL.to_string();
                        open_d.set_label("Mở vietnamlinuxfamily.net");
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
                toast_c.add_toast(adw::Toast::new("Đã sao chép nội dung vào bộ nhớ tạm"));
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
    {
        let win_c = window.clone();
        cancel_form_btn.connect_clicked(move |_| win_c.close());
    }

    if opts.open_requests {
        stack.set_visible_child_name("requests");
        view_toggle_btn.set_label("Viết yêu cầu mới");
    } else {
        stack.set_visible_child_name("form");
    }

    window.present();
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if matches!(args.get(1).map(String::as_str), Some("--help") | Some("-h")) {
        println!(
            "caramos-help [--type driver|os|bug|feedback] [--message TEXT] [--log PATH]\n\
             caramos-help --requests   Mở danh sách yêu cầu đã gửi\n\
             caramos-help --refresh    Cập nhật trạng thái phản hồi từ VNLF ở chế độ nền\n\
             caramos-help --accent-picker  Chọn màu nhấn tùy chỉnh cho Control Center"
        );
        return ExitCode::SUCCESS;
    }

    let opts = parse_cli_args(&args);
    if opts.refresh_only {
        return run_background_refresh();
    }
    if opts.accent_picker {
        return run_accent_picker_app();
    }

    let opts_slot = Rc::new(RefCell::new(Some(opts)));
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(move |application| {
        if let Some(win) = application.active_window() {
            win.present();
            return;
        }
        install_caramos_css();
        if let Some(o) = opts_slot.borrow_mut().take() {
            build_help_window(application, o);
        }
    });

    if app.run_with_args(&["caramos-help"]) == glib::ExitCode::SUCCESS {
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
    fn status_endpoint_validates_https_and_token_bounds() {
        let base = "https://vietnamlinuxfamily.net/api/caramos/help/v1";
        let page = "https://vietnamlinuxfamily.net/caramos/help/AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-abcde";
        assert_eq!(
            extract_status_endpoint(page, base).as_deref(),
            Some("https://vietnamlinuxfamily.net/api/caramos/help/v1/requests/AbCdEfGhIjKlMnOpQrStUvWxYz0123456789_-abcde")
        );
        assert!(extract_status_endpoint(
            "http://vietnamlinuxfamily.net/caramos/help/AbCdEfGhIjKlMnOpQrStUvWxYz",
            base
        )
        .is_none());
        assert!(
            extract_status_endpoint("https://vietnamlinuxfamily.net/caramos/help/short", base)
                .is_none()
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
