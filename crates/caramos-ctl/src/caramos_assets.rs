use crate::{
    atomic_write_file, atomic_write_file_mode, copy_directory_tree_overlay, CaramCtlError,
};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use tempfile::NamedTempFile;
use walkdir::WalkDir;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

/// CSS chuẩn 3 đảo nổi (Island Dock) của CaramOS gốc (`border-radius: 999px`, không dùng `border:`).
const CARAMOS_LIGHT_DOCK_CSS: &str = r##"
/* CARAMOS_20260803120000_PANEL_DOCKS_START */
#panel {
  background-color: transparent;
}

.panelLeft {
  background-color: transparent;
  box-shadow: none;
}

.panelLeft .applet-box {
  background-color: rgba(247, 243, 233, 0.82);
  border-radius: 999px;
  box-shadow: inset 0 0 0 1px rgba(31, 79, 50, 0.14);
  margin-top: 4px;
  margin-bottom: 4px;
}

.panelCenter {
  background-color: rgba(247, 243, 233, 0.82);
  border-radius: 999px;
  box-shadow: inset 0 0 0 1px rgba(31, 79, 50, 0.14);
  margin-top: 4px;
  margin-bottom: 4px;
  padding-left: 0;
  padding-right: 0;
}

.panelCenter .grouped-window-list-box {
  spacing: 0;
}

.panelCenter .grouped-window-list-item-box {
  margin-left: 0;
}

.panelCenter .grouped-window-list-item-box:hover,
.panelCenter .grouped-window-list-item-box:focus {
  border-radius: 999px;
}

.panelRight {
  background-color: rgba(247, 243, 233, 0.82);
  border-radius: 999px;
  box-shadow: inset 0 0 0 1px rgba(31, 79, 50, 0.14);
  margin-top: 4px;
  margin-bottom: 4px;
}

.panelRight > .applet-box:hover,
.panelRight > .applet-box:checked,
.panelRight > .systray .applet-box:hover,
.panelRight > .systray .applet-box:checked {
  background-color: rgba(239, 230, 239, 0.69);
  border-radius: 999px;
}

.grouped-window-list-item-box.top:active,
.grouped-window-list-item-box.bottom:active,
.grouped-window-list-item-box.top:checked,
.grouped-window-list-item-box.bottom:checked {
  border-color: transparent;
}

.caramos-running-dot {
  width: 3px;
  height: 3px;
  min-width: 3px;
  min-height: 3px;
  border-radius: 999px;
  background-color: #1f9ede;
}
/* CARAMOS_20260803120000_PANEL_DOCKS_END */
"##;

fn download_archive(url: &str, dir: &Path) -> Result<PathBuf, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(240))
        .build();
    let resp = agent
        .get(url)
        .set("User-Agent", "caramos-ctl/0.1")
        .call()
        .map_err(|e| e.to_string())?;
    let mut reader = resp.into_reader();
    let mut tmp = NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    let mut buf = [0u8; 65_536];
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            tmp.write_all(chunk).map_err(|e| e.to_string())?;
        }
    }
    tmp.as_file().sync_all().map_err(|e| e.to_string())?;
    let (_, path) = tmp.keep().map_err(|e| e.error.to_string())?;
    Ok(path)
}

fn run_ok(bin: &str, args: &[&str]) -> bool {
    Command::new(bin)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Giải mã chuỗi đặt trong ngoặc kép của tệp GNU gettext `.po`.
pub(crate) fn unquote_po_string(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

/// Đọc bảng dịch `msgid -> msgstr` từ tệp `.po` bằng Rust thuần (bỏ qua mục `fuzzy`).
pub(crate) fn parse_po_translations(po_text: &str) -> HashMap<String, String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Field {
        None,
        MsgCtxt,
        MsgId,
        MsgIdPlural,
        MsgStr,
    }

    let mut map = HashMap::new();
    let mut cur_ctx = String::new();
    let mut has_ctx = false;
    let mut cur_id = String::new();
    let mut cur_plural = String::new();
    let mut has_plural = false;
    let mut cur_str = String::new();
    let mut saw_id = false;
    let mut field = Field::None;
    let mut fuzzy = false;

    let flush = |map: &mut HashMap<String, String>,
                 ctx: &mut String,
                 has_ctx_flag: &mut bool,
                 id: &mut String,
                 plural: &mut String,
                 has_plural_flag: &mut bool,
                 tr: &mut String,
                 saw_id_flag: &mut bool,
                 fuzzy_flag: &mut bool| {
        if *saw_id_flag && !*fuzzy_flag && !tr.is_empty() {
            let mut key = if *has_ctx_flag {
                format!("{}\x04{}", ctx, id)
            } else {
                std::mem::take(id)
            };
            if *has_plural_flag && !plural.is_empty() {
                key.push('\0');
                key.push_str(plural);
            }
            map.insert(key, std::mem::take(tr));
        }
        ctx.clear();
        *has_ctx_flag = false;
        id.clear();
        plural.clear();
        *has_plural_flag = false;
        tr.clear();
        *saw_id_flag = false;
        *fuzzy_flag = false;
    };

    for raw_line in po_text.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            flush(
                &mut map,
                &mut cur_ctx,
                &mut has_ctx,
                &mut cur_id,
                &mut cur_plural,
                &mut has_plural,
                &mut cur_str,
                &mut saw_id,
                &mut fuzzy,
            );
            field = Field::None;
            continue;
        }
        if line.starts_with("#,") && line.contains("fuzzy") {
            fuzzy = true;
            continue;
        }
        if line.starts_with('#') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("msgctxt ") {
            if field == Field::MsgStr {
                flush(
                    &mut map,
                    &mut cur_ctx,
                    &mut has_ctx,
                    &mut cur_id,
                    &mut cur_plural,
                    &mut has_plural,
                    &mut cur_str,
                    &mut saw_id,
                    &mut fuzzy,
                );
            }
            cur_ctx = unquote_po_string(rest).unwrap_or_default();
            has_ctx = true;
            field = Field::MsgCtxt;
        } else if let Some(rest) = line.strip_prefix("msgid ") {
            if field == Field::MsgStr {
                flush(
                    &mut map,
                    &mut cur_ctx,
                    &mut has_ctx,
                    &mut cur_id,
                    &mut cur_plural,
                    &mut has_plural,
                    &mut cur_str,
                    &mut saw_id,
                    &mut fuzzy,
                );
            }
            cur_id = unquote_po_string(rest).unwrap_or_default();
            saw_id = true;
            field = Field::MsgId;
        } else if let Some(rest) = line.strip_prefix("msgid_plural ") {
            cur_plural = unquote_po_string(rest).unwrap_or_default();
            has_plural = true;
            field = Field::MsgIdPlural;
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            cur_str = unquote_po_string(rest).unwrap_or_default();
            field = Field::MsgStr;
        } else if let Some(rest) = line.strip_prefix("msgstr[0] ") {
            cur_str = unquote_po_string(rest).unwrap_or_default();
            field = Field::MsgStr;
        } else if line.starts_with("msgstr[") {
            field = Field::None;
        } else if line.starts_with('"') {
            if let Some(piece) = unquote_po_string(line) {
                match field {
                    Field::MsgCtxt => cur_ctx.push_str(&piece),
                    Field::MsgId => cur_id.push_str(&piece),
                    Field::MsgIdPlural => cur_plural.push_str(&piece),
                    Field::MsgStr => cur_str.push_str(&piece),
                    Field::None => {}
                }
            }
        }
    }
    flush(
        &mut map,
        &mut cur_ctx,
        &mut has_ctx,
        &mut cur_id,
        &mut cur_plural,
        &mut has_plural,
        &mut cur_str,
        &mut saw_id,
        &mut fuzzy,
    );
    map
}

