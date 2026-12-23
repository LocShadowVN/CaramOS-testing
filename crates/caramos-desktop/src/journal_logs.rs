//! Trình xem nhật ký hệ thống thuần Rust (`journalctl --no-pager -o json`),
//! tích hợp trong `caramos-task-manager --tab logs` (thay thế `gnome-logs`, 0 MiB RAM nền).

use crate::redact_sensitive_log;
use serde_json::Value;
use std::process::{Command, Stdio};

const SYS_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogBootScope {
    Current,
    Previous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogSeverity {
    ErrorsOnly,
    WarningsAndUp,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalLogEntry {
    pub timestamp_sec: u64,
    pub priority: u8,
    pub unit: String,
    pub message: String,
}

impl JournalLogEntry {
    pub fn severity_label(&self) -> &'static str {
        match self.priority {
            0..=2 => "NGHIÊM TRỌNG",
            3 => "LỖI",
            4 => "CẢNH BÁO",
            5 => "CHÚ Ý",
            6 => "THÔNG TIN",
            _ => "GỠ LỖI",
        }
    }

    pub fn format_line(&self) -> String {
        let secs = self.timestamp_sec % 86_400;
        let h = secs / 3600;
        let m = (secs % 3600) / 60;
        let s = secs % 60;
        format!(
            "[{:02}:{:02}:{:02}] [{}] {}: {}",
            h,
            m,
            s,
            self.severity_label(),
            self.unit,
            self.message
        )
    }
}

fn json_str_or_bytes(val: &Value) -> String {
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(arr) = val.as_array() {
        let bytes: Vec<u8> = arr
            .iter()
            .filter_map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
            .collect();
        return String::from_utf8_lossy(&bytes).to_string();
    }
    String::new()
}

pub fn parse_journal_json_line(line: &str) -> Option<JournalLogEntry> {
    let v: Value = serde_json::from_str(line).ok()?;
    let msg = v.get("MESSAGE").map(json_str_or_bytes).unwrap_or_default();
    let trimmed = msg.trim();
    if trimmed.is_empty() {
        return None;
    }
    let priority = v
        .get("PRIORITY")
        .and_then(|p| {
            p.as_str()
                .and_then(|s| s.parse::<u8>().ok())
                .or_else(|| p.as_u64().map(|n| n as u8))
        })
        .unwrap_or(6);
    let ts_usec = v
        .get("__REALTIME_TIMESTAMP")
        .and_then(|t| t.as_str())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let unit = v
        .get("_SYSTEMD_UNIT")
        .or_else(|| v.get("SYSLOG_IDENTIFIER"))
        .or_else(|| v.get("_COMM"))
        .map(json_str_or_bytes)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "kernel".to_string());

    Some(JournalLogEntry {
        timestamp_sec: ts_usec / 1_000_000,
        priority,
        unit,
        message: trimmed.to_string(),
    })
}

pub fn query_journal_logs(
    boot: LogBootScope,
    severity: LogSeverity,
    kernel_only: bool,
    search: &str,
    limit: usize,
) -> Result<Vec<JournalLogEntry>, String> {
    let mut args: Vec<String> = vec![
        "--no-pager".to_string(),
        "-o".to_string(),
        "json".to_string(),
        "-n".to_string(),
        limit.clamp(20, 500).to_string(),
        "--reverse".to_string(),
    ];
    match boot {
        LogBootScope::Current => args.push("-b".to_string()),
        LogBootScope::Previous => {
            args.push("-b".to_string());
            args.push("-1".to_string());
        }
    }
    match severity {
        LogSeverity::ErrorsOnly => {
            args.push("-p".to_string());
            args.push("0..3".to_string());
        }
        LogSeverity::WarningsAndUp => {
            args.push("-p".to_string());
            args.push("0..4".to_string());
        }
        LogSeverity::All => {}
    }
    if kernel_only {
        args.push("-k".to_string());
    }

    let out = Command::new("journalctl")
        .env("PATH", SYS_PATH)
        .env("LC_ALL", "C")
        .args(&args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Không chạy được journalctl: {}", e))?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() {
            "Không đọc được nhật ký hệ thống (có thể chưa có phiên khởi động trước).".to_string()
        } else {
            err
        });
    }

    let needle = search.trim().to_ascii_lowercase();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut entries = Vec::new();
    for line in stdout.lines() {
        if let Some(entry) = parse_journal_json_line(line) {
            if !needle.is_empty()
                && !entry.unit.to_ascii_lowercase().contains(&needle)
                && !entry.message.to_ascii_lowercase().contains(&needle)
            {
                continue;
            }
            entries.push(entry);
        }
    }
    Ok(entries)
}

pub fn format_redacted_journal_export(entries: &[JournalLogEntry]) -> String {
    let raw: String = entries
        .iter()
        .map(JournalLogEntry::format_line)
        .collect::<Vec<_>>()
        .join("\n");
    redact_sensitive_log(&raw)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn parses_journal_json_and_byte_array_messages() {
        let line = r#"{"__REALTIME_TIMESTAMP":"1700000000123456","PRIORITY":"3","_SYSTEMD_UNIT":"cups.service","MESSAGE":"Failed to open USB printer"}"#;
        let entry = parse_journal_json_line(line).unwrap();
        assert_eq!(entry.priority, 3);
        assert_eq!(entry.unit, "cups.service");
        assert_eq!(entry.severity_label(), "LỖI");
        assert!(entry.format_line().contains("cups.service"));

        let bytes_line = r#"{"__REALTIME_TIMESTAMP":"1700000001000000","PRIORITY":"4","SYSLOG_IDENTIFIER":"kernel","MESSAGE":[79,75]}"#;
        let b_entry = parse_journal_json_line(bytes_line).unwrap();
        assert_eq!(b_entry.message, "OK");
        assert_eq!(b_entry.unit, "kernel");
    }
}
