#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing,
    unreachable_patterns,
    unused_must_use
)]

//! Trung tâm cập nhật CaramOS: giao diện giống `update-center.webp` của CaramOS gốc
//! (thẻ "Bản cập nhật mới" xanh rừng, phiên bản hiện tại -> khả dụng, các viên thông tin, danh sách
//! thay đổi và thanh dưới "Để sau" / "Cập nhật ngay"). Chỉ hỏi mật khẩu quản trị MỘT lần cho cả
//! bản OTA CaramOS, gói Debian và Flatpak hệ thống.

use caramos_desktop::{
    apply_gtk_renderer_guard, build_caramos_logo_image, install_caramos_css, invoke_self_pkexec,
    is_live_environment, launch_caramos_help_bug, open_external_url, private_download_dir,
    read_caramos_edition, read_caramos_version, resolve_self_exe_for_pkexec, CaramDesktopError,
};
use gtk4::glib;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::cell::{Cell, RefCell};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
use std::rc::Rc;
use std::thread;
use std::time::Duration;
use tempfile::NamedTempFile;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

const APP_ID: &str = "org.caramos.UpdateCenter";
const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/LocShadowVN/CaramOS-debian/releases?per_page=50";
const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/LocShadowVN/CaramOS-debian/releases/latest";
const VERSION_FILE: &str = "/etc/caramos-version";
const CHANNEL_FILE: &str = "/etc/caramos-channel";

type RescanSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type ScanSlot = Rc<RefCell<Option<UpdateScan>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdateChannel {
    Stable,
    Testing,
}

impl UpdateChannel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Testing => "testing",
        }
    }

    fn display_label(self) -> &'static str {
        match self {
            Self::Stable => "Ổn định",
            Self::Testing => "Thử nghiệm",
        }
    }

    fn flipped(self) -> Self {
        match self {
            Self::Stable => Self::Testing,
            Self::Testing => Self::Stable,
        }
    }
}

/// Thứ tự SemVer: Alpha < Beta < Testing < Rc < Stable
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PreRelease {
    Alpha(u32),
    Beta(u32),
    Testing(u32),
    Rc(u32),
    Stable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct CaramVersion {
    major: u32,
    minor: u32,
    patch: u32,
    pre: PreRelease,
}

#[derive(Debug, Clone)]
struct ReleaseAssetInfo {
    name: String,
    download_url: String,
    size_bytes: u64,
    expected_sha256: Option<String>,
}

#[derive(Debug, Clone)]
struct CaramOsReleaseUpdate {
    current_version: String,
    new_version: String,
    is_prerelease: bool,
    title: String,
    notes: String,
    html_url: String,
    ota_bundle: Option<ReleaseAssetInfo>,
}

#[derive(Debug, Clone)]
struct UpdateScan {
    channel: UpdateChannel,
    online: bool,
    caramos_release: Option<CaramOsReleaseUpdate>,
    apt_items: Vec<(String, String)>,
    flatpak_items: Vec<(String, String)>,
}

impl UpdateScan {
    fn total(&self) -> usize {
        usize::from(self.caramos_release.is_some())
            + self.apt_items.len()
            + self.flatpak_items.len()
    }

    fn has_installable_ota(&self) -> bool {
        self.caramos_release
            .as_ref()
            .and_then(|r| r.ota_bundle.as_ref())
            .is_some()
    }

    fn installable_count(&self) -> usize {
        usize::from(self.has_installable_ota()) + self.apt_items.len() + self.flatpak_items.len()
    }

    fn needs_reboot_hint(&self) -> bool {
        self.apt_items.iter().any(|(pkg, _)| {
            pkg.starts_with("linux-image")
                || pkg.starts_with("systemd")
                || pkg.starts_with("libc6")
                || pkg.starts_with("firmware-")
                || pkg.starts_with("nvidia")
        })
    }
}

#[derive(Debug)]
enum UpgradeEvent {
    Step {
        headline: String,
        log: String,
    },
    Done {
        ok: bool,
        detail: String,
        reboot: bool,
    },
}

#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

fn read_current_channel() -> UpdateChannel {
    let raw = fs::read_to_string(CHANNEL_FILE).unwrap_or_default();
    if raw.trim().eq_ignore_ascii_case("testing") {
        UpdateChannel::Testing
    } else if raw.trim().eq_ignore_ascii_case("stable") {
        UpdateChannel::Stable
    } else if read_caramos_version().contains('-') {
        UpdateChannel::Testing
    } else {
        UpdateChannel::Stable
    }
}

fn parse_trailing_num(rest: &str) -> u32 {
    let digits: String = rest
        .trim_start_matches(['.', '-', '_'])
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse::<u32>().unwrap_or(0)
}

fn parse_caram_version(raw: &str) -> Option<CaramVersion> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let without_build = cleaned.split('+').next().unwrap_or("");
    let (core, pre_raw) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts
        .next()
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(0);

    let pre = match pre_raw {
        None => PreRelease::Stable,
        Some(tag) => {
            let lower = tag.to_ascii_lowercase();
            if let Some(rest) = lower.strip_prefix("alpha") {
                PreRelease::Alpha(parse_trailing_num(rest))
            } else if let Some(rest) = lower.strip_prefix("beta") {
                PreRelease::Beta(parse_trailing_num(rest))
            } else if let Some(rest) = lower.strip_prefix("testing") {
                PreRelease::Testing(parse_trailing_num(rest))
            } else if let Some(rest) = lower.strip_prefix("test") {
                PreRelease::Testing(parse_trailing_num(rest))
            } else if let Some(rest) = lower.strip_prefix("rc") {
                PreRelease::Rc(parse_trailing_num(rest))
            } else {
                PreRelease::Testing(parse_trailing_num(&lower))
            }
        }
    };

    Some(CaramVersion {
        major,
        minor,
        patch,
        pre,
    })
}

#[cfg(test)]
fn is_newer_version(current: &str, candidate: &str) -> bool {
    match (parse_caram_version(current), parse_caram_version(candidate)) {
        (Some(cur), Some(cand)) => cand > cur,
        _ => false,
    }
}

fn user_agent() -> String {
    format!("caramos-update-center/{}", read_caramos_version())
}

fn is_hex_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn fetch_sha256_text(agent: &ureq::Agent, url: &str) -> Option<String> {
    let text = agent
        .get(url)
        .set("User-Agent", &user_agent())
        .call()
        .ok()?
        .into_string()
        .ok()?;
    let token = text.split_whitespace().next()?;
    is_hex_sha256(token).then(|| token.to_ascii_lowercase())
}

fn extract_asset_sha(agent: &ureq::Agent, assets: &[GhAsset], asset: &GhAsset) -> Option<String> {
    if let Some(hex) = asset
        .digest
        .as_deref()
        .and_then(|d| d.trim().strip_prefix("sha256:"))
        .filter(|h| is_hex_sha256(h))
    {
        return Some(hex.to_ascii_lowercase());
    }
    let sha_name = format!("{}.sha256", asset.name);
    let sha_asset = assets.iter().find(|a| a.name == sha_name)?;
    fetch_sha256_text(agent, &sha_asset.browser_download_url)
}

fn select_edition_ota_asset<'a>(assets: &'a [GhAsset], edition: &str) -> Option<&'a GhAsset> {
    let preferred = format!("caramos-ota-bundle-{}-amd64.tar.gz", edition);
    if let Some(exact) = assets.iter().find(|a| a.name == preferred) {
        return Some(exact);
    }
    // Chỉ bản Desktop mới tương thích ngược với tên gói chung cũ `caramos-ota-bundle-amd64.tar.gz`;
    // tuyệt đối không tải gói Desktop đè lên Education hoặc Server.
    if edition == "desktop" {
        return assets
            .iter()
            .find(|a| a.name == "caramos-ota-bundle-amd64.tar.gz");
    }
    None
}

fn should_allow_background_auto_update(
    battery_pct: Option<u8>,
    on_ac_power: bool,
    metered_network: bool,
    free_root_mib: Option<u64>,
) -> bool {
    if metered_network {
        return false;
    }
    if !on_ac_power && battery_pct.is_some_and(|b| b < 50) {
        return false;
    }
    if free_root_mib.is_some_and(|m| m < 2048) {
        return false;
    }
    true
}

