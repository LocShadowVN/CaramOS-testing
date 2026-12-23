#![forbid(unsafe_code)]

//! Backend thuần Rust cho Trình quản lý tác vụ CaramOS (`caramos-task-manager`).
//! Đọc trực tiếp `/proc` và `/sys` (CPU, từng nhân, nhiệt độ, RAM/ZRAM, Disk I/O,
//! Mạng, GPU, Tiến trình, Ứng dụng khởi động và Dịch vụ hệ thống) không tốn daemon nền.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Số điểm lịch sử lưu cho biểu đồ 60 giây (Windows 10/11 style).
pub const HISTORY_LEN: usize = 60;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub idle: u64,
    pub total: u64,
}

impl CpuTimes {
    pub fn usage_percent(prev: CpuTimes, curr: CpuTimes) -> f64 {
        let total_delta = curr.total.saturating_sub(prev.total);
        if total_delta == 0 {
            return 0.0;
        }
        let idle_delta = curr.idle.saturating_sub(prev.idle);
        let active = total_delta.saturating_sub(idle_delta);
        ((active as f64) * 100.0 / (total_delta as f64)).clamp(0.0, 100.0)
    }
}

#[derive(Debug, Clone, Default)]
pub struct CpuSnapshot {
    pub model_name: String,
    pub logical_cores: usize,
    pub total_percent: f64,
    pub per_core_percent: Vec<f64>,
    pub avg_freq_mhz: Option<f64>,
    pub temp_celsius: Option<f64>,
    pub load_avg: (f64, f64, f64),
    pub uptime_secs: u64,
    pub process_count: usize,
    pub thread_count: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemSnapshot {
    pub total_kib: u64,
    pub available_kib: u64,
    pub used_kib: u64,
    pub cached_kib: u64,
    pub shmem_kib: u64,
    pub swap_total_kib: u64,
    pub swap_used_kib: u64,
    pub zram_orig_bytes: u64,
    pub zram_compr_bytes: u64,
    pub zram_mem_used_bytes: u64,
    pub has_zram: bool,
    pub is_live_session: bool,
}

impl MemSnapshot {
    pub fn used_percent(&self) -> f64 {
        if self.total_kib == 0 {
            return 0.0;
        }
        ((self.used_kib as f64) * 100.0 / (self.total_kib as f64)).clamp(0.0, 100.0)
    }

    pub fn zram_ratio(&self) -> f64 {
        if self.zram_compr_bytes == 0 {
            return 0.0;
        }
        (self.zram_orig_bytes as f64) / (self.zram_compr_bytes as f64)
    }
}

#[derive(Debug, Clone, Default)]
pub struct StorageMount {
    pub mount_point: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
}

impl StorageMount {
    pub fn used_percent(&self) -> f64 {
        if self.total_bytes == 0 {
            return 0.0;
        }
        ((self.used_bytes as f64) * 100.0 / (self.total_bytes as f64)).clamp(0.0, 100.0)
    }
}

#[derive(Debug, Clone, Default)]
pub struct DiskSnapshot {
    pub primary_device: String,
    pub read_bps: f64,
    pub write_bps: f64,
    pub active_percent: f64,
    pub temp_celsius: Option<f64>,
    pub smart_status: Option<String>,
    pub mounts: Vec<StorageMount>,
}

#[derive(Debug, Clone, Default)]
pub struct NetSnapshot {
    pub interface: String,
    pub is_wifi: bool,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub rx_total_bytes: u64,
    pub tx_total_bytes: u64,
    pub ipv4: String,
    pub link_speed_mbps: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub struct GpuSnapshot {
    pub name: String,
    pub driver: String,
    pub busy_percent: Option<f64>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
    pub temp_celsius: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    pub display_name: String,
    pub cmdline: String,
    pub state: char,
    pub uid: u32,
    pub user_name: String,
    pub cpu_percent: f64,
    pub mem_kib: u64,
    pub used_pss: bool,
    pub threads: u32,
    pub is_kernel: bool,
}

#[derive(Debug, Clone)]
pub struct ProcessRow {
    pub key: String,
    pub display_name: String,
    pub subtitle: String,
    pub primary_pid: u32,
    pub pids: Vec<u32>,
    pub count: usize,
    pub state_label: &'static str,
    pub user_name: String,
    pub cpu_percent: f64,
    pub mem_kib: u64,
    pub is_kernel: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessSort {
    Cpu,
    Memory,
    Name,
}

#[derive(Debug, Clone)]
pub struct StartupAppEntry {
    pub file_name: String,
    pub name: String,
    pub comment: String,
    pub exec: String,
    pub icon: String,
    pub enabled: bool,
    pub system_entry: bool,
    pub source_path: PathBuf,
}

#[derive(Debug, Clone)]
pub struct ServiceStatus {
    pub unit: &'static str,
    pub label: &'static str,
    pub description: &'static str,
    pub user_scope: bool,
    pub active_state: String,
    pub is_active: bool,
}

#[derive(Debug, Clone)]
pub struct SystemSnapshot {
    pub cpu: CpuSnapshot,
    pub mem: MemSnapshot,
    pub disk: DiskSnapshot,
    pub net: NetSnapshot,
    pub gpu: GpuSnapshot,
    pub processes: Vec<ProcessEntry>,
    pub cpu_history: VecDeque<f64>,
    pub mem_history: VecDeque<f64>,
    pub disk_history: VecDeque<f64>,
    pub net_rx_history: VecDeque<f64>,
    pub net_tx_history: VecDeque<f64>,
    pub gpu_history: VecDeque<f64>,
}

#[derive(Debug, Clone, Copy, Default)]
struct RawDiskCounters {
    read_sectors: u64,
    write_sectors: u64,
    io_ms: u64,
}

#[derive(Debug, Clone, Copy, Default)]
struct RawNetCounters {
    rx_bytes: u64,
    tx_bytes: u64,
}

#[derive(Debug, Clone)]
struct StaticHardwareInfo {
    cpu_model: String,
    gpu_name: String,
    gpu_driver: String,
    gpu_drm_dir: Option<PathBuf>,
    has_nvidia_smi: bool,
    uid_map: HashMap<u32, String>,
    is_live: bool,
}

pub struct TelemetryCollector {
    static_hw: StaticHardwareInfo,
    prev_cpu_total: Option<CpuTimes>,
    prev_cpu_cores: Vec<CpuTimes>,
    prev_proc_ticks: HashMap<u32, u64>,
    prev_disk: Option<RawDiskCounters>,
    prev_net: Option<(String, RawNetCounters)>,
    prev_instant: Option<Instant>,
    tick_counter: u64,
    cached_mounts: Vec<StorageMount>,
    cached_smart: Option<String>,
    cached_ipv4: HashMap<String, String>,
    cpu_history: VecDeque<f64>,
    mem_history: VecDeque<f64>,
    disk_history: VecDeque<f64>,
    net_rx_history: VecDeque<f64>,
    net_tx_history: VecDeque<f64>,
    gpu_history: VecDeque<f64>,
}

impl Default for TelemetryCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl TelemetryCollector {
    pub fn new() -> Self {
        let cpu_model = read_cpu_model_name();
        let (gpu_name, gpu_driver, gpu_drm_dir) = detect_primary_gpu();
        let has_nvidia_smi = command_exists("nvidia-smi");
        let uid_map = parse_etc_passwd(&fs::read_to_string("/etc/passwd").unwrap_or_default());
        let is_live = Path::new("/run/live/medium").exists()
            || Path::new("/lib/live/mount/medium").exists()
            || fs::read_to_string("/proc/cmdline")
                .map(|s| s.split_whitespace().any(|tok| tok == "boot=live"))
                .unwrap_or(false);

        let mut collector = Self {
            static_hw: StaticHardwareInfo {
                cpu_model,
                gpu_name,
                gpu_driver,
                gpu_drm_dir,
                has_nvidia_smi,
                uid_map,
                is_live,
            },
            prev_cpu_total: None,
            prev_cpu_cores: Vec::new(),
            prev_proc_ticks: HashMap::new(),
            prev_disk: None,
            prev_net: None,
            prev_instant: None,
            tick_counter: 0,
            cached_mounts: Vec::new(),
            cached_smart: None,
            cached_ipv4: HashMap::new(),
            cpu_history: VecDeque::from(vec![0.0; HISTORY_LEN]),
            mem_history: VecDeque::from(vec![0.0; HISTORY_LEN]),
            disk_history: VecDeque::from(vec![0.0; HISTORY_LEN]),
            net_rx_history: VecDeque::from(vec![0.0; HISTORY_LEN]),
            net_tx_history: VecDeque::from(vec![0.0; HISTORY_LEN]),
            gpu_history: VecDeque::from(vec![0.0; HISTORY_LEN]),
        };

        // Prime baseline counters so the first UI frame already shows meaningful deltas
        // after the initial short interval.
        if let Ok(stat_raw) = fs::read_to_string("/proc/stat") {
            let (total, cores) = parse_proc_stat_cpus(&stat_raw);
            collector.prev_cpu_total = Some(total);
            collector.prev_cpu_cores = cores;
        }
        if let Ok(disk_raw) = fs::read_to_string("/proc/diskstats") {
            let (_, counters) = parse_proc_diskstats(&disk_raw);
            collector.prev_disk = Some(counters);
        }
        if let Ok(net_raw) = fs::read_to_string("/proc/net/dev") {
            if let Some((iface, counters)) = select_primary_net_interface(&net_raw) {
                collector.prev_net = Some((iface, counters));
            }
        }
        collector.prev_instant = Some(Instant::now());
        collector
    }

