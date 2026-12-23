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

//! CaramOS Server Admin CLI (`caramos-server`) — 100% Pure Rust.
//!
//! Bộ công cụ quản trị tập trung cho **CaramOS Server (Debian 13 Headless)**:
//! - `status [--json]`: Tổng quan sức khỏe máy chủ (CPU load, RAM, Ổ đĩa, IP, SSH/Cockpit/UFW/Fail2ban/Podman).
//! - `firewall <status|allow-web|allow-lan-pxe|lockdown>`: Hồ sơ tường lửa UFW an toàn 1 lệnh.
//! - `storage`: Kiểm tra ổ đĩa, phân vùng & tình trạng SMART/NVMe.
//! - `backup <init|run|snapshots>`: Sao lưu mã hóa chống trùng lặp qua `restic`.
//! - `ota`: Kiểm tra cập nhật OTA của bản Server.

use clap::{Parser, Subcommand, ValueEnum};
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};

const SYS_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

#[derive(Debug, Parser)]
#[command(
    name = "caramos-server",
    version,
    about = "Trình quản trị máy chủ CaramOS Server (Debian 13 — 100% Rust)"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Hiển thị bảng tổng quan sức khỏe máy chủ (CPU, RAM, Đĩa, Mạng, Dịch vụ)
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Áp dụng nhanh hồ sơ tường lửa UFW an toàn
    Firewall {
        #[arg(value_enum)]
        profile: FirewallProfile,
    },
    /// Kiểm tra danh sách ổ đĩa & sức khỏe SMART/NVMe
    Storage,
    /// Sao lưu dữ liệu mã hóa bằng Restic (`init`, `run`, `snapshots`)
    Backup {
        #[arg(value_enum)]
        action: BackupAction,
        /// Đường dẫn kho lưu trữ Restic (ví dụ `/mnt/backup/caramos`)
        #[arg(long)]
        repo: String,
        /// Các thư mục cần sao lưu (dùng với `run`)
        #[arg(long, default_values_t = vec!["/etc".to_string(), "/home".to_string(), "/var/lib/containers".to_string()])]
        paths: Vec<String>,
    },
    /// Kiểm tra bản cập nhật OTA cho CaramOS Server
    Ota,
    /// In bảng chào đăng nhập SSH/Console thuần Rust (thay thế logic shell trong profile.d)
    Motd,
    /// Thiết lập lần khởi động đầu tiên cho CaramOS Server (UFW 22/9090, SSH, Cockpit, fail2ban, podman)
    Firstboot,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum FirewallProfile {
    /// Xem trạng thái UFW hiện tại
    Status,
    /// Mở thêm HTTP (80/tcp) & HTTPS (443/tcp) bên cạnh SSH/Cockpit
    AllowWeb,
    /// Mở cổng LAN PXE/iPXE (67,69,4011/udp & 8088/tcp) phục vụ `caramos-netboot`
    AllowLanPxe,
    /// Siết chặt về mặc định: chỉ cho phép SSH (22/tcp) và Cockpit (9090/tcp)
    Lockdown,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum BackupAction {
    Init,
    Run,
    Snapshots,
}

#[derive(Debug, Serialize)]
struct ServiceHealth {
    name: String,
    active: bool,
}

#[derive(Debug, Serialize)]
struct ServerStatusReport {
    version: String,
    edition: String,
    hostname: String,
    kernel: String,
    uptime_secs: u64,
    load_avg: String,
    mem_used_mib: u64,
    mem_total_mib: u64,
    ipv4_addrs: Vec<String>,
    services: Vec<ServiceHealth>,
}

fn cmd_stdout(bin: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(bin)
        .env("PATH", SYS_PATH)
        .args(args)
        .output()
        .ok()?;
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        None
    }
}

fn parse_meminfo_mib(raw: &str) -> (u64, u64) {
    let mut total_kib = 0u64;
    let mut avail_kib = 0u64;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kib = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kib = rest
                .split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0);
        }
    }
    let used_kib = total_kib.saturating_sub(avail_kib);
    (used_kib / 1024, total_kib / 1024)
}

fn parse_uptime_secs(raw: &str) -> u64 {
    raw.split_whitespace()
        .next()
        .and_then(|v| v.parse::<f64>().ok())
        .map(|s| s.max(0.0) as u64)
        .unwrap_or(0)
}