fn read_battery_and_ac_state() -> (Option<u8>, bool) {
    let Ok(rd) = fs::read_dir("/sys/class/power_supply") else {
        return (None, true);
    };
    let mut cap = None;
    let mut on_ac = false;
    let mut saw_battery = false;
    for entry in rd.flatten() {
        let p = entry.path();
        let kind = fs::read_to_string(p.join("type")).unwrap_or_default();
        match kind.trim() {
            "Mains" => {
                if fs::read_to_string(p.join("online"))
                    .map(|s| s.trim() == "1")
                    .unwrap_or(false)
                {
                    on_ac = true;
                }
            }
            "Battery" => {
                saw_battery = true;
                if let Some(c) = fs::read_to_string(p.join("capacity"))
                    .ok()
                    .and_then(|s| s.trim().parse::<u8>().ok())
                {
                    cap = Some(c);
                }
                if fs::read_to_string(p.join("status"))
                    .map(|s| matches!(s.trim(), "Charging" | "Full"))
                    .unwrap_or(false)
                {
                    on_ac = true;
                }
            }
            _ => {}
        }
    }
    if !saw_battery {
        on_ac = true;
    }
    (cap, on_ac)
}

fn is_metered_connection() -> bool {
    Command::new("nmcli")
        .env("LC_ALL", "C")
        .args(["-t", "-f", "GENERAL.METERED", "device", "show"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.contains("yes"))
        })
        .unwrap_or(false)
}

fn read_free_root_mib() -> Option<u64> {
    let out = Command::new("df")
        .args(["-BM", "--output=avail", "/"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().nth(1)?.trim().trim_end_matches('M');
    line.parse::<u64>().ok()
}

/// Trả về `Err(())` khi không kết nối được GitHub, `Ok(None)` khi đã là bản mới nhất.
fn check_github_release_update(channel: UpdateChannel) -> Result<Option<CaramOsReleaseUpdate>, ()> {
    let current_str = read_caramos_version();
    let Some(current_ver) = parse_caram_version(&current_str) else {
        return Ok(None);
    };

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(12))
        .timeout_read(Duration::from_secs(20))
        .build();
    let releases: Vec<GhRelease> = if channel == UpdateChannel::Stable {
        match agent
            .get(GITHUB_LATEST_RELEASE_API)
            .set("User-Agent", &user_agent())
            .set("Accept", "application/vnd.github+json")
            .call()
        {
            Ok(resp) => match resp.into_json::<GhRelease>() {
                Ok(rel) => vec![rel],
                Err(_) => Vec::new(),
            },
            Err(ureq::Error::Status(404, _)) => Vec::new(),
            Err(_) => {
                let resp = agent
                    .get(GITHUB_RELEASES_API)
                    .set("User-Agent", &user_agent())
                    .set("Accept", "application/vnd.github+json")
                    .call()
                    .map_err(|_| ())?;
                resp.into_json().map_err(|_| ())?
            }
        }
    } else {
        let resp = agent
            .get(GITHUB_RELEASES_API)
            .set("User-Agent", &user_agent())
            .set("Accept", "application/vnd.github+json")
            .call()
            .map_err(|_| ())?;
        resp.into_json().map_err(|_| ())?
    };

    let mut best: Option<(CaramVersion, GhRelease)> = None;
    for rel in releases {
        if rel.draft {
            continue;
        }
        let Some(ver) = parse_caram_version(&rel.tag_name) else {
            continue;
        };
        let rel_is_pre = rel.prerelease || ver.pre != PreRelease::Stable;
        if channel == UpdateChannel::Stable && rel_is_pre {
            continue;
        }
        if ver <= current_ver {
            continue;
        }
        if best.as_ref().map(|(b, _)| ver > *b).unwrap_or(true) {
            best = Some((ver, rel));
        }
    }

    let Some((best_ver, rel)) = best else {
        return Ok(None);
    };
    let edition = read_caramos_edition();
    let ota_bundle = select_edition_ota_asset(&rel.assets, &edition).map(|a| ReleaseAssetInfo {
        name: a.name.clone(),
        download_url: a.browser_download_url.clone(),
        size_bytes: a.size,
        expected_sha256: extract_asset_sha(&agent, &rel.assets, a),
    });

    Ok(Some(CaramOsReleaseUpdate {
        current_version: current_str,
        new_version: rel
            .tag_name
            .trim()
            .trim_start_matches(['v', 'V'])
            .to_string(),
        is_prerelease: rel.prerelease || best_ver.pre != PreRelease::Stable,
        title: if rel.name.trim().is_empty() {
            rel.tag_name.clone()
        } else {
            rel.name.clone()
        },
        notes: rel.body.trim().to_string(),
        html_url: rel.html_url,
        ota_bundle,
    }))
}

fn scan_apt_upgradable() -> Vec<(String, String)> {
    let mut items = Vec::new();
    let Ok(out) = Command::new("apt")
        .args(["list", "--upgradable"])
        .env("LC_ALL", "C")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return items;
    };
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.starts_with("Listing") || !line.contains('/') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let pkg = parts
            .next()
            .and_then(|p| p.split('/').next())
            .unwrap_or("")
            .trim()
            .to_string();
        let ver = parts.next().unwrap_or("").trim().to_string();
        if !pkg.is_empty() {
            items.push((pkg, ver));
        }
    }
    items
}

fn scan_flatpak_updates() -> Vec<(String, String)> {
    let mut items = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for scope in ["--user", "--system"] {
        let Ok(out) = Command::new("flatpak")
            .args([
                "remote-ls",
                scope,
                "--updates",
                "--columns=application,name",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut cols = line.split('\t');
            let app_id = cols.next().unwrap_or("").trim().to_string();
            if app_id.is_empty() || !seen.insert(app_id.clone()) {
                continue;
            }
            let title = cols
                .next()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(app_id.as_str())
                .to_string();
            items.push((title, app_id));
        }
    }
    items
}

fn scan_pending_updates() -> UpdateScan {
    let channel = read_current_channel();
    let (online, caramos_release) = match check_github_release_update(channel) {
        Ok(rel) => (true, rel),
        Err(()) => (false, None),
    };
    UpdateScan {
        channel,
        online,
        caramos_release,
        apt_items: scan_apt_upgradable(),
        flatpak_items: scan_flatpak_updates(),
    }
}

// ============================================================================
// PHẦN CHẠY QUYỀN ROOT (qua `pkexec caramos-update-center --pkexec-...`)
// ============================================================================

/// Các vùng của hệ thống mà gói OTA CaramOS được phép ghi đè.
const OTA_ALLOWED_PREFIXES: &[&str] = &[
    "usr/local/bin/caramos-",
    "usr/share/backgrounds/caramos/",
    "usr/share/backgrounds/caramos-login.png",
    "usr/share/cinnamon-background-properties/caramos.xml",
    "usr/share/gnome-background-properties/caramos.xml",
    "usr/share/pixmaps/caramos-",
    "usr/share/icons/hicolor/",
    "usr/share/icons/Tela-circle/",
    "usr/share/applications/caramos-",
    "usr/share/cinnamon/applets/caramos-",
    "usr/share/cinnamon/styles.d/",
    "usr/share/gnome-shell/extensions/caramos-shell@caramos/",
    "usr/share/themes/CaramOS-",
    "usr/share/themes/Cinnamon-Delight",
    "usr/share/glib-2.0/schemas/",
    "usr/share/locale/vi/LC_MESSAGES/caramos-",
    "usr/share/caramos/",
    "usr/share/caramos-app-center/",
    "usr/share/plymouth/themes/caramos/",
    "usr/share/polkit-1/actions/org.caramos.policy",
    "usr/share/cups/usb/caramos-",
    "usr/lib/udev/rules.d/",
    "usr/lib/systemd/system/caramos-",
    "usr/lib/systemd/system/grub-common.service.d/caramos-",
    "usr/lib/systemd/user/caramos-",
    "usr/lib/systemd/user-environment-generators/60-caramos-",
    "etc/dconf/db/local.d/",
    "etc/default/earlyoom",
    "etc/modprobe.d/60-caramos-",
    "etc/sysctl.d/60-caramos-",
    "etc/systemd/journald.conf.d/60-caramos-",
    "etc/xdg/mimeapps.list",
    "etc/fastfetch/",
    "etc/xdg/fastfetch/",
    "etc/xdg/xfce4/",
    "etc/xdg/caramos-xfce/",
    "etc/xdg/autostart/caramos-",
    "etc/calamares/branding/caramos/",
    "etc/lightdm/",
    "etc/gdm3/",
    "etc/environment.d/60-caramos-",
    "etc/X11/Xsession.d/61caramos-",
    "etc/ssh/sshd_config.d/60-caramos-",
    "etc/default/grub.d/",
    "etc/kernel/postinst.d/99-caramos-limine",
    "etc/kernel/postrm.d/99-caramos-limine",
    "etc/systemd/zram-generator.conf",
    "etc/profile.d/caramos-",
    "boot/grub/themes/caramos/",
    "boot/limine/",
    "etc/caramos-version",
    "etc/caramos-release",
    "etc/caramos-edition",
    "etc/caramos-bootloader",
    "etc/caramos-report-url",
    "etc/caramos-freeze.conf",
    "etc/skel/.face",
    "etc/initramfs-tools/hooks/caramos-freeze",
    "etc/initramfs-tools/scripts/init-bottom/caramos-freeze",
    "usr/share/xfce4/helpers/caramos-terminal.desktop",
];

fn normalize_ota_entry(raw: &str) -> Option<&str> {
    let trimmed = raw.trim_end_matches(['\n', '\r']);
    if trimmed.is_empty() || trimmed.contains('\0') || trimmed.contains('\\') {
        return None;
    }
    let rel = trimmed.strip_prefix("./").unwrap_or(trimmed);
    if rel.starts_with('/') || rel.split('/').any(|seg| seg == "..") {
        return None;
    }
    Some(rel)
}

fn validate_ota_entry_path(raw: &str) -> bool {
    let Some(rel) = normalize_ota_entry(raw) else {
        return false;
    };
    if rel.is_empty() || rel == "." {
        return true;
    }
    if let Some(dir) = rel.strip_suffix('/') {
        // Thư mục: chỉ chấp nhận thư mục cha của vùng được phép hoặc nằm trong vùng được phép.
        let with_slash = format!("{}/", dir);
        return OTA_ALLOWED_PREFIXES
            .iter()
            .any(|p| p.starts_with(&with_slash) || with_slash.starts_with(p));
    }
    OTA_ALLOWED_PREFIXES.iter().any(|p| rel.starts_with(p))
}

fn valid_staged_bundle(path: &str) -> bool {
    path.ends_with(".tar.gz")
        && !path.contains("..")
        && path.contains("/caramos-staging-")
        && (path.starts_with("/run/user/") || path.starts_with("/tmp/caramos-staging-"))
        && Path::new(path)
            .symlink_metadata()
            .map(|m| m.file_type().is_file())
            .unwrap_or(false)
}

fn valid_version_string(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 40
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn atomic_write_root_line(dest: &Path, line: &str) -> Result<(), CaramDesktopError> {
    let Some(parent) = dest.parent() else {
        return Ok(());
    };
    let mut tmp = NamedTempFile::new_in(parent).map_err(|e| CaramDesktopError::Io {
        context: format!("Tạo tệp tạm cho '{}'", dest.display()),
        source: e,
    })?;
    writeln!(tmp, "{}", line).map_err(|e| CaramDesktopError::Io {
        context: format!("Ghi '{}'", dest.display()),
        source: e,
    })?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| CaramDesktopError::Io {
            context: format!("fsync '{}'", dest.display()),
            source: e,
        })?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o644));
    }
    tmp.persist(dest).map_err(|e| CaramDesktopError::Io {
        context: format!("Lưu '{}'", dest.display()),
        source: e.error,
    })?;
    Ok(())
}