    pub fn sample(&mut self) -> SystemSnapshot {
        let now = Instant::now();
        let dt_secs = self
            .prev_instant
            .map(|prev| now.saturating_duration_since(prev).as_secs_f64())
            .unwrap_or(1.0)
            .max(0.05);
        self.prev_instant = Some(now);
        self.tick_counter = self.tick_counter.saturating_add(1);

        // 1. CPU
        let stat_raw = fs::read_to_string("/proc/stat").unwrap_or_default();
        let (curr_total, curr_cores) = parse_proc_stat_cpus(&stat_raw);
        let total_jiffies_delta = self
            .prev_cpu_total
            .map(|prev| curr_total.total.saturating_sub(prev.total))
            .unwrap_or(0);
        let total_percent = self
            .prev_cpu_total
            .map(|prev| CpuTimes::usage_percent(prev, curr_total))
            .unwrap_or(0.0);

        let mut per_core_percent = Vec::with_capacity(curr_cores.len());
        for (idx, curr_core) in curr_cores.iter().enumerate() {
            let pct = self
                .prev_cpu_cores
                .get(idx)
                .map(|prev| CpuTimes::usage_percent(*prev, *curr_core))
                .unwrap_or(0.0);
            per_core_percent.push(pct);
        }
        self.prev_cpu_total = Some(curr_total);
        self.prev_cpu_cores = curr_cores;

        // 2. Processes
        let (processes, total_threads) = self.collect_processes(total_jiffies_delta);
        let process_count = processes.len();

        let load_avg = parse_loadavg(&fs::read_to_string("/proc/loadavg").unwrap_or_default());
        let uptime_secs =
            parse_uptime_secs(&fs::read_to_string("/proc/uptime").unwrap_or_default());
        let cpu = CpuSnapshot {
            model_name: self.static_hw.cpu_model.clone(),
            logical_cores: per_core_percent.len().max(1),
            total_percent,
            per_core_percent,
            avg_freq_mhz: read_cpu_avg_freq_mhz(),
            temp_celsius: read_cpu_temperature(),
            load_avg,
            uptime_secs,
            process_count,
            thread_count: total_threads,
        };

        // 3. Memory & ZRAM
        let mut mem = parse_meminfo(&fs::read_to_string("/proc/meminfo").unwrap_or_default());
        mem.is_live_session = self.static_hw.is_live;
        if let Ok(zram_raw) = fs::read_to_string("/sys/block/zram0/mm_stat") {
            if let Some((orig, compr, mem_used)) = parse_zram_mm_stat(&zram_raw) {
                mem.has_zram = true;
                mem.zram_orig_bytes = orig;
                mem.zram_compr_bytes = compr;
                mem.zram_mem_used_bytes = mem_used;
            }
        }

        // 4. Disk I/O & Mounts
        let disk_raw = fs::read_to_string("/proc/diskstats").unwrap_or_default();
        let (primary_dev, curr_disk) = parse_proc_diskstats(&disk_raw);
        let (read_bps, write_bps, active_percent) = if let Some(prev) = self.prev_disk {
            let r_bytes = curr_disk
                .read_sectors
                .saturating_sub(prev.read_sectors)
                .saturating_mul(512);
            let w_bytes = curr_disk
                .write_sectors
                .saturating_sub(prev.write_sectors)
                .saturating_mul(512);
            let io_ms = curr_disk.io_ms.saturating_sub(prev.io_ms);
            let active = ((io_ms as f64) / (dt_secs * 1000.0) * 100.0).clamp(0.0, 100.0);
            (r_bytes as f64 / dt_secs, w_bytes as f64 / dt_secs, active)
        } else {
            (0.0, 0.0, 0.0)
        };
        self.prev_disk = Some(curr_disk);

        if self.tick_counter == 1 || self.tick_counter.is_multiple_of(6) {
            self.cached_mounts = collect_storage_mounts();
        }
        if self.tick_counter == 1 && !primary_dev.is_empty() {
            self.cached_smart = probe_smart_summary(&primary_dev);
        }
        let disk = DiskSnapshot {
            primary_device: if primary_dev.is_empty() {
                "Ổ đĩa hệ thống".to_string()
            } else {
                primary_dev
            },
            read_bps,
            write_bps,
            active_percent,
            temp_celsius: read_disk_temperature(),
            smart_status: self.cached_smart.clone(),
            mounts: self.cached_mounts.clone(),
        };

        // 5. Network
        let net_raw = fs::read_to_string("/proc/net/dev").unwrap_or_default();
        let net = if let Some((iface, curr_net)) = select_primary_net_interface(&net_raw) {
            let (rx_bps, tx_bps) = match &self.prev_net {
                Some((prev_iface, prev_c)) if prev_iface == &iface => {
                    let rx_d = curr_net.rx_bytes.saturating_sub(prev_c.rx_bytes);
                    let tx_d = curr_net.tx_bytes.saturating_sub(prev_c.tx_bytes);
                    (rx_d as f64 / dt_secs, tx_d as f64 / dt_secs)
                }
                _ => (0.0, 0.0),
            };
            self.prev_net = Some((iface.clone(), curr_net));

            if self.tick_counter == 1
                || self.tick_counter.is_multiple_of(8)
                || !self.cached_ipv4.contains_key(&iface)
            {
                let ip = read_interface_ipv4(&iface);
                self.cached_ipv4.insert(iface.clone(), ip);
            }
            let ipv4 = self
                .cached_ipv4
                .get(&iface)
                .cloned()
                .unwrap_or_else(|| "Chưa có IP".to_string());
            let is_wifi = Path::new("/sys/class/net")
                .join(&iface)
                .join("wireless")
                .exists();
            let link_speed_mbps =
                fs::read_to_string(Path::new("/sys/class/net").join(&iface).join("speed"))
                    .ok()
                    .and_then(|s| s.trim().parse::<i64>().ok())
                    .filter(|&v| v > 0)
                    .map(|v| v as u64);

            NetSnapshot {
                interface: iface,
                is_wifi,
                rx_bps,
                tx_bps,
                rx_total_bytes: curr_net.rx_bytes,
                tx_total_bytes: curr_net.tx_bytes,
                ipv4,
                link_speed_mbps,
            }
        } else {
            NetSnapshot {
                interface: "Chưa kết nối".to_string(),
                ipv4: "—".to_string(),
                ..NetSnapshot::default()
            }
        };

        // 6. GPU
        let gpu = self.sample_gpu();

        // 7. Push histories
        push_history(&mut self.cpu_history, cpu.total_percent);
        push_history(&mut self.mem_history, mem.used_percent());
        push_history(&mut self.disk_history, disk.active_percent);
        push_history(&mut self.net_rx_history, net.rx_bps / 1024.0);
        push_history(&mut self.net_tx_history, net.tx_bps / 1024.0);
        push_history(&mut self.gpu_history, gpu.busy_percent.unwrap_or(0.0));

        SystemSnapshot {
            cpu,
            mem,
            disk,
            net,
            gpu,
            processes,
            cpu_history: self.cpu_history.clone(),
            mem_history: self.mem_history.clone(),
            disk_history: self.disk_history.clone(),
            net_rx_history: self.net_rx_history.clone(),
            net_tx_history: self.net_tx_history.clone(),
            gpu_history: self.gpu_history.clone(),
        }
    }

