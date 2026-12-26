use crate::{atomic_write_bytes, control, CaramUiError};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

fn pick_first_existing(base: &Path, names: &[&str], required_child: &str) -> Option<String> {
    for &name in names {
        if base.join(name).join(required_child).exists() {
            return Some(name.to_string());
        }
    }
    None
}

fn has_be_vietnam_pro_font() -> bool {
    Command::new("fc-list")
        .args([":", "family"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("Be Vietnam Pro"))
        .unwrap_or(false)
}

fn gsettings_set(schema: &str, key: &str, value: &str) {
    let _ = Command::new("gsettings")
        .args(["set", schema, key, value])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

fn query_xdg_user_dir(kind: &str, fallback_rel: &str, home: &Path) -> PathBuf {
    let _ = Command::new("xdg-user-dirs-update")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Ok(out) = Command::new("xdg-user-dir").arg(kind).output() {
        if out.status.success() {
            let raw = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !raw.is_empty() {
                let p = PathBuf::from(raw);
                if p != home {
                    return p;
                }
            }
        }
    }
    home.join(fallback_rel)
}

pub(crate) fn is_live_session() -> bool {
    if Path::new("/run/live/medium").exists() || Path::new("/lib/live/mount/medium").exists() {
        return true;
    }
    fs::read_to_string("/proc/cmdline")
        .map(|s| s.split_whitespace().any(|tok| tok == "boot=live"))
        .unwrap_or(false)
}

fn mark_desktop_launcher_trusted(path: &Path) {
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
    }
    if let Some(s) = path.to_str() {
        let _ = Command::new("gio")
            .args(["set", "-t", "string", s, "metadata::trusted", "true"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Đồng bộ biểu tượng trên màn hình nền thực tế (`~/Màn hình nền` khi dùng tiếng Việt hoặc `~/Desktop`):
/// - Trên Live USB: hiển thị `install-caramos.desktop` + `caramos-app-center.desktop`.
/// - Trên máy đã cài: xóa `install-caramos.desktop`, giữ gọn `caramos-app-center.desktop` chuẩn CaramOS gốc.
fn sync_xdg_desktop_launchers(home: &Path) {
    let active_desktop = query_xdg_user_dir("DESKTOP", "Desktop", home);
    let _ = fs::create_dir_all(&active_desktop);
    let live = is_live_session();

    for alt in [home.join("Desktop"), home.join("Màn hình nền")] {
        if !live {
            let _ = fs::remove_file(alt.join("install-caramos.desktop"));
        }
        if alt != active_desktop && alt.is_dir() {
            if let Ok(rd) = fs::read_dir(&alt) {
                for entry in rd.flatten() {
                    let src = entry.path();
                    if src.extension().and_then(|e| e.to_str()) == Some("desktop") {
                        if let Some(name) = src.file_name() {
                            if !live && name == "install-caramos.desktop" {
                                let _ = fs::remove_file(&src);
                                continue;
                            }
                            let dst = active_desktop.join(name);
                            if !dst.exists() {
                                let _ = fs::copy(&src, &dst);
                            }
                        }
                    }
                }
            }
        }
    }

    let app_center_sys = Path::new("/usr/share/applications/caramos-app-center.desktop");
    let app_center_dst = active_desktop.join("caramos-app-center.desktop");
    if app_center_sys.is_file() && !app_center_dst.exists() {
        let _ = fs::copy(app_center_sys, &app_center_dst);
    }

    if live {
        let install_sys = Path::new("/usr/share/applications/install-caramos.desktop");
        let install_dst = active_desktop.join("install-caramos.desktop");
        if install_sys.is_file() {
            let needs_refresh = !install_dst.exists()
                || fs::read_to_string(&install_dst)
                    .map(|s| {
                        s.contains("Exec=pkexec /usr/bin/calamares")
                            || s.contains("Icon=caramos-logo")
                    })
                    .unwrap_or(true);
            if needs_refresh {
                let _ = fs::copy(install_sys, &install_dst);
            }
        }
    }

    if let Ok(rd) = fs::read_dir(&active_desktop) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("desktop") {
                mark_desktop_launcher_trusted(&p);
            }
        }
    }
}

/// Nâng cấp cấu hình fastfetch của người dùng nếu đang thiếu mảng `"modules"` hoặc `"disableLinewrap"`.
fn sync_user_fastfetch_config(home: &Path) {
    let user_cfg = home.join(".config/fastfetch/config.jsonc");
    let needs_upgrade = match fs::read_to_string(&user_cfg) {
        Ok(raw) => !raw.contains("\"modules\"") || !raw.contains("\"disableLinewrap\""),
        Err(_) => true,
    };
    if !needs_upgrade {
        return;
    }
    for sys_cfg in [
        Path::new("/etc/fastfetch/config.jsonc"),
        Path::new("/etc/xdg/fastfetch/config.jsonc"),
    ] {
        if let Ok(raw) = fs::read_to_string(sys_cfg) {
            if raw.contains("\"modules\"") && raw.contains("\"disableLinewrap\"") {
                let _ = atomic_write_bytes(&user_cfg, raw.as_bytes());
                break;
            }
        }
    }
}

/// Nâng cấp cấu hình Fcitx5 (tách trạng thái gõ theo từng ứng dụng để Terminal không dính Telex khi nhập sudo),
/// đồng bộ cấu hình Ghostty và đảm bảo `~/.bashrc` nạp script bảo vệ `sudo`.
fn sync_user_fcitx5_and_terminal_config(home: &Path) {
    let fcitx_cfg = home.join(".config/fcitx5/config");
    if let Ok(raw) = fs::read_to_string(&fcitx_cfg) {
        if raw.contains("ShareInputState=All") {
            let updated = raw.replace("ShareInputState=All", "ShareInputState=Program");
            let _ = atomic_write_bytes(&fcitx_cfg, updated.as_bytes());
        }
    }

    let user_ghostty = home.join(".config/ghostty/config");
    if !user_ghostty.is_file() {
        for sys_ghostty in [
            Path::new("/etc/xdg/ghostty/config"),
            Path::new("/etc/skel/.config/ghostty/config"),
        ] {
            if let Ok(raw) = fs::read_to_string(sys_ghostty) {
                let _ = atomic_write_bytes(&user_ghostty, raw.as_bytes());
                break;
            }
        }
    }

    let user_xfce_term = home.join(".config/xfce4/terminal/terminalrc");
    if !user_xfce_term.is_file() {
        for sys_xfce in [
            Path::new("/etc/xdg/xfce4/terminal/terminalrc"),
            Path::new("/etc/skel/.config/xfce4/terminal/terminalrc"),
        ] {
            if let Ok(raw) = fs::read_to_string(sys_xfce) {
                let _ = atomic_write_bytes(&user_xfce_term, raw.as_bytes());
                break;
            }
        }
    }

    // Đảm bảo shell tương tác không-login (Ghostty) luôn nạp lớp bảo vệ tắt Telex khi gõ sudo/su/passwd
    let guard_snippet = "\n# CaramOS: tắt Telex trong terminal khi gõ mật khẩu sudo\nif [ -f /etc/profile.d/caramos-terminal-sudo.sh ]; then\n    . /etc/profile.d/caramos-terminal-sudo.sh\nfi\n";
    let bashrc = home.join(".bashrc");
    let current_bashrc = fs::read_to_string(&bashrc).unwrap_or_default();
    if !current_bashrc.contains("caramos-terminal-sudo.sh") {
        let mut next = current_bashrc;
        next.push_str(guard_snippet);
        let _ = atomic_write_bytes(&bashrc, next.as_bytes());
    }

    // Nâng cấp Terminal mặc định trên GNOME sang wrapper Ghostty (caramos-terminal)
    if Path::new("/usr/local/bin/caramos-terminal").is_file() {
        gsettings_set(
            "org.gnome.desktop.default-applications.terminal",
            "exec",
            "caramos-terminal",
        );
        gsettings_set(
            "org.gnome.desktop.default-applications.terminal",
            "exec-arg",
            "-e",
        );
    }
}

/// Sao chép bộ mẫu tài liệu Word, Excel, PowerPoint, Văn bản và Công văn NĐ30 vào `~/Mẫu` (hoặc `~/Templates`)
/// để menu chuột phải Nemo "Tạo tài liệu mới" hoạt động ngay như trên Windows & CaramOS gốc.
/// Dùng tệp đánh dấu `templates-nd30-v1` để bổ sung mẫu mới một lần cho người dùng nâng cấp OTA
/// mà không hồi sinh các tệp người dùng chủ động xóa sau này.
fn sync_xdg_office_templates(home: &Path) {
    let templates_dir = query_xdg_user_dir("TEMPLATES", "Templates", home);
    let _ = fs::create_dir_all(&templates_dir);

    let marker = home.join(".config/caramos/templates-nd30-v1");
    let already_populated = fs::read_dir(&templates_dir)
        .ok()
        .map(|mut rd| rd.next().is_some())
        .unwrap_or(false);
    if already_populated && marker.exists() {
        return;
    }

    let is_vi = env::var("LANG")
        .map(|l| l.starts_with("vi"))
        .unwrap_or(true);
    let candidates: &[&str] = if is_vi {
        &[
            "/usr/share/caramos/templates/vi",
            "/usr/share/caramos/caramos-ota/templates/vi",
            "/usr/share/caramos/templates/en",
            "/usr/share/caramos/caramos-ota/templates/en",
        ]
    } else {
        &[
            "/usr/share/caramos/templates/en",
            "/usr/share/caramos/caramos-ota/templates/en",
            "/usr/share/caramos/templates/vi",
            "/usr/share/caramos/caramos-ota/templates/vi",
        ]
    };
    let Some(src_dir) = candidates.iter().map(Path::new).find(|p| p.is_dir()) else {
        return;
    };

    if let Ok(rd) = fs::read_dir(src_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            let is_regular = fs::symlink_metadata(&p)
                .map(|m| m.file_type().is_file())
                .unwrap_or(false);
            if !is_regular {
                continue;
            }
            if let Some(name) = p.file_name() {
                let dst = templates_dir.join(name);
                if !already_populated || !dst.exists() {
                    let _ = fs::copy(&p, &dst);
                }
            }
        }
    }
    if let Some(parent) = marker.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&marker, b"1\n");
}

/// Đồng bộ cấu hình panel XFCE (docklike-2.rc, whiskermenu-1.rc) vào `~/.config/xfce4/panel`
/// và sửa lỗi đảo giữa rỗng nếu `pinned=` bị thiếu/trống. Chỉ khởi động lại panel khi thực sự vá tệp.
fn sync_xfce_panel_configs(home: &Path) {
    let sys_panel = Path::new("/etc/xdg/caramos-xfce/xfce4/panel");
    if !sys_panel.is_dir() {
        return;
    }
    let user_panel = home.join(".config/xfce4/panel");
    let _ = fs::create_dir_all(&user_panel);
    let mut changed = false;
    if let Ok(rd) = fs::read_dir(sys_panel) {
        for entry in rd.flatten() {
            let src = entry.path();
            if !src.is_file() {
                continue;
            }
            let Some(name) = src.file_name() else {
                continue;
            };
            let dst = user_panel.join(name);
            let needs_repair = if !dst.is_file() {
                true
            } else if name == "docklike-2.rc" {
                fs::read_to_string(&dst)
                    .map(|raw| {
                        let pinned_val = raw
                            .lines()
                            .find_map(|l| l.trim().strip_prefix("pinned="))
                            .map(str::trim)
                            .unwrap_or("");
                        pinned_val.is_empty()
                    })
                    .unwrap_or(true)
            } else {
                false
            };
            if needs_repair && fs::copy(&src, &dst).is_ok() {
                changed = true;
            }
        }
    }
    if changed {
        let _ = Command::new("xfce4-panel")
            .arg("--restart")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub fn run_apply_theme(force: bool) -> Result<(), CaramUiError> {
    let de = control::detect_desktop_env();
    if de == control::DesktopEnv::Headless {
        return Ok(());
    }

    let home = env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/tmp"));

    // Luôn đồng bộ thư mục Màn hình nền, Mẫu tài liệu, ảnh đại diện & cấu hình fastfetch/Ghostty/Fcitx5 ở mọi phiên đăng nhập
    let avatar_src = Path::new("/usr/share/pixmaps/caramos-logo.png");
    let face_dst = home.join(".face");
    if avatar_src.is_file() && !face_dst.exists() {
        let _ = fs::copy(avatar_src, &face_dst);
    }
    sync_xdg_desktop_launchers(&home);
    sync_xdg_office_templates(&home);
    sync_user_fastfetch_config(&home);
    sync_user_fcitx5_and_terminal_config(&home);
    if de == control::DesktopEnv::Xfce {
        sync_xfce_panel_configs(&home);
    }

    let marker = home.join(".config/caramos-theme-applied");
    if !force && marker.exists() {
        return Ok(());
    }

    let themes_dir = Path::new("/usr/share/themes");
    let icons_dir = Path::new("/usr/share/icons");

    let gtk_theme = pick_first_existing(themes_dir, &["Cinnamon-Delight", "Arc"], "gtk-3.0")
        .unwrap_or_else(|| "Adwaita".to_string());
    let icon_theme = pick_first_existing(
        icons_dir,
        &["Tela-circle-light", "Tela-circle", "Papirus"],
        "index.theme",
    )
    .unwrap_or_else(|| "Papirus".to_string());
    let cursor_theme = pick_first_existing(
        icons_dir,
        &["Bibata-Modern-Classic", "breeze_cursors"],
        "cursors",
    )
    .unwrap_or_else(|| "breeze_cursors".to_string());

    let (ui_font, title_font) = if has_be_vietnam_pro_font() {
        ("Be Vietnam Pro 10", "Be Vietnam Pro Semi-Bold 10")
    } else {
        ("Noto Sans 10", "Noto Sans Semi-Bold 10")
    };

    match de {
        control::DesktopEnv::Gnome => {
            gsettings_set("org.gnome.desktop.interface", "icon-theme", &icon_theme);
            gsettings_set("org.gnome.desktop.interface", "cursor-theme", &cursor_theme);
            gsettings_set("org.gnome.desktop.interface", "font-name", ui_font);
            gsettings_set("org.gnome.desktop.interface", "document-font-name", ui_font);
            gsettings_set("org.gnome.desktop.interface", "font-hinting", "slight");
            gsettings_set(
                "org.gnome.desktop.interface",
                "font-antialiasing",
                "grayscale",
            );
            gsettings_set(
                "org.gnome.desktop.wm.preferences",
                "titlebar-font",
                title_font,
            );
            gsettings_set("org.gnome.desktop.interface", "clock-show-weekday", "true");
            gsettings_set("org.gnome.desktop.interface", "enable-hot-corners", "false");
            gsettings_set(
                "org.gnome.desktop.wm.preferences",
                "button-layout",
                ":minimize,maximize,close",
            );
        }
        control::DesktopEnv::Xfce => {
            control::xfconf_set("xsettings", "/Net/ThemeName", "string", &gtk_theme);
            control::xfconf_set("xsettings", "/Net/IconThemeName", "string", &icon_theme);
            control::xfconf_set("xsettings", "/Gtk/FontName", "string", ui_font);
            control::xfconf_set("xsettings", "/Gtk/CursorThemeName", "string", &cursor_theme);
            control::xfconf_set("xfwm4", "/general/theme", "string", &gtk_theme);
            control::xfconf_set("xfwm4", "/general/title_font", "string", title_font);
            gsettings_set("org.gnome.desktop.interface", "gtk-theme", &gtk_theme);
            gsettings_set("org.gnome.desktop.interface", "icon-theme", &icon_theme);
            gsettings_set("org.gnome.desktop.interface", "cursor-theme", &cursor_theme);
            gsettings_set("org.gnome.desktop.interface", "font-name", ui_font);
            gsettings_set("org.nemo.desktop", "computer-icon-visible", "false");
            gsettings_set("org.nemo.desktop", "home-icon-visible", "false");
            gsettings_set("org.nemo.desktop", "trash-icon-visible", "false");
            gsettings_set("org.nemo.desktop", "network-icon-visible", "false");
            gsettings_set("org.nemo.desktop", "volumes-visible", "true");
            gsettings_set("org.nemo.window-state", "side-pane-view", "tree");
            gsettings_set(
                "org.nemo.preferences",
                "show-image-thumbnails",
                "local-only",
            );
        }
        control::DesktopEnv::Cinnamon => {
            let shell_theme =
                pick_first_existing(themes_dir, &["Cinnamon-Delight", "Arc"], "cinnamon")
                    .unwrap_or_else(|| "Cinnamon-Delight".to_string());
            gsettings_set("org.cinnamon.theme", "name", &shell_theme);
            gsettings_set("org.cinnamon.desktop.interface", "gtk-theme", &gtk_theme);
            gsettings_set("org.cinnamon.desktop.interface", "icon-theme", &icon_theme);
            gsettings_set(
                "org.cinnamon.desktop.interface",
                "cursor-theme",
                &cursor_theme,
            );
            gsettings_set("org.cinnamon.desktop.interface", "font-name", ui_font);
            gsettings_set("org.cinnamon.desktop.wm.preferences", "theme", &gtk_theme);
            gsettings_set(
                "org.cinnamon.desktop.wm.preferences",
                "titlebar-font",
                title_font,
            );
            gsettings_set(
                "org.cinnamon.desktop.wm.preferences",
                "button-layout",
                ":minimize,maximize,close",
            );
            gsettings_set("org.gnome.desktop.interface", "gtk-theme", &gtk_theme);
            gsettings_set("org.gnome.desktop.interface", "icon-theme", &icon_theme);
            gsettings_set("org.gnome.desktop.interface", "cursor-theme", &cursor_theme);
            gsettings_set("org.gnome.desktop.interface", "font-name", ui_font);
            gsettings_set("org.gnome.desktop.wm.preferences", "theme", &gtk_theme);
        }
        control::DesktopEnv::Headless => return Ok(()),
    }

    let light_wp = control::find_themed_wallpaper(false);
    let dark_wp = control::find_themed_wallpaper(true);
    if let Some(ref uri) = light_wp {
        if de == control::DesktopEnv::Cinnamon {
            gsettings_set("org.cinnamon.desktop.background", "picture-uri", uri);
            gsettings_set("org.cinnamon.desktop.background", "picture-options", "zoom");
        }
        gsettings_set("org.gnome.desktop.background", "picture-uri", uri);
        gsettings_set("org.gnome.desktop.background", "picture-options", "zoom");
        if de == control::DesktopEnv::Xfce {
            let local = uri.strip_prefix("file://").unwrap_or(uri);
            crate::system_guards::apply_xfce_wallpaper_all_monitors(Path::new(local));
        }
    }
    if let Some(ref dark_uri) = dark_wp.or(light_wp) {
        gsettings_set("org.gnome.desktop.background", "picture-uri-dark", dark_uri);
    }

    let _ = Command::new("xdg-mime")
        .args([
            "default",
            "caramos-app-center-link.desktop",
            "x-scheme-handler/caramos-app",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = Command::new("xdg-mime")
        .args([
            "default",
            "caramos-deb-installer.desktop",
            "application/vnd.debian.binary-package",
            "application/x-deb",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    if !is_live_session() && Path::new("/usr/bin/flatpak").is_file() {
        // Chỉ thêm remote --user trên máy đã cài đặt (tránh ghi 20-40 MiB OSTree metadata vào Live tmpfs)
        let _ = Command::new("flatpak")
            .args([
                "remote-add",
                "--if-not-exists",
                "--user",
                "flathub",
                "https://dl.flathub.org/repo/flathub.flatpakrepo",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    atomic_write_bytes(&marker, b"1\n")
}
