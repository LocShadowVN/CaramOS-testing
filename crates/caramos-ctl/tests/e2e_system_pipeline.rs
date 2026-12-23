#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Bộ kiểm thử E2E cấp hệ thống cho `caramos-ctl`, 3 phiên bản × 2 bootloader,
//! danh sách gói, cấu hình repo, shell/JSON/desktop và nhị phân quản trị.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::tempdir;
use walkdir::WalkDir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn e2e_dry_run_matrix_all_3_editions_x_2_bootloaders() {
    let ctl = env!("CARGO_BIN_EXE_caramos-ctl");
    let root = repo_root();
    let editions = ["desktop", "education", "server"];
    let bootloaders = ["grub", "limine"];

    for ed in editions {
        for bl in bootloaders {
            let work = tempdir().unwrap();
            let iso_out = work.path().join(format!("test-{}-{}.iso", ed, bl));
            let out = Command::new(ctl)
                .current_dir(&root)
                .args([
                    "build",
                    "--dry-run",
                    "--edition",
                    ed,
                    "--bootloader",
                    bl,
                    "--version-str",
                    "0.2.0-dev.1",
                    "--work-dir",
                    &work.path().to_string_lossy(),
                    "--output-iso",
                    &iso_out.to_string_lossy(),
                ])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "Dry-run thất bại cho ({}, {}): {}",
                ed,
                bl,
                String::from_utf8_lossy(&out.stderr)
            );
            let rootfs = work.path().join("rootfs");
            assert_eq!(
                fs::read_to_string(rootfs.join("etc/caramos-edition"))
                    .unwrap()
                    .trim(),
                ed
            );
            assert_eq!(
                fs::read_to_string(rootfs.join("etc/caramos-version"))
                    .unwrap()
                    .trim(),
                "0.2.0-dev.1"
            );
            assert!(rootfs.join("etc/os-release").exists());
            if ed == "education" {
                // Đảm bảo user systemd bloat đã được mask trên Education
                assert!(rootfs
                    .join("etc/systemd/user/gvfs-goa-volume-monitor.service")
                    .symlink_metadata()
                    .is_ok());
                assert!(rootfs
                    .join("etc/systemd/user/localsearch-3.service")
                    .symlink_metadata()
                    .is_ok());
            }
        }
    }
}

#[test]
fn e2e_all_package_lists_zero_duplicates_zero_injection_and_edition_contracts() {
    let root = repo_root();
    let files = [
        "config/packages/base.txt",
        "config/packages/desktop.txt",
        "config/packages/education.txt",
        "config/packages/server.txt",
        "config/packages.txt",
    ];
    for rel in files {
        let raw = fs::read_to_string(root.join(rel)).unwrap();
        let mut seen = HashSet::new();
        for (idx, line) in raw.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            assert!(
                trimmed.chars().all(|c| c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || matches!(c, '-' | '.' | '+')),
                "{}:{}: Tên gói không hợp lệ '{}'",
                rel,
                idx + 1,
                trimmed
            );
            assert!(
                seen.insert(trimmed.to_string()),
                "{}:{}: Trùng lặp gói '{}'",
                rel,
                idx + 1,
                trimmed
            );
        }
        assert!(!seen.is_empty(), "{} không được rỗng", rel);
    }

    // Kiểm tra chéo: không có mã Python nào tồn tại trong kho
    for entry in WalkDir::new(root.join("config"))
        .into_iter()
        .chain(WalkDir::new(root.join("crates")))
        .filter_map(Result::ok)
    {
        if entry.file_type().is_file() {
            assert_ne!(
                entry.path().extension().and_then(|e| e.to_str()),
                Some("py"),
                "Phát hiện tệp Python cấm trong kho: {}",
                entry.path().display()
            );
        }
    }
}

#[test]
fn e2e_all_config_json_and_shell_files_are_strictly_valid() {
    let root = repo_root();
    let mut json_count = 0usize;
    let mut sh_count = 0usize;
    for entry in WalkDir::new(root.join("config"))
        .into_iter()
        .filter_map(Result::ok)
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext == "json" {
            let raw = fs::read_to_string(path).unwrap();
            let parsed: Result<serde_json::Value, _> = serde_json::from_str(&raw);
            assert!(parsed.is_ok(), "JSON lỗi cú pháp: {}", path.display());
            json_count += 1;
        }
        let is_shell = ext == "sh"
            || path.to_string_lossy().contains("etc/X11/Xsession.d/")
            || path.to_string_lossy().contains("etc/initramfs-tools/");
        if is_shell {
            let out = Command::new("sh")
                .args(["-n", &path.to_string_lossy()])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "Lỗi cú pháp POSIX sh tại {}: {}",
                path.display(),
                String::from_utf8_lossy(&out.stderr)
            );
            sh_count += 1;
        }
    }
    assert!(json_count >= 1);
    assert!(sh_count >= 5);
}

#[test]
fn e2e_ctl_server_and_netboot_cli_smoke_suite() {
    let cmds: &[(&str, &[&str])] = &[
        (env!("CARGO_BIN_EXE_caramos-ctl"), &["--help"]),
        (env!("CARGO_BIN_EXE_caramos-server"), &["--help"]),
        (env!("CARGO_BIN_EXE_caramos-server"), &["status", "--json"]),
        (env!("CARGO_BIN_EXE_caramos-server"), &["motd"]),
        (env!("CARGO_BIN_EXE_caramos-netboot"), &["--help"]),
        (
            env!("CARGO_BIN_EXE_caramos-netboot"),
            &["detect-interfaces", "--json"],
        ),
    ];
    for (bin, args) in cmds {
        let out = Command::new(bin).args(*args).output().unwrap();
        assert!(
            out.status.success(),
            "Lệnh {} {:?} thất bại: {}",
            bin,
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