    fn collect_processes(&mut self, total_jiffies_delta: u64) -> (Vec<ProcessEntry>, usize) {
        let Ok(rd) = fs::read_dir("/proc") else {
            return (Vec::new(), 0);
        };
        let mut next_ticks: HashMap<u32, u64> = HashMap::new();
        let mut entries = Vec::new();
        let mut total_threads: usize = 0;

        for item in rd.flatten() {
            let fname = item.file_name();
            let Some(pid_str) = fname.to_str() else {
                continue;
            };
            if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(pid) = pid_str.parse::<u32>() else {
                continue;
            };
            let proc_dir = item.path();
            let Ok(stat_raw) = fs::read_to_string(proc_dir.join("stat")) else {
                continue;
            };
            let Some(parsed_stat) = parse_pid_stat(&stat_raw) else {
                continue;
            };
            let Ok(status_raw) = fs::read_to_string(proc_dir.join("status")) else {
                continue;
            };
            let Some(parsed_status) = parse_pid_status(&status_raw) else {
                continue;
            };

            let cmdline_raw = fs::read(proc_dir.join("cmdline")).unwrap_or_default();
            let cmdline = format_cmdline(&cmdline_raw);
            let is_kernel = cmdline.is_empty() && parsed_status.vm_rss_kib == 0;

            let pss_opt = if is_kernel {
                None
            } else {
                fs::read_to_string(proc_dir.join("smaps_rollup"))
                    .ok()
                    .and_then(|s| parse_smaps_rollup_pss(&s))
            };
            let (mem_kib, used_pss) = match pss_opt {
                Some(pss) => (pss, true),
                None => (parsed_status.vm_rss_kib, false),
            };

            let proc_total_ticks = parsed_stat.utime.saturating_add(parsed_stat.stime);
            let cpu_percent = if total_jiffies_delta > 0 {
                if let Some(&prev_t) = self.prev_proc_ticks.get(&pid) {
                    let delta = proc_total_ticks.saturating_sub(prev_t);
                    ((delta as f64) * 100.0 / (total_jiffies_delta as f64)).clamp(0.0, 100.0)
                } else {
                    0.0
                }
            } else {
                0.0
            };
            next_ticks.insert(pid, proc_total_ticks);
            total_threads = total_threads.saturating_add(parsed_stat.threads as usize);

            let user_name = self
                .static_hw
                .uid_map
                .get(&parsed_status.uid)
                .cloned()
                .unwrap_or_else(|| parsed_status.uid.to_string());
            let display_name = friendly_process_name(&parsed_status.name, &cmdline);

            entries.push(ProcessEntry {
                pid,
                name: parsed_status.name,
                display_name,
                cmdline,
                state: parsed_stat.state,
                uid: parsed_status.uid,
                user_name,
                cpu_percent,
                mem_kib,
                used_pss,
                threads: parsed_stat.threads,
                is_kernel,
            });
        }

        self.prev_proc_ticks = next_ticks;
        (entries, total_threads)
    }

