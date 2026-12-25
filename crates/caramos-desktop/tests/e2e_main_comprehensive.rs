#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Bộ kiểm thử E2E & Bảo mật diện rộng cho `caramos-desktop` (nhánh `main` v0.1.2-testing.5):
//! - Chuyển mã tiếng Việt `TCVN3` / `VNI-Windows` ↔ `Unicode` (≥ 150 ca kiểm thử)
//! - PKCS#11 Firefox ESR, USB Token CCID & Máy in nhiệt Xprinter/POS (chống dương tính giả STM32)
//! - CaramOS Looks (6 phong cách Sáng/Tối, round-trip `.caramos-look`, từ chối symlink/quá cỡ/hex lỗi)
//! - Windows Data Transfer (lsblk JSON + BitLocker, bỏ qua symlink/junction, magic bytes font, Bookmarks chống XSS)
//! - Bảo mật `validate_apt_target`, `stage_deb_for_pkexec`, `redact_sensitive_log_with` (100+ ca token) & toàn vẹn catalog.

use caramos_desktop::deb_pkg::stage_deb_for_pkexec;
use caramos_desktop::looks::{
    export_look_file, import_look_file, preset_profile, validate_look_profile, LookPresetId,
    LookProfile, PanelEdge,
};
use caramos_desktop::vn_office::{
    convert_text_file_to_unicode, convert_vietnamese_text, detect_vietnamese_encoding,
    discover_firefox_profiles_in, pkcs11_list_has_opensc, tcvn3_to_unicode, unicode_to_tcvn3,
    vni_to_unicode, VnConvertMode, VnEncoding,
};
use caramos_desktop::win_migrate::{
    copy_selected_categories, discover_windows_users_in,
    extract_chromium_bookmarks_to_netscape_html, is_bitlocker_fstype, is_valid_block_device_path,
    is_valid_font_magic, parse_lsblk_json, scan_windows_profile_categories, MigrateCategory,
};
use caramos_desktop::{
    detect_usb_peripherals_in, redact_sensitive_log_with, validate_apt_target, DriverStatus,
    HardwareCategory, InstallSource, UsbScanEnv, CARAMOS_APP_CATALOG,
};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use tempfile::TempDir;

#[cfg(unix)]
use std::os::unix::fs::symlink;

fn make_usb_dev(
    root: &Path,
    name: &str,
    vendor: &str,
    product: &str,
    dev_class: &str,
    iface_class: &str,
    prod_name: &str,
) {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("idVendor"), format!("{}\n", vendor)).unwrap();
    fs::write(dir.join("idProduct"), format!("{}\n", product)).unwrap();
    fs::write(dir.join("bDeviceClass"), format!("{}\n", dev_class)).unwrap();
    fs::write(dir.join("product"), format!("{}\n", prod_name)).unwrap();
    let iface = dir.join(format!("{}:1.0", name));
    fs::create_dir_all(&iface).unwrap();
    fs::write(iface.join("bInterfaceClass"), format!("{}\n", iface_class)).unwrap();
}

