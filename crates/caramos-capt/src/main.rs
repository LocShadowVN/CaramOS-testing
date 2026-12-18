#![forbid(unsafe_code)]

use caramos_capt::capt::{
    CaptConfig, FaultInjection, StatusStyle, DEFAULT_BUSID, DEFAULT_MODEL, DEFAULT_PID,
    DEFAULT_SERIAL, DEFAULT_VID,
};
use caramos_capt::{device_id, hiscoa, upstream, usbip};
use clap::{Parser, Subcommand};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Parser)]
#[command(
    name = "caramos-capt",
    version,
    about = "Công cụ thuần Rust cho máy in Canon CAPT: giả lập USB/IP LBP2900, giải mã Hi-SCoA, khớp PPD IEEE 1284 & theo dõi upstream"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Giả lập máy in Canon LBP2900 (CAPT) qua USB/IP hoặc giải mã trang Hi-SCoA
    Vlbp2900 {
        #[command(subcommand)]
        action: VlbpAction,
    },
    /// Kiểm tra khớp chuỗi IEEE 1284 của 5 mẫu captdriver với các tệp PPD
    MatchDeviceId {
        #[arg(long, default_value = "/usr/share/ppd/captdriver")]
        ppd_dir: PathBuf,
    },
    /// Theo dõi & nâng commit ghim upstream captdriver
    Upstream {
        #[arg(long, default_value = ".")]
        pkg_root: PathBuf,
        #[command(subcommand)]
        action: UpstreamAction,
    },
}

#[derive(Debug, Subcommand)]
enum VlbpAction {
    Serve {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 3240)]
        port: u16,
        #[arg(long, default_value = "/tmp/vlbp2900/vlbp2900.log")]
        log: PathBuf,
        #[arg(long, default_value = "/tmp/vlbp2900")]
        out: PathBuf,
        #[arg(long, default_value_t = 1000)]
        print_delay_ms: u64,
        #[arg(long)]
        out_of_paper: bool,
        #[arg(long)]
        paper_jam: bool,
    },
    Attach {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 3240)]
        port: u16,
        #[arg(long, default_value = DEFAULT_BUSID)]
        busid: String,
    },
    Detach {
        port: u32,
    },
    Render {
        base: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
enum UpstreamAction {
    Check {
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        commit: Option<String>,
    },
    Record {
        #[arg(long)]
        url: Option<String>,
    },
    Bump {
        #[arg(long)]
        url: Option<String>,
        #[arg(long)]
        branch: Option<String>,
        #[arg(long)]
        commit: Option<String>,
        #[arg(long)]
        version: Option<String>,
    },
}

fn parse_env_pid() -> u16 {
    env::var("VLBP_PID")
        .ok()
        .and_then(|s| u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok())
        .unwrap_or(DEFAULT_PID)
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Commands::Vlbp2900 { action } => match action {
            VlbpAction::Serve {
                host,
                port,
                log,
                out,
                print_delay_ms,
                out_of_paper,
                paper_jam,
            } => {
                let cfg = CaptConfig {
                    vid: DEFAULT_VID,
                    pid: parse_env_pid(),
                    model: env::var("VLBP_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_string()),
                    serial: env::var("VLBP_SERIAL").unwrap_or_else(|_| DEFAULT_SERIAL.to_string()),
                    busid: DEFAULT_BUSID.to_string(),
                    status_style: StatusStyle::parse(
                        &env::var("VLBP_STATUS").unwrap_or_else(|_| "hybrid".to_string()),
                    ),
                    print_delay: Duration::from_millis(print_delay_ms),
                    out_dir: Some(out),
                    faults: FaultInjection {
                        out_of_paper,
                        paper_jam,
                        force_offline: false,
                    },
                };
                match usbip::bind_listener(&host, port) {
                    Ok((listener, addr)) => {
                        eprintln!(
                            "[caramos-capt] virtual {} ({:04x}:{:04x}) listening on {}",
                            cfg.model, cfg.vid, cfg.pid, addr
                        );
                        let stop = Arc::new(AtomicBool::new(false));
                        match usbip::serve_loop(listener, cfg, Some(&log), stop) {
                            Ok(_) => ExitCode::SUCCESS,
                            Err(e) => {
                                eprintln!("[caramos-capt] lỗi server: {}", e);
                                ExitCode::FAILURE
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("[caramos-capt] không mở được cổng: {}", e);
                        ExitCode::FAILURE
                    }
                }
            }
            #[cfg(unix)]
            VlbpAction::Attach { host, port, busid } => {
                match usbip::attach_vhci(&host, port, &busid) {
                    Ok(rhport) => {
                        println!("{}", rhport);
                        ExitCode::SUCCESS
                    }
                    Err(e) => {
                        eprintln!("[caramos-capt] lỗi attach: {}", e);
                        ExitCode::FAILURE
                    }
                }
            }
            #[cfg(not(unix))]
            VlbpAction::Attach { .. } => {
                eprintln!("[caramos-capt] attach chỉ hỗ trợ trên Linux");
                ExitCode::FAILURE
            }
            VlbpAction::Detach { port } => match usbip::detach_vhci(port) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("[caramos-capt] lỗi detach: {}", e);
                    ExitCode::FAILURE
                }
            },
            VlbpAction::Render { base } => match hiscoa::render_saved_page(&base) {
                Ok(summary) => {
                    if let Ok(json) = serde_json::to_string(&summary) {
                        println!("{}", json);
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("[caramos-capt] lỗi render: {}", e);
                    ExitCode::FAILURE
                }
            },
        },
        Commands::MatchDeviceId { ppd_dir } => match device_id::verify_captdriver_ppds(&ppd_dir) {
            Ok(failures) if failures.is_empty() => {
                println!(
                    "OK: cả {} mẫu Canon CAPT đều khớp PPD chính xác (status 0).",
                    device_id::EXPECTED_CAPTDRIVER_PRINTERS.len()
                );
                ExitCode::SUCCESS
            }
            Ok(failures) => {
                for f in failures {
                    eprintln!("FAIL: {}", f);
                }
                ExitCode::FAILURE
            }
            Err(e) => {
                eprintln!("[caramos-capt] {}", e);
                ExitCode::FAILURE
            }
        },
        Commands::Upstream { pkg_root, action } => {
            let pins = fs::read_to_string(pkg_root.join("Makefile"))
                .map(|s| upstream::parse_makefile_pins(&s))
                .unwrap_or_default();
            let res = match action {
                UpstreamAction::Check {
                    url,
                    branch,
                    commit,
                } => upstream::run_check(
                    &pkg_root,
                    url.as_deref().unwrap_or(&pins.url),
                    branch.as_deref().unwrap_or(&pins.branch),
                    commit.as_deref().unwrap_or(&pins.commit),
                ),
                UpstreamAction::Record { url } => {
                    upstream::run_record(&pkg_root, url.as_deref().unwrap_or(&pins.url))
                }
                UpstreamAction::Bump {
                    url,
                    branch,
                    commit,
                    version,
                } => upstream::run_bump(
                    &pkg_root,
                    url.as_deref().unwrap_or(&pins.url),
                    branch.as_deref().unwrap_or(&pins.branch),
                    commit.as_deref(),
                    version.as_deref(),
                ),
            };
            match res {
                Ok(0) => ExitCode::SUCCESS,
                Ok(1) => ExitCode::from(1),
                Ok(code) => ExitCode::from(code as u8),
                Err(e) => {
                    eprintln!("[caramos-capt] {}", e);
                    ExitCode::from(2)
                }
            }
        }
    }
}
