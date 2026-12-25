#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Kiểm thử E2E cho `caramos-ui`:
//! - Chạy thực `caramos-ui branding` tạo đủ 3 tệp `.desktop` mới (`looks`, `vn-office`, `windows-transfer`)
//! - Kiểm định cú pháp từng tệp `.desktop` và tương thích ngược OTA 100% qua `verify-ota-bundle`.

use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn repo_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn e2e_branding_generates_new_desktop_entries_and_ota_bundle_passes_legacy_verifier() {
    let ui_bin = env!("CARGO_BIN_EXE_caramos-ui");
    let root = repo_root();
    let tmp = TempDir::new().unwrap();
    let out_root = tmp.path().join("branding");

    let status = Command::new(ui_bin)
        .args([
            "branding",
            "--output-root",
            &out_root.to_string_lossy(),
            "--wallpaper-dir",
            &root
                .join("config/includes.chroot/usr/share/backgrounds")
                .to_string_lossy(),
            "--assets-dir",
            &root.join("assets").to_string_lossy(),
            "--version-str",
            "0.1.2-testing.5",
            "--width",
            "640",
            "--height",
            "480",
        ])
        .status()
        .unwrap();
    assert!(status.success(), "caramos-ui branding thất bại");

    let new_desktops = [
        ("caramos-looks.desktop", "--page looks"),
        ("caramos-vn-office.desktop", "--page office"),
        ("caramos-windows-transfer.desktop", "--page migrate"),
    ];
    for (fname, expected_flag) in new_desktops {
        let p = out_root.join("usr/share/applications").join(fname);
        assert!(p.is_file(), "Thiếu tệp {}", p.display());
        let txt = fs::read_to_string(&p).unwrap();
        assert!(txt.contains("[Desktop Entry]"));
        assert!(txt.contains("Name="));
        assert!(txt.contains("Exec=/usr/local/bin/caramos-settings"));
        assert!(txt.contains(expected_flag));
    }

    // Dựng gói OTA mẫu gồm 3 .desktop mới + mẫu Nghị định 30 + binary giả lập
    let ota_stage = tmp.path().join("ota-stage");
    fs::create_dir_all(ota_stage.join("usr/local/bin")).unwrap();
    fs::create_dir_all(ota_stage.join("usr/share/applications")).unwrap();
    fs::create_dir_all(ota_stage.join("usr/share/caramos/templates/vi")).unwrap();
    fs::write(ota_stage.join("usr/local/bin/caramos-settings"), b"bin").unwrap();
    for (fname, _) in new_desktops {
        fs::copy(
            out_root.join("usr/share/applications").join(fname),
            ota_stage.join("usr/share/applications").join(fname),
        )
        .unwrap();
    }
    let nd30 = root.join(
        "config/includes.chroot/usr/share/caramos/templates/vi/Công văn hành chính (NĐ30).docx",
    );
    assert!(nd30.is_file(), "Thiếu mẫu Nghị định 30");
    fs::copy(
        &nd30,
        ota_stage.join("usr/share/caramos/templates/vi/Công văn hành chính (NĐ30).docx"),
    )
    .unwrap();

    let bundle_path = tmp.path().join("caramos-ota-bundle-desktop-amd64.tar.gz");
    let tar_ok = Command::new("tar")
        .args([
            "-czf",
            &bundle_path.to_string_lossy(),
            "-C",
            &ota_stage.to_string_lossy(),
            ".",
        ])
        .status()
        .unwrap();
    assert!(tar_ok.success());

    let verify_out = Command::new(ui_bin)
        .args(["verify-ota-bundle", &bundle_path.to_string_lossy()])
        .output()
        .unwrap();
    assert!(
        verify_out.status.success(),
        "verify-ota-bundle thất bại: stdout={}, stderr={}",
        String::from_utf8_lossy(&verify_out.stdout),
        String::from_utf8_lossy(&verify_out.stderr)
    );
}