#[test]
fn e2e_vn_encoding_tcvn3_vni_150_plus_cases_and_file_security() {
    // 1. Đầy đủ 74 điểm mã TCVN3 -> Unicode (tất cả chữ thường có dấu + đ + 7 chữ hoa cơ sở)
    let tcvn_cases: &[(char, char)] = &[
        ('\u{00A1}', 'Ă'),
        ('\u{00A2}', 'Â'),
        ('\u{00A3}', 'Ê'),
        ('\u{00A4}', 'Ô'),
        ('\u{00A5}', 'Ơ'),
        ('\u{00A6}', 'Ư'),
        ('\u{00A7}', 'Đ'),
        ('\u{00A8}', 'ă'),
        ('\u{00A9}', 'â'),
        ('\u{00AA}', 'ê'),
        ('\u{00AB}', 'ô'),
        ('\u{00AC}', 'ơ'),
        ('\u{00AD}', 'ư'),
        ('\u{00AE}', 'đ'),
        ('\u{00B5}', 'à'),
        ('\u{00B6}', 'ả'),
        ('\u{00B7}', 'ã'),
        ('\u{00B8}', 'á'),
        ('\u{00B9}', 'ạ'),
        ('\u{00BB}', 'ằ'),
        ('\u{00BC}', 'ẳ'),
        ('\u{00BD}', 'ẵ'),
        ('\u{00BE}', 'ắ'),
        ('\u{00C6}', 'ặ'),
        ('\u{00C7}', 'ầ'),
        ('\u{00C8}', 'ẩ'),
        ('\u{00C9}', 'ẫ'),
        ('\u{00CA}', 'ấ'),
        ('\u{00CB}', 'ậ'),
        ('\u{00CC}', 'è'),
        ('\u{00CE}', 'ẻ'),
        ('\u{00CF}', 'ẽ'),
        ('\u{00D0}', 'é'),
        ('\u{00D1}', 'ẹ'),
        ('\u{00D2}', 'ề'),
        ('\u{00D3}', 'ể'),
        ('\u{00D4}', 'ễ'),
        ('\u{00D5}', 'ế'),
        ('\u{00D6}', 'ệ'),
        ('\u{00D7}', 'ì'),
        ('\u{00D8}', 'ỉ'),
        ('\u{00DC}', 'ĩ'),
        ('\u{00DD}', 'í'),
        ('\u{00DE}', 'ị'),
        ('\u{00DF}', 'ò'),
        ('\u{00E1}', 'ỏ'),
        ('\u{00E2}', 'õ'),
        ('\u{00E3}', 'ó'),
        ('\u{00E4}', 'ọ'),
        ('\u{00E5}', 'ồ'),
        ('\u{00E6}', 'ổ'),
        ('\u{00E7}', 'ỗ'),
        ('\u{00E8}', 'ố'),
        ('\u{00E9}', 'ộ'),
        ('\u{00EA}', 'ờ'),
        ('\u{00EB}', 'ở'),
        ('\u{00EC}', 'ỡ'),
        ('\u{00ED}', 'ớ'),
        ('\u{00EE}', 'ợ'),
        ('\u{00EF}', 'ù'),
        ('\u{00F1}', 'ủ'),
        ('\u{00F2}', 'ũ'),
        ('\u{00F3}', 'ú'),
        ('\u{00F4}', 'ụ'),
        ('\u{00F5}', 'ừ'),
        ('\u{00F6}', 'ử'),
        ('\u{00F7}', 'ữ'),
        ('\u{00F8}', 'ứ'),
        ('\u{00F9}', 'ự'),
        ('\u{00FA}', 'ỳ'),
        ('\u{00FB}', 'ỷ'),
        ('\u{00FC}', 'ỹ'),
        ('\u{00FD}', 'ý'),
        ('\u{00FE}', 'ỵ'),
    ];
    for &(src, expected) in tcvn_cases {
        assert_eq!(tcvn3_to_unicode(&src.to_string()), expected.to_string());
        assert_eq!(unicode_to_tcvn3(&expected.to_string()), src.to_string());
    }

    // 2. VNI-Windows -> Unicode (đầy đủ nguyên âm thường + hoa + kiểm tra không cắt sớm oâ/ôø/öù)
    let vni_cases: &[(&str, &str)] = &[
        ("aø", "à"),
        ("aù", "á"),
        ("aû", "ả"),
        ("aõ", "ã"),
        ("aï", "ạ"),
        ("aê", "ă"),
        ("aè", "ằ"),
        ("aé", "ắ"),
        ("aú", "ẳ"),
        ("aü", "ẵ"),
        ("aë", "ặ"),
        ("aâ", "â"),
        ("aà", "ầ"),
        ("aá", "ấ"),
        ("aå", "ẩ"),
        ("aã", "ẫ"),
        ("aä", "ậ"),
        ("AØ", "À"),
        ("AÙ", "Á"),
        ("AÛ", "Ả"),
        ("AÕ", "Ã"),
        ("AÏ", "Ạ"),
        ("AÊ", "Ă"),
        ("AÈ", "Ằ"),
        ("AÉ", "Ắ"),
        ("AÚ", "Ẳ"),
        ("AÜ", "Ẵ"),
        ("AË", "Ặ"),
        ("AÂ", "Â"),
        ("AÀ", "Ầ"),
        ("AÁ", "Ấ"),
        ("AÅ", "Ẩ"),
        ("AÃ", "Ẫ"),
        ("AÄ", "Ậ"),
        ("eø", "è"),
        ("eù", "é"),
        ("eû", "ẻ"),
        ("eõ", "ẽ"),
        ("eï", "ẹ"),
        ("eâ", "ê"),
        ("eà", "ề"),
        ("eá", "ế"),
        ("eå", "ể"),
        ("eã", "ễ"),
        ("eä", "ệ"),
        ("EØ", "È"),
        ("EÙ", "É"),
        ("EÛ", "Ẻ"),
        ("EÕ", "Ẽ"),
        ("EÏ", "Ẹ"),
        ("EÂ", "Ê"),
        ("EÀ", "Ề"),
        ("EÁ", "Ế"),
        ("EÅ", "Ể"),
        ("EÃ", "Ễ"),
        ("EÄ", "Ệ"),
        ("ì", "ì"),
        ("í", "í"),
        ("æ", "ỉ"),
        ("ó", "ĩ"),
        ("ò", "ị"),
        ("Ì", "Ì"),
        ("Í", "Í"),
        ("Æ", "Ỉ"),
        ("Ó", "Ĩ"),
        ("Ò", "Ị"),
        ("oø", "ò"),
        ("où", "ó"),
        ("oû", "ỏ"),
        ("oõ", "õ"),
        ("oï", "ọ"),
        ("oâ", "ô"),
        ("oà", "ồ"),
        ("oá", "ố"),
        ("oå", "ổ"),
        ("oã", "ỗ"),
        ("oä", "ộ"),
        ("ô", "ơ"),
        ("ôø", "ờ"),
        ("ôù", "ớ"),
        ("ôû", "ở"),
        ("ôõ", "ỡ"),
        ("ôï", "ợ"),
        ("OØ", "Ò"),
        ("OÙ", "Ó"),
        ("OÛ", "Ỏ"),
        ("OÕ", "Õ"),
        ("OÏ", "Ọ"),
        ("OÂ", "Ô"),
        ("OÀ", "Ồ"),
        ("OÁ", "Ố"),
        ("OÅ", "Ổ"),
        ("OÃ", "Ỗ"),
        ("OÄ", "Ộ"),
        ("Ô", "Ơ"),
        ("ÔØ", "Ờ"),
        ("ÔÙ", "Ớ"),
        ("ÔÛ", "Ở"),
        ("ÔÕ", "Ỡ"),
        ("ÔÏ", "Ợ"),
        ("uø", "ù"),
        ("uù", "ú"),
        ("uû", "ủ"),
        ("uõ", "ũ"),
        ("uï", "ụ"),
        ("ö", "ư"),
        ("öø", "ừ"),
        ("öù", "ứ"),
        ("öû", "ử"),
        ("öõ", "ữ"),
        ("öï", "ự"),
        ("UØ", "Ù"),
        ("UÙ", "Ú"),
        ("UÛ", "Ủ"),
        ("UÕ", "Ũ"),
        ("UÏ", "Ụ"),
        ("Ö", "Ư"),
        ("ÖØ", "Ừ"),
        ("ÖÙ", "Ứ"),
        ("ÖÛ", "Ử"),
        ("ÖÕ", "Ữ"),
        ("ÖÏ", "Ự"),
        ("yø", "ỳ"),
        ("yù", "ý"),
        ("yû", "ỷ"),
        ("yõ", "ỹ"),
        ("î", "ỵ"),
        ("YØ", "Ỳ"),
        ("YÙ", "Ý"),
        ("YÛ", "Ỷ"),
        ("YÕ", "Ỹ"),
        ("Î", "Ỵ"),
        ("ñ", "đ"),
        ("Ñ", "Đ"),
        (
            "Coäng hoøa xaõ hoäi chuû nghóa Vieät Nam",
            "Cộng hòa xã hội chủ nghĩa Việt Nam",
        ),
        (
            "Ñoäc laäp - Töï do - Haïnh phuùc",
            "Độc lập - Tự do - Hạnh phúc",
        ),
        ("Nghò ñònh 30/2020/NÑ-CP", "Nghị định 30/2020/NĐ-CP"),
    ];
    for &(src, expected) in vni_cases {
        assert_eq!(
            vni_to_unicode(src),
            expected,
            "VNI mismatch for input: {:?}",
            src
        );
    }

    // 3. Tự nhận diện bảng mã & chuyển đoạn công văn NĐ30
    assert_eq!(
        detect_vietnamese_encoding("Cộng hòa xã hội chủ nghĩa Việt Nam"),
        VnEncoding::Unicode
    );
    let tcvn_doc = unicode_to_tcvn3("công văn hành chính việt nam theo nghị định 30");
    assert_eq!(detect_vietnamese_encoding(&tcvn_doc), VnEncoding::Tcvn3);
    let (enc_t, out_t) = convert_vietnamese_text(&tcvn_doc, VnConvertMode::AutoToUnicode);
    assert_eq!(enc_t, VnEncoding::Tcvn3);
    assert_eq!(out_t, "công văn hành chính việt nam theo nghị định 30");

    let vni_sample = "Coäng hoøa xaõ hoäi chuû nghóa Vieät Nam";
    assert_eq!(
        detect_vietnamese_encoding(vni_sample),
        VnEncoding::VniWindows
    );

    // 4. Chuyển tệp .txt và bảo mật (từ chối byte NUL & symlink)
    let tmp = TempDir::new().unwrap();
    let txt_path = tmp.path().join("cong-van.txt");
    fs::write(&txt_path, vni_sample.as_bytes()).unwrap();
    let (out_path, enc_f) =
        convert_text_file_to_unicode(&txt_path, VnConvertMode::AutoToUnicode).unwrap();
    assert_eq!(enc_f, VnEncoding::VniWindows);
    assert_eq!(
        fs::read_to_string(&out_path).unwrap(),
        "Cộng hòa xã hội chủ nghĩa Việt Nam"
    );
    assert_eq!(fs::read_to_string(&txt_path).unwrap(), vni_sample);

    let bin_path = tmp.path().join("binary.txt");
    fs::write(&bin_path, b"abc\x00def").unwrap();
    assert!(convert_text_file_to_unicode(&bin_path, VnConvertMode::AutoToUnicode).is_err());

    #[cfg(unix)]
    {
        let link_path = tmp.path().join("link.txt");
        symlink(&txt_path, &link_path).unwrap();
        assert!(convert_text_file_to_unicode(&link_path, VnConvertMode::AutoToUnicode).is_err());
    }
}

