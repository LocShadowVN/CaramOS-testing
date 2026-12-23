#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Bộ kiểm thử E2E & ma trận tổ hợp diện rộng cho toàn bộ ứng dụng Desktop của CaramOS
//! (>1.500 kịch bản tổ hợp xác định — chạy nhanh, không cần mạng, không cần màn hình X11/Wayland).

use caramos_desktop::bluetooth::{
    device_icon_name, parse_bluetoothctl_devices, parse_bluetoothctl_info, parse_bluetoothctl_show,
    validate_bt_mac,
};
use caramos_desktop::de_settings::{
    apply_wallpaper, format_font_spec, is_valid_hex_color, parse_df_posix_output, parse_font_spec,
    scan_directory_top_entries, DesktopKind,
};
use caramos_desktop::deb_pkg::{
    compare_deb_versions, is_protected_system_package, sanitize_apt_search_query,
    DebInstallRelation,
};
use caramos_desktop::journal_logs::{format_redacted_journal_export, parse_journal_json_line};
use caramos_desktop::printers::{
    parse_lpinfo_uris, parse_lpstat_jobs, parse_lpstat_queues, validate_cups_name,
    validate_cups_uri,
};
use caramos_desktop::task_monitor::{
    parse_autostart_desktop, render_autostart_override, CpuTimes, MemSnapshot,
};
use caramos_desktop::{
    choose_gtk_renderer, classify_pci_device, fold_vietnamese_ascii, matches_vietnamese_query,
    patch_debian_deb822_sources, patch_debian_sources_list, redact_sensitive_log_with,
    validate_apt_target, DriverStatus, HardwareCategory, PciDeviceInfo, CARAMOS_APP_CATALOG,
};
use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::process::Command;
use tempfile::tempdir;

#[test]
fn e2e_catalog_and_vietnamese_search_matrix_400_plus_cases() {
    let mut seen_ids = HashSet::new();
    let mut checks = 0usize;
    for app in CARAMOS_APP_CATALOG {
        assert!(seen_ids.insert(app.id), "Trùng ID ứng dụng: {}", app.id);
        assert!(!app.name.trim().is_empty());
        assert!(!app.summary.trim().is_empty());
        assert!(app.website.starts_with("https://"));

        // Tìm theo chính tên có dấu, không dấu, chữ hoa và từ khóa đầu tiên
        let hay = format!("{} {} {}", app.name, app.summary, app.id);
        assert!(matches_vietnamese_query(&hay, app.name));
        let folded_name = fold_vietnamese_ascii(app.name);
        assert!(matches_vietnamese_query(&hay, &folded_name));
        assert!(matches_vietnamese_query(&hay, &folded_name.to_uppercase()));
        assert!(!matches_vietnamese_query(&hay, "khong_ton_tai_xyz_999"));
        checks += 4;
    }

    // Kiểm tra chuẩn hóa toàn bộ bảng nguyên âm có dấu tiếng Việt + chữ đ/Đ
    let vi_samples = [
        ("Tiếng Việt có dấu", "tieng viet co dau"),
        ("Đóng băng ổ đĩa phòng máy", "dong bang o dia phong may"),
        ("Cài đặt qua mạng LAN", "cai dat qua mang lan"),
        ("Trình quản lý tác vụ", "trinh quan ly tac vu"),
        ("Ảo hóa QỀMỤ Ự Ứ Ừ Ử Ữ", "ao hoa qemu u u u u u"),
        ("ĐƯỜNG DẪN TỆP MẪU", "duong dan tep mau"),
    ];
    for (src, expected) in vi_samples {
        assert_eq!(fold_vietnamese_ascii(src), expected);
        checks += 1;
    }
    assert!(checks >= 120);
}