    fn sample_gpu(&self) -> GpuSnapshot {
        let mut snap = GpuSnapshot {
            name: self.static_hw.gpu_name.clone(),
            driver: self.static_hw.gpu_driver.clone(),
            busy_percent: None,
            vram_used_bytes: None,
            vram_total_bytes: None,
            temp_celsius: None,
        };

        if let Some(ref drm_dev) = self.static_hw.gpu_drm_dir {
            if let Ok(raw) = fs::read_to_string(drm_dev.join("gpu_busy_percent")) {
                if let Ok(pct) = raw.trim().parse::<f64>() {
                    snap.busy_percent = Some(pct.clamp(0.0, 100.0));
                }
            }
            if let Ok(raw) = fs::read_to_string(drm_dev.join("mem_info_vram_used")) {
                if let Ok(v) = raw.trim().parse::<u64>() {
                    snap.vram_used_bytes = Some(v);
                }
            }
            if let Ok(raw) = fs::read_to_string(drm_dev.join("mem_info_vram_total")) {
                if let Ok(v) = raw.trim().parse::<u64>() {
                    snap.vram_total_bytes = Some(v);
                }
            }
            snap.temp_celsius = read_hwmon_temp_under(&drm_dev.join("hwmon"));
        }

        if snap.busy_percent.is_none()
            && self.static_hw.has_nvidia_smi
            && self.static_hw.gpu_driver == "nvidia"
        {
            if let Ok(out) = Command::new("nvidia-smi")
                .args([
                    "--query-gpu=utilization.gpu,memory.used,memory.total,temperature.gpu",
                    "--format=csv,noheader,nounits",
                ])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
            {
                if out.status.success() {
                    let line = String::from_utf8_lossy(&out.stdout);
                    if let Some(first) = line.lines().next() {
                        let cols: Vec<&str> = first.split(',').map(str::trim).collect();
                        if let Some(util) = cols.first().and_then(|s| s.parse::<f64>().ok()) {
                            snap.busy_percent = Some(util.clamp(0.0, 100.0));
                        }
                        if let Some(used_mib) = cols.get(1).and_then(|s| s.parse::<u64>().ok()) {
                            snap.vram_used_bytes = Some(used_mib.saturating_mul(1024 * 1024));
                        }
                        if let Some(tot_mib) = cols.get(2).and_then(|s| s.parse::<u64>().ok()) {
                            snap.vram_total_bytes = Some(tot_mib.saturating_mul(1024 * 1024));
                        }
                        if let Some(temp) = cols.get(3).and_then(|s| s.parse::<f64>().ok()) {
                            snap.temp_celsius = Some(temp);
                        }
                    }
                }
            }
        }

        snap
    }
}

fn push_history(buf: &mut VecDeque<f64>, val: f64) {
    if buf.len() >= HISTORY_LEN {
        buf.pop_front();
    }
    buf.push_back(val);
}

// ============================================================================
// PARSERS (100% PURE, TESTABLE)
// ============================================================================

pub fn parse_proc_stat_cpus(raw: &str) -> (CpuTimes, Vec<CpuTimes>) {
    let mut total = CpuTimes::default();
    let mut cores = Vec::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(tag) = parts.next() else {
            continue;
        };
        if !tag.starts_with("cpu") {
            continue;
        }
        let nums: Vec<u64> = parts.filter_map(|s| s.parse::<u64>().ok()).collect();
        if nums.len() < 4 {
            continue;
        }
        let idle = nums
            .get(3)
            .copied()
            .unwrap_or(0)
            .saturating_add(nums.get(4).copied().unwrap_or(0));
        let sum: u64 = nums.iter().copied().fold(0u64, u64::saturating_add);
        let sample = CpuTimes { idle, total: sum };
        if tag == "cpu" {
            total = sample;
        } else if tag
            .strip_prefix("cpu")
            .is_some_and(|rest| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit()))
        {
            cores.push(sample);
        }
    }
    (total, cores)
}

pub fn parse_meminfo(raw: &str) -> MemSnapshot {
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
    MemSnapshot {
        total_kib: total,
        available_kib: avail,
        used_kib: total.saturating_sub(avail),
        cached_kib: cached_total,
        shmem_kib: shmem,
        swap_total_kib: swap_total,
        swap_used_kib: swap_total.saturating_sub(swap_free),
        ..MemSnapshot::default()
    }
}

pub fn parse_zram_mm_stat(raw: &str) -> Option<(u64, u64, u64)> {
    let mut parts = raw.split_whitespace();
    let orig = parts.next()?.parse::<u64>().ok()?;
    let compr = parts.next()?.parse::<u64>().ok()?;
    let mem_used = parts.next()?.parse::<u64>().ok()?;
    Some((orig, compr, mem_used))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedPidStat {
    pub state: char,
    pub utime: u64,
    pub stime: u64,
    pub threads: u32,
}

pub fn parse_pid_stat(raw: &str) -> Option<ParsedPidStat> {
    let close_paren = raw.rfind(')')?;
    let after = raw.get(close_paren.saturating_add(2)..)?;
    let fields: Vec<&str> = after.split_whitespace().collect();
    // After ')': field 0 is state (col 3), col 14 is utime -> index 11, col 15 is stime -> index 12,
    // col 20 is num_threads -> index 17.
    let state = fields.first()?.chars().next().unwrap_or('?');
    let utime = fields.get(11)?.parse::<u64>().ok()?;
    let stime = fields.get(12)?.parse::<u64>().ok()?;
    let threads = fields
        .get(17)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(1);
    Some(ParsedPidStat {
        state,
        utime,
        stime,
        threads,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPidStatus {
    pub name: String,
    pub uid: u32,
    pub vm_rss_kib: u64,
}

pub fn parse_pid_status(raw: &str) -> Option<ParsedPidStatus> {
    let mut name: Option<String> = None;
    let mut uid: u32 = 0;
    let mut vm_rss_kib: u64 = 0;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("Name:") {
            let trimmed = rest.trim();
            if !trimmed.is_empty() {
                name = Some(trimmed.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("Uid:") {
            if let Some(u) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u32>().ok())
            {
                uid = u;
            }
        } else if let Some(rest) = line.strip_prefix("VmRSS:") {
            if let Some(v) = rest
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<u64>().ok())
            {
                vm_rss_kib = v;
            }
        }
    }
    Some(ParsedPidStatus {
        name: name?,
        uid,
        vm_rss_kib,
    })
}

pub fn parse_smaps_rollup_pss(raw: &str) -> Option<u64> {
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

pub fn is_whole_disk_name(dev: &str) -> bool {
    if dev.starts_with("loop")
        || dev.starts_with("ram")
        || dev.starts_with("zram")
        || dev.starts_with("sr")
        || dev.starts_with("dm-")
        || dev.starts_with("md")
    {
        return false;
    }
    if let Some(rest) = dev.strip_prefix("nvme") {
        // nvme0n1 is whole disk; nvme0n1p1 is a partition
        return !rest.contains('p') && rest.contains('n');
    }
    if let Some(rest) = dev.strip_prefix("mmcblk") {
        return !rest.contains('p') && !rest.is_empty();
    }
    if (dev.starts_with("sd")
        || dev.starts_with("vd")
        || dev.starts_with("xvd")
        || dev.starts_with("hd"))
        && dev.len() <= 4
    {
        return dev.bytes().all(|b| b.is_ascii_alphabetic());
    }
    false
}

fn parse_proc_diskstats(raw: &str) -> (String, RawDiskCounters) {
    let mut primary = String::new();
    let mut primary_activity = 0u64;
    let mut total = RawDiskCounters::default();

    for line in raw.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let Some(&dev) = cols.get(2) else {
            continue;
        };
        if !is_whole_disk_name(dev) {
            continue;
        }
        let read_sectors = cols.get(5).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let write_sectors = cols.get(9).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let io_ms = cols
            .get(12)
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);

        let activity = read_sectors.saturating_add(write_sectors);
        if primary.is_empty() || activity > primary_activity {
            primary = dev.to_string();
            primary_activity = activity;
        }
        total.read_sectors = total.read_sectors.saturating_add(read_sectors);
        total.write_sectors = total.write_sectors.saturating_add(write_sectors);
        total.io_ms = total.io_ms.saturating_add(io_ms);
    }

    (primary, total)
}

pub fn parse_proc_net_dev(raw: &str) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    for line in raw.lines().skip(2) {
        let Some((iface_part, rest)) = line.split_once(':') else {
            continue;
        };
        let iface = iface_part.trim();
        if iface.is_empty() || iface == "lo" {
            continue;
        }
        let cols: Vec<&str> = rest.split_whitespace().collect();
        let rx = cols
            .first()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let tx = cols.get(8).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        out.push((iface.to_string(), rx, tx));
    }
    out
}

fn select_primary_net_interface(raw: &str) -> Option<(String, RawNetCounters)> {
    let rows = parse_proc_net_dev(raw);
    if rows.is_empty() {
        return None;
    }
    let mut best: Option<(i32, u64, String, RawNetCounters)> = None;
    for (iface, rx, tx) in rows {
        let is_virtual = iface.starts_with("docker")
            || iface.starts_with("br-")
            || iface.starts_with("veth")
            || iface.starts_with("virbr")
            || iface.starts_with("tun");
        let oper_up =
            fs::read_to_string(Path::new("/sys/class/net").join(&iface).join("operstate"))
                .map(|s| s.trim() == "up")
                .unwrap_or(false);
        let priority = (if oper_up { 10 } else { 0 }) + (if is_virtual { 0 } else { 5 });
        let volume = rx.saturating_add(tx);
        let replace = match &best {
            None => true,
            Some((bp, bv, _, _)) => (priority, volume) > (*bp, *bv),
        };
        if replace {
            best = Some((
                priority,
                volume,
                iface,
                RawNetCounters {
                    rx_bytes: rx,
                    tx_bytes: tx,
                },
            ));
        }
    }
    best.map(|(_, _, iface, c)| (iface, c))
}

fn parse_loadavg(raw: &str) -> (f64, f64, f64) {
    let mut it = raw.split_whitespace();
    let a = it.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let b = it.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    let c = it.next().and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
    (a, b, c)
}

fn parse_uptime_secs(raw: &str) -> u64 {
    raw.split_whitespace()
        .next()
        .and_then(|s| s.parse::<f64>().ok())
        .map(|v| v.max(0.0) as u64)
        .unwrap_or(0)
}

fn parse_etc_passwd(raw: &str) -> HashMap<u32, String> {
    let mut map = HashMap::new();
    for line in raw.lines() {
        let mut cols = line.split(':');
        let Some(name) = cols.next() else { continue };
        let _pw = cols.next();
        let Some(uid_str) = cols.next() else { continue };
        if let Ok(uid) = uid_str.parse::<u32>() {
            map.insert(uid, name.to_string());
        }
    }
    map
}

fn format_cmdline(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = bytes
        .split(|&b| b == 0)
        .filter(|seg| !seg.is_empty())
        .map(|seg| String::from_utf8_lossy(seg).into_owned())
        .collect();
    parts.join(" ")
}

// ============================================================================
// FRIENDLY PROCESS GROUPING, FILTERING & SAFE TERMINATION
// ============================================================================

pub fn friendly_process_name(comm: &str, cmdline: &str) -> String {
    let low_comm = comm.to_ascii_lowercase();
    let low_cmd = cmdline.to_ascii_lowercase();

    if low_comm.contains("firefox")
        || low_cmd.contains("firefox-esr")
        || low_comm == "isolated web co"
        || low_comm == "webextensions"
        || low_comm == "privileged cont"
        || low_comm == "rdd process"
        || low_comm == "socket process"
        || low_comm == "utility process"
    {
        return "Firefox ESR".to_string();
    }
    if low_comm.contains("chromium") || low_comm.contains("chrome") {
        return "Trình duyệt Chrome / Chromium".to_string();
    }
    if low_comm == "gnome-shell" {
        return "GNOME Shell (Giao diện)".to_string();
    }
    if low_comm == "xwayland" {
        return "XWayland".to_string();
    }
    if low_comm == "gjs" && low_cmd.contains("ding") {
        return "Biểu tượng màn hình nền (DING)".to_string();
    }
    if low_comm == "nautilus" {
        return "Tệp tin (Files)".to_string();
    }
    if low_comm == "nemo" {
        return "Tệp tin (Nemo)".to_string();
    }
    if low_comm == "ghostty" {
        return "Ghostty Terminal".to_string();
    }
    if low_comm == "kgx" || low_comm == "gnome-console" {
        return "GNOME Console".to_string();
    }
    if low_comm == "xfce4-panel" {
        return "Thanh tác vụ XFCE".to_string();
    }
    if low_comm == "xfwm4" {
        return "Quản lý cửa sổ XFCE".to_string();
    }
    if low_comm == "fcitx5" {
        return "Bộ gõ Tiếng Việt (Fcitx5)".to_string();
    }
    if low_comm.starts_with("pipewire") || low_comm == "wireplumber" {
        return "Âm thanh PipeWire".to_string();
    }
    if low_comm == "caramos-task-ma" || low_cmd.contains("caramos-task-manager") {
        return "Trình quản lý tác vụ CaramOS".to_string();
    }
    if low_comm == "caramos-app-cen" || low_cmd.contains("caramos-app-center") {
        return "App Center CaramOS".to_string();
    }
    if low_comm == "caramos-update-" || low_cmd.contains("caramos-update-center") {
        return "Trung tâm cập nhật CaramOS".to_string();
    }
    if low_comm == "caramos-driver-" || low_cmd.contains("caramos-driver-check") {
        return "Kiểm tra Driver CaramOS".to_string();
    }
    if low_comm == "caramos-help" || low_cmd.contains("caramos-help") {
        return "Hỗ trợ & Hướng dẫn CaramOS".to_string();
    }
    if low_comm == "earlyoom" {
        return "Bảo vệ chống treo RAM (earlyoom)".to_string();
    }
    if low_comm == "networkmanager" {
        return "Trình quản lý mạng".to_string();
    }
    if low_comm == "systemd" {
        return "Hệ thống systemd".to_string();
    }
    if low_comm == "soffice.bin" {
        return "LibreOffice".to_string();
    }
    if low_comm.contains("desktopeditors") {
        return "ONLYOFFICE".to_string();
    }
    comm.to_string()
}

pub fn state_label_vi(state: char) -> &'static str {
    match state {
        'R' => "Đang chạy",
        'S' => "Đang ngủ",
        'D' => "Chờ I/O",
        'T' | 't' => "Tạm dừng",
        'Z' => "Zombie",
        'I' => "Nhàn rỗi",
        _ => "Hoạt động",
    }
}

pub fn build_process_rows(
    entries: &[ProcessEntry],
    grouped: bool,
    show_kernel: bool,
    query: &str,
    sort: ProcessSort,
) -> Vec<ProcessRow> {
    let q_trimmed = query.trim();
    let mut rows: Vec<ProcessRow> = if grouped {
        let mut by_group: BTreeMap<String, Vec<&ProcessEntry>> = BTreeMap::new();
        for p in entries {
            if !show_kernel && p.is_kernel {
                continue;
            }
            if !q_trimmed.is_empty() {
                let hay = format!("{} {} {} {}", p.display_name, p.name, p.pid, p.user_name);
                if !crate::matches_vietnamese_query(&hay, q_trimmed) {
                    continue;
                }
            }
            by_group.entry(p.display_name.clone()).or_default().push(p);
        }

        by_group
            .into_iter()
            .filter_map(|(group_name, members)| {
                let lead = members
                    .iter()
                    .max_by(|a, b| a.mem_kib.cmp(&b.mem_kib))
                    .copied()?;
                let total_cpu: f64 = members.iter().map(|m| m.cpu_percent).sum();
                let total_mem: u64 = members
                    .iter()
                    .map(|m| m.mem_kib)
                    .fold(0u64, u64::saturating_add);
                let mut pids: Vec<u32> = members.iter().map(|m| m.pid).collect();
                pids.sort_unstable();
                let count = members.len();
                let subtitle = if count > 1 {
                    format!(
                        "{} tiến trình · {} · PID chính {}",
                        count, lead.user_name, lead.pid
                    )
                } else {
                    format!(
                        "PID {} · {} · {} luồng",
                        lead.pid, lead.user_name, lead.threads
                    )
                };
                let any_running = members.iter().any(|m| m.state == 'R');
                let state_label = if any_running {
                    "Đang chạy"
                } else {
                    state_label_vi(lead.state)
                };
                Some(ProcessRow {
                    key: format!("grp:{}", group_name),
                    display_name: group_name,
                    subtitle,
                    primary_pid: lead.pid,
                    pids,
                    count,
                    state_label,
                    user_name: lead.user_name.clone(),
                    cpu_percent: total_cpu.clamp(0.0, 100.0),
                    mem_kib: total_mem,
                    is_kernel: members.iter().all(|m| m.is_kernel),
                })
            })
            .collect()
    } else {
        entries
            .iter()
            .filter(|p| show_kernel || !p.is_kernel)
            .filter(|p| {
                if q_trimmed.is_empty() {
                    return true;
                }
                let hay = format!("{} {} {} {}", p.display_name, p.name, p.pid, p.user_name);
                crate::matches_vietnamese_query(&hay, q_trimmed)
            })
            .map(|p| ProcessRow {
                key: format!("pid:{}", p.pid),
                display_name: p.display_name.clone(),
                subtitle: format!("PID {} · {} · {} luồng", p.pid, p.user_name, p.threads),
                primary_pid: p.pid,
                pids: vec![p.pid],
                count: 1,
                state_label: state_label_vi(p.state),
                user_name: p.user_name.clone(),
                cpu_percent: p.cpu_percent,
                mem_kib: p.mem_kib,
                is_kernel: p.is_kernel,
            })
            .collect()
    };

    match sort {
        ProcessSort::Cpu => rows.sort_by(|a, b| {
            b.cpu_percent
                .total_cmp(&a.cpu_percent)
                .then_with(|| b.mem_kib.cmp(&a.mem_kib))
                .then_with(|| a.display_name.cmp(&b.display_name))
        }),
        ProcessSort::Memory => rows.sort_by(|a, b| {
            b.mem_kib
                .cmp(&a.mem_kib)
                .then_with(|| b.cpu_percent.total_cmp(&a.cpu_percent))
                .then_with(|| a.display_name.cmp(&b.display_name))
        }),
        ProcessSort::Name => rows.sort_by(|a, b| {
            a.display_name
                .to_ascii_lowercase()
                .cmp(&b.display_name.to_ascii_lowercase())
                .then_with(|| b.mem_kib.cmp(&a.mem_kib))
        }),
    }

    rows
}

pub fn validate_kill_target(pid: u32, self_pid: u32, is_kernel: bool) -> Result<(), &'static str> {
    if pid <= 1 {
        return Err("Không được phép kết thúc tiến trình lõi hệ thống (PID 1).");
    }
    if pid == self_pid {
        return Err("Không thể tự kết thúc chính Trình quản lý tác vụ.");
    }
    if is_kernel {
        return Err("Không thể kết thúc luồng nhân Linux (kernel thread).");
    }
    Ok(())
}

pub fn terminate_pids(pids: &[u32], force: bool, is_kernel: bool) -> Result<usize, String> {
    let self_pid = std::process::id();
    let mut valid_pids = Vec::new();
    for &pid in pids {
        validate_kill_target(pid, self_pid, is_kernel).map_err(|e| e.to_string())?;
        valid_pids.push(pid);
    }
    if valid_pids.is_empty() {
        return Err("Chưa chọn tiến trình nào.".to_string());
    }
    let sig = if force { "-KILL" } else { "-TERM" };
    let mut killed = 0usize;
    let mut last_err: Option<String> = None;
    for pid in valid_pids {
        let out = Command::new("/usr/bin/kill")
            .env("LC_ALL", "C")
            .args([sig, &pid.to_string()])
            .stdin(Stdio::null())
            .output();
        match out {
            Ok(o) if o.status.success() => killed = killed.saturating_add(1),
            Ok(o) => {
                let err_msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                last_err = Some(if err_msg.contains("Operation not permitted") {
                    format!("Không đủ quyền dừng PID {} (thuộc hệ thống/root).", pid)
                } else if err_msg.is_empty() {
                    format!("Không thể gửi tín hiệu {} tới PID {}.", sig, pid)
                } else {
                    err_msg
                });
            }
            Err(e) => {
                last_err = Some(format!("Lỗi gọi /usr/bin/kill: {}", e));
            }
        }
    }
    if killed > 0 {
        Ok(killed)
    } else {
        Err(last_err.unwrap_or_else(|| "Không thể kết thúc tiến trình đã chọn.".to_string()))
    }
}

// ============================================================================
// STARTUP APPS (XDG AUTOSTART)
// ============================================================================

pub fn parse_autostart_desktop(file_name: &str, path: &Path, raw: &str) -> Option<StartupAppEntry> {
    let mut in_section = false;
    let mut name: Option<String> = None;
    let mut name_vi: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut comment_vi: Option<String> = None;
    let mut exec = String::new();
    let mut icon = String::new();
    let mut hidden = false;
    let mut gnome_enabled = true;
    let mut no_display = false;

    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_section {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        match key {
            "Name" => name = Some(val.to_string()),
            "Name[vi]" => name_vi = Some(val.to_string()),
            "Comment" => comment = Some(val.to_string()),
            "Comment[vi]" => comment_vi = Some(val.to_string()),
            "Exec" => exec = val.to_string(),
            "Icon" => icon = val.to_string(),
            "Hidden" => hidden = val.eq_ignore_ascii_case("true"),
            "X-GNOME-Autostart-enabled" => gnome_enabled = !val.eq_ignore_ascii_case("false"),
            "NoDisplay" => no_display = val.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }

    let final_name = name_vi.or(name)?;
    let final_comment = comment_vi.or(comment).unwrap_or_else(|| exec.clone());
    Some(StartupAppEntry {
        file_name: file_name.to_string(),
        name: final_name,
        comment: final_comment,
        exec,
        icon,
        enabled: !hidden && gnome_enabled,
        system_entry: no_display,
        source_path: path.to_path_buf(),
    })
}

pub fn render_autostart_override(original: &str, enabled: bool) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut in_main = false;
    let mut wrote_flags = false;
    let hidden_val = if enabled { "false" } else { "true" };
    let gnome_val = if enabled { "true" } else { "false" };

    for line in original.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            if in_main && !wrote_flags {
                lines.push(format!("Hidden={}", hidden_val));
                lines.push(format!("X-GNOME-Autostart-enabled={}", gnome_val));
                wrote_flags = true;
            }
            in_main = trimmed == "[Desktop Entry]";
            lines.push(line.to_string());
            continue;
        }
        if in_main
            && (trimmed.starts_with("Hidden=") || trimmed.starts_with("X-GNOME-Autostart-enabled="))
        {
            continue;
        }
        lines.push(line.to_string());
    }

    if !wrote_flags {
        if !lines.iter().any(|l| l.trim() == "[Desktop Entry]") {
            lines.insert(0, "[Desktop Entry]".to_string());
            lines.insert(1, "Type=Application".to_string());
        }
        lines.push(format!("Hidden={}", hidden_val));
        lines.push(format!("X-GNOME-Autostart-enabled={}", gnome_val));
    }

    let mut out = lines.join("\n");
    out.push('\n');
    out
}

