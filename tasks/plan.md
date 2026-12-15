# Implementation Plan: CaramOS Testing v0.1.0-rc.2

## Goal
Deliver `0.1.0-rc.2` with 3 first-class Debian 13 (`trixie`) editions (**Desktop GNOME Wayland**, **Education XFCE**, **Server Headless**), synced upstream CaramOS 1.5.4+ boot branding & 11/12/2026 native libadwaita app design, critical `rc.1` bugfixes, experimental `--bootloader limine`, and a parallel 3-edition CI release matrix.

## Architecture & Component Order
1. **Foundation (`edition-core`):**
   - Split package manifests (`config/packages/{base,desktop,education,server}.txt`) and edition overlays (`config/includes.edition/{desktop,education,server}/`).
   - Add `Edition` & `Bootloader` enums to `caramos-ctl`; write `/etc/caramos-edition`, `/etc/caramos-bootloader`, and edition-specific `/etc/os-release`.
   - Abstract desktop environment operations (`DesktopEnv`: `Gnome`, `Xfce`, `Cinnamon`, `Headless`) in `caramos-ui` and fix Legacy BIOS GRUB install, PipeWire HDMI/USB boot volume (`sound-level-guard`), GRUB 60s boot-success recovery (`boot-success`), XWayland Calamares launching, and Limine kernel sync (`sync-limine`).
2. **Boot & Branding (`boot-branding`):**
   - Sync upstream 1920x1080 golden lotus GRUB assets (`background.png`, `select_c.png`, `select_w.png`, `dejavu-sans-mono-20.pf2`, `live-theme.txt`) into `assets/grub/`.
   - Update `caramos-ui branding` and `caramos-ctl` ISO builder for edition-aware GRUB menus + full-screen Vietnamese loading notice + `--bootloader limine` hybrid ISO packaging.
3. **Three Editions (parallelizable after Task 3):**
   - **Desktop GNOME Wayland:** `gdm3`, `dash-to-panel`, `appindicator`, `kimpanel` (Fcitx5 Lotus), `caramos-shell@caramos` GNOME 46–48 ESM extension, Nautilus Office templates, "Việt Nam mỗi ngày" daily wallpaper.
   - **Education XFCE:** `lightdm` + `slick-greeter`, 3-island XFCE panel (`whiskermenu`, `docklike`, `panel-islands.css`, `xcape`), `nemo`, `veyon`, school-lab English UI toggle, `caramos-ui restore-look`.
   - **Server Headless:** Zero-GUI package list, hardened OpenSSH + UFW + fail2ban + Cockpit (`:9090`), and pure-Rust TUI installer `caramos-server-install` (GPT UEFI/BIOS, ext4/btrfs, DHCP/Static IP, SSH key, RAII unmount guard, `--dry-run`).
4. **Desktop Apps, OTA & CI (`apps-ota-ci`):**
   - Add `apply_gtk_renderer_guard()` (`GSK_RENDERER=cairo` on legacy GPU or ≤8.5 GiB RAM) to all 4 `caramos-desktop` binaries.
   - Overhaul CSS & UI chrome in `caramos-desktop` to match upstream `DESIGN.md` (11/12/2026 near-native libadwaita).
   - Add CHITUP Office & Veyon to App Center; add edition-scoped OTA bundles + smart auto-update deferral (`--auto-check`) to Update Center.
   - Upgrade `Makefile`, `.github/workflows/ci.yml` (parallel 3-edition matrix + consolidated release job), `Cargo.toml`, and `README.md` for `0.1.0-rc.2`.

## Risks & Mitigations
- **GNOME Shell extension UUIDs on Debian 13:** Verify exact installed UUID strings (`dash-to-panel@jderose9.github.com`, `ubuntu-appindicators@ubuntu.com`, `kimpanel@kde.org`, `caramos-shell@caramos`) and enable via dynamic dconf/gsettings fallback during chroot build if Debian uses alternate UUIDs.
- **Calamares Qt6 on GNOME Wayland:** Keep `QT_QPA_PLATFORM=xcb` over XWayland with `xhost +SI:localuser:root` and ignore `setxkbmap` non-zero exit on Wayland.
- **Strict Rust quality gate:** Keep `#![forbid(unsafe_code)]`, `-D warnings -D clippy::unwrap_used -D clippy::expect_used -D clippy::panic` passing at every checkpoint.
- **CI runner disk/time limits:** Run `desktop`, `education`, and `server` ISO builds in parallel matrix jobs (`fail-fast: false`) with a final `publish-release` aggregator job.

## Verification Checkpoints
- **Checkpoint 1 (after Tasks 1–3):** `cargo clippy` strict + `cargo test -p caramos-ctl -p caramos-ui` + GRUB/Limine branding tests pass.
- **Checkpoint 2 (after Tasks 4–6):** `caramos-ctl build --dry-run` passes for `desktop`, `education`, `server` (and `BOOTLOADER=limine`) + `caramos-server-install --dry-run` unit tests pass.
- **Checkpoint 3 (after Task 7):** Full `make all`, all 3 edition dry-runs, Limine dry-run, clean `git diff --stat`.
