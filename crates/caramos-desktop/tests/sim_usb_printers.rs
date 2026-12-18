#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::too_many_arguments
)]

//! Bộ kiểm thử giả lập máy in USB (không cần phần cứng thật):
//! - Giả lập cây `/sys/bus/usb/devices` & `/sys/class/usbmisc/lp*`
//! - Kiểm tra đủ 25 mã Canon CAPT (5 `captdriver` + 20 `v2.71`), HP/Brother/Epson/Samsung/Pantum/USB-Parallel
//! - Kiểm tra cắm song song 2 máy cùng model khác serial (không gộp nhầm hàng đợi CUPS)
//! - Kiểm tra đồng bộ USB ID 5 chiều giữa Rust, udev rules, usb-quirks, debian/control và setup-printers.

use caramos_desktop::{
    canon_capt_model_info, cups_queue_matches_usb_printer, detect_usb_peripherals_in,
    format_usb_device_label, is_usb_bluetooth_triplet, is_usb_printer_device,
    recommend_usb_printer_packages, usb_printer_vendor_name, CanonCaptAction, DriverStatus,
    HardwareCategory, UsbScanEnv, CANON_CAPT_ALL_PIDS,
};
use std::collections::{BTreeSet, HashSet};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn write_usb_dev(
    usb_dir: &Path,
    slot: &str,
    vid: &str,
    pid: &str,
    dev_class: &str,
    mfg: Option<&str>,
    prod: Option<&str>,
    serial: Option<&str>,
    ifaces: &[(&str, &str, &str, &str)],
) -> PathBuf {
    let dir = usb_dir.join(slot);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("idVendor"), format!("{}\n", vid)).unwrap();
    fs::write(dir.join("idProduct"), format!("{}\n", pid)).unwrap();
    fs::write(dir.join("bDeviceClass"), format!("{}\n", dev_class)).unwrap();
    if let Some(m) = mfg {
        fs::write(dir.join("manufacturer"), format!("{}\n", m)).unwrap();
    }
    if let Some(p) = prod {
        fs::write(dir.join("product"), format!("{}\n", p)).unwrap();
    }
    if let Some(s) = serial {
        fs::write(dir.join("serial"), format!("{}\n", s)).unwrap();
    }
    for (suffix, ic, isub, iproto) in ifaces {
        let idir = dir.join(format!("{}:{}", slot, suffix));
        fs::create_dir_all(&idir).unwrap();
        fs::write(idir.join("bInterfaceClass"), format!("{}\n", ic)).unwrap();
        fs::write(idir.join("bInterfaceSubClass"), format!("{}\n", isub)).unwrap();
        fs::write(idir.join("bInterfaceProtocol"), format!("{}\n", iproto)).unwrap();
    }
    dir
}

#[test]
fn simulates_all_25_canon_capt_printers_missing_and_ready() {
    assert_eq!(CANON_CAPT_ALL_PIDS.len(), 25);
    let mut open_count = 0usize;
    let mut official_count = 0usize;

    for pid in CANON_CAPT_ALL_PIDS {
        let upper = pid.to_ascii_uppercase();
        let (model, is_open) = canon_capt_model_info(&upper).expect("phải nhận cả hex hoa");
        assert!(model.contains("Canon"));
        if is_open {
            open_count += 1;
        } else {
            official_count += 1;
        }

        let tmp = tempdir().unwrap();
        let usb = tmp.path().join("usb");
        let misc = tmp.path().join("usbmisc");
        fs::create_dir_all(&usb).unwrap();
        fs::create_dir_all(&misc).unwrap();
        write_usb_dev(
            &usb,
            "1-1",
            "04a9",
            pid,
            "00",
            Some("Canon"),
            Some(model),
            Some("SER0001"),
            &[("1.0", "07", "01", "02")],
        );

        let empty_debs = HashSet::new();
        let cached = "/var/cache/caramos-debs/printer-driver-captdriver_0.2.1_amd64.deb";
        let env_missing = UsbScanEnv {
            sys_usb_dir: &usb,
            sys_usbmisc_dir: &misc,
            cups_queues: &[],
            has_rastertocapt: false,
            has_ccpd: false,
            has_cupsd: true,
            has_hci_bluetooth: false,
            has_video_dev: false,
            cached_captdriver_deb: Some(cached),
        };
        let findings = detect_usb_peripherals_in(&env_missing, &empty_debs, &[]);
        assert_eq!(findings.len(), 1, "PID {} phải trả về đúng 1 finding", pid);
        assert_eq!(findings[0].category, HardwareCategory::Printer);
        assert_eq!(findings[0].status, DriverStatus::MissingDriver);
        if is_open {
            assert_eq!(
                findings[0].canon_capt_action,
                CanonCaptAction::OpenSourceCaptdriver
            );
            assert_eq!(findings[0].recommended_packages, vec![cached.to_string()]);
        } else {
            assert_eq!(
                findings[0].canon_capt_action,
                CanonCaptAction::OfficialCanonV271
            );
        }

        let mut env_ready = env_missing.clone();
        env_ready.has_rastertocapt = is_open;
        env_ready.has_ccpd = !is_open;
        let ready_findings = detect_usb_peripherals_in(&env_ready, &empty_debs, &[]);
        assert_eq!(ready_findings[0].status, DriverStatus::Working);
        assert_eq!(ready_findings[0].canon_capt_action, CanonCaptAction::None);
    }

    assert_eq!(open_count, 5);
    assert_eq!(official_count, 20);
}