pub fn user_autostart_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("autostart");
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
    PathBuf::from(home).join(".config/autostart")
}

fn desktop_env_matches_filter(raw: &str, current_desktops: &[String]) -> bool {
    if current_desktops.is_empty() {
        return true;
    }
    let mut in_section = false;
    let mut only_show: Option<Vec<String>> = None;
    let mut not_show: Option<Vec<String>> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_section {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let list = || {
            v.split(';')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
        };
        match k.trim() {
            "OnlyShowIn" => only_show = Some(list()),
            "NotShowIn" => not_show = Some(list()),
            _ => {}
        }
    }
    if let Some(only) = only_show {
        if !only.iter().any(|d| current_desktops.contains(d)) {
            return false;
        }
    }
    if let Some(not) = not_show {
        if not.iter().any(|d| current_desktops.contains(d)) {
            return false;
        }
    }
    true
}

fn parse_autostart_override_flags(raw: &str) -> (Option<bool>, Option<bool>) {
    let mut in_section = false;
    let mut hidden: Option<bool> = None;
    let mut gnome_enabled: Option<bool> = None;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == "[Desktop Entry]";
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once('=') {
            match k.trim() {
                "Hidden" => hidden = Some(v.trim().eq_ignore_ascii_case("true")),
                "X-GNOME-Autostart-enabled" => {
                    gnome_enabled = Some(!v.trim().eq_ignore_ascii_case("false"))
                }
                _ => {}
            }
        }
    }
    (hidden, gnome_enabled)
}