fn format_uptime(secs: u64) -> String {
    let days = secs / 86_400;
    let hours = (secs % 86_400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        format!("{} ngày {} giờ {} phút", days, hours, mins)
    } else if hours > 0 {
        format!("{} giờ {} phút", hours, mins)
    } else {
        format!("{} phút", mins)
    }
}

fn collect_status() -> ServerStatusReport {
    let version = fs::read_to_string("/etc/caramos-version")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
    let edition = fs::read_to_string("/etc/caramos-edition")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "server".to_string());
    let hostname = fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "caramos-server".to_string());
    let kernel = cmd_stdout("uname", &["-r"]).unwrap_or_else(|| "unknown".to_string());
    let uptime_secs = fs::read_to_string("/proc/uptime")
        .map(|s| parse_uptime_secs(&s))
        .unwrap_or(0);
    let load_avg = fs::read_to_string("/proc/loadavg")
        .ok()
        .map(|s| s.split_whitespace().take(3).collect::<Vec<_>>().join(" "))
        .unwrap_or_else(|| "0.00 0.00 0.00".to_string());
    let (mem_used_mib, mem_total_mib) = fs::read_to_string("/proc/meminfo")
        .map(|s| parse_meminfo_mib(&s))
        .unwrap_or((0, 0));
    let ipv4_addrs: Vec<String> = cmd_stdout("hostname", &["-I"])
        .unwrap_or_default()
        .split_whitespace()
        .filter(|ip| ip.contains('.'))
        .map(ToString::to_string)
        .collect();

    let watched = [
        "ssh.service",
        "cockpit.socket",
        "ufw.service",
        "fail2ban.service",
        "podman.socket",
        "unattended-upgrades.service",
    ];
    let services = watched
        .into_iter()
        .map(|unit| {
            let active = cmd_stdout("systemctl", &["is-active", unit])
                .map(|s| s == "active")
                .unwrap_or(false);
            ServiceHealth {
                name: unit.to_string(),
                active,
            }
        })
        .collect();

    ServerStatusReport {
        version,
        edition,
        hostname,
        kernel,
        uptime_secs,
        load_avg,
        mem_used_mib,
        mem_total_mib,
        ipv4_addrs,
        services,
    }
}

fn run_inherit(bin: &str, args: &[&str]) -> ExitCode {
    match Command::new(bin).env("PATH", SYS_PATH).args(args).status() {
        Ok(st) if st.success() => ExitCode::SUCCESS,
        Ok(st) => {
            eprintln!(
                "[caramos-server] Lệnh '{}' thoát với mã {}",
                bin,
                st.code().unwrap_or(1)
            );
            ExitCode::FAILURE
        }
        Err(e) => {
            eprintln!("[caramos-server] Không thể chạy '{}': {}", bin, e);
            ExitCode::FAILURE
        }
    }
}

fn render_ufw_commands_for_profile(profile: FirewallProfile) -> Vec<Vec<&'static str>> {
    match profile {
        FirewallProfile::Status => vec![vec!["status", "verbose"]],
        FirewallProfile::AllowWeb => vec![
            vec!["allow", "80/tcp", "comment", "HTTP"],
            vec!["allow", "443/tcp", "comment", "HTTPS"],
            vec!["status", "numbered"],
        ],
        FirewallProfile::AllowLanPxe => vec![
            vec!["allow", "67/udp", "comment", "CaramOS PXE DHCP"],
            vec!["allow", "69/udp", "comment", "CaramOS PXE TFTP"],
            vec!["allow", "4011/udp", "comment", "CaramOS Proxy-DHCP"],
            vec!["allow", "8088/tcp", "comment", "CaramOS Netboot HTTP"],
            vec!["status", "numbered"],
        ],
        FirewallProfile::Lockdown => vec![
            vec!["--force", "reset"],
            vec!["default", "deny", "incoming"],
            vec!["default", "allow", "outgoing"],
            vec!["allow", "22/tcp", "comment", "OpenSSH"],
            vec!["allow", "9090/tcp", "comment", "Cockpit Web UI"],
            vec!["--force", "enable"],
            vec!["status", "verbose"],
        ],
    }
}

fn run_firewall(profile: FirewallProfile) -> ExitCode {
    for args in render_ufw_commands_for_profile(profile) {
        if run_inherit("ufw", &args) != ExitCode::SUCCESS {
            return ExitCode::FAILURE;
        }
    }
    ExitCode::SUCCESS
}