#[test]
fn simulates_popular_vietnam_usb_printers_and_missing_cups() {
    let tmp = tempdir().unwrap();
    let usb = tmp.path().join("usb");
    let misc = tmp.path().join("usbmisc");
    fs::create_dir_all(&usb).unwrap();
    fs::create_dir_all(&misc).unwrap();

    let fleet = [
        ("1-1", "03f0", "2b17", "HP", "HP LaserJet 1020", "HP1020A"),
        (
            "1-2",
            "03f0",
            "052a",
            "HP",
            "HP LaserJet Pro P1102",
            "HPP1102",
        ),
        ("1-3", "04f9", "0042", "Brother", "HL-2240D", "BR2240A"),
        ("1-4", "04b8", "1142", "Epson", "L3110 Series", "EP3110A"),
        ("1-5", "04e8", "330f", "Samsung", "ML-2165", "SM2165A"),
        ("1-6", "232b", "5811", "Pantum", "P2500W", "PT2500A"),
        (
            "1-7",
            "067b",
            "2305",
            "Prolific",
            "IEEE-1284 Controller",
            "PL2305A",
        ),
        ("1-8", "04a9", "176c", "Canon", "MG2570S", "CN2570A"),
    ];
    for (slot, vid, pid, mfg, prod, ser) in fleet {
        write_usb_dev(
            &usb,
            slot,
            vid,
            pid,
            "00",
            Some(mfg),
            Some(prod),
            Some(ser),
            &[("1.0", "07", "01", "02")],
        );
    }

    let env = UsbScanEnv {
        sys_usb_dir: &usb,
        sys_usbmisc_dir: &misc,
        cups_queues: &[],
        has_rastertocapt: false,
        has_ccpd: false,
        has_cupsd: false,
        has_hci_bluetooth: false,
        has_video_dev: false,
        cached_captdriver_deb: None,
    };
    let findings = detect_usb_peripherals_in(&env, &HashSet::new(), &[]);
    assert_eq!(findings.len(), fleet.len());
    for f in &findings {
        assert_eq!(f.category, HardwareCategory::Printer);
        assert_eq!(f.status, DriverStatus::MissingDriver);
        assert_eq!(
            f.recommended_packages.first().map(String::as_str),
            Some("cups"),
            "khi thiếu cupsd phải đưa `cups` lên đầu cho {}",
            f.device_name
        );
    }

    let mut all_debs: HashSet<String> = [
        "cups",
        "printer-driver-hpcups",
        "printer-driver-foo2zjs",
        "printer-driver-brlaser",
        "printer-driver-gutenprint",
        "printer-driver-escpr",
        "printer-driver-splix",
        "foomatic-db-compressed-ppds",
    ]
    .into_iter()
    .map(ToString::to_string)
    .collect();
    let ready = detect_usb_peripherals_in(&env, &all_debs, &[]);
    assert!(ready.iter().all(|f| f.status == DriverStatus::Working));

    all_debs.remove("printer-driver-foo2zjs");
    let (_, missing_p1102) =
        recommend_usb_printer_packages("03F0", "HP LaserJet Pro P1102", &all_debs);
    assert_eq!(missing_p1102, vec!["printer-driver-foo2zjs".to_string()]);
    let (_, missing_m402) =
        recommend_usb_printer_packages("03F0", "HP LaserJet Pro M402dn", &all_debs);
    assert!(missing_m402.is_empty());
}

