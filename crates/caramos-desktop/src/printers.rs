//! Bộ quản lý Máy in & Hàng đợi CUPS thuần Rust cho CaramOS Settings (`--page printers`),
//! thay thế hoàn toàn GUI `system-config-printer` và `print-applet` (Python3 + GTK3)
//! trong khi giữ nguyên `system-config-printer-udev` + `system-config-printer-common` (headless)
//! cho nhận diện máy in USB Canon CAPT tự động.

use std::collections::HashMap;
use std::path::Path;
use std::process::{Command, Stdio};

const SYS_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrinterQueue {
    pub name: String,
    pub uri: String,
    pub is_default: bool,
    pub enabled: bool,
    pub state_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintJob {
    pub job_id: String,
    pub queue: String,
    pub owner: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredPrinter {
    pub scheme: String,
    pub uri: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrintersSnapshot {
    pub cups_available: bool,
    pub queues: Vec<PrinterQueue>,
    pub jobs: Vec<PrintJob>,
}

pub fn validate_cups_name(name: &str) -> bool {
    let t = name.trim();
    !t.is_empty()
        && t.len() <= 80
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        && t.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
}

pub fn validate_cups_uri(uri: &str) -> bool {
    let t = uri.trim();
    if t.is_empty() || t.len() > 320 || t.chars().any(char::is_whitespace) {
        return false;
    }
    matches!(
        t.split("://").next(),
        Some("usb" | "ipp" | "ipps" | "dnssd" | "socket" | "lpd" | "ccp" | "hp")
    ) && t.contains("://")
}

fn run_cups_cmd(bin: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(bin)
        .env("PATH", SYS_PATH)
        .env("LC_ALL", "C")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Không chạy được {}: {}", bin, e))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(if !stderr.is_empty() {
            stderr
        } else {
            format!("Lệnh {} thất bại (mã {:?})", bin, out.status.code())
        })
    }
}

pub fn parse_lpstat_queues(lpstat_p: &str, lpstat_v: &str, lpstat_d: &str) -> Vec<PrinterQueue> {
    let default_name = lpstat_d
        .lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix("system default destination:")
                .map(|s| s.trim().to_string())
        })
        .unwrap_or_default();

    let mut uri_map: HashMap<String, String> = HashMap::new();
    for line in lpstat_v.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("device for ") {
            if let Some((q, u)) = rest.split_once(':') {
                uri_map.insert(q.trim().to_string(), u.trim().to_string());
            }
        }
    }

    let mut queues = Vec::new();
    for line in lpstat_p.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("printer ") else {
            continue;
        };
        let mut parts = rest.splitn(2, ' ');
        let Some(name) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let detail = parts.next().unwrap_or("").trim();
        let low = detail.to_ascii_lowercase();
        let enabled = !low.starts_with("disabled");
        let state_summary = if !enabled {
            "Đang tạm dừng".to_string()
        } else if low.contains("now printing") {
            "Đang in".to_string()
        } else if low.contains("is idle") || detail.is_empty() {
            "Sẵn sàng".to_string()
        } else {
            detail.to_string()
        };

        queues.push(PrinterQueue {
            name: name.to_string(),
            uri: uri_map.remove(name).unwrap_or_default(),
            is_default: name == default_name,
            enabled,
            state_summary,
        });
    }
    queues.sort_by(|a, b| b.is_default.cmp(&a.is_default).then(a.name.cmp(&b.name)));
    queues
}

pub fn parse_lpstat_jobs(raw: &str) -> Vec<PrintJob> {
    let mut jobs = Vec::new();
    for line in raw.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let (Some(&job_id), Some(&owner), Some(&size_s)) = (cols.first(), cols.get(1), cols.get(2))
        else {
            continue;
        };
        let queue = job_id
            .rsplit_once('-')
            .map(|(q, _)| q.to_string())
            .unwrap_or_else(|| job_id.to_string());
        let size_bytes = size_s.parse::<u64>().unwrap_or(0);
        jobs.push(PrintJob {
            job_id: job_id.to_string(),
            queue,
            owner: owner.to_string(),
            size_bytes,
        });
    }
    jobs
}

pub fn parse_lpinfo_uris(raw: &str) -> Vec<DiscoveredPrinter> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(scheme_cls) = parts.next() else {
            continue;
        };
        let Some(uri) = parts.next() else {
            continue;
        };
        if !validate_cups_uri(uri) {
            continue;
        }
        out.push(DiscoveredPrinter {
            scheme: scheme_cls.to_string(),
            uri: uri.to_string(),
        });
    }
    out
}

