#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Bộ kiểm thử giả lập branding, OTA kênh testing & kiểm định toàn diện GNOME 48 UI:
//! - Chạy `caramos-ui branding` thật và kiểm tra GRUB/Limine/Calamares/`.face`/`distributor-logo`/`.desktop`
//! - Chạy `caramos-ui ota --dry-run` đảm bảo dùng `/releases?per_page=` (không 404 khi mọi release là prerelease)
//! - Kiểm tra cú pháp CSS/JS/JSON/dconf của `caramos-shell@caramos` & `00/01-caramos-gnome-*`
//! - Ngăn tái diễn lỗi độ ưu tiên 2 ID ở đảo phải (`#panelRight`/`#panelCenter`) và đảo trái mất nền pill.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::tempdir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn assert_balanced_braces(label: &str, text: &str) {
    let mut depth: i32 = 0;
    for (idx, ch) in text.chars().enumerate() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                assert!(depth >= 0, "{} dư dấu '}}' tại ký tự {}", label, idx);
            }
            _ => {}
        }
    }
    assert_eq!(depth, 0, "{} thiếu dấu '}}' (depth={})", label, depth);
}

#[test]
fn simulates_branding_overlay_and_ota_testing_endpoint() {
    let root = repo_root();
    let ui = env!("CARGO_BIN_EXE_caramos-ui");
    let tmp = tempdir().unwrap();

    let out = Command::new(ui)
        .args([
            "branding",
            "--output-root",
            &tmp.path().to_string_lossy(),
            "--wallpaper-dir",
            &root
                .join("config/includes.chroot/usr/share/backgrounds")
                .to_string_lossy(),
            "--assets-dir",
            &root.join("assets").to_string_lossy(),
            "--version-str",
            "0.1.2-testing.1",
            "--width",
            "1280",
            "--height",
            "720",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "branding thất bại: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    for rel in [
        "etc/skel/.face",
        "usr/share/pixmaps/caramos-logo.png",
        "usr/share/icons/hicolor/256x256/apps/distributor-logo.png",
        "usr/share/icons/hicolor/scalable/apps/distributor-logo.svg",
        "usr/share/icons/Tela-circle/scalable/apps/distributor-logo.svg",
        "boot/grub/themes/caramos/background.png",
        "boot/limine/background.png",
        "etc/calamares/branding/caramos/branding.desc",
    ] {
        let p = tmp.path().join(rel);
        assert!(p.is_file(), "thiếu tệp branding '{}'", rel);
        assert!(fs::metadata(&p).unwrap().len() > 0, "tệp '{}' rỗng", rel);
    }

    // `.face` phải là PNG hợp lệ (chữ ký 89 50 4E 47)
    let face_bytes = fs::read(tmp.path().join("etc/skel/.face")).unwrap();
    assert_eq!(&face_bytes[..4], b"\x89PNG");

    let dc_desktop = fs::read_to_string(
        tmp.path()
            .join("usr/share/applications/caramos-driver-check.desktop"),
    )
    .unwrap();
    assert!(dc_desktop.contains("Icon=computer"));
    assert!(!dc_desktop.contains("Icon=preferences-desktop-peripherals"));

    let ota = Command::new(ui)
        .args(["ota", "--dry-run"])
        .output()
        .unwrap();
    assert!(ota.status.success());
    let ota_out = String::from_utf8_lossy(&ota.stdout);
    assert!(ota_out.contains("/releases?per_page="));
    assert!(!ota_out.contains("/releases/latest"));
}

#[test]
fn audits_gnome_shell_extension_css_specificity_js_and_dconf() {
    let root = repo_root();
    let ext_dir = root.join(
        "config/includes.edition/desktop/usr/share/gnome-shell/extensions/caramos-shell@caramos",
    );

    let meta_str = fs::read_to_string(ext_dir.join("metadata.json")).unwrap();
    let meta: serde_json::Value = serde_json::from_str(&meta_str).unwrap();
    let versions = meta["shell-version"].as_array().unwrap();
    assert!(versions.iter().any(|v| v.as_str() == Some("48")));

    let css = fs::read_to_string(ext_dir.join("stylesheet.css")).unwrap();
    let mut css_no_comments = String::with_capacity(css.len());
    let mut rest = css.as_str();
    while let Some((before, after_open)) = rest.split_once("/*") {
        css_no_comments.push_str(before);
        if let Some((_, after_close)) = after_open.split_once("*/") {
            rest = after_close;
        } else {
            rest = "";
            break;
        }
    }
    css_no_comments.push_str(rest);
    assert_balanced_braces("stylesheet.css", &css_no_comments);
    assert!(
        !css_no_comments.contains(":not("),
        "St CSS không nên dùng :not() phức hợp"
    );

    let reset_pos = css
        .find("#panel.dashtopanelMainPanel #panelRight")
        .expect("thiếu reset #panelRight");
    for required_after in [
        "#panel.dashtopanelMainPanel #panelLeft .caramos-left-pill",
        "#panel.dashtopanelMainPanel #panelRight.caramos-right-seg",
        "#panel.dashtopanelMainPanel #panelCenter.caramos-right-seg",
        "#panel.dashtopanelMainPanel #panelRight.caramos-right-first",
        "#panel.dashtopanelMainPanel #panelCenter.caramos-right-last",
        "#panel.caramos-island-light.dashtopanelMainPanel #panelLeft .caramos-left-pill",
        "#panel.caramos-island-light.dashtopanelMainPanel #panelRight.caramos-right-seg",
        "#panel.caramos-island-light.dashtopanelMainPanel #panelCenter.caramos-right-seg",
    ] {
        let pos = css
            .find(required_after)
            .unwrap_or_else(|| panic!("thiếu selector '{}'", required_after));
        assert!(
            pos > reset_pos,
            "selector '{}' phải đứng sau quy tắc reset #panelRight",
            required_after
        );
    }
    // Chiều cao do Dash-to-Panel panel-size quyết định để CaramOS Looks (34px/44px/50px) không bị cắt icon
    assert!(css.contains("min-height: 0;"));
    assert!(css.contains("caramos-panel-vertical"));
    assert!(css.contains("caramos-panel-fullbar"));
    assert!(css.contains("caramos-panel-compact"));
    for arc_rule in [
        ".arcmenu-margin-box",
        ".arcmenu-menu .ArcMenuIconGrid",
        ".arcmenu-menu .ArcMenuIconGrid StLabel",
        ".arcmenu-menu .arcmenu-small-button",
        "text-align: center;",
    ] {
        assert!(
            css.contains(arc_rule),
            "stylesheet.css thiếu quy tắc khôi phục ArcMenu '{}'",
            arc_rule
        );
    }

    let js_path = ext_dir.join("extension.js");
    let js = fs::read_to_string(&js_path).unwrap();
    for needle in [
        "_syncLeftIslandClasses",
        "caramos-left-pill",
        "dialog-question-symbolic",
        "settingsHasKey",
        "_clearLeftIslandClasses",
        "DING_SCHEMA_DIR",
    ] {
        assert!(js.contains(needle), "extension.js thiếu '{}'", needle);
    }
    assert!(!js.contains("help-browser-symbolic"));

    let js_tmp = tempdir().unwrap();
    let mjs_path = js_tmp.path().join("extension.mjs");
    fs::write(&mjs_path, &js).unwrap();
    if let Ok(check) = Command::new("node")
        .args(["--check", &mjs_path.to_string_lossy()])
        .output()
    {
        assert!(
            check.status.success(),
            "extension.js lỗi cú pháp JS: {}",
            String::from_utf8_lossy(&check.stderr)
        );
    }

    // Kiểm tra dconf 00 & 01: không trùng khóa trong cùng section, JSON hợp lệ
    let mut dconf_elements = BTreeSet::new();
    for fname in ["00-caramos-gnome-theme", "01-caramos-gnome-panel"] {
        let p = root
            .join("config/includes.edition/desktop/etc/dconf/db/local.d")
            .join(fname);
        let raw = fs::read_to_string(&p).unwrap();
        let mut section = String::new();
        let mut seen = HashSet::new();
        for line in raw.lines() {
            let t = line.trim();
            if t.is_empty() || t.starts_with('#') {
                continue;
            }
            if t.starts_with('[') && t.ends_with(']') {
                section = t.to_string();
                seen.clear();
                continue;
            }
            let (k, v) = t
                .split_once('=')
                .unwrap_or_else(|| panic!("{}: dòng không hợp lệ '{}'", fname, t));
            assert!(
                seen.insert(k.trim().to_string()),
                "{}: trùng khóa '{}' trong {}",
                fname,
                k,
                section
            );
            if k.trim() == "panel-element-positions" {
                let inner = v.trim().trim_start_matches('\'').trim_end_matches('\'');
                let parsed: serde_json::Value = serde_json::from_str(inner).unwrap();
                for item in parsed["0"].as_array().unwrap() {
                    dconf_elements.insert(item["element"].as_str().unwrap().to_string());
                }
            }
        }
        if fname == "00-caramos-gnome-theme" {
            assert!(raw.contains("accent-color='green'"));
            assert!(raw.contains("font-hinting='slight'"));
            assert!(raw.contains("font-antialiasing='grayscale'"));
            assert!(raw.contains("binding='<Control><Shift>Escape'"));
            assert!(raw.contains("command='/usr/local/bin/caramos-task-manager'"));
            assert!(raw.contains("show-directory-item-counts='never'"));
            assert!(raw.contains("thumbnail-limit=uint64 5"));
            assert!(raw.contains("fts-enabled=false"));
        } else {
            assert!(raw.contains("panel-size=44"));
            assert!(raw.contains("menu-layout='Eleven'"));
            assert!(raw.contains("menu-width-adjustment=20"));
            assert!(raw.contains("menu-arrow-rise=(true, 10)"));
            assert!(raw.contains("custom-menu-button-icon-size=26.0"));
            assert!(raw.contains("caramos-task-manager.desktop"));
            assert!(raw.contains("caramos-settings.desktop"));
        }
    }
    for req in [
        "leftBox",
        "taskbar",
        "rightBox",
        "dateMenu",
        "systemMenu",
        "centerBox",
    ] {
        assert!(
            dconf_elements.contains(req),
            "panel-element-positions thiếu {}",
            req
        );
    }
}