fn run_privileged_set_channel(channel: &str) -> Result<(), CaramDesktopError> {
    if !matches!(channel, "stable" | "testing") {
        return Err(CaramDesktopError::InvalidTarget {
            arg: channel.to_string(),
            reason: "Kênh cập nhật chỉ chấp nhận 'stable' hoặc 'testing'",
        });
    }
    atomic_write_root_line(Path::new(CHANNEL_FILE), channel)
}

fn tar_listing(args: &[&str], bundle: &str) -> Result<Vec<String>, CaramDesktopError> {
    let out = Command::new("tar")
        .arg("--quoting-style=literal")
        .args(args)
        .arg(bundle)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "tar".to_string(),
            source: e,
        })?;
    if !out.status.success() {
        return Err(CaramDesktopError::CommandFailed {
            action: "tar (liệt kê gói OTA)".to_string(),
            detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(ToString::to_string)
        .collect())
}

fn validate_ota_tar_entry(name: &str, verbose_line: &str) -> bool {
    let kind = verbose_line.chars().next().unwrap_or('?');
    if !validate_ota_entry_path(name) {
        return false;
    }
    match kind {
        '-' | 'd' => true,
        'l' => {
            // Chỉ chấp nhận symlink tương đối cùng vùng cho phép (không bắt đầu bằng `/`, không chứa `..` hay `\`).
            let Some((_, raw_target)) = verbose_line.rsplit_once(" -> ") else {
                return false;
            };
            let target = raw_target.trim();
            if target.is_empty()
                || target.starts_with('/')
                || target.contains('\\')
                || target.contains('\0')
                || target.split('/').any(|seg| seg == "..")
            {
                return false;
            }
            let Some(rel_name) = normalize_ota_entry(name) else {
                return false;
            };
            let resolved = match rel_name.rsplit_once('/') {
                Some((parent, _)) => format!("{}/{}", parent, target),
                None => target.to_string(),
            };
            validate_ota_entry_path(&resolved)
        }
        _ => false,
    }
}

fn apply_ota_bundle(bundle_path: &str, new_version: &str) -> Result<(), CaramDesktopError> {
    if !valid_staged_bundle(bundle_path) {
        return Err(CaramDesktopError::InvalidTarget {
            arg: bundle_path.to_string(),
            reason: "Gói OTA không nằm trong vùng tải riêng của CaramOS",
        });
    }
    if !valid_version_string(new_version) {
        return Err(CaramDesktopError::InvalidTarget {
            arg: new_version.to_string(),
            reason: "Chuỗi phiên bản CaramOS không hợp lệ",
        });
    }

    let names = tar_listing(&["-tzf"], bundle_path)?;
    let verbose = tar_listing(&["-tvzf"], bundle_path)?;
    if names.len() != verbose.len() {
        return Err(CaramDesktopError::CommandFailed {
            action: "Kiểm tra gói OTA".to_string(),
            detail: "Danh sách tệp trong gói OTA không nhất quán".to_string(),
        });
    }
    for (name, line) in names.iter().zip(verbose.iter()) {
        if !validate_ota_tar_entry(name, line) {
            return Err(CaramDesktopError::InvalidTarget {
                arg: name.clone(),
                reason: "Gói OTA chứa mục ngoài vùng cho phép của CaramOS",
            });
        }
    }

    let out = Command::new("tar")
        .args([
            "--unlink-first",
            "--no-same-owner",
            "--no-overwrite-dir",
            "--no-same-permissions",
            "-xzf",
            bundle_path,
            "-C",
            "/",
        ])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "tar".to_string(),
            source: e,
        })?;
    if !out.status.success() {
        return Err(CaramDesktopError::CommandFailed {
            action: "Giải nén gói OTA".to_string(),
            detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }

    // Bảo đảm quyền thực thi 0755 bất kể umask của tiến trình root
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(rd) = fs::read_dir("/usr/local/bin") {
            for entry in rd.flatten() {
                if entry.file_name().to_string_lossy().starts_with("caramos-")
                    && entry.path().is_file()
                {
                    let _ = fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o755));
                }
            }
        }
        for hook in [
            "/etc/kernel/postinst.d/99-caramos-limine",
            "/etc/kernel/postrm.d/99-caramos-limine",
            "/etc/initramfs-tools/hooks/caramos-freeze",
            "/etc/initramfs-tools/scripts/init-bottom/caramos-freeze",
        ] {
            if Path::new(hook).is_file() {
                let _ = fs::set_permissions(hook, fs::Permissions::from_mode(0o755));
            }
        }
    }

    // Đồng bộ nguyên tử các tệp cấu hình hệ thống đặt trong /usr/share/caramos/ota-sys/
    if Path::new("/usr/local/bin/caramos-ui").is_file() {
        let _ = Command::new("/usr/local/bin/caramos-ui")
            .arg("sync-ota-sys")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    for (bin, args) in [
        ("/usr/bin/dconf", &["update"][..]),
        (
            "/usr/bin/glib-compile-schemas",
            &["/usr/share/glib-2.0/schemas"][..],
        ),
        (
            "/usr/bin/update-desktop-database",
            &["/usr/share/applications"][..],
        ),
        (
            "/usr/bin/gtk-update-icon-cache",
            &["-f", "-q", "/usr/share/icons/hicolor"][..],
        ),
        ("/usr/bin/udevadm", &["control", "--reload"][..]),
        ("/usr/bin/systemctl", &["daemon-reload"][..]),
    ] {
        if Path::new(bin).is_file() {
            let _ = Command::new(bin)
                .args(args)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
    let _ = fs::remove_file(bundle_path);
    let edition = read_caramos_edition();
    // Bảo đảm bộ sinh biến môi trường đồ họa thuần Rust (60-caramos-graphics) luôn gắn sẵn sau cập nhật OTA
    #[cfg(unix)]
    if edition != "server" && Path::new("/usr/local/bin/caramos-ui").is_file() {
        let gen_dir = Path::new("/usr/lib/systemd/user-environment-generators");
        if fs::create_dir_all(gen_dir).is_ok() {
            let gen_link = gen_dir.join("60-caramos-graphics");
            let _ = fs::remove_file(&gen_link);
            let _ = std::os::unix::fs::symlink("/usr/local/bin/caramos-ui", &gen_link);
        }
    }
    let bootloader = fs::read_to_string("/etc/caramos-bootloader")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "grub".to_string());
    let _ = atomic_write_root_line(
        Path::new("/etc/caramos-release"),
        &format!(
            "VERSION=\"{}\"\nCODENAME=\"trixie\"\nEDITION=\"{}\"\nBOOTLOADER=\"{}\"",
            new_version, edition, bootloader
        ),
    );
    atomic_write_root_line(Path::new(VERSION_FILE), new_version)
}

fn apt_upgrade() -> Result<(), CaramDesktopError> {
    const SAFE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
    let upd = Command::new("apt-get")
        .env("PATH", SAFE_PATH)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(["-o", "DPkg::Lock::Timeout=180", "update"])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "apt-get".to_string(),
            source: e,
        })?;
    if !upd.status.success() {
        eprintln!(
            "[WARN] apt-get update: {}",
            String::from_utf8_lossy(&upd.stderr).trim()
        );
    }
    let upg = Command::new("apt-get")
        .env("PATH", SAFE_PATH)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args([
            "-o",
            "DPkg::Lock::Timeout=180",
            "-o",
            "Dpkg::Options::=--force-confdef",
            "-o",
            "Dpkg::Options::=--force-confold",
            "full-upgrade",
            "-y",
        ])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "apt-get".to_string(),
            source: e,
        })?;
    if !upg.status.success() {
        return Err(CaramDesktopError::CommandFailed {
            action: "apt-get full-upgrade".to_string(),
            detail: String::from_utf8_lossy(&upg.stderr).trim().to_string(),
        });
    }
    let _ = Command::new("apt-get")
        .env("PATH", SAFE_PATH)
        .env("DEBIAN_FRONTEND", "noninteractive")
        .args(["-o", "DPkg::Lock::Timeout=180", "autoremove", "-y"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    Ok(())
}

fn flatpak_system_update() -> Result<(), CaramDesktopError> {
    if !Path::new("/usr/bin/flatpak").is_file() {
        return Ok(());
    }
    let out = Command::new("flatpak")
        .args(["update", "--system", "-y", "--noninteractive"])
        .output()
        .map_err(|e| CaramDesktopError::SpawnFailed {
            binary: "flatpak".to_string(),
            source: e,
        })?;
    if out.status.success() {
        Ok(())
    } else {
        Err(CaramDesktopError::CommandFailed {
            action: "flatpak update --system".to_string(),
            detail: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        })
    }
}

/// `--pkexec-full-update [--apt-upgrade] [--ota <gói> <phiên bản>] [--flatpak-system]`
fn run_privileged_full_update(args: &[String]) -> Result<(), CaramDesktopError> {
    let mut do_apt = false;
    let mut do_flatpak = false;
    let mut ota: Option<(String, String)> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--apt-upgrade" => do_apt = true,
            "--flatpak-system" => do_flatpak = true,
            "--ota" => {
                let (Some(bundle), Some(ver)) = (iter.next(), iter.next()) else {
                    return Err(CaramDesktopError::InvalidTarget {
                        arg: "--ota".to_string(),
                        reason: "Thiếu đường dẫn gói OTA hoặc phiên bản",
                    });
                };
                ota = Some((bundle.clone(), ver.clone()));
            }
            other => {
                return Err(CaramDesktopError::InvalidTarget {
                    arg: other.to_string(),
                    reason: "Tham số cập nhật không được hỗ trợ",
                })
            }
        }
    }

    let mut errors = Vec::new();
    if do_apt {
        println!("STEP Đang cập nhật các gói hệ thống Debian...");
        if let Err(e) = apt_upgrade() {
            errors.push(e.to_string());
        }
    }
    if let Some((bundle, ver)) = ota {
        println!("STEP Đang áp dụng bản cập nhật CaramOS {}...", ver);
        if let Err(e) = apply_ota_bundle(&bundle, &ver) {
            errors.push(e.to_string());
        }
    }
    if do_flatpak {
        println!("STEP Đang cập nhật ứng dụng Flatpak dùng chung...");
        if let Err(e) = flatpak_system_update() {
            errors.push(e.to_string());
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(CaramDesktopError::CommandFailed {
            action: "Cập nhật CaramOS".to_string(),
            detail: errors.join(" | "),
        })
    }
}