pub fn load_printers_snapshot() -> PrintersSnapshot {
    let cups_available = Path::new("/usr/bin/lpstat").is_file();
    if !cups_available {
        return PrintersSnapshot {
            cups_available: false,
            queues: Vec::new(),
            jobs: Vec::new(),
        };
    }
    let p_out = run_cups_cmd("lpstat", &["-p"]).unwrap_or_default();
    let v_out = run_cups_cmd("lpstat", &["-v"]).unwrap_or_default();
    let d_out = run_cups_cmd("lpstat", &["-d"]).unwrap_or_default();
    let o_out = run_cups_cmd("lpstat", &["-o"]).unwrap_or_default();

    PrintersSnapshot {
        cups_available: true,
        queues: parse_lpstat_queues(&p_out, &v_out, &d_out),
        jobs: parse_lpstat_jobs(&o_out),
    }
}

pub fn discover_local_and_network_printers() -> Vec<DiscoveredPrinter> {
    let raw = run_cups_cmd("lpinfo", &["-v"])
        .or_else(|_| run_cups_cmd("/usr/sbin/lpinfo", &["-v"]))
        .unwrap_or_default();
    parse_lpinfo_uris(&raw)
}

pub fn set_default_printer(queue: &str) -> Result<(), String> {
    if !validate_cups_name(queue) {
        return Err("Tên hàng đợi máy in không hợp lệ".to_string());
    }
    run_cups_cmd("lpoptions", &["-d", queue]).map(|_| ())
}

pub fn set_printer_enabled(queue: &str, enable: bool) -> Result<(), String> {
    if !validate_cups_name(queue) {
        return Err("Tên hàng đợi máy in không hợp lệ".to_string());
    }
    let bin = if enable { "cupsenable" } else { "cupsdisable" };
    run_cups_cmd(bin, &[queue]).map(|_| ())
}

pub fn print_test_page(queue: &str) -> Result<String, String> {
    if !validate_cups_name(queue) {
        return Err("Tên hàng đợi máy in không hợp lệ".to_string());
    }
    let test_file = "/usr/share/cups/data/testprint";
    if Path::new(test_file).is_file() {
        run_cups_cmd("lp", &["-d", queue, "-t", "CaramOS Test Page", test_file])
    } else {
        let mut child = Command::new("lp")
            .env("PATH", SYS_PATH)
            .args(["-d", queue, "-t", "CaramOS Test Page"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Không chạy được lp: {}", e))?;
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(b"CaramOS Debian - Trang in thu nghiem (Test Page)\nOK!\n");
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("Lỗi chờ lp: {}", e))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
}

pub fn cancel_print_job(job_id: &str) -> Result<(), String> {
    let trimmed = job_id.trim();
    if trimmed.is_empty()
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err("Mã lệnh in không hợp lệ".to_string());
    }
    run_cups_cmd("cancel", &[trimmed]).map(|_| ())
}

pub fn remove_printer_queue(queue: &str) -> Result<(), String> {
    if !validate_cups_name(queue) {
        return Err("Tên hàng đợi máy in không hợp lệ".to_string());
    }
    run_cups_cmd("lpadmin", &["-x", queue]).map(|_| ())
}

pub fn add_everywhere_printer(queue: &str, uri: &str) -> Result<(), String> {
    if !validate_cups_name(queue) {
        return Err("Tên máy in chỉ gồm chữ không dấu, số, gạch nối/gạch dưới".to_string());
    }
    if !validate_cups_uri(uri) {
        return Err(
            "Địa chỉ URI máy in không hợp lệ (ví dụ ipp://192.168.1.50/ipp/print hoặc usb://...)"
                .to_string(),
        );
    }
    run_cups_cmd(
        "lpadmin",
        &["-p", queue, "-v", uri, "-m", "everywhere", "-E"],
    )
    .map(|_| ())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn validates_names_uris_and_parses_lpstat() {
        assert!(validate_cups_name("Canon_LBP2900"));
        assert!(!validate_cups_name("bad name;rm"));
        assert!(validate_cups_uri("usb://Canon/LBP2900?serial=0000A1"));
        assert!(validate_cups_uri("ipp://192.168.1.10/ipp/print"));
        assert!(!validate_cups_uri("file:///etc/passwd"));

        let p = "printer Canon_LBP2900 is idle.  enabled since Mon\nprinter HP_Office disabled since Tue -\n";
        let v = "device for Canon_LBP2900: usb://Canon/LBP2900\ndevice for HP_Office: ipp://192.168.1.8/ipp/print\n";
        let d = "system default destination: Canon_LBP2900\n";
        let queues = parse_lpstat_queues(p, v, d);
        assert_eq!(queues.len(), 2);
        assert_eq!(queues[0].name, "Canon_LBP2900");
        assert!(queues[0].is_default && queues[0].enabled);
        assert_eq!(queues[1].name, "HP_Office");
        assert!(!queues[1].enabled);

        let jobs = parse_lpstat_jobs("Canon_LBP2900-42 user 16384 Mon 10:00\n");
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].job_id, "Canon_LBP2900-42");
        assert_eq!(jobs[0].queue, "Canon_LBP2900");

        let disc = parse_lpinfo_uris(
            "direct usb://Canon/LBP2900\nnetwork ipp://printer.local/ipp/print\nnetwork http\n",
        );
        assert_eq!(disc.len(), 2);
    }
}