pub fn list_startup_apps(include_system: bool) -> Vec<StartupAppEntry> {
    let mut merged: BTreeMap<String, StartupAppEntry> = BTreeMap::new();
    let current_desktops: Vec<String> = env::var("XDG_CURRENT_DESKTOP")
        .unwrap_or_default()
        .split(':')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut dirs: Vec<PathBuf> = vec![PathBuf::from("/etc/xdg/autostart")];
    if current_desktops.iter().any(|d| d == "xfce") {
        dirs.push(PathBuf::from("/etc/xdg/caramos-xfce/autostart"));
    }
    dirs.push(user_autostart_dir());

    for dir in dirs {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for item in rd.flatten() {
            let path = item.path();
            if path.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Ok(raw) = fs::read_to_string(&path) else {
                continue;
            };
            if let Some(entry) = parse_autostart_desktop(fname, &path, &raw) {
                if !desktop_env_matches_filter(&raw, &current_desktops) {
                    merged.remove(fname);
                    continue;
                }
                merged.insert(fname.to_string(), entry);
            } else if let Some(existing) = merged.get_mut(fname) {
                // Hỗ trợ tệp ghi đè tối giản của xfce4-session-settings (chỉ có Hidden=true, không có Name=)
                let (hidden, gnome_en) = parse_autostart_override_flags(&raw);
                if hidden.is_some() || gnome_en.is_some() {
                    let is_hidden = hidden.unwrap_or(!existing.enabled);
                    let is_gnome_en = gnome_en.unwrap_or(true);
                    existing.enabled = !is_hidden && is_gnome_en;
                }
            }
        }
    }

    let mut items: Vec<StartupAppEntry> = merged
        .into_values()
        .filter(|e| include_system || !e.system_entry)
        .collect();
    items.sort_by(|a, b| {
        a.name
            .to_ascii_lowercase()
            .cmp(&b.name.to_ascii_lowercase())
    });
    items
}

pub fn set_startup_app_enabled(entry: &StartupAppEntry, enabled: bool) -> Result<(), String> {
    let dir = user_autostart_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Không tạo được thư mục autostart: {}", e))?;
    let target = dir.join(&entry.file_name);
    let source = if target.exists() {
        &target
    } else {
        &entry.source_path
    };
    let original = fs::read_to_string(source).unwrap_or_else(|_| {
        format!(
            "[Desktop Entry]\nType=Application\nName={}\nExec={}\n",
            entry.name, entry.exec
        )
    });
    let updated = render_autostart_override(&original, enabled);
    fs::write(&target, updated.as_bytes())
        .map_err(|e| format!("Không ghi được tệp cấu hình khởi động: {}", e))
}

// ============================================================================
// SERVICES & SAFE OPTIMIZATIONS
// ============================================================================

pub fn collect_core_services() -> Vec<ServiceStatus> {
    let specs: &[(&str, &str, &str, bool)] = &[
        (
            "NetworkManager.service",
            "NetworkManager",
            "Quản lý kết nối Wi-Fi, mạng dây LAN và VPN",
            false,
        ),
        (
            "systemd-zram-setup@zram0.service",
            "ZRAM (Nén RAM zstd)",
            "Nén bộ nhớ trong RAM giúp giảm lag trên máy 2–8 GB RAM",
            false,
        ),
        (
            "earlyoom.service",
            "earlyoom (Chống treo máy)",
            "Tự động giải phóng tab quá tải trước khi máy đứng hình vì hết RAM",
            false,
        ),
        (
            "cups.service",
            "CUPS (Dịch vụ máy in)",
            "Hỗ trợ in ấn USB & mạng (Canon CAPT, HP, Epson, Brother)",
            false,
        ),
        (
            "bluetooth.service",
            "Bluetooth",
            "Kết nối tai nghe, loa, chuột và bàn phím không dây",
            false,
        ),
        (
            "pipewire.service",
            "PipeWire (Âm thanh)",
            "Bộ xử lý âm thanh & chia sẻ màn hình độ trễ thấp",
            true,
        ),
        (
            "caramos-sound-level.service",
            "CaramOS Sound Level",
            "Tự đặt mức âm lượng khởi động êm dịu bảo vệ tai nghe",
            true,
        ),
        (
            "caramos-daily-wallpaper.timer",
            "Việt Nam mỗi ngày",
            "Lịch tự động đổi hình nền danh thắng Việt Nam hằng ngày",
            true,
        ),
    ];

    specs
        .iter()
        .map(|&(unit, label, description, user_scope)| {
            let mut cmd = Command::new("systemctl");
            if user_scope {
                cmd.arg("--user");
            }
            let state = cmd
                .args(["is-active", unit])
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .output()
                .ok()
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "inactive".to_string());
            let is_active = state == "active";
            ServiceStatus {
                unit,
                label,
                description,
                user_scope,
                active_state: state,
                is_active,
            }
        })
        .collect()
}

pub fn measure_user_trash_bytes() -> u64 {
    let home = env::var("HOME").unwrap_or_default();
    if home.is_empty() {
        return 0;
    }
    dir_size_bounded(&PathBuf::from(home).join(".local/share/Trash/files"), 4000)
}

pub fn empty_user_trash() -> Result<u64, String> {
    let home =
        env::var("HOME").map_err(|_| "Không xác định được thư mục người dùng.".to_string())?;
    let base = PathBuf::from(home).join(".local/share/Trash");
    let freed = dir_size_bounded(&base.join("files"), 8000);
    for sub in ["files", "info"] {
        let dir = base.join(sub);
        if let Ok(rd) = fs::read_dir(&dir) {
            for item in rd.flatten() {
                let p = item.path();
                let is_real_dir = fs::symlink_metadata(&p)
                    .map(|m| m.file_type().is_dir())
                    .unwrap_or(false);
                let res = if is_real_dir {
                    fs::remove_dir_all(&p)
                } else {
                    fs::remove_file(&p)
                };
                if let Err(e) = res {
                    return Err(format!("Không thể xóa {}: {}", p.display(), e));
                }
            }
        }
    }
    Ok(freed)
}

pub fn run_memory_compact_privileged() -> Result<String, String> {
    let ui_bin = if Path::new("/usr/local/bin/caramos-ui").exists() {
        "/usr/local/bin/caramos-ui"
    } else {
        "caramos-ui"
    };
    let out = Command::new("pkexec")
        .args([ui_bin, "memory", "--compact", "--top", "5"])
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Không chạy được pkexec: {}", e))?;
    if out.status.success() {
        Ok("Đã dồn bộ nhớ RAM & thu gọn nhật ký hệ thống thành công.".to_string())
    } else if out.status.code() == Some(126) || out.status.code() == Some(127) {
        Err("Bạn đã hủy xác thực quyền quản trị.".to_string())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            "Không thể tối ưu bộ nhớ lúc này.".to_string()
        } else {
            stderr
        })
    }
}