#[test]
fn distinguishes_two_identical_printers_with_different_serials() {
    let tmp = tempdir().unwrap();
    let usb = tmp.path().join("usb");
    let misc = tmp.path().join("usbmisc");
    fs::create_dir_all(&usb).unwrap();
    fs::create_dir_all(&misc).unwrap();

    write_usb_dev(
        &usb,
        "1-1",
        "04a9",
        "2676",
        "00",
        Some("Canon"),
        Some("LBP2900"),
        Some("ROOM101A"),
        &[("1.0", "07", "01", "02")],
    );
    write_usb_dev(
        &usb,
        "1-2",
        "04a9",
        "2676",
        "00",
        Some("Canon"),
        Some("LBP2900"),
        Some("ROOM102B"),
        &[("1.0", "07", "01", "02")],
    );

    let env = UsbScanEnv {
        sys_usb_dir: &usb,
        sys_usbmisc_dir: &misc,
        cups_queues: &[],
        has_rastertocapt: true,
        has_ccpd: false,
        has_cupsd: true,
        has_hci_bluetooth: false,
        has_video_dev: false,
        cached_captdriver_deb: None,
    };
    let findings = detect_usb_peripherals_in(&env, &HashSet::new(), &[]);
    assert_eq!(
        findings.len(),
        2,
        "2 máy LBP2900 khác serial phải hiện đủ 2"
    );

    let queues = vec![
        "device for Canon_Room101: usb://Canon/LBP2900?serial=ROOM101A".to_string(),
        "device for Canon_LBP3300: ccp://localhost:59687".to_string(),
    ];
    assert!(cups_queue_matches_usb_printer(
        &queues,
        "04a9",
        Some("ROOM101A"),
        "Canon LBP2900"
    ));
    assert!(
        !cups_queue_matches_usb_printer(&queues, "04a9", Some("ROOM102B"), "Canon LBP2900"),
        "không được khớp nhầm hàng đợi của máy có serial khác"
    );
    assert!(cups_queue_matches_usb_printer(
        &queues,
        "04a9",
        None,
        "Canon LBP3300"
    ));
}

#[cfg(unix)]
#[test]
fn discovers_usbmisc_lp_fallback_and_separates_non_printer_usb() {
    let tmp = tempdir().unwrap();
    let usb = tmp.path().join("usb");
    let misc = tmp.path().join("usbmisc");
    fs::create_dir_all(&usb).unwrap();
    fs::create_dir_all(&misc).unwrap();

    // Máy in chỉ lộ qua /sys/class/usbmisc/lp0/device (thiếu class 07)
    let lp_dev = write_usb_dev(
        &usb,
        "2-1",
        "04f9",
        "0051",
        "00",
        Some("Brother"),
        Some("HL-L2321D"),
        Some("BRL2321"),
        &[("1.0", "ff", "00", "00")],
    );
    let lp0 = misc.join("lp0");
    fs::create_dir_all(&lp0).unwrap();
    symlink(lp_dev.join("2-1:1.0"), lp0.join("device")).unwrap();

    // Android USB RNDIS tethering (e0/01/03) — không phải máy in, không phải Bluetooth
    write_usb_dev(
        &usb,
        "2-2",
        "18d1",
        "4ee3",
        "00",
        Some("Google"),
        Some("Pixel"),
        Some("PX001"),
        &[("1.0", "e0", "01", "03")],
    );
    // USB flash drive (class 08)
    write_usb_dev(
        &usb,
        "2-3",
        "0781",
        "5581",
        "00",
        Some("SanDisk"),
        Some("Ultra"),
        Some("SD001"),
        &[("1.0", "08", "06", "50")],
    );
    // USB Bluetooth adapter (e0/01/01)
    write_usb_dev(
        &usb,
        "2-4",
        "8087",
        "0029",
        "00",
        Some("Intel"),
        Some("AX200 BT"),
        None,
        &[("1.0", "e0", "01", "01")],
    );
    // USB Webcam UVC (0e)
    write_usb_dev(
        &usb,
        "2-5",
        "046d",
        "0825",
        "00",
        Some("Logitech"),
        Some("C270 HD"),
        None,
        &[("1.0", "0e", "01", "00")],
    );
    // USB Fingerprint reader (Goodix 27c6)
    write_usb_dev(
        &usb,
        "2-6",
        "27c6",
        "538d",
        "00",
        Some("Goodix"),
        Some("FingerPrint"),
        None,
        &[("1.0", "ff", "00", "00")],
    );

    assert!(!is_usb_printer_device("00", &["ff".to_string()]));
    assert!(!is_usb_bluetooth_triplet("e0", "01", "03"));
    assert_eq!(usb_printer_vendor_name("04F9"), Some("Brother"));
    assert_eq!(
        format_usb_device_label("04f9", "0051", Some("Brother"), Some("Brother HL-L2321D")),
        "Brother HL-L2321D"
    );

    let env = UsbScanEnv {
        sys_usb_dir: &usb,
        sys_usbmisc_dir: &misc,
        cups_queues: &[],
        has_rastertocapt: false,
        has_ccpd: false,
        has_cupsd: true,
        has_hci_bluetooth: true,
        has_video_dev: true,
        cached_captdriver_deb: None,
    };
    let findings = detect_usb_peripherals_in(&env, &HashSet::new(), &[]);
    let cats: Vec<HardwareCategory> = findings.iter().map(|f| f.category).collect();
    assert_eq!(
        cats.iter()
            .filter(|c| **c == HardwareCategory::Printer)
            .count(),
        1
    );
    assert_eq!(
        cats.iter()
            .filter(|c| **c == HardwareCategory::Bluetooth)
            .count(),
        1
    );
    assert_eq!(
        cats.iter()
            .filter(|c| **c == HardwareCategory::Webcam)
            .count(),
        1
    );
    assert_eq!(
        cats.iter()
            .filter(|c| **c == HardwareCategory::Fingerprint)
            .count(),
        1
    );
}