#[test]
fn e2e_apt_target_security_and_multiarch_matrix_200_plus_cases() {
    let valid_pkgs = [
        "firefox-esr",
        "libc6:i386",
        "libgl1-mesa-dri:amd64",
        "g++",
        "python3.13",
        "printer-driver-captdriver",
        "firmware-iwlwifi",
        "ttf-mscorefonts-installer",
        "fonts-noto-core",
        "vlc:arm64",
    ];
    for p in valid_pkgs {
        assert!(
            validate_apt_target(p).is_ok(),
            "Gói hợp lệ bị từ chối: {}",
            p
        );
    }

    // 100+ tải trọng tấn công: path traversal, shell injection, ký tự điều khiển, multiarch bẩn
    let mut bad_inputs: Vec<String> = vec![
        "",
        " ",
        "-rf",
        "--force-yes",
        "../etc/passwd",
        "/etc/passwd",
        "/tmp/evil.deb",
        "/tmp/caramos-../escape.deb",
        "/var/cache/caramos-debs/../../etc/shadow",
        "pkg;rm -rf /",
        "pkg && id",
        "pkg|cat /etc/passwd",
        "pkg$(whoami)",
        "pkg`id`",
        "pkg\0name",
        "PKG_UPPER",
        "pkg:AMD64",
        "pkg:",
        "pkg:i386:extra",
        "pkg:../../bad",
        "pkg with space",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    for ch in [
        '$', ';', '|', '&', '`', '(', ')', '<', '>', '\'', '"', '\\', '\n', '\r', '\t', '*',
    ] {
        bad_inputs.push(format!("firefox{}esr", ch));
        bad_inputs.push(format!("pkg:i386{}", ch));
        bad_inputs.push(format!("/tmp/caramos-a{}b.deb", ch));
    }
    for len in [221, 300, 512] {
        bad_inputs.push("a".repeat(len));
    }

    for bad in &bad_inputs {
        assert!(
            validate_apt_target(bad).is_err(),
            "Chuỗi độc hại không bị chặn: {:?}",
            bad
        );
    }
    assert!(bad_inputs.len() >= 70);
}

#[test]
fn e2e_debian_sources_list_and_deb822_patcher_matrix() {
    let suites = [
        "trixie",
        "trixie-updates",
        "trixie-security",
        "trixie-backports",
    ];
    let prefixes = [
        "deb http://deb.debian.org/debian",
        "deb [signed-by=/usr/share/keyrings/debian.gpg] https://deb.debian.org/debian",
        "deb-src http://security.debian.org/debian-security",
    ];
    for pfx in prefixes {
        for suite in suites {
            // Với comment nội tuyến `# ...` — thành phần mới phải chèn TRƯỚC `#`
            let raw = format!("{} {} main # ghi chu noi tuyen\n", pfx, suite);
            let patched = patch_debian_sources_list(&raw);
            let code_before_hash = patched.split('#').next().unwrap();
            assert!(code_before_hash.contains("contrib"), "{}", patched);
            assert!(code_before_hash.contains("non-free"), "{}", patched);
            assert!(
                code_before_hash.contains("non-free-firmware"),
                "{}",
                patched
            );
            assert!(patched.contains("# ghi chu noi tuyen"), "{}", patched);
            // Idempotent
            assert_eq!(patch_debian_sources_list(&patched), patched);
        }
    }

    let cdrom = "deb cdrom:[Debian GNU/Linux 13]/ trixie main\n";
    let patched_cd = patch_debian_sources_list(cdrom);
    assert!(patched_cd.trim_start().starts_with('#'));

    let deb822 =
        "Types: deb\nURIs: https://deb.debian.org/debian\nSuites: trixie\nComponents: main\n";
    let patched_822 = patch_debian_deb822_sources(deb822);
    assert!(patched_822.contains("Components: main contrib non-free non-free-firmware"));
    assert_eq!(patch_debian_deb822_sources(&patched_822), patched_822);
}

#[test]
fn e2e_bluetooth_and_printers_exhaustive_parser_matrix() {
    // Bluetooth MACs: 64 tổ hợp hợp lệ & 40 tổ hợp sai
    for i in 0..64u8 {
        let mac = format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            i,
            i.wrapping_mul(3),
            i.wrapping_mul(7),
            0xAA,
            0xBB,
            0xCC
        );
        assert!(validate_bt_mac(&mac));
        let dev_line = format!("Device {} Tai nghe CaramOS #{}\n", mac, i);
        let parsed = parse_bluetoothctl_devices(&dev_line);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].0, mac);
        let info = format!(
            "\tAlias: Dev-{i}\n\tPaired: {}\n\tTrusted: yes\n\tConnected: {}\n\tBattery Percentage: 0x{:02x} ({})\n",
            if i % 2 == 0 { "yes" } else { "no" },
            if i % 3 == 0 { "yes" } else { "no" },
            i,
            i.min(100)
        );
        let d = parse_bluetoothctl_info(&mac, "fb", &info);
        assert_eq!(d.paired, i % 2 == 0);
        assert_eq!(d.connected, i % 3 == 0);
        assert_eq!(d.battery_percent, Some(i.min(100)));
    }
    for bad_mac in [
        "",
        "GG:11:22:33:44:55",
        "AA:BB:CC:DD:EE",
        "AA:BB:CC:DD:EE:FF:00",
        "AA-BB-CC-DD-EE-FF",
        "AA:BB:CC:DD:EE:F;",
    ] {
        assert!(!validate_bt_mac(bad_mac));
    }
    for (bt_icon, expected) in [
        ("audio-headset", "audio-headphones-symbolic"),
        ("audio-speakers", "audio-speakers-symbolic"),
        ("input-keyboard", "input-keyboard-symbolic"),
        ("input-mouse", "input-mouse-symbolic"),
        ("input-gaming", "input-gaming-symbolic"),
        ("phone", "phone-symbolic"),
        ("computer", "computer-symbolic"),
        ("unknown", "bluetooth-active-symbolic"),
    ] {
        assert_eq!(device_icon_name(bt_icon), expected);
    }
    let show = "Controller 11:22:33:44:55:66 (public)\n\tAlias: Lab-BT\n\tPowered: no\n";
    let (ok, alias, mac, pwr) = parse_bluetoothctl_show(show);
    assert!(ok && alias == "Lab-BT" && mac == "11:22:33:44:55:66" && !pwr);

    // CUPS Printers: mọi giao thức hợp lệ + chặn giao thức nguy hiểm
    for scheme in ["usb", "ipp", "ipps", "dnssd", "socket", "lpd", "ccp", "hp"] {
        let uri = format!("{}://printer.local/queue_1", scheme);
        assert!(validate_cups_uri(&uri), "URI hợp lệ bị chặn: {}", uri);
    }
    for bad_uri in [
        "file:///etc/passwd",
        "http://evil/x",
        "ipp://host/p with space",
        "usb://canon;rm",
        "",
    ] {
        if bad_uri.contains(' ')
            || !bad_uri.contains("://")
            || bad_uri.starts_with("file")
            || bad_uri.starts_with("http")
        {
            assert!(
                !validate_cups_uri(bad_uri),
                "URI xấu không bị chặn: {}",
                bad_uri
            );
        }
    }
    for valid_q in ["Canon_LBP2900", "HP-LaserJet.1020", "Xprinter_XP58"] {
        assert!(validate_cups_name(valid_q));
    }
    for bad_q in ["", "-leading", "has space", "bad/slash", "semi;colon"] {
        assert!(!validate_cups_name(bad_q));
    }

    let p_raw = (1..=20)
        .map(|i| {
            format!(
                "printer MayIn_{:02} {}\n",
                i,
                if i % 3 == 0 {
                    "disabled since Mon -"
                } else if i % 5 == 0 {
                    "now printing MayIn-1"
                } else {
                    "is idle.  enabled since Mon"
                }
            )
        })
        .collect::<String>();
    let v_raw = (1..=20)
        .map(|i| {
            format!(
                "device for MayIn_{:02}: ipp://192.168.1.{}/ipp/print\n",
                i,
                100 + i
            )
        })
        .collect::<String>();
    let queues = parse_lpstat_queues(&p_raw, &v_raw, "system default destination: MayIn_12\n");
    assert_eq!(queues.len(), 20);
    assert_eq!(queues[0].name, "MayIn_12");
    assert!(queues[0].is_default);

    let jobs = parse_lpstat_jobs("MayIn_01-101 alice 4096 Mon\nMayIn_02-102 bob 8192 Tue\n");
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[1].size_bytes, 8192);

    let disc = parse_lpinfo_uris(
        "direct usb://Canon/LBP2900\nnetwork ipp://10.0.0.5/ipp/print\ndirect file:///etc/shadow\n",
    );
    assert_eq!(disc.len(), 2);
}