fn dir_size_bounded(root: &Path, max_entries: usize) -> u64 {
    let mut stack = vec![root.to_path_buf()];
    let mut total = 0u64;
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(rd) = fs::read_dir(&dir) else {
            continue;
        };
        for item in rd.flatten() {
            seen = seen.saturating_add(1);
            if seen > max_entries {
                return total;
            }
            let Ok(meta) = item.metadata() else {
                continue;
            };
            if meta.is_file() {
                total = total.saturating_add(meta.len());
            } else if meta.is_dir() {
                stack.push(item.path());
            }
        }
    }
    total
}

// ============================================================================
// HARDWARE PROBES & FORMATTERS
// ============================================================================

fn read_cpu_model_name() -> String {
    if let Ok(raw) = fs::read_to_string("/proc/cpuinfo") {
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim() == "model name" {
                    let clean = v.split_whitespace().collect::<Vec<_>>().join(" ");
                    if !clean.is_empty() {
                        return clean;
                    }
                }
            }
        }
    }
    "Bộ vi xử lý x86_64".to_string()
}

fn read_cpu_avg_freq_mhz() -> Option<f64> {
    // Prefer cpufreq scaling_cur_freq (kHz)
    let mut sum_mhz = 0.0f64;
    let mut count = 0usize;
    if let Ok(rd) = fs::read_dir("/sys/devices/system/cpu") {
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if name
                .strip_prefix("cpu")
                .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
            {
                let p = item.path().join("cpufreq/scaling_cur_freq");
                if let Ok(raw) = fs::read_to_string(p) {
                    if let Ok(khz) = raw.trim().parse::<f64>() {
                        if khz > 0.0 {
                            sum_mhz += khz / 1000.0;
                            count = count.saturating_add(1);
                        }
                    }
                }
            }
        }
    }
    if count > 0 {
        return Some(sum_mhz / (count as f64));
    }
    if let Ok(raw) = fs::read_to_string("/proc/cpuinfo") {
        for line in raw.lines() {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim() == "cpu MHz" {
                    if let Ok(mhz) = v.trim().parse::<f64>() {
                        sum_mhz += mhz;
                        count = count.saturating_add(1);
                    }
                }
            }
        }
    }
    if count > 0 {
        Some(sum_mhz / (count as f64))
    } else {
        None
    }
}

fn read_cpu_temperature() -> Option<f64> {
    let preferred = ["coretemp", "k10temp", "zenpower", "cpu_thermal", "acpitz"];
    if let Ok(rd) = fs::read_dir("/sys/class/hwmon") {
        let mut fallback: Option<f64> = None;
        for item in rd.flatten() {
            let dir = item.path();
            let sensor_name = fs::read_to_string(dir.join("name"))
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
            let temp = read_single_hwmon_temp(&dir);
            let Some(c) = temp else { continue };
            if preferred.iter().any(|p| sensor_name.contains(p)) {
                return Some(c);
            }
            if fallback.is_none() {
                fallback = Some(c);
            }
        }
        if fallback.is_some() {
            return fallback;
        }
    }
    if let Ok(rd) = fs::read_dir("/sys/class/thermal") {
        for item in rd.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if !name.starts_with("thermal_zone") {
                continue;
            }
            if let Ok(raw) = fs::read_to_string(item.path().join("temp")) {
                if let Ok(mc) = raw.trim().parse::<f64>() {
                    let c = mc / 1000.0;
                    if (5.0..=125.0).contains(&c) {
                        return Some(c);
                    }
                }
            }
        }
    }
    None
}

fn read_disk_temperature() -> Option<f64> {
    let Ok(rd) = fs::read_dir("/sys/class/hwmon") else {
        return None;
    };
    for item in rd.flatten() {
        let dir = item.path();
        let name = fs::read_to_string(dir.join("name"))
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if name.contains("nvme") || name.contains("drivetemp") {
            if let Some(c) = read_single_hwmon_temp(&dir) {
                return Some(c);
            }
        }
    }
    None
}

fn read_hwmon_temp_under(hwmon_root: &Path) -> Option<f64> {
    let rd = fs::read_dir(hwmon_root).ok()?;
    for item in rd.flatten() {
        if let Some(c) = read_single_hwmon_temp(&item.path()) {
            return Some(c);
        }
    }
    None
}

fn read_single_hwmon_temp(dir: &Path) -> Option<f64> {
    for fname in ["temp1_input", "temp2_input"] {
        if let Ok(raw) = fs::read_to_string(dir.join(fname)) {
            if let Ok(mc) = raw.trim().parse::<f64>() {
                let c = mc / 1000.0;
                if (5.0..=125.0).contains(&c) {
                    return Some(c);
                }
            }
        }
    }
    None
}

fn detect_primary_gpu() -> (String, String, Option<PathBuf>) {
    let mut name = String::new();
    if let Ok(out) = Command::new("lspci")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    {
        if out.status.success() {
            let stdout = String::from_utf8_lossy(&out.stdout);
            for line in stdout.lines() {
                if line.contains("VGA compatible controller")
                    || line.contains("3D controller")
                    || line.contains("Display controller")
                {
                    if let Some((_, rhs)) = line.split_once(": ") {
                        name = rhs.trim().to_string();
                        break;
                    }
                }
            }
        }
    }

    let mut driver = "unknown".to_string();
    let mut drm_dev: Option<PathBuf> = None;
    if let Ok(rd) = fs::read_dir("/sys/class/drm") {
        let mut cards: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|s| s.strip_prefix("card"))
                    .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
            })
            .collect();
        cards.sort();
        for card in cards {
            let dev = card.join("device");
            if let Ok(resolved) = fs::canonicalize(dev.join("driver")) {
                if let Some(drv) = resolved.file_name().and_then(|n| n.to_str()) {
                    driver = drv.to_string();
                    drm_dev = Some(dev);
                    break;
                }
            }
        }
    }

    if name.is_empty() {
        name = format!("Đồ họa ({})", driver);
    }
    (name, driver, drm_dev)
}

fn collect_storage_mounts() -> Vec<StorageMount> {
    let Ok(out) = Command::new("df")
        .args([
            "-B1", "-P", "-l", "-T", "-x", "tmpfs", "-x", "devtmpfs", "-x", "squashfs", "-x",
            "efivarfs", "-x", "tracefs",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut seen = HashMap::new();
    let mut mounts = Vec::new();
    for line in stdout.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 7 {
            continue;
        }
        let fs_type = cols.get(1).copied().unwrap_or("");
        let total = cols.get(2).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let used = cols.get(3).and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let target = cols.get(6..).map(|tail| tail.join(" ")).unwrap_or_default();
        if total == 0 || target.is_empty() || target.starts_with("/run/live") {
            continue;
        }
        if seen.insert(target.clone(), ()).is_some() {
            continue;
        }
        mounts.push(StorageMount {
            mount_point: target,
            fs_type: fs_type.to_string(),
            total_bytes: total,
            used_bytes: used,
        });
    }
    mounts.truncate(6);
    mounts
}

fn probe_smart_summary(dev_name: &str) -> Option<String> {
    if !command_exists("smartctl") {
        return None;
    }
    let dev_path = format!("/dev/{}", dev_name);
    let out = Command::new("smartctl")
        .args(["-H", &dev_path])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let txt = String::from_utf8_lossy(&out.stdout);
    if txt.contains("PASSED") || txt.contains("OK") {
        Some("Tốt (SMART PASSED)".to_string())
    } else if txt.contains("FAILED") {
        Some("Cảnh báo lỗi SMART".to_string())
    } else {
        None
    }
}

fn read_interface_ipv4(iface: &str) -> String {
    let Ok(out) = Command::new("ip")
        .args(["-4", "-o", "addr", "show", "dev", iface])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return "—".to_string();
    };
    if !out.status.success() {
        return "—".to_string();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if let Some(pos) = cols.iter().position(|&c| c == "inet") {
            if let Some(&addr) = cols.get(pos.saturating_add(1)) {
                return addr.split('/').next().unwrap_or(addr).to_string();
            }
        }
    }
    "Chưa có IP".to_string()
}

