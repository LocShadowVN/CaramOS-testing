#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Bộ kiểm thử giả lập phòng máy trường học (CaramOS Education):
//! - Máy cấu hình yếu (2–4 GB RAM, iGPU đời cũ, VM không GPU) -> tự chọn GSK_RENDERER=cairo
//! - Phần cứng phòng máy (Intel i915, Broadcom thiếu firmware, NVIDIA + nomodeset, Realtek LAN)
//! - Kho ứng dụng STEM/trường học (Veyon, Scratch, GeoGebra, Thonny, tìm kiếm không dấu tiếng Việt)
//! - Cấu hình đóng băng ổ đĩa initramfs (`caramos-freeze.conf`, hook, script init-bottom)
//! - Ẩn danh nhật ký 40 máy học sinh trước khi gửi báo lỗi.

use caramos_desktop::{
    choose_gtk_renderer, classify_pci_device, detect_nomodeset_in_cmdline, fold_vietnamese_ascii,
    matches_vietnamese_query, redact_sensitive_log_with, DriverStatus, HardwareCategory,
    PciDeviceInfo, CARAMOS_APP_CATALOG,
};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

#[test]
fn simulates_40_seat_school_lab_hardware_profiles() {
    let no_gpu = HashSet::new();
    let intel: HashSet<String> = ["i915".to_string()].into_iter().collect();
    let amd: HashSet<String> = ["amdgpu".to_string()].into_iter().collect();

    // Máy phòng tin cũ 2 GB / 4 GB / 8 GB RAM -> luôn ép cairo tiết kiệm RAM
    for ram_gib in [2u64, 4, 8] {
        assert_eq!(
            choose_gtk_renderer(None, &intel, Some(ram_gib * 1024 * 1024)),
            Some("cairo")
        );
    }
    // Máy ảo QEMU không GPU dù 16 GB RAM -> cairo
    assert_eq!(
        choose_gtk_renderer(None, &no_gpu, Some(16 * 1024 * 1024)),
        Some("cairo")
    );
    // Máy giáo viên 16 GB RAM + AMD GPU -> giữ renderer phần cứng mặc định
    assert_eq!(
        choose_gtk_renderer(None, &amd, Some(16 * 1024 * 1024)),
        None
    );

    // Giả lập 4 máy đại diện trong phòng học + máy giáo viên
    let devices = [
        PciDeviceInfo {
            slot: "0000:00:02.0".to_string(),
            vendor_id: 0x8086,
            device_id: 0x0412,
            class_code: 0x030000,
            driver: Some("i915".to_string()),
            human_name: "Intel HD Graphics 4600 (Máy HS 01)".to_string(),
        },
        PciDeviceInfo {
            slot: "0000:02:00.0".to_string(),
            vendor_id: 0x10ec,
            device_id: 0x8168,
            class_code: 0x020000,
            driver: Some("r8169".to_string()),
            human_name: "Realtek RTL8111/8168 Gigabit LAN".to_string(),
        },
        PciDeviceInfo {
            slot: "0000:03:00.0".to_string(),
            vendor_id: 0x14e4,
            device_id: 0x43ba,
            class_code: 0x028000,
            driver: Some("brcmfmac".to_string()),
            human_name: "Broadcom BCM43602 Wi-Fi (Laptop GV)".to_string(),
        },
        PciDeviceInfo {
            slot: "0000:01:00.0".to_string(),
            vendor_id: 0x10de,
            device_id: 0x1c82,
            class_code: 0x030000,
            driver: None,
            human_name: "NVIDIA GTX 1050 Ti (Máy đồ họa)".to_string(),
        },
    ];
    let fw_errs = vec!["Direct firmware load for brcm/brcmfmac43602-pcie.bin failed".to_string()];

    let intel_f = classify_pci_device(&devices[0], &BTreeSet::new(), &[], false, false).unwrap();
    assert_eq!(intel_f.category, HardwareCategory::Graphics);
    assert_eq!(intel_f.status, DriverStatus::Working);

    let lan_f = classify_pci_device(&devices[1], &BTreeSet::new(), &[], false, false).unwrap();
    assert_eq!(lan_f.category, HardwareCategory::Ethernet);
    assert_eq!(lan_f.status, DriverStatus::Working);

    let wifi_f =
        classify_pci_device(&devices[2], &BTreeSet::new(), &fw_errs, false, false).unwrap();
    assert!(wifi_f
        .recommended_packages
        .contains(&"firmware-brcm80211".to_string()));

    let nv_nomode = classify_pci_device(&devices[3], &BTreeSet::new(), &[], true, false).unwrap();
    assert_eq!(nv_nomode.status, DriverStatus::Blocked);
    assert!(detect_nomodeset_in_cmdline(
        "BOOT_IMAGE=/vmlinuz root=UUID=abc quiet splash nomodeset"
    ));
    assert!(!detect_nomodeset_in_cmdline(
        "BOOT_IMAGE=/vmlinuz root=UUID=abc quiet splash"
    ));
}

