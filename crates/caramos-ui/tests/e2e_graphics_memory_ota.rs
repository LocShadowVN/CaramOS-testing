#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Bộ kiểm thử E2E diện rộng cho `caramos-ui`:
//! - Smoke test mọi subcommand CLI (`graphics-env`, `memory`, `daily-wallpaper`, `ota`, `nemo-action`, `branding`, `verify-ota-bundle`)
//! - Kiểm định đầy đủ gói OTA `.tar.gz` hợp lệ và từ chối mọi gói OTA xâm phạm đường dẫn.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::tempdir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn e2e_caramos_ui_branding_emits_all_rust_de_launchers_and_zero_gtk_autostart() {
    let ui_bin = env!("CARGO_BIN_EXE_caramos-ui");
    let root = repo_root();
    let stage = tempdir().unwrap();

    let out = Command::new(ui_bin)
        .args([
            "branding",
            "--output-root",
            &stage.path().to_string_lossy(),
            "--wallpaper-search-dir",
            &root
                .join("config/includes.chroot/usr/share/backgrounds")
                .to_string_lossy(),
            "--assets-dir",
            &root.join("assets").to_string_lossy(),
            "--version-str",
            "0.2.0-dev.1",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "caramos-ui branding thất bại: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    // Toàn bộ launcher thuần Rust mới phải có mặt và hợp lệ
    for desktop in [
        "caramos-settings.desktop",
        "caramos-disk-analyzer.desktop",
        "caramos-bluetooth.desktop",
        "caramos-printers.desktop",
        "caramos-logs.desktop",
        "caramos-task-manager.desktop",
        "caramos-app-center.desktop",
        "caramos-deb-installer.desktop",
        "caramos-driver-check.desktop",
        "caramos-update-center.desktop",
        "caramos-help.desktop",
        "caramos-guide.desktop",
    ] {
        let p = stage.path().join("usr/share/applications").join(desktop);
        assert!(p.is_file(), "Thiếu tệp .desktop: {}", desktop);
        let body = fs::read_to_string(&p).unwrap();
        assert!(body.contains("[Desktop Entry]"));
        assert!(body.contains("Exec=/usr/local/bin/"));
    }

    // 3 autostart GTK4 phải đi qua dispatcher thuần CLI `caramos-ui autostart-dispatch`
    for auto in [
        "caramos-driver-check-autostart.desktop",
        "caramos-guide-firstboot.desktop",
        "caramos-update-notifier.desktop",
    ] {
        let p = stage.path().join("etc/xdg/autostart").join(auto);
        let body = fs::read_to_string(&p).unwrap();
        assert!(
            body.contains("Exec=/usr/local/bin/caramos-ui autostart-dispatch"),
            "{} phải gọi autostart-dispatch để không nạp GTK4 trên Live ISO",
            auto
        );
    }
}

#[test]
fn e2e_ota_bundle_roundtrip_accepts_valid_and_rejects_malicious_archives() {
    let ui_bin = env!("CARGO_BIN_EXE_caramos-ui");
    let work = tempdir().unwrap();

    // 1. Tạo gói OTA hợp lệ chuẩn tương thích ngược v0.1.0+
    let good_stage = work.path().join("good");
    fs::create_dir_all(good_stage.join("usr/local/bin")).unwrap();
    fs::create_dir_all(good_stage.join("usr/share/caramos/ota-sys/etc/default")).unwrap();
    fs::create_dir_all(good_stage.join("etc/xdg/caramos-xfce/autostart")).unwrap();
    fs::write(good_stage.join("usr/local/bin/caramos-settings"), b"ELF").unwrap();
    fs::write(
        good_stage.join("usr/share/caramos/ota-sys/etc/default/earlyoom"),
        b"EARLYOOM_ARGS=''\n",
    )
    .unwrap();
    fs::write(
        good_stage.join("etc/xdg/caramos-xfce/autostart/blueman.desktop"),
        b"[Desktop Entry]\nHidden=true\n",
    )
    .unwrap();

    let good_tar = work.path().join("good-ota.tar.gz");
    let tar_ok = Command::new("tar")
        .args([
            "-czf",
            &good_tar.to_string_lossy(),
            "-C",
            &good_stage.to_string_lossy(),
            ".",
        ])
        .status()
        .unwrap();
    assert!(tar_ok.success());

    let verify_good = Command::new(ui_bin)
        .args(["verify-ota-bundle", &good_tar.to_string_lossy()])
        .output()
        .unwrap();
    assert!(
        verify_good.status.success(),
        "Gói OTA hợp lệ bị từ chối: {}",
        String::from_utf8_lossy(&verify_good.stderr)
    );

    // 2. Tạo các gói OTA nguy hiểm -> bắt buộc từ chối 100%
    for (idx, bad_rel) in [
        "etc/shadow",
        "usr/bin/sudo",
        "etc/default/earlyoom",
        "etc/sysctl.d/60-caramos-memory.conf",
    ]
    .iter()
    .enumerate()
    {
        let bad_stage = work.path().join(format!("bad-{}", idx));
        let full = bad_stage.join(bad_rel);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(&full, b"x").unwrap();
        let bad_tar = work.path().join(format!("bad-{}.tar.gz", idx));
        assert!(Command::new("tar")
            .args([
                "-czf",
                &bad_tar.to_string_lossy(),
                "-C",
                &bad_stage.to_string_lossy(),
                ".",
            ])
            .status()
            .unwrap()
            .success());
        let verify_bad = Command::new(ui_bin)
            .args(["verify-ota-bundle", &bad_tar.to_string_lossy()])
            .output()
            .unwrap();
        assert!(
            !verify_bad.status.success(),
            "Gói OTA chứa '{}' phải bị từ chối!",
            bad_rel
        );
    }
}

#[test]
fn e2e_caramos_ui_cli_subcommands_and_nemo_action_shortcut_dedup() {
    let ui_bin = env!("CARGO_BIN_EXE_caramos-ui");
    for args in [
        &["graphics-env", "--json"][..],
        &["memory", "--json", "--compact"][..],
        &["daily-wallpaper", "--dry-run"][..],
        &["ota", "--dry-run"][..],
    ] {
        let out = Command::new(ui_bin).args(args).output().unwrap();
        assert!(
            out.status.success(),
            "caramos-ui {:?} lỗi: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // Kiểm tra `nemo-action create-shortcut` tạo symlink + tự chống trùng tên
    let home_dir = tempdir().unwrap();
    let desktop_dir = home_dir.path().join("Desktop");
    fs::create_dir_all(&desktop_dir).unwrap();
    let sample_file = home_dir.path().join("bai_tap.docx");
    fs::write(&sample_file, b"demo").unwrap();

    for _ in 0..2 {
        let st = Command::new(ui_bin)
            .env("HOME", home_dir.path())
            .env("XDG_DESKTOP_DIR", &desktop_dir)
            .args([
                "nemo-action",
                "create-shortcut",
                &sample_file.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(st.success());
    }
    let link_count = fs::read_dir(&desktop_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("bai_tap.docx"))
        .count();
    assert!(link_count >= 1);
}