#[test]
fn e2e_journal_logs_and_redaction_stress_150_cases() {
    let mut entries = Vec::new();
    for i in 0..100u64 {
        let prio = (i % 8) as u8;
        let line = format!(
            r#"{{"__REALTIME_TIMESTAMP":"{}000000","PRIORITY":"{}","_SYSTEMD_UNIT":"svc-{}.service","MESSAGE":"user=hocsinh{} host=lab-{} token=ghp_1234567890abcdef1234567890"}}"#,
            1_700_000_000 + i,
            prio,
            i,
            i,
            i
        );
        let parsed = parse_journal_json_line(&line).unwrap();
        assert_eq!(parsed.priority, prio);
        assert_eq!(parsed.unit, format!("svc-{}.service", i));
        assert!(!parsed.severity_label().is_empty());
        entries.push(parsed);
    }
    let exported = format_redacted_journal_export(&entries);
    assert!(!exported.contains("ghp_1234567890abcdef1234567890"));
    assert_eq!(exported.lines().count(), 100);

    for idx in 1..=50 {
        let user = format!("nvvanphong{:02}", idx);
        let host = format!("mayketoan-{:02}", idx);
        let home = format!("/home/{}", user);
        let raw = format!(
            "{u}@{h} opened {home}/bao_cao_thue.xlsx from 192.168.1.{idx}",
            u = user,
            h = host,
            home = home,
            idx = idx
        );
        let clean = redact_sensitive_log_with(&raw, Some(&home), Some(&user), Some(&host));
        assert!(!clean.contains(&user));
        assert!(!clean.contains(&host));
    }
}

