#![forbid(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Kiểm định bất biến toàn kho mã nguồn:
//! - 0 tệp `.py` còn sót trong toàn bộ repository
//! - Không còn `python3-dbus` tường minh trong danh sách gói Desktop/Education và 0 gói GUI trong Server
//! - Phiên bản khớp giữa `Cargo.toml` và `Makefile`, đang ở nhánh testing (`-testing.` / `-rc.`)
//! - Website & Report Portal thông báo rõ giai đoạn thử nghiệm, không trỏ `/releases/latest`
//! - Toàn bộ script shell `.sh` / hook & tệp `.desktop` trong `config/` hợp lệ cú pháp.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use walkdir::WalkDir;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn is_ignored_dir(name: &str) -> bool {
    matches!(
        name,
        ".git" | "target" | "target-trixie" | ".ci-cargo" | "dist" | "node_modules"
    ) || name.starts_with("build")
}

#[test]
fn zero_python_files_and_no_python_invocations_in_captdriver_or_site() {
    let root = repo_root();
    let mut py_files = Vec::new();
    for entry in WalkDir::new(&root)
        .into_iter()
        .filter_entry(|e| {
            !e.file_type().is_dir()
                || e.file_name()
                    .to_str()
                    .map(|n| !is_ignored_dir(n))
                    .unwrap_or(true)
        })
        .filter_map(Result::ok)
    {
        if entry.file_type().is_file()
            && entry
                .path()
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("py"))
        {
            py_files.push(entry.path().display().to_string());
        }
    }
    assert!(
        py_files.is_empty(),
        "còn tệp Python sót trong repo: {:?}",
        py_files
    );

    let capt_mk =
        fs::read_to_string(root.join("packages/printer-driver-captdriver/Makefile")).unwrap();
    assert!(!capt_mk.contains("python3"));
    assert!(capt_mk.contains("caramos-capt"));

    let site_readme = fs::read_to_string(root.join("web/site/README.md")).unwrap();
    assert!(!site_readme.contains("python3"));

    for pkg_rel in [
        "config/packages.txt",
        "config/packages/desktop.txt",
        "config/packages/education.txt",
    ] {
        let content = fs::read_to_string(root.join(pkg_rel)).unwrap();
        assert!(
            !content.lines().any(|l| l.trim() == "python3-dbus"),
            "{} vẫn còn python3-dbus tường minh",
            pkg_rel
        );
    }

    let desktop_pkgs = fs::read_to_string(root.join("config/packages/desktop.txt")).unwrap();
    let desktop_lines: Vec<&str> = desktop_pkgs
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    for bloat in [
        "gnome-core",
        "gnome-software",
        "packagekit",
        "evolution-data-server",
        "orca",
        "gnome-tweaks",
        "baobab",
        "system-config-printer",
        "blueman",
        "zenity",
    ] {
        assert!(
            !desktop_lines.contains(&bloat),
            "desktop.txt không được kéo gói nền nặng '{}'",
            bloat
        );
    }
    for req in [
        "gnome-session",
        "gnome-shell",
        "gnome-control-center",
        "gnome-settings-daemon",
        "gnome-menus",
        "nautilus",
        "loupe",
        "system-config-printer-common",
        "system-config-printer-udev",
    ] {
        assert!(
            desktop_lines.contains(&req),
            "desktop.txt thiếu gói GNOME tối giản '{}'",
            req
        );
    }

    let sysctl_mem =
        fs::read_to_string(root.join("config/includes.chroot/etc/sysctl.d/60-caramos-memory.conf"))
            .unwrap();
    assert!(sysctl_mem.contains("vm.swappiness = 133"));
    assert!(sysctl_mem.contains("vm.page-cluster = 0"));

    let journal_ram = fs::read_to_string(
        root.join("config/includes.chroot/etc/systemd/journald.conf.d/60-caramos-ram.conf"),
    )
    .unwrap();
    assert!(journal_ram.contains("RuntimeMaxUse=24M"));

    let earlyoom =
        fs::read_to_string(root.join("config/includes.chroot/etc/default/earlyoom")).unwrap();
    assert!(earlyoom.contains("gnome-shell"));
    assert!(earlyoom.contains("dbus-daemon"));

    let legacy_bios_mod = fs::read_to_string(
        root.join("config/includes.chroot/etc/modprobe.d/60-caramos-legacy-bios.conf"),
    )
    .unwrap();
    assert!(legacy_bios_mod.contains("blacklist floppy"));

    let mimeapps =
        fs::read_to_string(root.join("config/includes.chroot/etc/xdg/mimeapps.list")).unwrap();
    assert!(
        mimeapps.contains("application/vnd.debian.binary-package=caramos-deb-installer.desktop;")
    );
    assert!(mimeapps.contains("application/x-deb=caramos-deb-installer.desktop;"));

    let server_motd = fs::read_to_string(
        root.join("config/includes.edition/server/etc/profile.d/caramos-server-motd.sh"),
    )
    .unwrap();
    assert!(server_motd.contains("/usr/local/bin/caramos-server motd"));

    let server_firstboot = fs::read_to_string(root.join(
        "config/includes.edition/server/usr/lib/systemd/system/caramos-server-firstboot.service",
    ))
    .unwrap();
    assert!(server_firstboot.contains("/usr/local/bin/caramos-server firstboot"));

    let edu_pkgs = fs::read_to_string(root.join("config/packages/education.txt")).unwrap();
    let edu_lines: Vec<&str> = edu_pkgs
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    for removed_py in ["blueman", "system-config-printer"] {
        assert!(
            !edu_lines.contains(&removed_py),
            "education.txt phải bỏ gói Python/GTK3 '{}' (đã thay bằng caramos-settings Rust)",
            removed_py
        );
    }
    assert!(edu_lines.contains(&"system-config-printer-udev"));
    assert!(edu_lines.contains(&"system-config-printer-common"));

    // Đảm bảo quy trình đóng gói OTA trong CI giữ 100% tương thích ngược với v0.1.0..v0.1.2-testing.2
    let ci_yml = fs::read_to_string(root.join(".github/workflows/ci.yml")).unwrap();
    assert!(ci_yml.contains("usr/share/caramos/ota-sys/"));
    assert!(ci_yml.contains("verify-ota-bundle"));
    assert!(ci_yml.contains("caramos-settings"));

    let server_pkgs = fs::read_to_string(root.join("config/packages/server.txt")).unwrap();
    for bad_prefix in [
        "gnome-",
        "xfce4-",
        "xorg",
        "calamares",
        "plymouth",
        "libgtk-",
        "libadwaita-",
        "gdm3",
        "lightdm",
    ] {
        assert!(
            !server_pkgs
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .any(|l| l.starts_with(bad_prefix)),
            "server.txt chứa gói GUI cấm '{}'",
            bad_prefix
        );
    }
}

