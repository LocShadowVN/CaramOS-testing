# Spec: `desktop-gnome` — V1 (`0.1.0-rc.2`)

## Objective
Replace Cinnamon with **GNOME on Wayland** (Debian 13 Trixie / GNOME 48 + `gdm3`) for the flagship **CaramOS Desktop** edition while preserving CaramOS's signature Vietnamese-first experience: floating 3-island bottom taskbar (Center/Left toggle), one-click Dark/Light mode + accent color + `?` Help/Feedback integration, smooth Fcitx5 + Lotus Vietnamese typing on Wayland, "Việt Nam mỗi ngày" daily wallpapers, and seamless live-to-installed Calamares flow.

## Tech Stack
- Debian 13 `gnome-core`, `gdm3`, `nautilus`, `gnome-console` (or `ptyxis`), `gnome-tweaks`, `xdg-desktop-portal-gnome`.
- Official Debian Trixie GNOME Shell extensions:
  - `gnome-shell-extension-dash-to-panel` (floating bottom taskbar with Center/Left alignment & island CSS).
  - `gnome-shell-extension-appindicator` (system tray icons for Zalo, Telegram, etc.).
  - `gnome-shell-extension-kimpanel` (required for Fcitx5 + Lotus popup/status integration on GNOME Wayland).
- Custom lightweight CaramOS GNOME Shell Extension: `caramos-shell@caramos` (compiled/installed under `/usr/share/gnome-shell/extensions/caramos-shell@caramos/`).
- `fcitx5` + `fcitx5-lotus` (with `fcitx5-bamboo` fallback), `Be Vietnam Pro`, `Tela-circle` icons, `Bibata-Modern-Classic` cursor.

## Commands
- Dry-run Desktop GNOME: `make dry-run EDITION=desktop`
- Validate JS syntax of GNOME extension: `node --check` (or `gjs` syntax check in tests) + Rust unit tests.

## Project Structure
- `config/packages/desktop.txt` → GNOME Wayland packages, extensions, portals, PipeWire, printers, Fcitx5, Calamares, `gdm3`. (Zero `cinnamon-*`, `lightdm`, `slick-greeter`, `flameshot` packages.)
- `config/includes.edition/desktop/etc/dconf/db/local.d/`:
  - `00-caramos-gnome-theme` → Fonts (`Be Vietnam Pro`), `Tela-circle-light`, `Bibata-Modern-Classic`, `03-sage-mist-2k.jpg` / `02-indigo-night-2k.jpg`, `:minimize,maximize,close`, Vietnamese clock/date format, Windows-familiar shortcuts (`Super+L`, `Ctrl+Alt+Delete`, `Super+E` → Nautilus, `Print` / `Super+Shift+S` → GNOME native interactive screenshot).
  - `01-caramos-gnome-panel` → Enables `dash-to-panel@jderose9.github.com`, `ubuntu-appindicators@ubuntu.com` / Debian appindicator UUID, `kimpanel@kde.org`, `caramos-shell@caramos`; configures Dash-to-Panel bottom 48px floating bar, rounded island geometry, CaramOS logo app button, Center default (switchable to Left).
- `config/includes.edition/desktop/usr/share/gnome-shell/extensions/caramos-shell@caramos/` → `metadata.json`, `extension.js`, `stylesheet.css` (GNOME 46–48 ESM format):
  - Adds `?` **Góp ý & Hỗ trợ** panel indicator menu (Nhờ giúp đỡ, Báo lỗi, Góp ý, Yêu cầu của bạn, Hướng dẫn nhanh, Kiểm tra Driver, Trung tâm Ứng dụng, Trung tâm Cập nhật).
  - Adds Quick Settings toggles/actions in GNOME Quick Settings: **Thanh tác vụ Giữa / Trái** (switches `dash-to-panel` alignment), **Màu nhấn CaramOS** (launches `caramos-help --accent-picker`), **Việt Nam mỗi ngày** wallpaper toggle.
  - Styles floating 3-island bottom panel (`border-radius: 999px`, light translucent cream/glass & dark slate variants matching CaramOS).
- `config/includes.edition/desktop/etc/gdm3/daemon.conf` → Wayland enabled (`WaylandEnable=true`); live autologin managed cleanly by `caramos-ui live-setup` / `post-install`.
- `config/includes.chroot/usr/lib/systemd/user/caramos-daily-wallpaper.{service,timer}` → Pure-Rust `caramos-ui daily-wallpaper` fetching curated Wikimedia Commons Vietnam landscapes daily with attribution metadata, registering under GNOME Backgrounds ("Việt Nam mỗi ngày").
- `crates/caramos-ui/src/control.rs` & `theme_apply.rs` → GNOME Wayland implementations for `set_dark_mode` (updates `color-scheme`, `accent-color`, icon theme, wallpaper, Nautilus), `set_accent_color` (maps to GNOME 47/48 native `accent-color` + GTK4 `@accent_bg_color` override), `toggle-panel-layout` (Center ↔ Left), `toggle-night-light` (`org.gnome.settings-daemon.plugins.color night-light-enabled`), `lock`/`logout`/`reboot`/`poweroff` via `gnome-session-quit`/`loginctl`.

