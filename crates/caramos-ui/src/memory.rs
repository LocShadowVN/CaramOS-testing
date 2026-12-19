use crate::CaramUiError;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::{Command, Stdio};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct MemInfo {
    pub total_kib: u64,
    pub available_kib: u64,
    pub used_kib: u64,
    pub cached_kib: u64,
    pub shmem_kib: u64,
    pub swap_total_kib: u64,
    pub swap_used_kib: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub(crate) struct ZramStats {
    pub orig_data_bytes: u64,
    pub compr_data_bytes: u64,
    pub mem_used_bytes: u64,
    pub ratio: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct ProcMemEntry {
    pub name: String,
    pub count: usize,
    pub kib: u64,
    pub metric: &'static str,
}

#[derive(Debug, Clone, Serialize)]
struct MemoryReport {
    live_session: bool,
    memory: MemInfo,
    zram: Option<ZramStats>,
    top_processes: Vec<ProcMemEntry>,
    compacted: bool,
}

pub(crate) fn parse_meminfo(raw: &str) -> MemInfo {
    let mut total = 0u64;
    let mut available = None;
    let mut free = 0u64;
    let mut buffers = 0u64;
    let mut cached = 0u64;
    let mut sreclaimable = 0u64;
    let mut shmem = 0u64;
    let mut swap_total = 0u64;
    let mut swap_free = 0u64;

    for line in raw.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let Some(val) = rest
            .split_whitespace()
            .next()
            .and_then(|s| s.parse::<u64>().ok())
        else {
            continue;
        };
        match key.trim() {
            "MemTotal" => total = val,
            "MemAvailable" => available = Some(val),
            "MemFree" => free = val,
            "Buffers" => buffers = val,
            "Cached" => cached = val,
            "SReclaimable" => sreclaimable = val,
            "Shmem" => shmem = val,
            "SwapTotal" => swap_total = val,
            "SwapFree" => swap_free = val,
            _ => {}
        }
    }

    let cached_total = buffers.saturating_add(cached).saturating_add(sreclaimable);
    let avail = available.unwrap_or_else(|| free.saturating_add(cached_total).min(total));
    MemInfo {
        total_kib: total,
        available_kib: avail,
        used_kib: total.saturating_sub(avail),
        cached_kib: cached_total,
        shmem_kib: shmem,
        swap_total_kib: swap_total,
        swap_used_kib: swap_total.saturating_sub(swap_free),
    }
}

pub(crate) fn parse_zram_mm_stat(raw: &str) -> Option<ZramStats> {
    let mut parts = raw.split_whitespace();
    let orig = parts.next()?.parse::<u64>().ok()?;
    let compr = parts.next()?.parse::<u64>().ok()?;
    let mem_used = parts.next()?.parse::<u64>().ok()?;
    let ratio = if compr > 0 {
        (orig as f64) / (compr as f64)
    } else {
        0.0
    };
    Some(ZramStats {
        orig_data_bytes: orig,
        compr_data_bytes: compr,
        mem_used_bytes: mem_used,
        ratio,
    })
}

pub(crate) fn parse_status_name_and_rss(raw: &str) -> Option<(String, u64)> {
    let mut name: Option<String> = None;
    let mut rss: Option<u64> = None;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("Name:") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                name = Some(trimmed.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok());
        }
    }
    Some((name?, rss?))
}

pub(crate) fn parse_smaps_rollup_pss(raw: &str) -> Option<u64> {
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("Pss:") {
            return rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok());
        }
    }
    None
}