/// Biên dịch bảng dịch sang tệp nhị phân GNU gettext `.mo` chuẩn (`0x950412de` little-endian) bằng Rust thuần.
/// Luôn giữ/bổ sung tiêu đề MIME UTF-8 (`msgid ""`) để glibc `loadmsgcat` giải mã đúng tiếng Việt và dạng số nhiều.
pub(crate) fn compile_mo_binary(entries: &HashMap<String, String>) -> Vec<u8> {
    const DEFAULT_HEADER: &[u8] =
        b"Content-Type: text/plain; charset=UTF-8\nContent-Transfer-Encoding: 8bit\nPlural-Forms: nplurals=1; plural=0;\n";
    let mut sorted: BTreeMap<&[u8], &[u8]> = BTreeMap::new();
    for (k, v) in entries {
        if !v.is_empty() {
            sorted.insert(k.as_bytes(), v.as_bytes());
        }
    }
    sorted.entry(b"").or_insert(DEFAULT_HEADER);
    let count = sorted.len() as u32;
    let orig_tab_offset: u32 = 28;
    let trans_tab_offset: u32 = orig_tab_offset.saturating_add(count.saturating_mul(8));
    let strings_offset: u32 = trans_tab_offset.saturating_add(count.saturating_mul(8));

    let mut orig_tab = Vec::with_capacity((count as usize).saturating_mul(8));
    let mut trans_tab = Vec::with_capacity((count as usize).saturating_mul(8));
    let mut pool = Vec::new();

    for &k in sorted.keys() {
        let off = strings_offset.saturating_add(pool.len() as u32);
        orig_tab.extend_from_slice(&(k.len() as u32).to_le_bytes());
        orig_tab.extend_from_slice(&off.to_le_bytes());
        pool.extend_from_slice(k);
        pool.push(0);
    }
    for &v in sorted.values() {
        let off = strings_offset.saturating_add(pool.len() as u32);
        trans_tab.extend_from_slice(&(v.len() as u32).to_le_bytes());
        trans_tab.extend_from_slice(&off.to_le_bytes());
        pool.extend_from_slice(v);
        pool.push(0);
    }

    let mut out = Vec::with_capacity(28 + orig_tab.len() + trans_tab.len() + pool.len());
    out.extend_from_slice(&0x9504_12de_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&orig_tab_offset.to_le_bytes());
    out.extend_from_slice(&trans_tab_offset.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&orig_tab);
    out.extend_from_slice(&trans_tab);
    out.extend_from_slice(&pool);
    out
}

