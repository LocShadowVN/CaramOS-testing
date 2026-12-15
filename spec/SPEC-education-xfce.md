# Spec: `education-xfce` — V1 (`0.1.0-rc.2`)

## Objective
Build **CaramOS Education (XFCE)** tailored for 2 GB RAM computers and Vietnamese school computer labs, faithfully bringing upstream CaramOS 1.4.0–1.5.4 XFCE UX onto Debian 13 (Trixie): 3-island floating XFCE panel, low idle RAM (~610 MB), Whisker Menu + Docklike + Nemo, school-lab management (**Veyon**), pre-integrated Vietnamese & Informatics textbook workflow, and `Restore CaramOS Look`.

## Tech Stack
- Debian 13 `xfce4`, `xfce4-whiskermenu-plugin`, `xfce4-docklike-plugin`, `xfce4-notifyd`, `xfce4-screenshooter`, `xfce4-terminal`, `xcape`, `lightdm`, `slick-greeter`, `nemo`, `nemo-fileroller`.
- School-lab & education: `veyon-service`, `veyon-master`, `fcitx5` + `fcitx5-lotus`, `calamares`.
- Pure-Rust utilities: `caramos-ui` (`apply-theme`, `control`, `restore-look`, `daily-wallpaper`) + all 4 `caramos-desktop` GTK4/libadwaita apps running with `GSK_RENDERER=cairo` on ≤8.5 GiB RAM / legacy GPUs.

## Commands
- Dry-run Education XFCE: `make dry-run EDITION=education`
- Test XFCE restore & config helpers: `cargo test -p caramos-ui -- xfce`

## Project Structure
- `config/packages/education.txt` → XFCE desktop, `lightdm`, `slick-greeter`, `xfce4-whiskermenu-plugin`, `xfce4-docklike-plugin`, `nemo`, `nemo-fileroller`, `xcape`, `xfce4-screenshooter`, `veyon-service`, `veyon-master`, `calamares`, `fcitx5`, printers.
- `config/includes.edition/education/`:
  - `etc/xdg/caramos-xfce/xfce4/xfconf/xfce-perchannel-xml/`:
    - `xfce4-panel.xml` → 3 transparent floating 48px panels (Left: `whiskermenu`, Center: `docklike`, Right: `systray` + `clock` + CaramOS Control/Help launchers + `showdesktop`).
    - `xsettings.xml` → `Cinnamon-Delight` GTK theme, `Tela-circle-light`, `Be Vietnam Pro 10`, `Bibata-Modern-Classic`, event sounds off by default.
    - `xfwm4.xml` → Windows open centered (`placement_ratio=100`, `placement_mode=center`), `:minimize,maximize,close`, rounded theme.
    - `xfce4-desktop.xml` → Default CaramOS `03-sage-mist-2k.jpg`, clean desktop icons, readable high-contrast labels.
    - `xfce4-keyboard-shortcuts.xml` → Windows-familiar shortcuts (`Super+E` → Nemo, `Super+D` → Show desktop, `Super+L` → Lock, `Print` / `Super+Shift+S` → `xfce4-screenshooter -r`).
    - `xfce4-notifyd.xml` → Bottom-right notifications (`notify-location=3`).
  - `etc/xdg/caramos-xfce/xfce4/panel/{whiskermenu-1.rc,docklike.rc}` → CaramOS logo, `menu-opacity=99` (enables rounded corners), curated Education default pins (Nemo, Firefox, App Center, Terminal, Settings).
  - `etc/X11/Xsession.d/61caramos-xfce` → Prepends `/etc/xdg/caramos-xfce` to `XDG_CONFIG_DIRS`, starts `xcape -e 'Super_L=Alt_L|F1'` so standalone `Super` opens Whisker Menu while `Super+D`/`Super+E`/`Super+L` keep working.
  - `usr/share/caramos/xfce/{panel-islands.css,panel-islands-dark.css}` → Synced & adapted from upstream CaramOS 1.5.4 XFCE 3-island panel & rounded Whisker Menu CSS.
  - `usr/share/applications/caramos-restore-look.desktop` → Launches `caramos-ui restore-look` (*Khôi phục giao diện CaramOS*).