pub(crate) fn aggregate_top_processes(
    samples: Vec<(String, u64, Option<u64>)>,
    limit: usize,
) -> Vec<ProcMemEntry> {
    let mut grouped: BTreeMap<String, (usize, u64, bool)> = BTreeMap::new();
    for (name, rss_kib, pss_kib) in samples {
        let (val, used_pss) = match pss_kib {
            Some(pss) => (pss, true),
            None => (rss_kib, false),
        };
        if val == 0 {
            continue;
        }
        let entry = grouped.entry(name).or_insert((0, 0, true));
        entry.0 += 1;
        entry.1 = entry.1.saturating_add(val);
        entry.2 = entry.2 && used_pss;
    }

    let mut rows: Vec<ProcMemEntry> = grouped
        .into_iter()
        .map(|(name, (count, kib, all_pss))| ProcMemEntry {
            name,
            count,
            kib,
            metric: if all_pss { "PSS" } else { "RSS" },
        })
        .collect();
    rows.sort_by(|a, b| b.kib.cmp(&a.kib).then_with(|| a.name.cmp(&b.name)));
    rows.truncate(limit);
    rows
}

fn collect_top_processes(limit: usize) -> Vec<ProcMemEntry> {
    if limit == 0 {
        return Vec::new();
    }
    let Ok(rd) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut samples = Vec::new();
    for entry in rd.flatten() {
        let fname = entry.file_name();
        let Some(pid_str) = fname.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let p = entry.path();
        let Ok(status_raw) = fs::read_to_string(p.join("status")) else {
            continue;
        };
        let Some((name, rss_kib)) = parse_status_name_and_rss(&status_raw) else {
            continue;
        };
        let pss_kib = fs::read_to_string(p.join("smaps_rollup"))
            .ok()
            .and_then(|s| parse_smaps_rollup_pss(&s));
        samples.push((name, rss_kib, pss_kib));
    }
    aggregate_top_processes(samples, limit)
}

fn format_mib(kib: u64) -> String {
    let mib = (kib as f64) / 1024.0;
    if mib >= 1024.0 {
        format!("{:.2} GiB ({:.0} MiB)", mib / 1024.0, mib)
    } else {
        format!("{:.0} MiB", mib)
    }
}