#[test]
fn verifies_education_catalog_and_vietnamese_search() {
    let ids: HashSet<&str> = CARAMOS_APP_CATALOG.iter().map(|e| e.id).collect();
    assert_eq!(
        ids.len(),
        CARAMOS_APP_CATALOG.len(),
        "không được trùng ID app"
    );
    for required in ["veyon", "libreoffice", "onlyoffice"] {
        assert!(
            ids.contains(required),
            "thiếu ứng dụng trường học {}",
            required
        );
    }

    assert_eq!(
        fold_vietnamese_ascii("Đóng băng ổ đĩa phòng máy"),
        "dong bang o dia phong may"
    );
    assert!(matches_vietnamese_query(
        "Bộ văn phòng LibreOffice tiếng Việt",
        "van phong tieng viet"
    ));
    assert!(matches_vietnamese_query(
        "Quản lý phòng máy Veyon",
        "phong may"
    ));
    assert!(!matches_vietnamese_query("GIMP chỉnh ảnh", "scratch"));
}

#[test]
fn verifies_education_freeze_scripts_packages_and_desktop_launchers() {
    let root = repo_root();
    let cfg =
        fs::read_to_string(root.join("config/includes.edition/education/etc/caramos-freeze.conf"))
            .unwrap();
    assert!(
        cfg.contains("MODE=thawed"),
        "đóng băng phải tắt mặc định sau cài đặt"
    );
    assert!(cfg.contains("TMPFS_SIZE=50%"));
    assert!(cfg.contains("BACKEND=disk"));
    assert!(cfg.contains("DISK_IMAGE_GB=4"));
    assert!(cfg.contains("SCRATCH_LABEL=CARAMOS_SCRATCH"));

    let hook =
        root.join("config/includes.edition/education/etc/initramfs-tools/hooks/caramos-freeze");
    let hook_txt = fs::read_to_string(&hook).unwrap();
    assert!(hook_txt.contains("manual_add_modules overlay"));
    assert!(hook_txt.contains("manual_add_modules loop"));
    assert!(hook_txt.contains("manual_add_modules ext4"));
    assert!(hook_txt.contains("losetup"));

    let script = root.join(
        "config/includes.edition/education/etc/initramfs-tools/scripts/init-bottom/caramos-freeze",
    );
    let script_txt = fs::read_to_string(&script).unwrap();
    for needle in [
        "boot=live|caramos.freeze=off",
        "thaw-once",
        "MODE=frozen",
        "\"$BACKEND\" = \"disk\"",
        "mount -t overlay overlay",
        "caramos-freeze-tmpfs",
        "CARAMOS_SCRATCH",
        "scratch.img",
        "losetup",
        "/run/caramos-freeze-lower",
    ] {
        assert!(
            script_txt.contains(needle),
            "init-bottom thiếu '{}'",
            needle
        );
    }
    assert!(
        !script_txt.contains("${rootmnt}/run/caramos-freeze-lower"),
        "init-bottom không được mount dưới ${{rootmnt}}/run (bị /init move /run che mất)"
    );

    let xfwm_xml = fs::read_to_string(root.join(
        "config/includes.edition/education/etc/xdg/caramos-xfce/xfce4/xfconf/xfce-perchannel-xml/xfwm4.xml",
    ))
    .unwrap();
    assert!(xfwm_xml.contains("vblank_mode\" type=\"string\" value=\"xpresent\""));

    let docklike =
        fs::read_to_string(root.join(
            "config/includes.edition/education/etc/xdg/caramos-xfce/xfce4/panel/docklike-2.rc",
        ))
        .unwrap();
    assert!(docklike.contains("showPreviews=false"));
    assert!(docklike.contains("caramos-settings.desktop"));
    assert!(!docklike.contains("veyon-master.desktop"));

    let xfce_desktop = fs::read_to_string(root.join(
        "config/includes.edition/education/etc/xdg/caramos-xfce/xfce4/xfconf/xfce-perchannel-xml/xfce4-desktop.xml",
    ))
    .unwrap();
    for mon in [
        "monitor0",
        "monitorVirtual-1",
        "monitoreDP-1",
        "monitorHDMI-1",
    ] {
        assert!(
            xfce_desktop.contains(mon),
            "xfce4-desktop.xml thiếu cấu hình hình nền cho {}",
            mon
        );
    }

    for css_rel in [
        "config/includes.edition/education/usr/share/caramos/xfce/panel-islands.css",
        "config/includes.edition/education/usr/share/caramos/xfce/panel-islands-dark.css",
    ] {
        let css = fs::read_to_string(root.join(css_rel)).unwrap();
        assert!(
            css.contains("background-color: transparent;"),
            "{} thiếu nền trong suốt cho XfdesktopIconView",
            css_rel
        );
    }

    let gnome_css = fs::read_to_string(
        root.join("config/includes.edition/desktop/usr/share/gnome-shell/extensions/caramos-shell@caramos/stylesheet.css"),
    )
    .unwrap();
    assert!(gnome_css.contains("caramos-panel-vertical"));
    assert!(gnome_css.contains("caramos-panel-fullbar"));
    assert!(gnome_css.contains("caramos-panel-compact"));

    let gnome_js = fs::read_to_string(
        root.join("config/includes.edition/desktop/usr/share/gnome-shell/extensions/caramos-shell@caramos/extension.js"),
    )
    .unwrap();
    assert!(gnome_js.contains("_syncPanelLayoutClasses"));
    assert!(gnome_js.contains("caramos-panel-vertical"));

    for sh_file in [&hook, &script] {
        let out = Command::new("sh")
            .args(["-n", &sh_file.to_string_lossy()])
            .output()
            .unwrap();
        assert!(out.status.success(), "lỗi cú pháp shell: {:?}", sh_file);
    }

    let edu_pkgs = fs::read_to_string(root.join("config/packages/education.txt")).unwrap();
    for pkg in ["dnsmasq-base", "ipxe", "xfce4-panel", "xfwm4"] {
        assert!(
            edu_pkgs.lines().any(|l| l.trim() == pkg),
            "education.txt thiếu gói {}",
            pkg
        );
    }
    // Veyon không cài sẵn trên ISO để tối ưu RAM cho máy yếu (người dùng tự cài 1 chạm qua App Center)
    for opt_pkg in ["veyon-service", "veyon-master", "dbus-x11", "gnome-core"] {
        assert!(
            !edu_pkgs.lines().any(|l| l.trim() == opt_pkg),
            "education.txt không nên cài sẵn gói {}",
            opt_pkg
        );
    }

    let freeze_bin = env!("CARGO_BIN_EXE_caramos-freeze");
    let help = Command::new(freeze_bin).arg("--help").output().unwrap();
    assert!(help.status.success());
}

#[test]
fn redacts_40_student_machine_logs_safely() {
    for idx in 1..=40 {
        let user = format!("hocsinh{:02}", idx);
        let host = format!("phongmay-{:02}", idx);
        let raw = format!(
            "Error on {u}@{h}: failed reading /home/{u}/Documents/bai_thi.docx token=ghp_secret1234567890",
            u = user,
            h = host
        );
        let home = format!("/home/{}", user);
        let safe = redact_sensitive_log_with(&raw, Some(&home), Some(&user), Some(&host));
        assert!(!safe.contains(&user), "lộ tên học sinh {}", user);
        assert!(!safe.contains(&host), "lộ hostname {}", host);
    }
}