#[test]
fn e2e_smartcard_firefox_profiles_and_thermal_pos_detection() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let prof_ok = home.join(".mozilla/firefox/abc123.default-esr");
    fs::create_dir_all(&prof_ok).unwrap();
    fs::write(prof_ok.join("cert9.db"), b"sqlite").unwrap();
    let prof_empty = home.join(".mozilla/firefox/empty-dir");
    fs::create_dir_all(&prof_empty).unwrap();

    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside-profile");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("cert9.db"), b"evil").unwrap();
        symlink(&outside, home.join(".mozilla/firefox/evil-symlink")).unwrap();
    }

    let found = discover_firefox_profiles_in(&home);
    assert_eq!(found, vec![prof_ok]);
    assert!(pkcs11_list_has_opensc(
        "  2. OpenSC VN USB Token\n    library name: /usr/lib/x86_64-linux-gnu/opensc-pkcs11.so"
    ));
    assert!(!pkcs11_list_has_opensc("  1. NSS Internal PKCS #11 Module"));

    // Quét ngoại vi USB giả lập: Feitian ePass2003, Gemalto, CCID chung, Xprinter POS & ST-Link (phải KHÔNG nhầm ST-Link là máy in!)
    let usb_dir = tmp.path().join("usb");
    let usbmisc_dir = tmp.path().join("usbmisc");
    fs::create_dir_all(&usb_dir).unwrap();
    fs::create_dir_all(&usbmisc_dir).unwrap();

    make_usb_dev(&usb_dir, "1-1", "096e", "0807", "00", "0b", "ePass2003");
    make_usb_dev(&usb_dir, "1-2", "08e6", "3437", "00", "0b", "GemPC Twin");
    make_usb_dev(
        &usb_dir,
        "1-3",
        "0483",
        "5740",
        "00",
        "07",
        "Xprinter XP-58",
    );
    make_usb_dev(
        &usb_dir,
        "1-4",
        "1fc9",
        "2016",
        "00",
        "07",
        "POS-80 Thermal",
    );
    make_usb_dev(&usb_dir, "1-5", "0483", "3748", "00", "ff", "STM32 STLink");

    let env = UsbScanEnv {
        sys_usb_dir: &usb_dir,
        sys_usbmisc_dir: &usbmisc_dir,
        cups_queues: &[],
        has_rastertocapt: false,
        has_ccpd: false,
        has_cupsd: true,
        has_hci_bluetooth: false,
        has_video_dev: false,
        cached_captdriver_deb: None,
    };

    let findings_missing = detect_usb_peripherals_in(&env, &HashSet::new(), &[]);
    let smartcards: Vec<_> = findings_missing
        .iter()
        .filter(|f| f.category == HardwareCategory::SmartCard)
        .collect();
    assert_eq!(smartcards.len(), 2);
    assert!(smartcards
        .iter()
        .all(|s| s.status == DriverStatus::MissingDriver));
    assert!(smartcards[0]
        .recommended_packages
        .contains(&"opensc-pkcs11".to_string()));

    let printers: Vec<_> = findings_missing
        .iter()
        .filter(|f| f.category == HardwareCategory::Printer)
        .collect();
    assert_eq!(
        printers.len(),
        2,
        "STM32 STLink không được nhận nhầm là máy in!"
    );
    assert!(printers
        .iter()
        .all(|p| !p.device_name.to_ascii_lowercase().contains("stlink")));
    assert!(printers[0]
        .recommended_packages
        .contains(&"cups-filters".to_string()));

    let ready_debs: HashSet<String> = [
        "pcscd",
        "libccid",
        "opensc",
        "opensc-pkcs11",
        "libnss3-tools",
        "cups",
    ]
    .into_iter()
    .map(ToString::to_string)
    .collect();
    let findings_ready = detect_usb_peripherals_in(&env, &ready_debs, &[]);
    assert!(findings_ready
        .iter()
        .filter(|f| f.category == HardwareCategory::SmartCard)
        .all(|f| f.status == DriverStatus::Working));
}