/// Chuyển tệp mẫu `.nemo_action.in` (`_Name=...`, `_Comment=...`) thành `.nemo_action` hợp lệ kèm bản dịch tiếng Việt.
pub(crate) fn render_localized_nemo_action(
    template: &str,
    vi_map: &HashMap<String, String>,
) -> String {
    let mut out = String::with_capacity(template.len() + 128);
    for line in template.lines() {
        if let Some(rest) = line.strip_prefix('_') {
            if let Some((key, val)) = rest.split_once('=') {
                let key_t = key.trim();
                let val_t = val.trim();
                out.push_str(key_t);
                out.push('=');
                out.push_str(val_t);
                out.push('\n');
                if let Some(vi_val) = vi_map.get(val_t) {
                    out.push_str(key_t);
                    out.push_str("[vi]=");
                    out.push_str(vi_val);
                    out.push('\n');
                }
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn find_spice_payload_dir(root: &Path, uuid: &str) -> Option<PathBuf> {
    let action_file = format!("{}.nemo_action", uuid);
    let action_tpl = format!("{}.nemo_action.in", uuid);
    WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
        .find(|e| {
            e.file_type().is_dir()
                && e.file_name() == uuid
                && e.path()
                    .parent()
                    .and_then(|p| p.file_name())
                    .map(|n| n == "files")
                    .unwrap_or(false)
                && (e.path().join("applet.js").is_file()
                    || e.path().join("metadata.json").is_file()
                    || e.path().join(&action_file).is_file()
                    || e.path().join(&action_tpl).is_file())
        })
        .or_else(|| {
            WalkDir::new(root)
                .into_iter()
                .filter_map(Result::ok)
                .find(|e| {
                    e.file_type().is_dir()
                        && e.file_name() == uuid
                        && (e.path().join("applet.js").is_file()
                            || e.path().join("metadata.json").is_file()
                            || e.path().join(&action_file).is_file()
                            || e.path().join(&action_tpl).is_file())
                })
        })
        .map(|e| e.into_path())
}

fn find_spice_vi_po(extract_dir: &Path, uuid: &str) -> HashMap<String, String> {
    for entry in WalkDir::new(extract_dir).into_iter().filter_map(Result::ok) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path_s = entry.path().to_string_lossy();
        if path_s.contains(uuid) && matches!(entry.file_name().to_str(), Some("vi.po" | "vi_VN.po"))
        {
            if let Ok(raw) = fs::read_to_string(entry.path()) {
                return parse_po_translations(&raw);
            }
        }
    }
    HashMap::new()
}

fn find_dir_containing(root: &Path, rel_child: &str) -> Option<PathBuf> {
    WalkDir::new(root)
        .into_iter()
        .filter_map(Result::ok)
        .find(|e| e.file_type().is_dir() && e.path().join(rel_child).is_file())
        .map(|e| e.into_path())
}

fn install_spice_from_extracted(
    extract_dir: &Path,
    uuid: &str,
    dst_base: &Path,
    locale_vi_dir: Option<&Path>,
) -> Result<bool, CaramCtlError> {
    let Some(src) = find_spice_payload_dir(extract_dir, uuid) else {
        return Ok(false);
    };
    let dst = dst_base.join(uuid);
    let _ = fs::remove_dir_all(&dst);
    let _ = copy_directory_tree_overlay(&src, &dst)?;

    let vi_map = find_spice_vi_po(extract_dir, uuid);
    if let Some(loc_dir) = locale_vi_dir {
        if !vi_map.is_empty() {
            let mo_bytes = compile_mo_binary(&vi_map);
            let _ = atomic_write_file(&loc_dir.join(format!("{}.mo", uuid)), &mo_bytes);
        }
    }

    let template_name = format!("{}.nemo_action.in", uuid);
    if let Some(tpl) = WalkDir::new(extract_dir)
        .into_iter()
        .filter_map(Result::ok)
        .find(|e| e.file_type().is_file() && e.file_name() == template_name.as_str())
    {
        if let Ok(raw_tpl) = fs::read_to_string(tpl.path()) {
            let rendered = render_localized_nemo_action(&raw_tpl, &vi_map);
            let _ = atomic_write_file(
                &dst_base.join(format!("{}.nemo_action", uuid)),
                rendered.as_bytes(),
            );
        }
    }
    Ok(true)
}

fn sync_app_center_brand_icons<W: Write>(work_tmp: &Path, rootfs: &Path, writer: &mut W) {
    if let Ok(zip_path) = download_archive(
        "https://github.com/VN-Linux-Family/CaramOS-app-center/archive/refs/heads/main.zip",
        work_tmp,
    ) {
        let ext = work_tmp.join("upstream-app-icons");
        let _ = fs::remove_dir_all(&ext);
        let _ = fs::create_dir_all(&ext);
        let zip_s = zip_path.to_string_lossy();
        let ext_s = ext.to_string_lossy();
        if run_ok("unzip", &["-qo", zip_s.as_ref(), "-d", ext_s.as_ref()]) {
            let icons_dst = rootfs.join("usr/share/caramos-app-center/icons");
            let _ = fs::create_dir_all(&icons_dst);
            let mut icon_count = 0usize;
            for entry in WalkDir::new(&ext).into_iter().filter_map(Result::ok) {
                if !entry.file_type().is_file() {
                    continue;
                }
                let p = entry.path();
                let in_icons_dir = p.to_string_lossy().to_ascii_lowercase().contains("/icons/");
                let is_img = matches!(
                    p.extension()
                        .and_then(|e| e.to_str())
                        .map(str::to_ascii_lowercase)
                        .as_deref(),
                    Some("png" | "svg")
                );
                if in_icons_dir && is_img {
                    if let Some(name) = p.file_name() {
                        if fs::copy(p, icons_dst.join(name)).is_ok() {
                            icon_count += 1;
                        }
                    }
                }
            }
            let _ = writeln!(
                writer,
                "  ✔ Đã đồng bộ {} biểu tượng thương hiệu cho Trung tâm Ứng dụng.",
                icon_count
            );
        }
        let _ = fs::remove_file(&zip_path);
        let _ = fs::remove_dir_all(&ext);
    }
}

fn patch_cinnamenu_icons_and_schema(cinnamenu_dir: &Path, logo_path: &Path) {
    if !cinnamenu_dir.is_dir() {
        return;
    }
    if logo_path.is_file() {
        let _ = fs::copy(logo_path, cinnamenu_dir.join("icon.png"));
        let _ = fs::copy(logo_path, cinnamenu_dir.join("icon-symbolic.png"));
        if let Ok(rd) = fs::read_dir(cinnamenu_dir) {
            for sub in rd.flatten() {
                if sub.path().is_dir()
                    && sub
                        .file_name()
                        .to_str()
                        .map(|n| n.chars().all(|c| c.is_ascii_digit() || c == '.'))
                        .unwrap_or(false)
                {
                    let _ = fs::copy(logo_path, sub.path().join("icon.png"));
                    let _ = fs::copy(logo_path, sub.path().join("icon-symbolic.png"));
                }
            }
        }
    }

    for entry in WalkDir::new(cinnamenu_dir)
        .max_depth(3)
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry.file_type().is_file() && entry.file_name() == "settings-schema.json" {
            if let Ok(raw) = fs::read_to_string(entry.path()) {
                let updated = raw
                    .replace(
                        "\"icon-symbolic\"",
                        "\"/usr/share/pixmaps/caramos-logo.png\"",
                    )
                    .replace("\"Menu\"", "\"\"");
                let _ = atomic_write_file(entry.path(), updated.as_bytes());
            }
        }
    }
}

pub(crate) fn patch_calamares_settings_conf(raw: &str) -> String {
    let mut branded_lines = Vec::new();
    let mut found_branding = false;
    for line in raw.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("branding:") {
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            branded_lines.push(format!("{}branding: caramos", indent));
            found_branding = true;
        } else {
            branded_lines.push(line.to_string());
        }
    }
    if !found_branding {
        branded_lines.push("branding: caramos".to_string());
    }
    let mut updated = format!("{}\n", branded_lines.join("\n"));

    if !updated.contains("shellprocess@caramos") {
        let mut out_lines = Vec::new();
        for line in updated.lines() {
            if line.trim() == "- umount" {
                let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
                out_lines.push(format!("{}- shellprocess@caramos", indent));
            }
            out_lines.push(line.to_string());
        }
        updated = format!("{}\n", out_lines.join("\n"));
    }

    if !updated.contains("shellprocess-caramos.conf") {
        let lines: Vec<&str> = updated.lines().collect();
        if let Some(inst_idx) = lines.iter().position(|l| {
            let t = l.trim();
            t == "instances:" || t == "instances: []"
        }) {
            let mut item_indent = String::new();
            for subsequent in lines.iter().skip(inst_idx + 1) {
                let trimmed = subsequent.trim();
                if trimmed.is_empty() || trimmed.starts_with('#') {
                    continue;
                }
                if trimmed.starts_with("- ") {
                    item_indent = subsequent
                        .chars()
                        .take_while(|c| c.is_whitespace())
                        .collect();
                }
                break;
            }
            let mut rebuilt = Vec::with_capacity(lines.len() + 3);
            for (i, &line) in lines.iter().enumerate() {
                if i == inst_idx {
                    rebuilt.push("instances:".to_string());
                    rebuilt.push(format!("{}- id: caramos", item_indent));
                    rebuilt.push(format!("{}  module: shellprocess", item_indent));
                    rebuilt.push(format!(
                        "{}  config: shellprocess-caramos.conf",
                        item_indent
                    ));
                } else {
                    rebuilt.push(line.to_string());
                }
            }
            updated = format!("{}\n", rebuilt.join("\n"));
        } else {
            if !updated.ends_with('\n') {
                updated.push('\n');
            }
            updated.push_str(
                "\ninstances:\n- id: caramos\n  module: shellprocess\n  config: shellprocess-caramos.conf\n",
            );
        }
    }

    updated
}

fn configure_calamares_and_desktop(rootfs: &Path, version: &str) -> Result<(), CaramCtlError> {
    for rel in [
        "etc/xdg/autostart/calamares-desktop-icon.desktop",
        "usr/bin/add-calamares-desktop-icon",
        "usr/share/applications/install-debian.desktop",
        "usr/share/applications/calamares-install-debian.desktop",
        "etc/skel/Desktop/install-debian.desktop",
        "etc/skel/Desktop/calamares-install-debian.desktop",
        "etc/skel/Desktop/Install Debian.desktop",
        "etc/skel/Desktop/Files.desktop",
        "etc/skel/Desktop/files.desktop",
        "etc/skel/Desktop/nemo.desktop",
        "etc/skel/Desktop/caramos-driver-check.desktop",
        "etc/skel/Desktop/caramos-update-center.desktop",
    ] {
        let _ = fs::remove_file(rootfs.join(rel));
    }

    let settings_path = rootfs.join("etc/calamares/settings.conf");
    if let Ok(raw) = fs::read_to_string(&settings_path) {
        let updated = patch_calamares_settings_conf(&raw);
        let _ = atomic_write_file(&settings_path, updated.as_bytes());
    }

    // Bảo đảm unpackfs.conf luôn trỏ đúng tới `/run/live/medium/live/filesystem.squashfs` của Debian 13 live-boot
    let unpackfs_conf = r##"---
unpack:
    - source: "/run/live/medium/live/filesystem.squashfs"
      sourcefs: "squashfs"
      destination: ""
"##;
    atomic_write_file(
        &rootfs.join("etc/calamares/modules/unpackfs.conf"),
        unpackfs_conf.as_bytes(),
    )?;

    // Cấu hình bootloader.conf chuẩn Debian Secure Boot (efiBootloaderId: debian khớp shim-signed) + cài ngoại tuyến
    let bootloader_conf = r##"---
efiBootloaderId: "debian"
kernelSearchPath: "/usr/lib/modules"
kernelName: "vmlinuz"
grubInstall: "grub-install"
grubMkconfig: "grub-mkconfig"
grubCfg: "/boot/grub/grub.cfg"
grubProbe: "grub-probe"
efiBootMgr: "efibootmgr"
installEFIFallback: true
"##;
    atomic_write_file(
        &rootfs.join("etc/calamares/modules/bootloader.conf"),
        bootloader_conf.as_bytes(),
    )?;

    // Thay script `bootloader-config` đòi mạng của calamares-settings-debian bằng trình cài GRUB ngoại tuyến Rust
    if rootfs.join("usr/sbin/bootloader-config").exists() {
        let offline_bootloader = b"#!/bin/sh\nexec /usr/local/bin/caramos-ui install-bootloader\n";
        atomic_write_file_mode(
            &rootfs.join("usr/sbin/bootloader-config"),
            offline_bootloader,
            0o755,
        )?;
    }

    // Khóa keyboard.conf: tắt `guessLayout` để Calamares KHÔNG tự đoán bố cục XKB `vn`
    // (XKB `vn` biến phím số 1..0 thành ăâêô... gây lệch mật khẩu giữa LightDM và Cinnamon/Fcitx5/sudo).
    let keyboard_conf = r##"---
xOrgConfFileName: "/etc/X11/xorg.conf.d/00-keyboard.conf"
convertedKeymapPath: "/lib/kbd/keymaps/xkb"
writeEtcDefaultKeyboard: true
guessLayout: false
"##;
    atomic_write_file(
        &rootfs.join("etc/calamares/modules/keyboard.conf"),
        keyboard_conf.as_bytes(),
    )?;

    // Khóa packages.conf: KHÔNG gọi mạng APT khi đang cài ngoại tuyến
    let packages_conf = r##"backend: apt
update_db: false
update_system: false

operations:
  - try_remove:
      - live-boot
      - live-config
      - live-config-systemd
      - calamares
      - calamares-settings-debian
"##;
    atomic_write_file(
        &rootfs.join("etc/calamares/modules/packages.conf"),
        packages_conf.as_bytes(),
    )?;

    // Ghi users.conf chuẩn: cấp sẵn nhóm `lotus`, `input`, `video`, `i2c`, `lpadmin`, `bluetooth`, `sudo`
    let users_conf = r##"defaultGroups:
    - name: users
      must_exist: true
      system: true
    - lp
    - lpadmin
    - video
    - audio
    - input
    - lotus
    - i2c
    - name: sudo
      must_exist: true
      system: true
    - adm
    - cdrom
    - dip
    - plugdev
    - bluetooth
    - netdev

autologinGroup: autologin
doAutologin: false
sudoersGroup: sudo
sudoersConfigureWithGroup: true
setRootPassword: false
doReusePassword: false
allowWeakPasswords: true
allowWeakPasswordsDefault: true

passwordRequirements:
    minLength: 1
    maxLength: -1

userShell: /bin/bash
"##;
    atomic_write_file(
        &rootfs.join("etc/calamares/modules/users.conf"),
        users_conf.as_bytes(),
    )?;

    let install_desktop = format!(
        "[Desktop Entry]\nType=Application\nVersion=1.0\n\
         Name=Cài đặt CaramOS {v}\n\
         Comment=Cài đặt CaramOS {v} (Debian 13) lên ổ cứng\n\
         Exec=/usr/local/bin/caramos-ui launch-installer\n\
         Icon=caramos-logo\n\
         Terminal=false\nCategories=System;\nStartupNotify=true\nStartupWMClass=calamares\n",
        v = version
    );
    atomic_write_file_mode(
        &rootfs.join("usr/share/applications/install-caramos.desktop"),
        install_desktop.as_bytes(),
        0o644,
    )?;
    let app_center_src = rootfs.join("usr/share/applications/caramos-app-center.desktop");
    for desk_rel in ["etc/skel/Desktop", "etc/skel/Màn hình nền"] {
        let skel_desktop = rootfs.join(desk_rel);
        let _ = fs::create_dir_all(&skel_desktop);
        atomic_write_file_mode(
            &skel_desktop.join("install-caramos.desktop"),
            install_desktop.as_bytes(),
            0o755,
        )?;
        if app_center_src.is_file() {
            let dst = skel_desktop.join("caramos-app-center.desktop");
            if fs::copy(&app_center_src, &dst).is_ok() {
                #[cfg(unix)]
                {
                    let _ = fs::set_permissions(&dst, fs::Permissions::from_mode(0o755));
                }
            }
        }
    }

    let spices_dir = rootfs.join("etc/skel/.config/cinnamon/spices");
    let cinnamenu_cfg = r##"{
  "menu-icon-custom": { "type": "checkbox", "value": true },
  "menu-icon": { "type": "iconfilechooser", "value": "/usr/share/pixmaps/caramos-logo.png" },
  "menu-icon-size": { "type": "spinbutton", "value": 32 },
  "menu-label": { "type": "entry", "value": "" },
  "show-application-icons": { "type": "checkbox", "value": true },
  "show-category-icons": { "type": "checkbox", "value": true },
  "show-places": { "type": "checkbox", "value": false },
  "show-recents": { "type": "checkbox", "value": false },
  "show-bookmarks": { "type": "checkbox", "value": false },
  "show-emoji": { "type": "checkbox", "value": false },
  "show-home-folder": { "type": "checkbox", "value": false },
  "show-sidebar-items": { "type": "combobox", "value": 0 },
  "apps-grid-column-count": { "type": "spinbutton", "value": 4 },
  "apps-grid-icon-size": { "type": "spinbutton", "value": 44 },
  "enable-autoscroll": { "type": "checkbox", "value": true }
}
"##;
    atomic_write_file(
        &spices_dir.join("Cinnamenu@json/0.json"),
        cinnamenu_cfg.as_bytes(),
    )?;

    // Đảo giữa chuẩn CaramOS gốc (`island-dock.webp`): 4 biểu tượng ghim gọn gàng, tắt đếm cửa sổ
    let gwl_cfg = r##"{
  "pinned-apps": {
    "type": "generic",
    "value": [
      "firefox-esr.desktop",
      "nemo.desktop",
      "caramos-app-center.desktop",
      "cinnamon-settings.desktop"
    ]
  },
  "group-apps": { "type": "checkbox", "value": true },
  "title-display": { "type": "combobox", "value": 1 },
  "number-display": { "type": "combobox", "value": 1 }
}
"##;
    atomic_write_file(
        &spices_dir.join("grouped-window-list@cinnamon.org/1.json"),
        gwl_cfg.as_bytes(),
    )?;
    Ok(())
}