- `crates/caramos-ui/src/theme_apply.rs` & `control.rs` → XFCE (`xfconf-query`) backend for Dark/Light mode (`Cinnamon-Delight` ↔ `Cinnamon-Delight-Dark`, `xfce4-panel` CSS import, `xfce4-desktop` wallpaper), `restore-look` subcommand, and `lightdm` + `slick-greeter` live-autologin/post-install cleanup.

## Requirements
1. **Low-RAM School-Lab Profile:**
   - Target idle RAM ≤ 650 MiB on 2 GB RAM VMs (no heavy GNOME/Cinnamon daemons; `earlyoom` + `zram` active; GTK4 apps auto-use `cairo` renderer).
2. **Authentic CaramOS XFCE 3-Island Look:**
   - Bottom 3 transparent panels (`panel-1`, `panel-2`, `panel-3`) styled via `panel-islands.css` / `panel-islands-dark.css` matching CaramOS 1.5.4.
   - Standalone `Super` opens Whisker Menu (`xcape`); `Super+E`, `Super+D`, `Super+L`, `Print`, `Super+Shift+S` work out-of-the-box.
   - `nemo` set as default file manager with Vietnamese Office templates (`Mới ▸ Văn bản Word / Bảng tính Excel / Trình chiếu PowerPoint`).
3. **Education & School-Lab Readiness:**
   - Pre-install `veyon-service` and `veyon-master` (classroom monitoring & screen broadcast) with a clean shortcut/entry and documentation in Guide.
   - Default to Vietnamese locale (`vi_VN.UTF-8`) while offering a 1-click **Chế độ ngôn ngữ SGK Tin học (English UI + giữ bộ gõ tiếng Việt Lotus)** toggle in `caramos-ui` / Guide so school labs matching English informatics textbooks can switch cleanly without losing Vietnamese typing.
   - App Center prioritizes Education apps (`GCompris`, `Tux Paint`, `Klavaro`, `KTurtle`, `Thonny`, `TurboWarp / Scratch 3`, `GeoGebra 6`, `Stellarium`, `Veyon`) on `education` edition.
4. **Restore CaramOS Look (`caramos-ui restore-look`):**
   - Pure-Rust subcommand that resets user `~/.config/xfce4/{xfconf,panel}` back to `/etc/xdg/caramos-xfce/` defaults and restarts `xfce4-panel` if a student accidentally breaks/deletes the taskbar.

## Code Style
- Use `xfconf-query` via Rust helper `xfconf_set(channel, property, value)` with explicit `--create -t <type>` flags; never shell-interpolate user strings.

## Testing Strategy
- Unit tests for: `xfce4-panel.xml` integrity (3 transparent panels, matching plugin IDs against `panel-islands.css`), `restore-look` directory reset logic on tempdir, `lightdm` `xfce` autologin patcher/cleaner, school-lab English UI toggle (`normalize_locale_file_content` preserving Lotus).
- `caramos-ctl build --dry-run --edition education` verifies zero Cinnamon/GNOME packages leak into Education edition.

## Boundaries
- **Always:** Verify Debian 13 package names (`xfce4-docklike-plugin`, `xfce4-whiskermenu-plugin`, `veyon-master`, `veyon-service`, `xcape`); keep XFCE light.
- **Ask first:** Pre-installing >300 MB of heavy educational Flatpaks inside the ISO itself (prefer lightweight apt packages + 1-click App Center install so ISO stays compact).
- **Never:** Pull `gnome-core` or `cinnamon-core` into `education.txt`.

## Success Criteria
- `education` edition passes `--dry-run` with complete XFCE 3-island overlay, `lightdm` `xfce` session, `panel-islands.css`, `xcape` hook, and `veyon` packages.
- `caramos-ui restore-look` restores broken XFCE panel configs cleanly and passes unit tests.

## Out of Scope (Deferred)
- Compiling upstream C `xfce4-caramos-plugin` custom lunar-clock binary (use native `xfce4-panel` clock + CaramOS Control/Help launchers in rc.2; evaluate C/Rust XFCE plugin in V2).

## Open Questions
- None.