#[test]
fn e2e_caramos_looks_presets_roundtrip_and_security() {
    let tmp = TempDir::new().unwrap();
    for preset in LookPresetId::ALL {
        for dark in [false, true] {
            let p = preset_profile(preset, dark);
            let validated = validate_look_profile(&p).unwrap();
            assert_eq!(validated.dark_mode, dark);
            assert!(validated.panel_size >= 32 && validated.panel_size <= 64);

            let out = tmp
                .path()
                .join(format!("{}-{}.caramos-look", preset.slug(), dark));
            export_look_file(&out, &p).unwrap();
            let loaded = import_look_file(&out).unwrap();
            assert_eq!(loaded, validated);
        }
    }

    // Kiểm tra bảo mật: từ chối mã màu hex xấu, schema sai, tệp quá 64 KiB & symlink
    let bad_hex = LookProfile {
        accent_hex: "red;rm -rf /".to_string(),
        ..preset_profile(LookPresetId::CaramOs, false)
    };
    assert!(validate_look_profile(&bad_hex).is_err());

    let bad_schema = LookProfile {
        schema_version: 99,
        panel_edge: PanelEdge::Bottom,
        ..preset_profile(LookPresetId::MacOs, true)
    };
    assert!(validate_look_profile(&bad_schema).is_err());

    let huge = tmp.path().join("huge.caramos-look");
    fs::write(&huge, vec![b' '; 70 * 1024]).unwrap();
    assert!(import_look_file(&huge).is_err());

    #[cfg(unix)]
    {
        let real = tmp.path().join("real.caramos-look");
        export_look_file(&real, &preset_profile(LookPresetId::Windows, false)).unwrap();
        let sym = tmp.path().join("sym.caramos-look");
        symlink(&real, &sym).unwrap();
        assert!(import_look_file(&sym).is_err());
        assert!(export_look_file(&sym, &preset_profile(LookPresetId::Unity, true)).is_err());
    }
}

