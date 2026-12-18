#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Bộ kiểm thử giả lập máy chủ & triển khai phòng máy trường học (`caramos-ctl`, `caramos-netboot`, `caramos-server`):
//! - Chạy `caramos-ctl build --dry-run` cho cả 3 phiên bản (Desktop GRUB/Limine, Education, Server) ở kênh `testing`
//! - Xác nhận `LOGO=caramos-logo`, `/etc/caramos-channel=testing`, Desktop không có `lightdm`, Server có 0 tệp GUI
//! - Xác nhận `caramos-ctl prune` báo kho sạch (không còn file di sản Python/Mint)
//! - Xác nhận `caramos-netboot` & `caramos-server` CLI chạy an toàn và chặn tham số độc hại.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::tempdir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn simulates_three_edition_testing_dry_run_and_isolation() {
    let root = repo_root();
    let ctl = env!("CARGO_BIN_EXE_caramos-ctl");
    let tmp = tempdir().unwrap();
    let ver = "0.1.2-testing.1";

    for (edition, bootloader) in [
        ("desktop", "grub"),
        ("desktop", "limine"),
        ("education", "grub"),
        ("server", "grub"),
    ] {
        let work = tmp.path().join(format!("work-{}-{}", edition, bootloader));
        let iso = work.join(format!("CaramOS-{}-{}.iso", ver, edition));
        let out = Command::new(ctl)
            .current_dir(&root)
            .args([
                "build",
                "--dry-run",
                "--edition",
                edition,
                "--bootloader",
                bootloader,
                "--version-str",
                ver,
                "--work-dir",
                &work.to_string_lossy(),
                "--includes-dir",
                "config/includes.chroot",
                "--output-iso",
                &iso.to_string_lossy(),
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "dry-run thất bại ({}/{}): {}",
            edition,
            bootloader,
            String::from_utf8_lossy(&out.stderr)
        );

        let rootfs = work.join("rootfs");
        assert_eq!(
            fs::read_to_string(rootfs.join("etc/caramos-edition"))
                .unwrap()
                .trim(),
            edition
        );
        assert_eq!(
            fs::read_to_string(rootfs.join("etc/caramos-channel"))
                .unwrap()
                .trim(),
            "testing"
        );
        let os_rel = fs::read_to_string(rootfs.join("etc/os-release")).unwrap();
        assert!(os_rel.contains(&format!("VERSION_ID=\"{}\"", ver)));
        assert!(os_rel.contains("LOGO=caramos-logo"));
        assert!(os_rel.contains("HOME_URL=\"https://caramos-debian.pages.dev\""));

        match edition {
            "desktop" => {
                assert!(rootfs
                    .join("etc/dconf/db/local.d/00-caramos-gnome-theme")
                    .is_file());
                assert!(rootfs
                    .join("etc/dconf/db/local.d/01-caramos-gnome-panel")
                    .is_file());
                let defaults = fs::read_to_string(
                    rootfs.join("etc/dconf/db/local.d/99-caramos-gnome-defaults"),
                )
                .unwrap();
                assert!(defaults.contains("accent-color='green'"));
                assert!(defaults.contains("font-antialiasing='grayscale'"));
                assert!(rootfs
                    .join("usr/share/gnome-shell/extensions/caramos-shell@caramos/extension.js")
                    .is_file());
                assert!(!rootfs.join("etc/lightdm").exists());
                if bootloader == "limine" {
                    assert!(work.join("iso/boot/limine/limine.conf").is_file());
                } else {
                    assert!(work.join("iso/boot/grub/grub.cfg").is_file());
                }
            }
            "education" => {
                assert!(rootfs.join("etc/caramos-freeze.conf").is_file());
                assert!(rootfs
                    .join("etc/initramfs-tools/hooks/caramos-freeze")
                    .is_file());
                assert!(rootfs
                    .join("etc/initramfs-tools/scripts/init-bottom/caramos-freeze")
                    .is_file());
            }
            "server" => {
                for forbidden in [
                    "etc/gdm3",
                    "etc/lightdm",
                    "etc/dconf",
                    "etc/skel/.face",
                    "usr/share/gnome-shell",
                    "usr/share/themes",
                    "usr/share/applications",
                ] {
                    assert!(
                        !rootfs.join(forbidden).exists(),
                        "bản Server không được chứa '{}'",
                        forbidden
                    );
                }
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn verifies_prune_clean_and_netboot_server_cli_guards() {
    let root = repo_root();
    let ctl = env!("CARGO_BIN_EXE_caramos-ctl");
    let prune = Command::new(ctl)
        .args(["prune", "--repo-root", &root.to_string_lossy()])
        .output()
        .unwrap();
    assert!(prune.status.success());
    let stdout = String::from_utf8_lossy(&prune.stdout);
    assert!(
        stdout.contains("Không phát hiện tệp di sản"),
        "prune còn thấy tệp di sản:\n{}",
        stdout
    );

    let netboot = env!("CARGO_BIN_EXE_caramos-netboot");
    let ifaces = Command::new(netboot)
        .args(["detect-interfaces", "--json"])
        .output()
        .unwrap();
    assert!(ifaces.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&ifaces.stdout).expect("detect-interfaces phải xuất JSON hợp lệ");
    assert!(parsed.is_array());

    // Chặn tiền tố phòng máy chứa ký tự shell injection
    let bad_nb = Command::new(netboot)
        .args([
            "serve",
            "--iso",
            "/nonexistent.iso",
            "--lab-prefix",
            "bad;rm -rf /",
        ])
        .output()
        .unwrap();
    assert!(!bad_nb.status.success());

    let server = env!("CARGO_BIN_EXE_caramos-server");
    let srv_help = Command::new(server).arg("--help").output().unwrap();
    assert!(srv_help.status.success());
    let srv_status = Command::new(server)
        .args(["status", "--json"])
        .output()
        .unwrap();
    if srv_status.status.success() {
        let _: serde_json::Value = serde_json::from_slice(&srv_status.stdout).unwrap();
    }
}