## Requirements
1. **Pure Wayland First, XWayland Seamless:**
   - Default GDM3 session is GNOME Wayland (`gnome`).
   - `caramos-fcitx5.sh` & `/etc/environment.d/60-caramos-im.conf` configure Fcitx5 cleanly for Wayland + GTK4/GTK3/QT6/XWayland + Flatpak apps without breaking GNOME Shell or `sudo` password prompts.
   - `gnome-shell-extension-kimpanel` is pre-enabled via dconf so Fcitx5 Lotus indicator & menu render cleanly in the panel.
2. **CaramOS Floating Island Look on GNOME:**
   - Bottom 48px floating bar via `dash-to-panel` + `caramos-shell@caramos` stylesheet giving rounded pill clusters (Start logo left, pinned/running apps center or left, tray/clock/Quick Settings/`?` right).
   - One-click **Center (Windows 11) ↔ Left (Windows 10)** toggle persisted in dconf.
   - Native GNOME 48 Dark Mode (`prefer-dark` / `default`) synchronized with `Sage Mist` / `Indigo Night` wallpapers (preserving custom user wallpapers).
   - Native GNOME 48 Accent Color + custom hex accent support.
3. **"Việt Nam mỗi ngày" Daily Wallpaper (`caramos-ui daily-wallpaper`):**
   - Pure-Rust subcommand with embedded curated list of Wikimedia Commons free-license Vietnam photos (Sơn Đoòng, Hà Giang terraced fields, Hội An, Thác Bản Giốc, Hạ Long, Tràng An, Đà Lạt, Phú Quốc, etc. + author & license credits).
   - Stores cache in `~/.local/share/backgrounds/caramos-vietnam-everyday/`, generates GNOME XML metadata, updates wallpaper daily only when user has selected the "Việt Nam mỗi ngày" collection (picking any other wallpaper disables auto-rotation cleanly).
4. **Native GNOME Apps & Templates:**
   - Replaces Nemo with **Nautilus** (`~/Mẫu` right-click "Tài liệu mới" works natively in Nautilus with our Vietnamese Office `.docx`/`.xlsx`/`.pptx`/`.txt` templates!).
   - Replaces `flameshot` with GNOME Shell native screenshot (`Print` / `Super+Shift+S`).
   - Terminal: Ghostty default with automatic fallback to `kgx` (`gnome-console`) on legacy GPUs (< OpenGL 4.3).
   - First-login experience: App Center, Driver Check, and Quick Guide work identically on GNOME Wayland.

## Code Style
- GNOME Shell 48 extension uses standard ESM (`import ... from 'resource:///org/gnome/shell/...'`, `export default class CaramOSShellExtension extends Extension`), clean `enable()` / `disable()` teardown with zero leaked signals or actors.

## Testing Strategy
- Rust unit tests for GNOME dconf commands, accent-color mapping, panel-layout toggle, GDM3 autologin config patcher/cleaner, and `daily-wallpaper` cache/rotation logic (offline deterministic tests).
- Static validation test verifying `caramos-shell@caramos/metadata.json` (`shell-version` includes `"47"`, `"48"`), valid UUID matching directory name, and clean JS syntax.
- `caramos-ctl build --dry-run --edition desktop` verifies zero Cinnamon files leak into Desktop edition overlay and all GNOME dconf/extension/GDM3 files exist.

## Boundaries
- **Always:** Keep `enable()`/`disable()` leak-free in GNOME Shell extension; verify exact extension UUIDs packaged by Debian 13 Trixie during implementation.
- **Ask first:** Adding non-Debian-packaged third-party GNOME extensions.
- **Never:** Pull `cinnamon-core` or `lightdm` into `desktop.txt`.

## Success Criteria
- Desktop edition uses zero Cinnamon packages; boots into GNOME Wayland via `gdm3` with Fcitx5 Lotus + `kimpanel`, floating CaramOS taskbar, `?` Help indicator, and working Calamares installer.
- Switching Dark/Light, Accent Color, and Taskbar Center/Left works via `caramos-ui control` and GNOME Quick Settings.

## Out of Scope (Deferred)
- GNOME X11 fallback session customization (Wayland is primary; XWayland handles legacy apps).
- Custom GDM login screen CSS theming beyond logo/background (keep GDM3 rock-solid across updates).

## Open Questions
- None (verified Debian Trixie ships `gnome-shell-extension-dash-to-panel`, `gnome-shell-extension-appindicator`, and `gnome-shell-extension-kimpanel`).