#[test]
fn e2e_windows_migrate_lsblk_bitlocker_fonts_bookmarks_and_symlink_safety() {
    // 1. Parse lsblk JSON (NTFS đã gắn, chưa gắn & BitLocker)
    let lsblk_raw = r#"{
      "blockdevices": [
        {"name": "nvme0n1", "path": "/dev/nvme0n1", "fstype": null, "size": 512000000000, "children": [
          {"name": "nvme0n1p3", "path": "/dev/nvme0n1p3", "fstype": "ntfs", "label": "Windows", "size": 256000000000, "mountpoint": "/mnt/win"},
          {"name": "nvme0n1p4", "path": "/dev/nvme0n1p4", "fstype": "ntfs", "label": "Data", "size": "128000000000", "mountpoint": null},
          {"name": "nvme0n1p5", "path": "/dev/nvme0n1p5", "fstype": "BitLocker", "label": "Encrypted", "size": 64000000000, "mountpoint": null}
        ]}
      ]
    }"#;
    let parts = parse_lsblk_json(lsblk_raw);
    assert_eq!(parts.len(), 3);
    assert!(is_bitlocker_fstype(&parts[2].fstype));
    assert!(is_valid_block_device_path("/dev/nvme0n1p3"));
    assert!(!is_valid_block_device_path("/dev/../etc/passwd"));
    assert!(!is_valid_block_device_path("/dev/-malicious"));
    assert!(!is_valid_block_device_path("sda1"));

    // 2. Tạo cây Windows giả lập với user thật, Public/Default (bỏ), symlink rác, desktop.ini, font thật/giả, Bookmarks XSS
    let tmp = TempDir::new().unwrap();
    let win_root = tmp.path().join("win");
    let target_home = tmp.path().join("linux-home");
    let user_dir = win_root.join("Users/Minh");
    fs::create_dir_all(user_dir.join("Documents/Zalo Received Files")).unwrap();
    fs::create_dir_all(user_dir.join("Pictures")).unwrap();
    fs::create_dir_all(win_root.join("Users/Public/Documents")).unwrap();
    fs::create_dir_all(win_root.join("Users/Default/Documents")).unwrap();
    fs::create_dir_all(win_root.join("Windows/Fonts")).unwrap();
    fs::create_dir_all(&target_home).unwrap();

    fs::write(user_dir.join("Documents/bao-cao.docx"), b"DOCX_CONTENT").unwrap();
    fs::write(user_dir.join("Documents/desktop.ini"), b"[.ShellClassInfo]").unwrap();
    fs::write(
        user_dir.join("Documents/Zalo Received Files/hop-dong.pdf"),
        b"%PDF-1.7",
    )
    .unwrap();
    fs::write(user_dir.join("Pictures/anh.jpg"), b"JPEG").unwrap();

    // Font thật (magic bytes TrueType 00 01 00 00) & font giả mạo (.ttf chứa text)
    let mut valid_ttf = vec![0x00, 0x01, 0x00, 0x00];
    valid_ttf.extend_from_slice(&[0u8; 32]);
    fs::write(win_root.join("Windows/Fonts/times.ttf"), &valid_ttf).unwrap();
    fs::write(win_root.join("Windows/Fonts/fake.ttf"), b"not-a-font-file").unwrap();
    assert!(is_valid_font_magic(&valid_ttf));
    assert!(!is_valid_font_magic(b"not-a-font-file"));

    // Symlink trên nguồn (phải bị bỏ qua 100%)
    let secret = tmp.path().join("secret.txt");
    fs::write(&secret, b"TOP_SECRET").unwrap();
    #[cfg(unix)]
    symlink(&secret, user_dir.join("Documents/escape.txt")).unwrap();

    // Bookmarks Chrome có XSS & javascript:
    let bm_dir = user_dir.join("AppData/Local/Google/Chrome/User Data/Default");
    fs::create_dir_all(&bm_dir).unwrap();
    fs::write(
        bm_dir.join("Bookmarks"),
        r#"{
          "roots": {
            "bookmark_bar": {
              "children": [
                {"type": "url", "name": "CaramOS <script>alert(1)</script>", "url": "https://vietnamlinuxfamily.net/"},
                {"type": "url", "name": "Evil JS", "url": "javascript:alert(1)"},
                {"type": "url", "name": "Evil Data", "url": "data:text/html,hi"}
              ]
            }
          }
        }"#,
    )
    .unwrap();

    let users = discover_windows_users_in(&win_root);
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].username, "Minh");

    let (bm_count, bm_html) = extract_chromium_bookmarks_to_netscape_html(&user_dir).unwrap();
    assert_eq!(bm_count, 1);
    assert!(bm_html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
    assert!(!bm_html.contains("javascript:"));
    assert!(!bm_html.contains("data:text/html"));

    let summaries = scan_windows_profile_categories(&win_root, &user_dir);
    let doc_sum = summaries
        .iter()
        .find(|s| s.category == MigrateCategory::Documents)
        .unwrap();
    // bao-cao.docx + Zalo Received Files/hop-dong.pdf (bỏ desktop.ini & symlink escape.txt)
    assert_eq!(doc_sum.file_count, 2);

    // Tạo sẵn tệp trùng tên khác nội dung trên Linux để kiểm tra KHÔNG ghi đè
    fs::create_dir_all(target_home.join("Documents")).unwrap();
    fs::write(
        target_home.join("Documents/bao-cao.docx"),
        b"EXISTING_LINUX_DATA",
    )
    .unwrap();

    let cancel = AtomicBool::new(false);
    let res = copy_selected_categories(
        &win_root,
        &user_dir,
        &target_home,
        &[
            MigrateCategory::Documents,
            MigrateCategory::WindowsFonts,
            MigrateCategory::BrowserBookmarks,
        ],
        &cancel,
        |_| {},
    );
    assert!(!res.cancelled);
    assert!(res.errors.is_empty());
    assert_eq!(res.fonts_installed, 1);
    assert!(res.bookmarks_output.is_some());
    assert_eq!(
        fs::read(target_home.join("Documents/bao-cao.docx")).unwrap(),
        b"EXISTING_LINUX_DATA"
    );
    assert!(target_home
        .join("Documents/bao-cao (Windows 1).docx")
        .is_file());
    assert!(!target_home.join("Documents/escape.txt").exists());
    assert!(target_home
        .join(".local/share/fonts/windows-imported/times.ttf")
        .is_file());
    assert!(!target_home
        .join(".local/share/fonts/windows-imported/fake.ttf")
        .exists());
}