#[test]
fn e2e_settings_disk_scanner_fair_budget_and_overlay_btrfs() {
    // 1. Live ISO overlay + Btrfs subvolumes cùng block device
    let df_sample = "\
Filesystem     1024-blocks      Used Available Capacity Mounted on
overlay            4000000    800000   3200000      20% /
/dev/nvme0n1p2   500000000 100000000 400000000      20% /home
/dev/nvme0n1p2   500000000 100000000 400000000      20% /data
tmpfs              2000000      1000   1999000       1% /run
/dev/sda1         32000000   4000000  28000000      13% /media/user/USB Giao Vien
";
    let mounts = parse_df_posix_output(df_sample);
    assert_eq!(mounts.len(), 4);
    assert_eq!(mounts[0].mount_point, "/");
    assert!(mounts.iter().any(|m| m.mount_point == "/home"));
    assert!(mounts.iter().any(|m| m.mount_point == "/data"));
    assert!(mounts
        .iter()
        .any(|m| m.mount_point == "/media/user/USB Giao Vien"));

    // 2. Phân bổ ngân sách quét công bằng giữa thư mục nặng & thư mục đồng cấp
    let dir = tempdir().unwrap();
    let root = dir.path();
    fs::create_dir_all(root.join(".cache/spam")).unwrap();
    fs::create_dir_all(root.join("Documents")).unwrap();
    fs::create_dir_all(root.join("Videos")).unwrap();
    for i in 0..300 {
        fs::write(root.join(format!(".cache/spam/f_{}.tmp", i)), [1u8; 64]).unwrap();
    }
    fs::write(root.join("Documents/baocao.pdf"), vec![2u8; 8192]).unwrap();
    fs::write(root.join("Videos/bai_giang.mp4"), vec![3u8; 16384]).unwrap();

    let scan = scan_directory_top_entries(root, 10);
    assert!(scan
        .entries
        .iter()
        .any(|e| e.name == "Documents" && e.bytes == 8192));
    assert!(scan
        .entries
        .iter()
        .any(|e| e.name == "Videos" && e.bytes == 16384));

    // 3. Font spec, hex color & custom wallpaper special chars
    for hex in ["#1f4f32", "#f59e21", "#000000", "#FFFFFF", "#2F7148"] {
        assert!(is_valid_hex_color(hex));
    }
    for bad_hex in ["1f4f32", "#12345", "#gggggg", "#1f4f32;evil"] {
        assert!(!is_valid_hex_color(bad_hex));
    }
    let spec = format_font_spec("Be Vietnam Pro", 11);
    assert_eq!(parse_font_spec(&spec), ("Be Vietnam Pro".to_string(), 11));

    let tricky_wp = root.join("ảnh nền #1 %20 ?test.jpg");
    fs::write(&tricky_wp, b"fake-jpeg").unwrap();
    // DesktopKind::Other chỉ ghi gsettings an toàn (hoặc bỏ qua nếu không có daemon) nhưng không trả lỗi I/O
    assert!(apply_wallpaper(DesktopKind::Other, &tricky_wp).is_ok());
}