fn command_exists(bin: &str) -> bool {
    let path_var = env::var_os("PATH").unwrap_or_default();
    for dir in env::split_paths(&path_var) {
        let full = dir.join(bin);
        if full.is_file() {
            return true;
        }
    }
    false
}

pub fn format_kib(kib: u64) -> String {
    let mib = (kib as f64) / 1024.0;
    if mib >= 1024.0 {
        format!("{:.2} GiB", mib / 1024.0)
    } else if mib >= 10.0 {
        format!("{:.0} MiB", mib)
    } else {
        format!("{:.1} MiB", mib)
    }
}

pub fn format_bytes(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GB", b / (1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{} B", bytes)
    }
}

pub fn format_rate_bps(bps: f64) -> String {
    if bps >= 1024.0 * 1024.0 {
        format!("{:.1} MB/s", bps / (1024.0 * 1024.0))
    } else if bps >= 1024.0 {
        format!("{:.0} KB/s", bps / 1024.0)
    } else {
        format!("{:.0} B/s", bps.max(0.0))
    }
}

pub fn format_uptime(secs: u64) -> String {
    let d = Duration::from_secs(secs).as_secs();
    let days = d / 86_400;
    let hours = (d % 86_400) / 3_600;
    let mins = (d % 3_600) / 60;
    let rem = d % 60;
    if days > 0 {
        format!("{} ngày {:02}:{:02}:{:02}", days, hours, mins, rem)
    } else {
        format!("{:02}:{:02}:{:02}", hours, mins, rem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proc_stat_and_computes_cpu_delta() {
        let s1 = "cpu  100 0 50 850 0 0 0 0\ncpu0 50 0 25 425 0 0 0 0\ncpu1 50 0 25 425 0 0 0 0\n";
        let s2 =
            "cpu  150 0 100 950 0 0 0 0\ncpu0 100 0 50 450 0 0 0 0\ncpu1 50 0 50 500 0 0 0 0\n";
        let (t1, c1) = parse_proc_stat_cpus(s1);
        let (t2, c2) = parse_proc_stat_cpus(s2);
        assert_eq!(c1.len(), 2);
        assert_eq!(c2.len(), 2);
        let total_pct = CpuTimes::usage_percent(t1, t2);
        assert!((total_pct - 50.0).abs() < 0.01);
        assert!(!c1.is_empty() && !c2.is_empty());
        if let (Some(&p0), Some(&n0)) = (c1.first(), c2.first()) {
            let core0 = CpuTimes::usage_percent(p0, n0);
            assert!((core0 - 75.0).abs() < 0.01);
        }
    }

    #[test]
    fn parses_meminfo_and_zram() {
        let raw = "\
MemTotal:        4096000 kB
MemFree:          512000 kB
MemAvailable:    2560000 kB
Buffers:          100000 kB
Cached:           900000 kB
SReclaimable:     100000 kB
Shmem:            300000 kB
SwapTotal:       2048000 kB
SwapFree:        1536000 kB
";
        let m = parse_meminfo(raw);
        assert_eq!(m.total_kib, 4_096_000);
        assert_eq!(m.used_kib, 1_536_000);
        assert_eq!(m.cached_kib, 1_100_000);
        assert_eq!(m.swap_used_kib, 512_000);
        assert!((m.used_percent() - 37.5).abs() < 0.01);

        let zr = parse_zram_mm_stat("300000000 100000000 105000000 0 105000000 0 0 0");
        assert_eq!(zr, Some((300_000_000, 100_000_000, 105_000_000)));
    }

    #[test]
    fn parses_pid_stat_with_spaces_and_parens() {
        let raw = "4210 (Web Content (1)) R 1000 4210 4210 0 -1 4194304 10 0 0 0 120 35 0 0 20 0 12 0 1000 0 0";
        let st = parse_pid_stat(raw);
        assert_eq!(
            st,
            Some(ParsedPidStat {
                state: 'R',
                utime: 120,
                stime: 35,
                threads: 12
            })
        );
    }

    #[test]
    fn parses_pid_status_and_smaps_pss() {
        let status = "Name:\tfirefox-esr\nUid:\t1000\t1000\t1000\t1000\nVmRSS:\t245760 kB\n";
        let p = parse_pid_status(status);
        assert_eq!(
            p,
            Some(ParsedPidStatus {
                name: "firefox-esr".to_string(),
                uid: 1000,
                vm_rss_kib: 245_760,
            })
        );
        let smaps = "Rss: 245760 kB\nPss: 180000 kB\n";
        assert_eq!(parse_smaps_rollup_pss(smaps), Some(180_000));
    }

    #[test]
    fn filters_whole_disks_and_net_dev() {
        assert!(is_whole_disk_name("sda"));
        assert!(is_whole_disk_name("vda"));
        assert!(is_whole_disk_name("nvme0n1"));
        assert!(!is_whole_disk_name("sda1"));
        assert!(!is_whole_disk_name("nvme0n1p2"));
        assert!(!is_whole_disk_name("zram0"));
        assert!(!is_whole_disk_name("loop0"));

        let net_raw = "\
Inter-|   Receive                                                |  Transmit
 face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed
    lo: 1000 10 0 0 0 0 0 0 1000 10 0 0 0 0 0 0
  ens3: 500000 100 0 0 0 0 0 0 120000 50 0 0 0 0 0 0
";
        let rows = parse_proc_net_dev(net_raw);
        assert_eq!(rows, vec![("ens3".to_string(), 500_000, 120_000)]);
    }

    #[test]
    fn kill_guard_blocks_pid1_self_and_kernel_threads() {
        assert!(validate_kill_target(1, 500, false).is_err());
        assert!(validate_kill_target(0, 500, false).is_err());
        assert!(validate_kill_target(500, 500, false).is_err());
        assert!(validate_kill_target(77, 500, true).is_err());
        assert!(validate_kill_target(1234, 500, false).is_ok());
    }

    #[test]
    fn autostart_desktop_parse_and_toggle_override() {
        let raw = "\
[Desktop Entry]
Type=Application
Name=Fcitx 5
Name[vi]=Bộ gõ Tiếng Việt Fcitx5
Comment=Input Method
Exec=/usr/bin/fcitx5
X-GNOME-Autostart-enabled=true
";
        let parsed = parse_autostart_desktop(
            "fcitx5.desktop",
            Path::new("/etc/xdg/autostart/fcitx5.desktop"),
            raw,
        );
        assert!(parsed.is_some());
        if let Some(entry) = parsed {
            assert_eq!(entry.name, "Bộ gõ Tiếng Việt Fcitx5");
            assert!(entry.enabled);
        }
        let disabled = render_autostart_override(raw, false);
        assert!(disabled.contains("Hidden=true"));
        assert!(disabled.contains("X-GNOME-Autostart-enabled=false"));
        let reparsed = parse_autostart_desktop(
            "fcitx5.desktop",
            Path::new("/tmp/fcitx5.desktop"),
            &disabled,
        );
        assert!(reparsed.is_some_and(|e| !e.enabled));
    }

    #[test]
    fn groups_firefox_subprocesses_cleanly() {
        let entries = vec![
            ProcessEntry {
                pid: 100,
                name: "firefox-esr".to_string(),
                display_name: friendly_process_name(
                    "firefox-esr",
                    "/usr/lib/firefox-esr/firefox-esr",
                ),
                cmdline: "/usr/lib/firefox-esr/firefox-esr".to_string(),
                state: 'S',
                uid: 1000,
                user_name: "user".to_string(),
                cpu_percent: 4.5,
                mem_kib: 200_000,
                used_pss: true,
                threads: 40,
                is_kernel: false,
            },
            ProcessEntry {
                pid: 101,
                name: "Isolated Web Co".to_string(),
                display_name: friendly_process_name(
                    "Isolated Web Co",
                    "/usr/lib/firefox-esr/firefox-esr -contentproc",
                ),
                cmdline: "/usr/lib/firefox-esr/firefox-esr -contentproc".to_string(),
                state: 'R',
                uid: 1000,
                user_name: "user".to_string(),
                cpu_percent: 8.0,
                mem_kib: 150_000,
                used_pss: true,
                threads: 12,
                is_kernel: false,
            },
        ];
        let grouped = build_process_rows(&entries, true, false, "", ProcessSort::Memory);
        assert_eq!(grouped.len(), 1);
        if let Some(row) = grouped.first() {
            assert_eq!(row.display_name, "Firefox ESR");
            assert_eq!(row.count, 2);
            assert_eq!(row.mem_kib, 350_000);
            assert!((row.cpu_percent - 12.5).abs() < 0.01);
            assert_eq!(row.state_label, "Đang chạy");
        }
    }
}