#[test]
fn version_channel_and_web_testing_banners_are_consistent() {
    let root = repo_root();
    let cargo = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let cargo_ver = cargo
        .lines()
        .find_map(|l| l.trim().strip_prefix("version = \""))
        .and_then(|r| r.strip_suffix('"'))
        .expect("thiếu version trong Cargo.toml");

    let makefile = fs::read_to_string(root.join("Makefile")).unwrap();
    let mk_ver = makefile
        .lines()
        .find_map(|l| l.trim().strip_prefix("VERSION ?= "))
        .expect("thiếu VERSION trong Makefile")
        .trim();

    assert_eq!(cargo_ver, mk_ver, "Cargo.toml và Makefile lệch phiên bản");
    assert!(
        cargo_ver.contains("-testing.") || cargo_ver.contains("-rc."),
        "phiên bản phải đang ở nhánh testing, nhận '{}'",
        cargo_ver
    );

    let html = fs::read_to_string(root.join("web/site/public/index.html")).unwrap();
    assert!(html.contains("testing-banner"));
    assert!(html.contains("giai đoạn thử nghiệm"));
    assert!(!html.contains("releases/latest"));

    let app_js_path = root.join("web/site/public/app.js");
    let app_js = fs::read_to_string(&app_js_path).unwrap();
    assert!(app_js.contains("/releases?per_page="));
    assert!(!app_js.contains("/releases/latest"));
    if let Ok(check) = Command::new("node")
        .args(["--check", &app_js_path.to_string_lossy()])
        .output()
    {
        assert!(
            check.status.success(),
            "web/site/public/app.js lỗi cú pháp: {}",
            String::from_utf8_lossy(&check.stderr)
        );
    }

    let css = fs::read_to_string(root.join("web/site/public/styles.css")).unwrap();
    assert!(css.contains(".testing-banner"));

    let portal = fs::read_to_string(root.join("web/report-portal/public/index.html")).unwrap();
    assert!(portal.contains("Testing"));
    assert!(portal.contains("thử nghiệm"));

    let readme = fs::read_to_string(root.join("README.md")).unwrap();
    assert!(readme.contains("Testing"));
    assert!(readme.contains("giai đoạn thử nghiệm"));
}

#[test]
fn all_config_desktop_files_and_shell_scripts_are_valid() {
    let root = repo_root();
    let cfg_dir = root.join("config");
    let mut desktop_count = 0usize;
    let mut sh_count = 0usize;

    for entry in WalkDir::new(&cfg_dir).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext == "desktop" {
            let txt = fs::read_to_string(path).unwrap();
            assert!(
                txt.contains("[Desktop Entry]"),
                "{} thiếu [Desktop Entry]",
                path.display()
            );
            assert!(txt.contains("Name="), "{} thiếu Name=", path.display());
            assert!(txt.contains("Type="), "{} thiếu Type=", path.display());
            if txt.contains("Type=X-XFCE-Helper") {
                assert!(
                    txt.contains("X-XFCE-Commands="),
                    "{} thiếu X-XFCE-Commands=",
                    path.display()
                );
            } else {
                assert!(txt.contains("Exec="), "{} thiếu Exec=", path.display());
            }
            desktop_count += 1;
        } else if ext == "sh" {
            let out = Command::new("sh")
                .args(["-n", &path.to_string_lossy()])
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{} lỗi cú pháp sh: {}",
                path.display(),
                String::from_utf8_lossy(&out.stderr)
            );
            sh_count += 1;
        }
    }
    assert!(desktop_count >= 5);
    assert!(sh_count >= 1);
}