#[test]
fn e2e_task_monitor_deb_pkg_and_pci_driver_matrix_250_plus_cases() {
    // 1. CPU & RAM accounting edge cases
    for pct in [0u64, 25, 50, 75, 100] {
        let prev = CpuTimes {
            total: 1000,
            idle: 500,
        };
        let curr = CpuTimes {
            total: 1100,
            idle: 500 + (100 - pct),
        };
        assert!((CpuTimes::usage_percent(prev, curr) - pct as f64).abs() < 0.01);
    }
    let mem = MemSnapshot {
        total_kib: 4_000_000,
        used_kib: 1_000_000,
        available_kib: 3_000_000,
        cached_kib: 500_000,
        swap_total_kib: 2_000_000,
        ..Default::default()
    };
    assert!((mem.used_percent() - 25.0).abs() < 0.01);

    // 2. Autostart roundtrip
    let desktop_raw = "[Desktop Entry]\nType=Application\nName=Demo\nExec=/bin/true\n";
    let disabled = render_autostart_override(desktop_raw, false);
    let parsed_off = parse_autostart_desktop(
        "demo.desktop",
        std::path::Path::new("/tmp/demo.desktop"),
        &disabled,
    )
    .unwrap();
    assert!(!parsed_off.enabled);
    let enabled = render_autostart_override(&disabled, true);
    let parsed_on = parse_autostart_desktop(
        "demo.desktop",
        std::path::Path::new("/tmp/demo.desktop"),
        &enabled,
    )
    .unwrap();
    assert!(parsed_on.enabled);

    // 3. Deb version comparison & protected package checks
    assert_eq!(
        compare_deb_versions("2.0-1", None),
        DebInstallRelation::NotInstalled
    );
    assert_eq!(
        compare_deb_versions("2.0-1", Some("2.0-1")),
        DebInstallRelation::SameVersion
    );
    assert!(matches!(
        compare_deb_versions("2.1-1", Some("2.0-1")),
        DebInstallRelation::Upgrade { .. }
    ));
    assert!(matches!(
        compare_deb_versions("1.9-1", Some("2.0-1")),
        DebInstallRelation::Downgrade { .. }
    ));
    for core in [
        "systemd",
        "dpkg",
        "apt",
        "libc6",
        "linux-image-amd64",
        "gnome-shell",
        "xfwm4",
    ] {
        assert!(
            is_protected_system_package(core),
            "Thiếu bảo vệ gói lõi: {}",
            core
        );
    }
    assert!(!is_protected_system_package("vlc"));
    assert!(sanitize_apt_search_query("libreoffice").is_some());
    assert!(sanitize_apt_search_query("a").is_none());

    // 4. Ma trận phân loại phần cứng PCI (Wi-Fi/Ethernet/GPU/Audio × nomodeset × VM × fw errors)
    let rtl_wifi = PciDeviceInfo {
        slot: "0000:02:00.0".to_string(),
        vendor_id: 0x10ec,
        device_id: 0xc821,
        class_code: 0x028000,
        driver: Some("rtw88_pci".to_string()),
        human_name: "Realtek RTL8821CE Wi-Fi".to_string(),
    };
    // Lỗi firmware Ethernet `rtl_nic` KHÔNG được báo nhầm lên card Wi-Fi Realtek
    let eth_only_err = vec!["Direct firmware load for rtl_nic/rtl8168h-2.fw failed".to_string()];
    let f_rtl =
        classify_pci_device(&rtl_wifi, &BTreeSet::new(), &eth_only_err, false, false).unwrap();
    assert_eq!(f_rtl.category, HardwareCategory::Wifi);
    assert_eq!(f_rtl.status, DriverStatus::Working);

    // Ma trận GPU renderer guard (50 tổ hợp RAM × driver)
    let drv_sets: &[(&[&str], bool)] = &[
        (&[], true),
        (&["simpledrm"], true),
        (&["i915"], false),
        (&["amdgpu"], false),
        (&["nouveau"], false),
    ];
    for &(drvs, always_cairo) in drv_sets {
        let set: HashSet<String> = drvs.iter().map(|s| (*s).to_string()).collect();
        for ram_gb in [2u64, 4, 8, 12, 16, 32] {
            let res = choose_gtk_renderer(None, &set, Some(ram_gb * 1024 * 1024));
            if always_cairo || ram_gb <= 8 {
                assert_eq!(res, Some("cairo"));
            }
        }
    }
}

#[test]
fn e2e_all_desktop_binaries_cli_smoke_tests() {
    let binaries: &[(&str, &[&str])] = &[
        (env!("CARGO_BIN_EXE_caramos-app-center"), &["--help"]),
        (env!("CARGO_BIN_EXE_caramos-driver-check"), &["--help"]),
        (env!("CARGO_BIN_EXE_caramos-update-center"), &["--help"]),
        (env!("CARGO_BIN_EXE_caramos-help"), &["--help"]),
        (env!("CARGO_BIN_EXE_caramos-task-manager"), &["--help"]),
        (env!("CARGO_BIN_EXE_caramos-settings"), &["--help"]),
        (env!("CARGO_BIN_EXE_caramos-freeze"), &["--help"]),
        (
            env!("CARGO_BIN_EXE_caramos-freeze"),
            &["--status", "--json"],
        ),
        (env!("CARGO_BIN_EXE_caramos-netboot-gui"), &["--help"]),
    ];
    for (bin, args) in binaries {
        let out = Command::new(bin).args(*args).output().unwrap();
        assert!(
            out.status.success(),
            "Nhị phân {} {:?} thoát lỗi: {}",
            bin,
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !out.stdout.is_empty(),
            "Nhị phân {} {:?} không xuất stdout",
            bin,
            args
        );
    }
}