#[test]
fn e2e_security_redaction_apt_target_stage_deb_and_catalog_integrity() {
    // 1. 100+ ca ẩn danh secret token (ghp_, gho_, ghu_, ghs_, github_pat_, Bearer, Authorization)
    let prefixes = ["ghp_", "gho_", "ghu_", "ghs_", "github_pat_"];
    for i in 0..25 {
        for p in prefixes {
            let tok = format!("{}SecretKeyMaterial{:04}XYZ", p, i);
            let line = format!("ERR token={} user=minh host=pc-vanphong /home/minh/a", tok);
            let safe = redact_sensitive_log_with(
                &line,
                Some("/home/minh"),
                Some("minh"),
                Some("pc-vanphong"),
            );
            assert!(!safe.contains(&tok), "lộ token {}", p);
            assert!(safe.contains("<REDACTED_TOKEN>"));
            assert!(!safe.contains("/home/minh"));
        }
    }
    let bearer = redact_sensitive_log_with(
        "curl header: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig\nAuthorization: Basic dXNlcjpwYXNz\n",
        None,
        None,
        None,
    );
    assert!(!bearer.contains("eyJhbGciOiJIUzI1NiJ9"));
    assert!(!bearer.contains("dXNlcjpwYXNz"));
    assert!(bearer.contains("Bearer <REDACTED_TOKEN>"));
    assert!(bearer.contains("Authorization: <REDACTED_TOKEN>"));

    // 2. validate_apt_target chặn symlink & ký tự điều khiển
    assert!(validate_apt_target("pcscd").is_ok());
    assert!(validate_apt_target("vlc\nrm -rf /").is_err());
    assert!(validate_apt_target("vlc bad").is_err());
    #[cfg(unix)]
    {
        let tmp_real = TempDir::new().unwrap();
        let real_deb = tmp_real.path().join("evil.deb");
        fs::write(&real_deb, b"!<arch>\n").unwrap();
        let sym_path = format!("/tmp/caramos-e2e-sym-{}.deb", std::process::id());
        let _ = fs::remove_file(&sym_path);
        symlink(&real_deb, &sym_path).unwrap();
        let res = validate_apt_target(&sym_path);
        let _ = fs::remove_file(&sym_path);
        assert!(res.is_err(), "validate_apt_target phải chặn symlink .deb!");
    }

    // 3. stage_deb_for_pkexec từ chối symlink & tạo tệp đệm an toàn + tự xóa Drop
    let tmp = TempDir::new().unwrap();
    let real_deb = tmp.path().join("ok.deb");
    let mut f = fs::File::create(&real_deb).unwrap();
    f.write_all(b"!<arch>\ndebian-binary   0\n").unwrap();
    let staged = stage_deb_for_pkexec(&real_deb).unwrap();
    assert!(validate_apt_target(&staged.path().to_string_lossy()).is_ok());
    let sp = staged.path().to_path_buf();
    drop(staged);
    assert!(!sp.exists());

    #[cfg(unix)]
    {
        let sym_deb = tmp.path().join("sym.deb");
        symlink(&real_deb, &sym_deb).unwrap();
        assert!(stage_deb_for_pkexec(&sym_deb).is_err());
    }

    // 4. Toàn vẹn danh mục App Center (ID duy nhất, tồn tại vn-digital-signature & chitup-office, tên APT hợp lệ)
    let mut seen_ids = HashSet::new();
    for entry in CARAMOS_APP_CATALOG {
        assert!(
            seen_ids.insert(entry.id),
            "Trùng ID trong CARAMOS_APP_CATALOG: {}",
            entry.id
        );
        if let InstallSource::Apt { packages, .. } = entry.source {
            for pkg in packages {
                assert!(
                    validate_apt_target(pkg).is_ok(),
                    "Tên gói APT không hợp lệ '{}' trong '{}'",
                    pkg,
                    entry.id
                );
            }
        }
    }
    assert!(seen_ids.contains("vn-digital-signature"));
    assert!(seen_ids.contains("chitup-office"));
}