fn run_storage() -> ExitCode {
    println!("\n=== Danh sách ổ đĩa & phân vùng ===");
    let _ = run_inherit(
        "lsblk",
        &["-o", "NAME,SIZE,FSTYPE,FSUSED,FSUSE%,MOUNTPOINTS,MODEL"],
    );
    if Path::new("/usr/sbin/smartctl").is_file() || Path::new("/usr/bin/smartctl").is_file() {
        println!("\n=== Quét nhanh sức khỏe SMART ===");
        if let Some(scan) = cmd_stdout("smartctl", &["--scan"]) {
            for line in scan.lines() {
                if let Some(dev) = line.split_whitespace().next() {
                    let health = cmd_stdout("smartctl", &["-H", dev])
                        .and_then(|out| {
                            out.lines()
                                .find(|l| {
                                    l.contains("overall-health") || l.contains("SMART Health")
                                })
                                .map(str::trim)
                                .map(ToString::to_string)
                        })
                        .unwrap_or_else(|| "Không đọc được (cần sudo)".to_string());
                    println!("  • {}: {}", dev, health);
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn validate_repo_arg(repo: &str) -> bool {
    let t = repo.trim();
    !t.is_empty() && !t.starts_with('-') && !t.contains('\0') && !t.contains('\n')
}

fn run_backup(action: BackupAction, repo: &str, paths: &[String]) -> ExitCode {
    if !validate_repo_arg(repo) {
        eprintln!("[caramos-server] Đường dẫn kho Restic không hợp lệ.");
        return ExitCode::FAILURE;
    }
    let mut args: Vec<String> = vec!["-r".to_string(), repo.trim().to_string()];
    match action {
        BackupAction::Init => args.push("init".to_string()),
        BackupAction::Snapshots => args.push("snapshots".to_string()),
        BackupAction::Run => {
            args.push("backup".to_string());
            for p in paths {
                if Path::new(p).exists() {
                    args.push(p.clone());
                }
            }
            if args.len() <= 3 {
                eprintln!("[caramos-server] Không có thư mục nguồn hợp lệ để sao lưu.");
                return ExitCode::FAILURE;
            }
        }
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_inherit("restic", &refs)
}

fn render_server_motd(
    version: &str,
    user: &str,
    ip: Option<&str>,
    is_live: bool,
    mem_used_mib: u64,
    mem_total_mib: u64,
    uptime_secs: u64,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "\n\x1b[1;33m  CaramOS {} — Server (Debian 13 Trixie · 100% Rust)\x1b[0m\n",
        version
    ));
    if let Some(addr) = ip.filter(|s| !s.trim().is_empty()) {
        out.push_str(&format!(
            "  • Địa chỉ IP:       \x1b[1;32m{}\x1b[0m\n",
            addr
        ));
        out.push_str(&format!("  • SSH:              ssh {}@{}\n", user, addr));
        out.push_str(&format!(
            "  • Cockpit Web UI:   https://{}:9090 (Storage · Network · Podman)\n",
            addr
        ));
    }
    if mem_total_mib > 0 {
        out.push_str(&format!(
            "  • RAM & Hoạt động:  {} / {} MiB · Uptime {}\n",
            mem_used_mib,
            mem_total_mib,
            format_uptime(uptime_secs)
        ));
    }
    if is_live {
        out.push_str("  • Cài lên ổ cứng:   \x1b[1;36msudo caramos-server-install\x1b[0m\n");
    } else {
        out.push_str("  • Quản trị nhanh:   caramos-server status | firewall | storage | backup\n");
        out.push_str("  • Phát cài qua LAN: sudo caramos-netboot serve --iso <file.iso>\n");
        out.push_str("  • Kiểm tra OTA:     caramos-server ota\n");
    }
    out
}

fn run_motd() -> ExitCode {
    let rep = collect_status();
    let user = std::env::var("USER")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "user".to_string());
    let is_live = fs::read_to_string("/proc/cmdline")
        .map(|s| s.split_whitespace().any(|tok| tok == "boot=live"))
        .unwrap_or(false);
    let rendered = render_server_motd(
        &rep.version,
        &user,
        rep.ipv4_addrs.first().map(String::as_str),
        is_live,
        rep.mem_used_mib,
        rep.mem_total_mib,
        rep.uptime_secs,
    );
    println!("{}", rendered);
    ExitCode::SUCCESS
}

fn run_firstboot() -> ExitCode {
    let marker = Path::new("/var/lib/caramos-server-firstboot.done");
    if marker.exists() {
        return ExitCode::SUCCESS;
    }
    if Path::new("/usr/sbin/ufw").is_file() || Path::new("/usr/bin/ufw").is_file() {
        for args in [
            vec!["--force", "default", "deny", "incoming"],
            vec!["--force", "default", "allow", "outgoing"],
            vec!["allow", "22/tcp", "comment", "OpenSSH"],
            vec!["allow", "9090/tcp", "comment", "Cockpit Web UI"],
            vec!["--force", "enable"],
        ] {
            let _ = Command::new("ufw")
                .env("PATH", SYS_PATH)
                .args(&args)
                .status();
        }
    }
    let _ = Command::new("systemctl")
        .env("PATH", SYS_PATH)
        .args([
            "enable",
            "--now",
            "ssh.service",
            "fail2ban.service",
            "cockpit.socket",
            "podman.socket",
        ])
        .status();
    let _ = fs::create_dir_all("/var/lib");
    let _ = fs::write(marker, b"1\n");
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Status { json } => {
            let rep = collect_status();
            if json {
                if let Ok(txt) = serde_json::to_string_pretty(&rep) {
                    println!("{}", txt);
                }
            } else {
                println!(
                    "\n\x1b[1;33m  CaramOS {} ({}) — {}\x1b[0m",
                    rep.version, rep.edition, rep.hostname
                );
                println!("  • Nhân Linux    : {}", rep.kernel);
                println!("  • Thời gian chạy: {}", format_uptime(rep.uptime_secs));
                println!("  • Tải CPU       : {}", rep.load_avg);
                println!(
                    "  • Bộ nhớ RAM    : {} MiB / {} MiB",
                    rep.mem_used_mib, rep.mem_total_mib
                );
                if let Some(ip) = rep.ipv4_addrs.first() {
                    println!("  • Địa chỉ IPv4  : {}", rep.ipv4_addrs.join(", "));
                    println!("  • Cockpit Web   : https://{}:9090", ip);
                }
                println!("  • Dịch vụ lõi   :");
                for svc in &rep.services {
                    let badge = if svc.active {
                        "\x1b[1;32m[HOẠT ĐỘNG]\x1b[0m"
                    } else {
                        "\x1b[1;31m[TẮT]\x1b[0m"
                    };
                    println!("      - {:<28} {}", svc.name, badge);
                }
                println!();
            }
            ExitCode::SUCCESS
        }
        Commands::Firewall { profile } => run_firewall(profile),
        Commands::Storage => run_storage(),
        Commands::Backup {
            action,
            repo,
            paths,
        } => run_backup(action, &repo, &paths),
        Commands::Ota => run_inherit("/usr/local/bin/caramos-ui", &["ota"]),
        Commands::Motd => run_motd(),
        Commands::Firstboot => run_firstboot(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn parses_meminfo_uptime_and_firewall_profiles() {
        let mem =
            "MemTotal:       4096000 kB\nMemFree:        1024000 kB\nMemAvailable:   2048000 kB\n";
        assert_eq!(parse_meminfo_mib(mem), (2000, 4000));
        assert_eq!(parse_uptime_secs("90061.42 12345.00\n"), 90061);
        assert_eq!(format_uptime(90061), "1 ngày 1 giờ 1 phút");

        let pxe_cmds = render_ufw_commands_for_profile(FirewallProfile::AllowLanPxe);
        assert!(pxe_cmds.iter().any(|c| c.contains(&"4011/udp")));
        assert!(pxe_cmds.iter().any(|c| c.contains(&"8088/tcp")));

        let lock_cmds = render_ufw_commands_for_profile(FirewallProfile::Lockdown);
        assert!(lock_cmds.iter().any(|c| c.contains(&"22/tcp")));
        assert!(lock_cmds.iter().any(|c| c.contains(&"9090/tcp")));

        assert!(validate_repo_arg("/mnt/backup/caramos"));
        assert!(!validate_repo_arg("--evil"));

        let motd = render_server_motd(
            "0.1.2-testing.3",
            "admin",
            Some("10.0.0.5"),
            false,
            320,
            4096,
            3660,
        );
        assert!(motd.contains("10.0.0.5"));
        assert!(motd.contains("https://10.0.0.5:9090"));
        assert!(motd.contains("caramos-server status"));
        let motd_live = render_server_motd("0.1.2-testing.3", "user", None, true, 250, 4096, 60);
        assert!(motd_live.contains("sudo caramos-server-install"));
    }
}