// ============================================================================
// PHẦN CHẠY QUYỀN NGƯỜI DÙNG
// ============================================================================

fn stream_download_verified(
    url: &str,
    dest_dir: &Path,
    file_name: &str,
    expected_sha256: &str,
) -> Result<PathBuf, CaramDesktopError> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(900))
        .build();
    let resp = agent
        .get(url)
        .set("User-Agent", &user_agent())
        .call()
        .map_err(|e| CaramDesktopError::Network {
            url: url.to_string(),
            reason: e.to_string(),
        })?;

    let mut reader = resp.into_reader();
    let mut tmp = NamedTempFile::new_in(dest_dir).map_err(|e| CaramDesktopError::Io {
        context: "Tạo tệp đệm tải xuống".to_string(),
        source: e,
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65_536];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| CaramDesktopError::Network {
                url: url.to_string(),
                reason: e.to_string(),
            })?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
            tmp.write_all(chunk).map_err(|e| CaramDesktopError::Io {
                context: "Ghi dữ liệu tải xuống".to_string(),
                source: e,
            })?;
        }
    }
    if hex::encode(hasher.finalize()) != expected_sha256.to_ascii_lowercase() {
        return Err(CaramDesktopError::ChecksumMismatch {
            file: file_name.to_string(),
        });
    }
    tmp.as_file()
        .sync_all()
        .map_err(|e| CaramDesktopError::Io {
            context: "fsync tệp tải về".to_string(),
            source: e,
        })?;
    #[cfg(unix)]
    {
        let _ = fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o644));
    }
    let safe_name: String = file_name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let dst = dest_dir.join(safe_name);
    tmp.persist(&dst).map_err(|e| CaramDesktopError::Io {
        context: format!("Lưu '{}'", dst.display()),
        source: e.error,
    })?;
    Ok(dst)
}