pub fn install_caramos_desktop_assets<W: Write>(
    rootfs: &Path,
    version: &str,
    writer: &mut W,
) -> Result<(), CaramCtlError> {
    let work_tmp = rootfs.join("tmp/caramos-assets-stage");
    let _ = fs::create_dir_all(&work_tmp);

    let _ = writeln!(
        writer,
        "▶ [CARAMOS ASSETS] Đồng bộ Be Vietnam Pro, Cinnamon-Delight, Tela-circle, Bibata, Cinnamenu & Nemo Actions..."
    );

    sync_app_center_brand_icons(&work_tmp, rootfs, writer);

    if let Ok(zip_path) = download_archive(
        "https://github.com/bettergui/BeVietnamPro/archive/refs/heads/master.zip",
        &work_tmp,
    ) {
        let ext = work_tmp.join("be-vietnam-pro");
        let _ = fs::create_dir_all(&ext);
        let zip_s = zip_path.to_string_lossy();
        let ext_s = ext.to_string_lossy();
        if run_ok("unzip", &["-qo", zip_s.as_ref(), "-d", ext_s.as_ref()]) {
            let font_dst = rootfs.join("usr/share/fonts/truetype/be-vietnam-pro");
            let _ = fs::create_dir_all(&font_dst);
            for entry in WalkDir::new(&ext).into_iter().filter_map(Result::ok) {
                if entry.file_type().is_file()
                    && entry
                        .path()
                        .extension()
                        .and_then(|e| e.to_str())
                        .map(|e| e.eq_ignore_ascii_case("ttf"))
                        .unwrap_or(false)
                {
                    if let Some(name) = entry.path().file_name() {
                        let _ = fs::copy(entry.path(), font_dst.join(name));
                    }
                }
            }
            let _ = writeln!(writer, "  ✔ Đã cài phông chữ Be Vietnam Pro.");
        }
        let _ = fs::remove_file(&zip_path);
        let _ = fs::remove_dir_all(&ext);
    }

    if let Ok(tar_path) = download_archive(
        "https://github.com/ful1e5/Bibata_Cursor/releases/download/v2.0.6/Bibata-Modern-Classic.tar.xz",
        &work_tmp,
    ) {
        let icons_dir = rootfs.join("usr/share/icons");
        let _ = fs::create_dir_all(&icons_dir);
        let tar_s = tar_path.to_string_lossy();
        let icons_s = icons_dir.to_string_lossy();
        if run_ok("tar", &["-xf", tar_s.as_ref(), "-C", icons_s.as_ref()]) {
            let _ = writeln!(writer, "  ✔ Đã cài con trỏ Bibata-Modern-Classic.");
        }
        let _ = fs::remove_file(&tar_path);
    }

    let delight_zip = download_archive(
        "https://github.com/DrMcC0y/Cinnamon-Delight/archive/refs/heads/main.zip",
        &work_tmp,
    )
    .or_else(|_| {
        download_archive(
            "https://github.com/DrMcC0y/Cinnamon-Delight/archive/refs/heads/master.zip",
            &work_tmp,
        )
    });
    if let Ok(zip_path) = delight_zip {
        let ext = work_tmp.join("cinnamon-delight");
        let _ = fs::create_dir_all(&ext);
        let zip_s = zip_path.to_string_lossy();
        let ext_s = ext.to_string_lossy();
        if run_ok("unzip", &["-qo", zip_s.as_ref(), "-d", ext_s.as_ref()]) {
            if let Some(src) = find_dir_containing(&ext, "cinnamon/cinnamon.css") {
                let dst = rootfs.join("usr/share/themes/Cinnamon-Delight");
                let _ = fs::remove_dir_all(&dst);
                let _ = copy_directory_tree_overlay(&src, &dst)?;
                let css_path = dst.join("cinnamon/cinnamon.css");
                if let Ok(mut css) = fs::read_to_string(&css_path) {
                    if !css.contains("CARAMOS_20260803120000_PANEL_DOCKS_START") {
                        css.push_str(CARAMOS_LIGHT_DOCK_CSS);
                        let _ = atomic_write_file(&css_path, css.as_bytes());
                    }
                }
                let _ = writeln!(
                    writer,
                    "  ✔ Đã cài theme sáng Cinnamon-Delight + 3 đảo nổi chuẩn CaramOS gốc."
                );
            }
        }
        let _ = fs::remove_file(&zip_path);
        let _ = fs::remove_dir_all(&ext);
    }

    // Sao lưu các SVG tùy biến CaramOS trong Tela-circle trước khi chạy install.sh (tránh bị install.sh xóa mất)
    let custom_tela_backup = work_tmp.join("custom-tela-backup");
    let tela_existing = rootfs.join("usr/share/icons/Tela-circle");
    if tela_existing.is_dir() {
        let _ = copy_directory_tree_overlay(&tela_existing, &custom_tela_backup);
    }

    if let Ok(zip_path) = download_archive(
        "https://github.com/vinceliuice/Tela-circle-icon-theme/archive/refs/heads/master.zip",
        &work_tmp,
    ) {
        let ext = work_tmp.join("tela-circle");
        let _ = fs::create_dir_all(&ext);
        let zip_s = zip_path.to_string_lossy();
        let ext_s = ext.to_string_lossy();
        if run_ok("unzip", &["-qo", zip_s.as_ref(), "-d", ext_s.as_ref()]) {
            let installer = ext.join("Tela-circle-icon-theme-master/install.sh");
            if installer.is_file() {
                let icons_dst = rootfs.join("usr/share/icons");
                let _ = fs::create_dir_all(&icons_dst);
                let icons_s = icons_dst.to_string_lossy();
                let ok = Command::new("bash")
                    .arg(&installer)
                    .args(["-d", icons_s.as_ref(), "standard"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                if ok {
                    let _ = writeln!(
                        writer,
                        "  ✔ Đã cài bộ biểu tượng Tela-circle (light & dark)."
                    );
                }
            }
        }
        let _ = fs::remove_file(&zip_path);
        let _ = fs::remove_dir_all(&ext);
    }

    if custom_tela_backup.is_dir() {
        for variant in ["Tela-circle", "Tela-circle-light", "Tela-circle-dark"] {
            let dst_v = rootfs.join("usr/share/icons").join(variant);
            if dst_v.is_dir() {
                let _ = copy_directory_tree_overlay(&custom_tela_backup, &dst_v);
            }
        }
        let _ = fs::remove_dir_all(&custom_tela_backup);
    }

    let applets_dst = rootfs.join("usr/share/cinnamon/applets");
    let locale_vi_dst = rootfs.join("usr/share/locale/vi/LC_MESSAGES");
    let _ = fs::create_dir_all(&applets_dst);
    let _ = fs::create_dir_all(&locale_vi_dst);

    if let Ok(zip_path) = download_archive(
        "https://github.com/linuxmint/cinnamon-spices-applets/archive/refs/heads/master.zip",
        &work_tmp,
    ) {
        let ext = work_tmp.join("spices-applets");
        let _ = fs::create_dir_all(&ext);
        let zip_s = zip_path.to_string_lossy();
        let ext_s = ext.to_string_lossy();
        if run_ok("unzip", &["-qo", zip_s.as_ref(), "-d", ext_s.as_ref()]) {
            for uuid in ["Cinnamenu@json", "weather@mockturtl"] {
                let _ =
                    install_spice_from_extracted(&ext, uuid, &applets_dst, Some(&locale_vi_dst))?;
            }
            let logo = rootfs.join("usr/share/pixmaps/caramos-logo.png");
            patch_cinnamenu_icons_and_schema(&applets_dst.join("Cinnamenu@json"), &logo);
            let _ = writeln!(
                writer,
                "  ✔ Đã cài Start Menu Cinnamenu@json & dịch tiếng Việt."
            );
        }
        let _ = fs::remove_file(&zip_path);
        let _ = fs::remove_dir_all(&ext);
    }

    let nemo_actions = rootfs.join("usr/share/nemo/actions");
    let _ = fs::create_dir_all(&nemo_actions);
    if let Ok(zip_path) = download_archive(
        "https://github.com/linuxmint/cinnamon-spices-actions/archive/refs/heads/master.zip",
        &work_tmp,
    ) {
        let ext = work_tmp.join("spices-actions");
        let _ = fs::create_dir_all(&ext);
        let zip_s = zip_path.to_string_lossy();
        let ext_s = ext.to_string_lossy();
        if run_ok("unzip", &["-qo", zip_s.as_ref(), "-d", ext_s.as_ref()]) {
            for uuid in [
                "copy-path-to-clipboard@claudiux",
                "create-desktop-shortcut@anaximeno",
                "send-with-kdeconnect@rcalixte",
            ] {
                let _ = install_spice_from_extracted(&ext, uuid, &nemo_actions, None)?;
            }
        }
        let _ = fs::remove_file(&zip_path);
        let _ = fs::remove_dir_all(&ext);
    }

    #[cfg(unix)]
    for entry in WalkDir::new(&nemo_actions)
        .into_iter()
        .filter_map(Result::ok)
    {
        if entry.file_type().is_file()
            && matches!(
                entry.path().extension().and_then(|e| e.to_str()),
                Some("py" | "sh")
            )
        {
            let _ = fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o755));
        }
    }

    // Vá đầy đủ kích thước biểu tượng khay hệ thống (systray) cho cả Cinnamon 6.0..6.6
    let systray_js = rootfs.join("usr/share/cinnamon/applets/systray@cinnamon.org/applet.js");
    if let Ok(src) = fs::read_to_string(&systray_js) {
        let patched = src
            .replace(
                "this.icon_size = this.getPanelIconSize(St.IconType.FULLCOLOR) * global.ui_scale;",
                "this.icon_size = Math.min(this.getPanelIconSize(St.IconType.FULLCOLOR) * global.ui_scale, 16 * global.ui_scale);",
            )
            .replace(
                "this.icon_size = this.getPanelIconSize() * global.ui_scale;",
                "this.icon_size = Math.min(this.getPanelIconSize() * global.ui_scale, 16 * global.ui_scale);",
            )
            .replace(
                "icon.set_y_align(Clutter.ActorAlign.FILL);",
                "icon.set_y_align(Clutter.ActorAlign.CENTER);",
            )
            .replace(
                "button.set_y_align(Clutter.ActorAlign.FILL);",
                "button.set_y_align(Clutter.ActorAlign.CENTER);",
            );
        let _ = atomic_write_file(&systray_js, patched.as_bytes());
    }

    let nemo_desktop = rootfs.join("usr/share/applications/nemo.desktop");
    if let Ok(content) = fs::read_to_string(&nemo_desktop) {
        if !content.contains("StartupWMClass=") {
            let updated = format!("{}\nStartupWMClass=Nemo\n", content.trim_end());
            let _ = atomic_write_file(&nemo_desktop, updated.as_bytes());
        }
    }

    configure_calamares_and_desktop(rootfs, version)?;

    let _ = fs::remove_dir_all(&work_tmp);
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn po_parser_and_nemo_action_localizer_strip_underscores_and_add_vietnamese() {
        let po = r#"
msgid ""
msgstr "Content-Type: text/plain; charset=UTF-8\n"

msgid "Copy path to clipboard"
msgstr "Chép đường dẫn vào bộ nhớ tạm"

#, fuzzy
msgctxt "menu"
msgid "Open"
msgstr "Mở sai"

msgctxt "button"
msgid "Open"
msgstr "Mở ngay"

msgid "%d item"
msgid_plural "%d items"
msgstr[0] "%d mục"
"#;
        let map = parse_po_translations(po);
        assert!(map.get("").is_some_and(|h| h.contains("charset=UTF-8")));
        assert_eq!(
            map.get("Copy path to clipboard").map(String::as_str),
            Some("Chép đường dẫn vào bộ nhớ tạm")
        );
        assert!(!map.contains_key("menu\x04Open"));
        assert_eq!(
            map.get("button\x04Open").map(String::as_str),
            Some("Mở ngay")
        );
        assert_eq!(
            map.get("%d item\0%d items").map(String::as_str),
            Some("%d mục")
        );

        let mo = compile_mo_binary(&map);
        assert_eq!(&mo[..4], &0x9504_12de_u32.to_le_bytes());
        assert!(mo.windows(13).any(|w| w == b"charset=UTF-8"));

        let tpl = "[Nemo Action]\nActive=true\n_Name=Copy path to clipboard\nExec=foo\n";
        let rendered = render_localized_nemo_action(tpl, &map);
        assert!(rendered.contains("\nName=Copy path to clipboard\n"));
        assert!(rendered.contains("\nName[vi]=Chép đường dẫn vào bộ nhớ tạm\n"));
        assert!(!rendered.contains("_Name="));
    }

    #[test]
    fn calamares_settings_patcher_registers_shellprocess_instance_cleanly() {
        let without_instances =
            "---\nsequence:\n- exec:\n  - bootloader\n  - umount\nbranding: debian\n";
        let patched1 = patch_calamares_settings_conf(without_instances);
        assert!(patched1.contains("branding: caramos"));
        assert!(patched1.contains("  - shellprocess@caramos\n  - umount"));
        assert!(patched1.contains("\ninstances:\n- id: caramos\n  module: shellprocess\n  config: shellprocess-caramos.conf\n"));

        let with_indented_instances = "---\ninstances:\n  - id: before\n    module: shellprocess\n    config: before.conf\nsequence:\n- exec:\n  - umount\nbranding: auto\n";
        let patched2 = patch_calamares_settings_conf(with_indented_instances);
        assert_eq!(patched2.matches("instances:").count(), 1);
        assert!(patched2.contains("branding: caramos"));
        assert!(!patched2.contains("branding: auto"));
        assert!(patched2.contains("instances:\n  - id: caramos\n    module: shellprocess\n    config: shellprocess-caramos.conf\n  - id: before"));

        let with_empty_instances =
            "---\ninstances: []\nsequence:\n- exec:\n  - umount\nbranding: debian\n";
        let patched3 = patch_calamares_settings_conf(with_empty_instances);
        assert_eq!(patched3.matches("instances:").count(), 1);
        assert!(!patched3.contains("instances: []"));
        assert!(patched3.contains("instances:\n- id: caramos\n  module: shellprocess\n  config: shellprocess-caramos.conf\n"));
    }

    #[test]
    fn configure_calamares_disables_keyboard_guess_layout_and_keeps_sudo() {
        let dir = tempfile::tempdir().unwrap();
        configure_calamares_and_desktop(dir.path(), "0.1.0-testing.9").unwrap();
        let kbd =
            fs::read_to_string(dir.path().join("etc/calamares/modules/keyboard.conf")).unwrap();
        assert!(kbd.contains("guessLayout: false"));
        assert!(kbd.contains("writeEtcDefaultKeyboard: true"));
        let users =
            fs::read_to_string(dir.path().join("etc/calamares/modules/users.conf")).unwrap();
        assert!(users.contains("sudoersGroup: sudo"));
        assert!(users.contains("sudoersConfigureWithGroup: true"));
    }
}