fn extract_pipe_pids(content: &str, needle: &str) -> BTreeSet<String> {
    for line in content.lines() {
        if let Some((_, rest)) = line.split_once(needle) {
            if let Some((quoted, _)) = rest.split_once('"') {
                return quoted
                    .split('|')
                    .map(|s| s.trim().to_ascii_lowercase())
                    .filter(|s| s.len() == 4)
                    .collect();
            }
        }
    }
    BTreeSet::new()
}

#[test]
fn canon_capt_usb_ids_match_across_all_five_repo_sources() {
    let root = repo_root();
    let rust_all: BTreeSet<String> = CANON_CAPT_ALL_PIDS
        .iter()
        .map(|s| (*s).to_string())
        .collect();
    let rust_open: BTreeSet<String> = CANON_CAPT_ALL_PIDS
        .iter()
        .filter(|p| canon_capt_model_info(p).is_some_and(|(_, open)| open))
        .map(|s| (*s).to_string())
        .collect();
    let rust_official: BTreeSet<String> = rust_all.difference(&rust_open).cloned().collect();

    let rule71 = fs::read_to_string(
        root.join("config/includes.chroot/usr/lib/udev/rules.d/71-caramos-capt-printers.rules"),
    )
    .unwrap();
    let rule72 = fs::read_to_string(
        root.join("config/includes.chroot/usr/lib/udev/rules.d/72-caramos-canon-capt.rules"),
    )
    .unwrap();
    let quirks = fs::read_to_string(
        root.join("config/includes.chroot/usr/share/cups/usb/caramos-canon-capt.usb-quirks"),
    )
    .unwrap();
    let control =
        fs::read_to_string(root.join("packages/printer-driver-captdriver/debian/control")).unwrap();
    let setup =
        fs::read_to_string(root.join("packages/printer-driver-captdriver/debian/setup-printers"))
            .unwrap();

    let r71_open = extract_pipe_pids(&rule71, "ATTR{idProduct}==\"");
    assert_eq!(r71_open, rust_open, "71-udev open CAPT PIDs lệch Rust");

    let r71_all_line = rule71
        .lines()
        .filter(|l| l.starts_with("ATTR{idProduct}==\""))
        .nth(1)
        .unwrap();
    let r71_all = extract_pipe_pids(r71_all_line, "ATTR{idProduct}==\"");
    assert_eq!(r71_all, rust_all, "71-udev full CAPT PIDs lệch Rust");

    let r72_all = extract_pipe_pids(&rule72, "ATTRS{idProduct}==\"");
    assert_eq!(r72_all, rust_all, "72-udev full CAPT PIDs lệch Rust");

    let quirk_pids: BTreeSet<String> = quirks
        .lines()
        .filter_map(|l| {
            let t = l.trim();
            if t.starts_with("0x04a9 0x") && t.ends_with("blacklist") {
                t.split_whitespace()
                    .nth(1)
                    .and_then(|s| s.strip_prefix("0x"))
                    .map(str::to_ascii_lowercase)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        quirk_pids, rust_official,
        "usb-quirks phải chứa đúng 20 PID chỉ dùng Canon CAPT v2.71"
    );

    let mut modalias_pids = BTreeSet::new();
    for part in control.split("usb:v04A9p").skip(1) {
        if part.len() >= 4 {
            modalias_pids.insert(part[..4].to_ascii_lowercase());
        }
    }
    assert_eq!(
        modalias_pids, rust_open,
        "debian/control XB-Modaliases lệch 5 PID captdriver"
    );

    let setup_pids: BTreeSet<String> = setup
        .lines()
        .find_map(|l| l.strip_prefix("PRODUCTS=\""))
        .and_then(|r| r.strip_suffix('"'))
        .map(|s| s.split_whitespace().map(str::to_ascii_lowercase).collect())
        .unwrap_or_default();
    assert_eq!(
        setup_pids, rust_open,
        "debian/setup-printers PRODUCTS lệch 5 PID captdriver"
    );
}