fn flatpak_user_update() -> Result<(), String> {
    let out = Command::new("flatpak")
        .args(["update", "--user", "-y", "--noninteractive"])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn has_system_flatpak_updates() -> bool {
    Command::new("flatpak")
        .args([
            "remote-ls",
            "--system",
            "--updates",
            "--columns=application",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .map(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
        .unwrap_or(false)
}

fn run_update_job(scan: UpdateScan, tx: async_channel::Sender<UpgradeEvent>) {
    let step = |headline: &str, log: &str| {
        let _ = tx.send_blocking(UpgradeEvent::Step {
            headline: headline.to_string(),
            log: log.to_string(),
        });
    };
    let mut errors: Vec<String> = Vec::new();
    let mut priv_args: Vec<String> = Vec::new();

    let mut downloaded_ota_path: Option<PathBuf> = None;
    if let Some(rel) = scan.caramos_release.as_ref() {
        if let Some(asset) = rel.ota_bundle.as_ref() {
            match asset.expected_sha256.as_deref() {
                None => errors.push(
                    "Bản phát hành thiếu mã SHA-256 cho gói OTA nên CaramOS không cài để đảm bảo an toàn."
                        .to_string(),
                ),
                Some(sha) => {
                    step(
                        &format!("Đang tải bản cập nhật CaramOS {}...", rel.new_version),
                        &format!("GET {}", asset.download_url),
                    );
                    match private_download_dir().and_then(|dir| {
                        stream_download_verified(&asset.download_url, &dir, &asset.name, sha)
                    }) {
                        Ok(path) => {
                            step("Đã tải và kiểm tra SHA-256 thành công.", &path.display().to_string());
                            priv_args.push("--ota".to_string());
                            priv_args.push(path.display().to_string());
                            priv_args.push(rel.new_version.clone());
                            downloaded_ota_path = Some(path);
                        }
                        Err(e) => errors.push(e.to_string()),
                    }
                }
            }
        }
    }
    if !scan.apt_items.is_empty() {
        priv_args.push("--apt-upgrade".to_string());
    }
    if !scan.flatpak_items.is_empty() && has_system_flatpak_updates() {
        priv_args.push("--flatpak-system".to_string());
    }

    if !priv_args.is_empty() {
        step(
            "Đang cài bản cập nhật (cần mật khẩu quản trị một lần)...",
            &format!(
                "pkexec caramos-update-center --pkexec-full-update {}",
                priv_args.join(" ")
            ),
        );
        let stream_res: Result<(), CaramDesktopError> = (|| {
            let exe = resolve_self_exe_for_pkexec()?;
            let mut cmd = Command::new("pkexec");
            cmd.arg(exe)
                .arg("--pkexec-full-update")
                .args(&priv_args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().map_err(|e| CaramDesktopError::SpawnFailed {
                binary: "pkexec".to_string(),
                source: e,
            })?;
            let stderr_handle = child.stderr.take().map(|err_pipe| {
                thread::spawn(move || {
                    let mut buf = Vec::new();
                    let mut reader = err_pipe;
                    let _ = reader.read_to_end(&mut buf);
                    buf
                })
            });
            if let Some(out_pipe) = child.stdout.take() {
                let reader = BufReader::new(out_pipe);
                for line in reader.lines().map_while(Result::ok) {
                    let trimmed = line.trim();
                    if let Some(msg) = trimmed.strip_prefix("STEP ") {
                        step(msg, trimmed);
                    } else if !trimmed.is_empty() {
                        step("Đang cài bản cập nhật...", trimmed);
                    }
                }
            }
            let status = child.wait().map_err(|e| CaramDesktopError::Io {
                context: "Chờ pkexec hoàn tất".to_string(),
                source: e,
            })?;
            let stderr_bytes = stderr_handle
                .and_then(|h| h.join().ok())
                .unwrap_or_default();
            if status.success() {
                Ok(())
            } else if matches!(status.code(), Some(126))
                || (matches!(status.code(), Some(127))
                    && !String::from_utf8_lossy(&stderr_bytes)
                        .to_ascii_lowercase()
                        .contains("no such file"))
            {
                Err(CaramDesktopError::AuthCancelled)
            } else {
                let detail = String::from_utf8_lossy(&stderr_bytes).trim().to_string();
                Err(CaramDesktopError::CommandFailed {
                    action: "pkexec --pkexec-full-update".to_string(),
                    detail: if detail.is_empty() {
                        "Thao tác cập nhật hệ thống thất bại".to_string()
                    } else {
                        detail
                    },
                })
            }
        })();
        match stream_res {
            Ok(()) => step("Đã cài xong phần hệ thống.", "OK"),
            Err(CaramDesktopError::AuthCancelled) => {
                if let Some(ref p) = downloaded_ota_path {
                    let _ = fs::remove_file(p);
                }
                let _ = tx.send_blocking(UpgradeEvent::Done {
                    ok: false,
                    detail: "Bạn đã hủy nhập mật khẩu quản trị nên chưa có gì thay đổi."
                        .to_string(),
                    reboot: false,
                });
                return;
            }
            Err(e) => {
                if let Some(ref p) = downloaded_ota_path {
                    let _ = fs::remove_file(p);
                }
                errors.push(e.to_string());
            }
        }
    }

    if !scan.flatpak_items.is_empty() {
        step(
            "Đang cập nhật ứng dụng Flathub của bạn...",
            "flatpak update --user -y",
        );
        if let Err(e) = flatpak_user_update() {
            errors.push(format!("Flatpak: {}", e));
        }
    }

    let reboot = errors.is_empty()
        && (scan.has_installable_ota()
            || scan.needs_reboot_hint()
            || Path::new("/run/reboot-required").exists());
    let detail = if errors.is_empty() {
        "CaramOS đã được cập nhật.".to_string()
    } else {
        errors.join("\n")
    };
    let _ = tx.send_blocking(UpgradeEvent::Done {
        ok: errors.is_empty(),
        detail,
        reboot,
    });
}

fn notify_updates_available(scan: &UpdateScan) {
    let body = match scan.caramos_release.as_ref() {
        Some(rel) => format!(
            "CaramOS {} đã sẵn sàng (đang dùng {}).",
            rel.new_version, rel.current_version
        ),
        None => format!("Có {} bản cập nhật cho hệ thống và ứng dụng.", scan.total()),
    };
    let Ok(out) = Command::new("notify-send")
        .args([
            "--app-name=CaramOS",
            "--icon=caramos-logo",
            "--wait",
            "--action=open=Xem bản cập nhật",
            "Có bản cập nhật mới",
            &body,
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return;
    };
    if String::from_utf8_lossy(&out.stdout).trim() == "open" {
        if let Ok(exe) = env::current_exe() {
            let _ = Command::new(exe)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    }
}

fn format_bytes(bytes: u64) -> String {
    let text = if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1_000_000_000.0)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1_000_000.0)
    } else {
        format!("{} KB", (bytes / 1024).max(1))
    };
    text.replace('.', ",")
}

fn exit_from(res: Result<(), CaramDesktopError>) -> ExitCode {
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", e);
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    apply_gtk_renderer_guard();
    let args: Vec<String> = env::args().collect();
    let rest: Vec<String> = args.iter().skip(2).cloned().collect();
    match args.get(1).map(String::as_str) {
        Some("--pkexec-full-update") => return exit_from(run_privileged_full_update(&rest)),
        Some("--pkexec-set-channel") => {
            return exit_from(run_privileged_set_channel(
                rest.first().map(String::as_str).unwrap_or(""),
            ))
        }
        Some("--help") | Some("-h") => {
            println!(
                "caramos-update-center [--check | --auto-check]\n\
                 \n\
                 Trung tâm cập nhật hệ thống CaramOS (OTA theo phiên bản, Debian 13 & Flathub)."
            );
            return ExitCode::SUCCESS;
        }
        Some("--check") => {
            if is_live_environment() {
                return ExitCode::SUCCESS;
            }
            let scan = scan_pending_updates();
            if scan.total() > 0 {
                notify_updates_available(&scan);
            }
            return ExitCode::SUCCESS;
        }
        Some("--auto-check") => {
            if is_live_environment() {
                return ExitCode::SUCCESS;
            }
            let (battery, on_ac) = read_battery_and_ac_state();
            if !should_allow_background_auto_update(
                battery,
                on_ac,
                is_metered_connection(),
                read_free_root_mib(),
            ) {
                return ExitCode::SUCCESS;
            }
            let scan = scan_pending_updates();
            if scan.total() > 0 {
                notify_updates_available(&scan);
            }
            return ExitCode::SUCCESS;
        }
        _ => {}
    }

    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(|application| {
        if let Some(win) = application.active_window() {
            win.present();
            return;
        }
        install_caramos_css();
        build_window(application);
    });
    if app.run_with_args(&["caramos-update-center"]) == glib::ExitCode::SUCCESS {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

// ============================================================================
// GIAO DIỆN GTK4 / LIBADWAITA
// ============================================================================

fn text_label(text: &str, classes: &[&str]) -> gtk4::Label {
    let lbl = gtk4::Label::new(Some(text));
    lbl.set_xalign(0.0);
    lbl.set_wrap(true);
    lbl.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    for class in classes {
        lbl.add_css_class(class);
    }
    lbl
}

fn version_box(caption: &str, version: &str) -> gtk4::Box {
    let b = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    b.add_css_class("update-ver-box");
    let cap = text_label(caption, &["secondary"]);
    cap.set_opacity(0.85);
    let ver = text_label(version, &["card-title"]);
    ver.set_markup(&format!(
        "<span size='large' weight='800' foreground='#ffffff'>{}</span>",
        glib::markup_escape_text(version)
    ));
    b.append(&cap);
    b.append(&ver);
    b
}

fn pill(caption: &str, value: &str) -> gtk4::Label {
    let lbl = gtk4::Label::new(None);
    lbl.set_markup(&format!(
        "{} <b>{}</b>",
        glib::markup_escape_text(caption),
        glib::markup_escape_text(value)
    ));
    lbl.add_css_class("update-pill");
    lbl
}

fn check_line(text: &str) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let mark = gtk4::Label::new(Some("✓"));
    mark.add_css_class("pro-mark");
    mark.set_valign(gtk4::Align::Start);
    row.append(&mark);
    let lbl = text_label(text, &["pro-line"]);
    lbl.set_hexpand(true);
    row.append(&lbl);
    row
}

fn build_hero(scan: &UpdateScan) -> gtk4::Box {
    let hero = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    hero.add_css_class("update-hero-card");
    let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 14);
    top.append(&build_caramos_logo_image(48));
    let texts = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    texts.set_hexpand(true);

    let (title, subtitle) = match scan.caramos_release.as_ref() {
        Some(rel) => ("Bản cập nhật mới".to_string(), rel.title.clone()),
        None if scan.total() > 0 => (
            "Có bản cập nhật hệ thống".to_string(),
            format!("{} gói và ứng dụng có phiên bản mới hơn.", scan.total()),
        ),
        None if !scan.online => (
            "Chưa kiểm tra được bản CaramOS mới".to_string(),
            "Không kết nối được máy chủ cập nhật. Hãy kiểm tra Internet rồi bấm làm mới."
                .to_string(),
        ),
        None => (
            "CaramOS đã là bản mới nhất".to_string(),
            "Máy của bạn đang dùng phiên bản mới nhất trên kênh đã chọn.".to_string(),
        ),
    };
    if scan.caramos_release.is_some() || scan.total() > 0 {
        let badge = gtk4::Label::new(Some("Bản cập nhật mới"));
        badge.add_css_class("update-hero-badge");
        badge.set_halign(gtk4::Align::Start);
        texts.append(&badge);
    }
    texts.append(&text_label(&title, &["hero-title-light"]));
    let sub = text_label(&subtitle, &["hero-subtitle"]);
    sub.set_opacity(0.9);
    texts.append(&sub);
    top.append(&texts);
    hero.append(&top);

    let versions = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let current = read_caramos_version();
    versions.append(&version_box("Phiên bản hiện tại", &current));
    if let Some(rel) = scan.caramos_release.as_ref() {
        let arrow = gtk4::Label::new(Some("→"));
        arrow.set_markup("<span size='x-large' weight='800' foreground='#ffffff'>→</span>");
        versions.append(&arrow);
        versions.append(&version_box("Phiên bản khả dụng", &rel.new_version));
    }
    hero.append(&versions);
    hero
}

fn build_window(app: &adw::Application) {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Trung tâm cập nhật")
        .default_width(760)
        .default_height(680)
        .icon_name("caramos-logo")
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&adw::WindowTitle::new(
        "CaramOS - Trung tâm cập nhật",
        "CaramOS · Debian 13",
    )));
    header.pack_start(&build_caramos_logo_image(22));
    let refresh_btn = gtk4::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.set_tooltip_text(Some("Kiểm tra lại"));
    let channel_btn = gtk4::Button::with_label("");
    channel_btn.add_css_class("flat");
    channel_btn.set_tooltip_text(Some("Đổi kênh cập nhật"));
    header.pack_end(&refresh_btn);
    header.pack_end(&channel_btn);
    root.append(&header);

    let stack = gtk4::Stack::new();
    stack.set_vexpand(true);
    stack.set_transition_type(gtk4::StackTransitionType::Crossfade);

    let checking = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    checking.set_valign(gtk4::Align::Center);
    checking.set_halign(gtk4::Align::Center);
    let spin = gtk4::Spinner::new();
    spin.set_size_request(40, 40);
    spin.start();
    checking.append(&spin);
    checking.append(&text_label(
        "Đang kiểm tra bản cập nhật CaramOS, Debian và Flathub...",
        &["dim-label"],
    ));
    stack.add_named(&checking, Some("checking"));

    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();
    let clamp = adw::Clamp::builder()
        .maximum_size(720)
        .margin_start(20)
        .margin_end(20)
        .margin_top(20)
        .margin_bottom(24)
        .build();
    let main_box = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    clamp.set_child(Some(&main_box));
    scroll.set_child(Some(&clamp));
    stack.add_named(&scroll, Some("main"));

    let prog_box = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    prog_box.set_margin_start(40);
    prog_box.set_margin_end(40);
    prog_box.set_margin_top(32);
    let prog_title = text_label("Đang cập nhật CaramOS", &["page-title"]);
    let prog_status = text_label("Đang chuẩn bị...", &[]);
    let prog_bar = gtk4::ProgressBar::new();
    let prog_hint = text_label(
        "Đừng tắt máy hay rút điện trong lúc cập nhật.",
        &["dim-label", "secondary"],
    );
    let log_buffer = gtk4::TextBuffer::new(None);
    let log_view = gtk4::TextView::with_buffer(&log_buffer);
    log_view.set_editable(false);
    log_view.set_monospace(true);
    log_view.set_wrap_mode(gtk4::WrapMode::WordChar);
    let log_scroll = gtk4::ScrolledWindow::builder()
        .min_content_height(160)
        .child(&log_view)
        .build();
    let log_exp = gtk4::Expander::new(Some("Xem chi tiết"));
    log_exp.set_child(Some(&log_scroll));
    prog_box.append(&prog_title);
    prog_box.append(&prog_status);
    prog_box.append(&prog_bar);
    prog_box.append(&prog_hint);
    prog_box.append(&log_exp);
    stack.add_named(&prog_box, Some("progress"));

    let done_page = adw::StatusPage::builder()
        .icon_name("emblem-ok-symbolic")
        .title("Đã cập nhật xong")
        .build();
    let done_actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    done_actions.set_halign(gtk4::Align::Center);
    let done_help = gtk4::Button::with_label("Nhờ giúp đỡ");
    done_help.add_css_class("pill-outline");
    let done_reboot = gtk4::Button::with_label("Khởi động lại ngay");
    done_reboot.add_css_class("pill");
    done_reboot.add_css_class("suggested-action");
    let done_close = gtk4::Button::with_label("Đóng");
    done_close.add_css_class("pill");
    done_actions.append(&done_help);
    done_actions.append(&done_close);
    done_actions.append(&done_reboot);
    done_page.set_child(Some(&done_actions));
    stack.add_named(&done_page, Some("done"));
    root.append(&stack);

    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    bar.add_css_class("install-bar");
    let bar_total = text_label("", &["bar-total"]);
    bar_total.set_hexpand(true);
    let later_btn = gtk4::Button::with_label("Để sau");
    later_btn.add_css_class("pill-outline");
    let update_btn = gtk4::Button::with_label("Cập nhật ngay");
    update_btn.add_css_class("pill");
    update_btn.add_css_class("suggested-action");
    bar.append(&bar_total);
    bar.append(&later_btn);
    bar.append(&update_btn);
    bar.set_visible(false);
    root.append(&bar);
    {
        let bar_vis = bar.clone();
        stack.connect_visible_child_name_notify(move |st| {
            let show = st.visible_child_name().as_deref() == Some("main");
            bar_vis.set_visible(show);
        });
    }

    toast_overlay.set_child(Some(&root));
    window.set_content(Some(&toast_overlay));

    let latest_scan: ScanSlot = Rc::new(RefCell::new(None));
    let busy = Rc::new(Cell::new(false));
    let last_log = Rc::new(RefCell::new(String::new()));
    let rescan_slot: RescanSlot = Rc::new(RefCell::new(None));

    let render = Rc::new({
        let main_box = main_box.clone();
        let bar_total = bar_total.clone();
        let update_btn = update_btn.clone();
        let channel_btn = channel_btn.clone();
        move |scan: &UpdateScan| {
            while let Some(child) = main_box.first_child() {
                main_box.remove(&child);
            }
            channel_btn.set_label(&format!("Kênh: {}", scan.channel.display_label()));
            main_box.append(&build_hero(scan));

            let pills = gtk4::FlowBox::new();
            pills.set_selection_mode(gtk4::SelectionMode::None);
            pills.set_column_spacing(8);
            pills.set_row_spacing(8);
            pills.set_max_children_per_line(4);
            pills.insert(&pill("Kênh cập nhật", scan.channel.display_label()), -1);
            if let Some(rel) = scan.caramos_release.as_ref() {
                pills.insert(
                    &pill(
                        "Mức độ",
                        if rel.is_prerelease {
                            "Thử nghiệm"
                        } else {
                            "Khuyến nghị"
                        },
                    ),
                    -1,
                );
                if let Some(asset) = rel.ota_bundle.as_ref() {
                    pills.insert(&pill("Dung lượng", &format_bytes(asset.size_bytes)), -1);
                }
            }
            if !scan.apt_items.is_empty() {
                pills.insert(&pill("Gói Debian", &scan.apt_items.len().to_string()), -1);
            }
            if !scan.flatpak_items.is_empty() {
                pills.insert(&pill("Flathub", &scan.flatpak_items.len().to_string()), -1);
            }
            main_box.append(&pills);

            if scan.total() > 0 {
                let card = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
                card.add_css_class("hw-card");
                card.append(&text_label("Bản cập nhật này gồm", &["card-title"]));
                if let Some(rel) = scan.caramos_release.as_ref() {
                    if rel.ota_bundle.is_some() {
                        card.append(&check_line(&format!(
                            "CaramOS {}: giao diện, ứng dụng và cấu hình mới của CaramOS",
                            rel.new_version
                        )));
                    } else {
                        card.append(&check_line(&format!(
                            "CaramOS {} chỉ có bản cài mới (ISO): xem hướng dẫn trên trang phát hành",
                            rel.new_version
                        )));
                    }
                }
                if !scan.apt_items.is_empty() {
                    card.append(&check_line(&format!(
                        "{} gói hệ thống Debian 13 (bản vá bảo mật và sửa lỗi)",
                        scan.apt_items.len()
                    )));
                }
                if !scan.flatpak_items.is_empty() {
                    let names: Vec<&str> = scan
                        .flatpak_items
                        .iter()
                        .take(4)
                        .map(|(n, _)| n.as_str())
                        .collect();
                    card.append(&check_line(&format!(
                        "{} ứng dụng Flathub: {}{}",
                        scan.flatpak_items.len(),
                        names.join(", "),
                        if scan.flatpak_items.len() > 4 {
                            "..."
                        } else {
                            ""
                        }
                    )));
                }
                if scan.needs_reboot_hint() || scan.has_installable_ota() {
                    card.append(&text_label(
                        "Cần khởi động lại máy sau khi cập nhật.",
                        &["secondary", "status-warn"],
                    ));
                }
                main_box.append(&card);
            }

            if let Some(rel) = scan.caramos_release.as_ref() {
                if !rel.notes.is_empty() {
                    let exp = gtk4::Expander::new(Some("Có gì mới trong bản này"));
                    let notes = text_label(&rel.notes, &["secondary"]);
                    notes.set_selectable(true);
                    notes.set_margin_top(6);
                    exp.set_child(Some(&notes));
                    main_box.append(&exp);
                }
                if rel.html_url.starts_with("https://") {
                    let link = gtk4::Button::with_label("Xem trang phát hành");
                    link.add_css_class("see-more");
                    link.add_css_class("flat");
                    link.set_halign(gtk4::Align::Start);
                    let url = rel.html_url.clone();
                    link.connect_clicked(move |_| open_external_url(&url));
                    main_box.append(&link);
                }
            }

            if !scan.apt_items.is_empty() {
                let exp = gtk4::Expander::new(Some(&format!(
                    "Danh sách {} gói Debian",
                    scan.apt_items.len()
                )));
                let text: Vec<String> = scan
                    .apt_items
                    .iter()
                    .map(|(p, v)| format!("{}  {}", p, v))
                    .collect();
                let lbl = text_label(&text.join("\n"), &["secondary", "dim-label"]);
                lbl.set_selectable(true);
                exp.set_child(Some(&lbl));
                main_box.append(&exp);
            }

            let count = scan.installable_count();
            if count == 0 {
                bar_total.set_text("Không có gì cần cập nhật");
                update_btn.set_sensitive(false);
            } else {
                bar_total.set_text(&format!("{} mục sẽ được cập nhật", count));
                update_btn.set_sensitive(true);
            }
        }
    });

    let rescan: Rc<dyn Fn()> = Rc::new({
        let stack = stack.clone();
        let refresh_btn = refresh_btn.clone();
        let update_btn = update_btn.clone();
        let latest = Rc::clone(&latest_scan);
        let render = Rc::clone(&render);
        move || {
            stack.set_visible_child_name("checking");
            refresh_btn.set_sensitive(false);
            update_btn.set_sensitive(false);
            let (tx, rx) = async_channel::bounded::<UpdateScan>(1);
            thread::spawn(move || {
                let _ = tx.send_blocking(scan_pending_updates());
            });
            let stack_d = stack.clone();
            let refresh_d = refresh_btn.clone();
            let latest_d = Rc::clone(&latest);
            let render_d = Rc::clone(&render);
            glib::spawn_future_local(async move {
                if let Ok(scan) = rx.recv().await {
                    render_d(&scan);
                    *latest_d.borrow_mut() = Some(scan);
                    refresh_d.set_sensitive(true);
                    stack_d.set_visible_child_name("main");
                }
            });
        }
    });
    *rescan_slot.borrow_mut() = Some(Rc::clone(&rescan));

    {
        let rescan = Rc::clone(&rescan);
        refresh_btn.connect_clicked(move |_| rescan());
    }
    {
        let window = window.clone();
        later_btn.connect_clicked(move |_| window.close());
    }
    {
        let window = window.clone();
        done_close.connect_clicked(move |_| window.close());
    }
    done_reboot.connect_clicked(|_| {
        let _ = Command::new("systemctl")
            .arg("reboot")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    });
    {
        let last_log = Rc::clone(&last_log);
        done_help.connect_clicked(move |_| {
            launch_caramos_help_bug(
                "Trung tâm cập nhật báo lỗi khi cập nhật CaramOS.",
                "update-center.log",
                &last_log.borrow(),
            );
        });
    }

    // Đổi kênh cập nhật Ổn định <-> Thử nghiệm
    {
        let window = window.clone();
        let latest = Rc::clone(&latest_scan);
        let toast = toast_overlay.clone();
        let slot = Rc::clone(&rescan_slot);
        let busy = Rc::clone(&busy);
        let ch_btn_self = channel_btn.clone();
        let upd_btn_guard = update_btn.clone();
        channel_btn.connect_clicked(move |_| {
            if busy.get() {
                return;
            }
            let current = latest
                .borrow()
                .as_ref()
                .map(|s| s.channel)
                .unwrap_or_else(read_current_channel);
            let target = current.flipped();
            let body = match target {
                UpdateChannel::Testing => "Kênh Thử nghiệm nhận bản vá và tính năng mới sớm (đang là kênh hoạt động chính trong giai đoạn Testing). Có thể còn lỗi phát sinh.",
                UpdateChannel::Stable => "Kênh Ổn định chỉ nhận các bản không gắn nhãn Pre-release. Trong giai đoạn Testing hiện tại, hãy chọn kênh Thử nghiệm để nhận bản sửa lỗi.",
            };
            let dlg = adw::MessageDialog::new(
                Some(&window),
                Some(&format!("Chuyển sang kênh {}?", target.display_label())),
                Some(body),
            );
            dlg.add_response("cancel", "Hủy");
            dlg.add_response("switch", "Chuyển kênh");
            dlg.set_response_appearance("switch", adw::ResponseAppearance::Suggested);
            dlg.set_close_response("cancel");
            let toast = toast.clone();
            let slot = Rc::clone(&slot);
            let busy_c = Rc::clone(&busy);
            let ch_c = ch_btn_self.clone();
            let upd_c = upd_btn_guard.clone();
            dlg.connect_response(None, move |_, resp| {
                if resp != "switch" || busy_c.get() {
                    return;
                }
                busy_c.set(true);
                ch_c.set_sensitive(false);
                upd_c.set_sensitive(false);
                let (tx, rx) = async_channel::bounded::<Result<(), CaramDesktopError>>(1);
                thread::spawn(move || {
                    let _ = tx.send_blocking(invoke_self_pkexec(
                        "--pkexec-set-channel",
                        &[target.as_str().to_string()],
                    ));
                });
                let toast = toast.clone();
                let slot = Rc::clone(&slot);
                let busy_d = Rc::clone(&busy_c);
                let ch_d = ch_c.clone();
                let upd_d = upd_c.clone();
                glib::spawn_future_local(async move {
                    let res = rx.recv().await;
                    busy_d.set(false);
                    ch_d.set_sensitive(true);
                    match res {
                        Ok(Ok(())) => {
                            toast.add_toast(adw::Toast::new(&format!(
                                "Đã chuyển sang kênh {}",
                                target.display_label()
                            )));
                            let f = slot.borrow().as_ref().map(Rc::clone);
                            if let Some(f) = f {
                                f();
                            }
                        }
                        Ok(Err(e)) => {
                            upd_d.set_sensitive(true);
                            toast.add_toast(adw::Toast::new(&e.to_string()));
                        }
                        Err(_) => {
                            upd_d.set_sensitive(true);
                        }
                    }
                });
            });
            dlg.present();
        });
    }

    // Cập nhật ngay
    {
        let stack = stack.clone();
        let latest = Rc::clone(&latest_scan);
        let busy = Rc::clone(&busy);
        let refresh_btn = refresh_btn.clone();
        let channel_btn = channel_btn.clone();
        let later_btn = later_btn.clone();
        let update_btn_c = update_btn.clone();
        let prog_status = prog_status.clone();
        let prog_bar = prog_bar.clone();
        let log_buffer = log_buffer.clone();
        let done_page = done_page.clone();
        let done_help = done_help.clone();
        let done_reboot = done_reboot.clone();
        let last_log = Rc::clone(&last_log);
        let app = app.clone();
        let window = window.clone();
        update_btn.connect_clicked(move |_| {
            if busy.get() {
                return;
            }
            let Some(scan) = latest.borrow().clone() else {
                return;
            };
            busy.set(true);
            for w in [&refresh_btn, &channel_btn, &later_btn, &update_btn_c] {
                w.set_sensitive(false);
            }
            log_buffer.set_text("");
            last_log.borrow_mut().clear();
            prog_status.set_text("Đang chuẩn bị...");
            stack.set_visible_child_name("progress");
            let hold = app.hold();

            let pulse_flag = Rc::clone(&busy);
            let pulse_bar = prog_bar.clone();
            glib::timeout_add_local(Duration::from_millis(120), move || {
                if pulse_flag.get() {
                    pulse_bar.pulse();
                    glib::ControlFlow::Continue
                } else {
                    glib::ControlFlow::Break
                }
            });

            let (tx, rx) = async_channel::unbounded::<UpgradeEvent>();
            thread::spawn(move || run_update_job(scan, tx));

            let busy_d = Rc::clone(&busy);
            let stack_d = stack.clone();
            let prog_status_d = prog_status.clone();
            let log_d = log_buffer.clone();
            let last_log_d = Rc::clone(&last_log);
            let done_page_d = done_page.clone();
            let done_help_d = done_help.clone();
            let done_reboot_d = done_reboot.clone();
            let widgets = [
                refresh_btn.clone(),
                channel_btn.clone(),
                later_btn.clone(),
                update_btn_c.clone(),
            ];
            let window_d = window.clone();
            let app_d = app.clone();
            glib::spawn_future_local(async move {
                let _hold = hold;
                while let Ok(ev) = rx.recv().await {
                    match ev {
                        UpgradeEvent::Step { headline, log } => {
                            prog_status_d.set_text(&headline);
                            let line = format!("{}\n", log);
                            let mut end = log_d.end_iter();
                            log_d.insert(&mut end, &line);
                            last_log_d.borrow_mut().push_str(&line);
                        }
                        UpgradeEvent::Done { ok, detail, reboot } => {
                            busy_d.set(false);
                            for w in &widgets {
                                w.set_sensitive(true);
                            }
                            last_log_d.borrow_mut().push_str(&detail);
                            if ok {
                                done_page_d.set_icon_name(Some("emblem-ok-symbolic"));
                                done_page_d.set_title("Đã cập nhật xong");
                                done_page_d.set_description(Some(if reboot {
                                    "Hãy khởi động lại máy để dùng phiên bản mới."
                                } else {
                                    "Máy của bạn đã là bản mới nhất."
                                }));
                            } else {
                                done_page_d.set_icon_name(Some("dialog-warning-symbolic"));
                                done_page_d.set_title("Chưa cập nhật xong");
                                done_page_d.set_description(Some(&detail));
                            }
                            done_help_d.set_visible(!ok);
                            done_reboot_d.set_visible(ok && reboot);
                            stack_d.set_visible_child_name("done");
                            if !window_d.is_active() {
                                let n = gtk4::gio::Notification::new(if ok {
                                    "Đã cập nhật CaramOS"
                                } else {
                                    "Cập nhật CaramOS chưa xong"
                                });
                                n.set_body(Some(&detail));
                                app_d.send_notification(Some("caramos-update-done"), &n);
                            }
                            break;
                        }
                    }
                }
            });
        });
    }

    {
        let busy = Rc::clone(&busy);
        let toast = toast_overlay.clone();
        window.connect_close_request(move |_| {
            if busy.get() {
                toast.add_toast(adw::Toast::new(
                    "Đang cập nhật, vui lòng chờ xong rồi đóng cửa sổ.",
                ));
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }

    rescan();
    window.present();
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn semver_orders_testing_rc_and_stable_strictly() {
        assert!(is_newer_version("0.1.0", "v0.1.1-testing.1"));
        assert!(is_newer_version("0.1.1-testing.1", "v0.1.1-testing.2"));
        assert!(is_newer_version("0.1.1-testing.2", "v0.1.1-rc.1"));
        assert!(is_newer_version("0.1.1-rc.1", "v0.1.1"));
        assert!(!is_newer_version("0.1.1", "v0.1.1-testing.9"));
        assert!(!is_newer_version("0.1.1", "v0.1.1"));
    }

    #[test]
    fn ota_path_validator_blocks_traversal_and_system_binaries() {
        assert!(validate_ota_entry_path(
            "./usr/local/bin/caramos-app-center"
        ));
        assert!(validate_ota_entry_path(
            "usr/share/cinnamon/applets/caramos-control-center@caramos/applet.js"
        ));
        assert!(validate_ota_entry_path(
            "usr/share/locale/vi/LC_MESSAGES/caramos-control-center.mo"
        ));
        assert!(validate_ota_entry_path("./usr/local/bin/"));
        assert!(validate_ota_entry_path("./"));
        assert!(!validate_ota_entry_path("./usr/bin/"));
        assert!(!validate_ota_entry_path("./etc/sudoers.d/"));
        assert!(!validate_ota_entry_path("../etc/shadow"));
        assert!(!validate_ota_entry_path(
            "usr/share/backgrounds/caramos/../../../etc/shadow"
        ));
        assert!(!validate_ota_entry_path("/etc/passwd"));
        assert!(!validate_ota_entry_path("usr/bin/sudo"));
        assert!(validate_ota_entry_path(
            "./usr/share/caramos/templates/vi/Trình chiếu PowerPoint.pptx"
        ));
        assert!(validate_ota_tar_entry(
            "./usr/share/backgrounds/caramos/default.png",
            "lrwxrwxrwx root/root 0 2026-01-01 00:00 ./usr/share/backgrounds/caramos/default.png -> 03-sage-mist-2k.jpg"
        ));
        assert!(!validate_ota_tar_entry(
            "./usr/share/backgrounds/caramos/evil.png",
            "lrwxrwxrwx root/root 0 2026-01-01 00:00 ./usr/share/backgrounds/caramos/evil.png -> /etc/shadow"
        ));
        assert!(!validate_ota_tar_entry(
            "./usr/share/backgrounds/caramos/evil2.png",
            "lrwxrwxrwx root/root 0 2026-01-01 00:00 ./usr/share/backgrounds/caramos/evil2.png -> ../../../../etc/shadow"
        ));
    }

    #[test]
    fn staged_bundle_must_live_in_private_staging_dir() {
        assert!(!valid_staged_bundle("/tmp/evil.tar.gz"));
        assert!(!valid_staged_bundle(
            "/home/user/caramos-staging-1000/x.tar.gz"
        ));
        assert!(valid_version_string("0.1.1-testing.2"));
        assert!(!valid_version_string("1.0;rm -rf /"));
    }

    #[test]
    fn edition_ota_selector_allowlist_and_auto_update_guard_work() {
        let assets = vec![
            GhAsset {
                name: "caramos-ota-bundle-desktop-amd64.tar.gz".to_string(),
                browser_download_url: "https://example.invalid/desktop.tar.gz".to_string(),
                size: 100,
                digest: None,
            },
            GhAsset {
                name: "caramos-ota-bundle-education-amd64.tar.gz".to_string(),
                browser_download_url: "https://example.invalid/edu.tar.gz".to_string(),
                size: 90,
                digest: None,
            },
            GhAsset {
                name: "caramos-ota-bundle-amd64.tar.gz".to_string(),
                browser_download_url: "https://example.invalid/generic.tar.gz".to_string(),
                size: 80,
                digest: None,
            },
        ];
        assert_eq!(
            select_edition_ota_asset(&assets, "education").map(|a| a.name.as_str()),
            Some("caramos-ota-bundle-education-amd64.tar.gz")
        );
        // Server và Education tuyệt đối không nhận gói Desktop chung
        assert!(select_edition_ota_asset(&assets, "server").is_none());
        assert_eq!(
            select_edition_ota_asset(&assets, "desktop").map(|a| a.name.as_str()),
            Some("caramos-ota-bundle-desktop-amd64.tar.gz")
        );

        assert!(validate_ota_entry_path(
            "usr/share/gnome-shell/extensions/caramos-shell@caramos/extension.js"
        ));
        assert!(validate_ota_entry_path(
            "etc/xdg/caramos-xfce/xfce4/xfconf/xfce-perchannel-xml/xfce4-panel.xml"
        ));
        assert!(validate_ota_entry_path(
            "etc/kernel/postinst.d/99-caramos-limine"
        ));
        assert!(validate_ota_entry_path(
            "etc/environment.d/60-caramos-im.conf"
        ));
        assert!(validate_ota_entry_path("etc/X11/Xsession.d/61caramos-xfce"));
        assert!(validate_ota_entry_path(
            "etc/ssh/sshd_config.d/60-caramos-server.conf"
        ));
        assert!(validate_ota_entry_path("etc/skel/.face"));
        assert!(validate_ota_entry_path(
            "usr/share/icons/Tela-circle/scalable/apps/distributor-logo.svg"
        ));
        assert!(validate_ota_entry_path(
            "usr/share/caramos/ota-sys/etc/default/earlyoom"
        ));
        assert!(validate_ota_tar_entry(
            "./usr/local/bin/caramos-terminal",
            "lrwxrwxrwx root/root 0 2026-01-01 00:00 ./usr/local/bin/caramos-terminal -> caramos-ui"
        ));

        assert!(should_allow_background_auto_update(
            Some(80),
            false,
            false,
            Some(8192)
        ));
        assert!(!should_allow_background_auto_update(
            Some(30),
            false,
            false,
            Some(8192)
        ));
        assert!(should_allow_background_auto_update(
            Some(30),
            true,
            false,
            Some(8192)
        ));
        assert!(!should_allow_background_auto_update(
            Some(95),
            true,
            true,
            Some(8192)
        ));
        assert!(!should_allow_background_auto_update(
            Some(95),
            true,
            false,
            Some(1024)
        ));
    }
}