fn try_compact_memory() -> bool {
    let _ = Command::new("sync")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let compacted = fs::write("/proc/sys/vm/compact_memory", b"1\n").is_ok();
    if compacted {
        let _ = Command::new("journalctl")
            .args(["--vacuum-size=16M"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    compacted
}

pub fn run_memory_command(json: bool, top: usize, compact: bool) -> Result<(), CaramUiError> {
    let compacted = if compact { try_compact_memory() } else { false };
    let mem_raw = fs::read_to_string("/proc/meminfo").map_err(|e| CaramUiError::Io {
        context: "Đọc /proc/meminfo".to_string(),
        source: e,
    })?;
    let memory = parse_meminfo(&mem_raw);
    let zram = fs::read_to_string("/sys/block/zram0/mm_stat")
        .ok()
        .and_then(|s| parse_zram_mm_stat(&s));
    let live_session = Path::new("/run/live/medium").exists()
        || Path::new("/lib/live/mount/medium").exists()
        || fs::read_to_string("/proc/cmdline")
            .map(|s| s.split_whitespace().any(|tok| tok == "boot=live"))
            .unwrap_or(false);
    let top_processes = collect_top_processes(top);

    let report = MemoryReport {
        live_session,
        memory,
        zram,
        top_processes,
        compacted,
    };

    let mut out = io::stdout().lock();
    if json {
        let rendered = serde_json::to_string_pretty(&report)
            .map_err(|e| CaramUiError::InvalidArgs(e.to_string()))?;
        writeln!(out, "{}", rendered).map_err(|e| CaramUiError::Io {
            context: "Ghi JSON báo cáo bộ nhớ".to_string(),
            source: e,
        })?;
        return Ok(());
    }

    let pct = if report.memory.total_kib > 0 {
        (report.memory.used_kib as f64) * 100.0 / (report.memory.total_kib as f64)
    } else {
        0.0
    };
    let _ = writeln!(out, "CaramOS Memory Analyzer (100% Rust)");
    let _ = writeln!(
        out,
        "  • Tổng RAM      : {}",
        format_mib(report.memory.total_kib)
    );
    let _ = writeln!(
        out,
        "  • Đang dùng thực: {} ({:.1}%)",
        format_mib(report.memory.used_kib),
        pct
    );
    let _ = writeln!(
        out,
        "  • Nhớ đệm đĩa   : {} (tự giải phóng khi ứng dụng cần)",
        format_mib(report.memory.cached_kib)
    );
    let _ = writeln!(
        out,
        "  • Shmem / tmpfs : {}{}",
        format_mib(report.memory.shmem_kib),
        if report.live_session {
            " (gồm overlay RAM của phiên Live USB)"
        } else {
            ""
        }
    );
    if let Some(ref zr) = report.zram {
        let _ = writeln!(
            out,
            "  • ZRAM (zstd)   : {} / {} (nén {} -> {}, tỉ lệ {:.2}x)",
            format_mib(report.memory.swap_used_kib),
            format_mib(report.memory.swap_total_kib),
            format_mib(zr.orig_data_bytes / 1024),
            format_mib(zr.compr_data_bytes / 1024),
            zr.ratio
        );
    } else {
        let _ = writeln!(
            out,
            "  • Tráo đổi Swap : {} / {}",
            format_mib(report.memory.swap_used_kib),
            format_mib(report.memory.swap_total_kib)
        );
    }
    if compact {
        let _ = writeln!(
            out,
            "  • Dồn phân mảnh : {}",
            if report.compacted {
                "đã thực thi (compact_memory + gọn journald)"
            } else {
                "cần chạy với sudo/pkexec để ghi /proc/sys/vm/compact_memory"
            }
        );
    }
    if !report.top_processes.is_empty() {
        let _ = writeln!(out, "\nTop tiến trình theo RAM:");
        for row in &report.top_processes {
            let _ = writeln!(
                out,
                "  {:>9}  [{}]  {} (x{})",
                format_mib(row.kib),
                row.metric,
                row.name,
                row.count
            );
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn parses_meminfo_and_zram_stats_accurately() {
        let raw = "\
MemTotal:        4096000 kB
MemFree:          512000 kB
MemAvailable:    2560000 kB
Buffers:          100000 kB
Cached:          1800000 kB
SReclaimable:     100000 kB
Shmem:            350000 kB
SwapTotal:       4096000 kB
SwapFree:        3584000 kB
";
        let m = parse_meminfo(raw);
        assert_eq!(m.total_kib, 4_096_000);
        assert_eq!(m.used_kib, 1_536_000);
        assert_eq!(m.cached_kib, 2_000_000);
        assert_eq!(m.shmem_kib, 350_000);
        assert_eq!(m.swap_used_kib, 512_000);

        let zr = parse_zram_mm_stat("104857600 26214400 28000000 0 28000000 100 0 0 0\n").unwrap();
        assert_eq!(zr.orig_data_bytes, 104_857_600);
        assert_eq!(zr.compr_data_bytes, 26_214_400);
        assert!((zr.ratio - 4.0).abs() < 0.01);
    }

    #[test]
    fn parses_and_aggregates_process_memory_preferring_pss() {
        let st = "Name:\tgnome-shell\nState:\tS (sleeping)\nVmRSS:\t  280000 kB\n";
        assert_eq!(
            parse_status_name_and_rss(st),
            Some(("gnome-shell".to_string(), 280_000))
        );
        let smaps = "55f0-7fff ---p 00000000 00:00 0 [rollup]\nRss: 280000 kB\nPss: 210500 kB\n";
        assert_eq!(parse_smaps_rollup_pss(smaps), Some(210_500));

        let rows = aggregate_top_processes(
            vec![
                ("firefox-esr".to_string(), 150_000, Some(120_000)),
                ("firefox-esr".to_string(), 140_000, Some(100_000)),
                ("gnome-shell".to_string(), 200_000, None),
            ],
            5,
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.first().map(|r| r.name.as_str()), Some("firefox-esr"));
        assert_eq!(
            rows.first().map(|r| (r.count, r.kib, r.metric)),
            Some((2, 220_000, "PSS"))
        );
        assert_eq!(
            rows.get(1).map(|r| (r.kib, r.metric)),
            Some((200_000, "RSS"))
        );
    }
}
