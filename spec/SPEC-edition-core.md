# Spec: `edition-core` — V1 (`0.1.0-rc.2`)

## Objective
Refactor the CaramOS Rust workspace from a single hardcoded Cinnamon build into a clean multi-edition architecture supporting `desktop` (GNOME Wayland), `education` (XFCE), and `server` (Headless), while fixing all critical `0.1.0-rc.1` bugs discovered during testing and upstream parity review.

## Tech Stack
- Rust Cargo workspace (`crates/caramos-ctl`, `crates/caramos-ui`, `crates/caramos-desktop`), Rust stable (2021 edition), `#![forbid(unsafe_code)]`.
- Debian 13 (`trixie`) via `mmdebstrap`, `systemd`, `pipewire`/`wireplumber`, `calamares` (Qt6).

## Commands
- Lint: `cargo clippy --workspace --all-targets -- -D warnings -D clippy::unwrap_used -D clippy::expect_used -D clippy::panic`
- Test: `cargo test --workspace`
- Dry-run per edition:
  - `make dry-run EDITION=desktop`
  - `make dry-run EDITION=education`
  - `make dry-run EDITION=server`

## Project Structure
- `config/packages/base.txt` → Shared Debian 13 kernel, live-boot, firmware, zram, earlyoom, core CLI utilities.
- `config/packages/desktop.txt` → GNOME Wayland (`gnome-core`, `gdm3`, extensions, Calamares, Fcitx5, printers).
- `config/packages/education.txt` → XFCE (`xfce4`, `lightdm`, `slick-greeter`, `docklike`, `whiskermenu`, `nemo`, `xcape`, Calamares, Fcitx5, Veyon/education stack, printers).
- `config/packages/server.txt` → Headless server packages (OpenSSH, UFW, fail2ban, Cockpit, storage/network admin CLI; no X11/Wayland/DE).
- `config/includes.chroot/` → Shared system overlay (systemd units, udev, zram, locale, templates).
- `config/includes.edition/{desktop,education,server}/` → Edition-specific overlays staged after base overlay.
- `crates/caramos-ctl/src/main.rs` → Add `Edition` enum (`Desktop`, `Education`, `Server`) + `--edition` CLI flag; merge `base.txt` + `<edition>.txt`; write `/etc/caramos-edition`.
- `crates/caramos-ui/src/control.rs` & `theme_apply.rs` → Add `DesktopEnv` runtime detection (`Gnome`, `Xfce`, `Cinnamon`, `Headless`) so control/theme/live-setup/post-install never hardcode Cinnamon or LightDM.
- `crates/caramos-desktop/src/lib.rs` → Add pure-Rust GTK4 Cairo renderer guard (`apply_gtk_renderer_guard()`).

## Requirements & rc.1 Bugfixes
1. **Edition Contract (`/etc/caramos-edition`):**
   - `caramos-ctl build --edition <desktop|education|server>` writes `desktop`, `education`, or `server` to `/etc/caramos-edition` and updates `/etc/os-release` `VARIANT`/`VARIANT_ID`/`PRETTY_NAME` accordingly.
   - Default ISO filename format: `CaramOS-<VERSION>-<EDITION>-debian-trixie-amd64.iso`.
   - `Makefile` accepts `EDITION?=desktop` and `BOOTLOADER?=grub`.
2. **Fix Legacy BIOS Bootloader Install (`control.rs:run_install_bootloader`):**
   - When `/sys/firmware/efi` is absent, detect root target block device (parent disk of `/`, e.g., `/dev/vda`, `/dev/sda`, `/dev/nvme0n1`) and run `grub-install --target=i386-pc --recheck <disk>` before `update-grub`.
   - Keep UEFI path (`--target=x86_64-efi` for `debian` + `--removable` for `caramos`) intact.
3. **Fix PipeWire HDMI/USB 100% Boot Volume (`caramos-ui sound-level-guard`):**
   - Pure-Rust subcommand invoked by user systemd unit `caramos-sound-level.service` (`PartOf=pipewire-pulse.service`, `After=pipewire-pulse.service wireplumber.service`, `ConditionUser=!@system`).
   - On start and on `pactl subscribe` `Event 'new' on sink #<id>` for `alsa_output.*` (ignoring Bluetooth/sources/streams), reads exact per-channel raw volumes via `LC_ALL=C pactl get-sink-volume`, nudges `+1%`, and immediately restores exact per-channel values so channel balance is preserved and PipeWire applies the real gain.
4. **Fix GTK4/OpenGL Crashes & High RAM on Old GPUs (`apply_gtk_renderer_guard`):**
   - Call before `adw::Application::new` in all 4 `caramos-desktop` binaries.
   - Respect existing `GSK_RENDERER` env var; otherwise set `GSK_RENDERER=cairo` if `/sys/class/drm/card*` has no driver in `{i915, xe, amdgpu, radeon, nouveau, nvidia}` OR `/proc/meminfo` `MemTotal <= 8.5 GiB` (`8_912_896 KiB`).
   - Also keep Ghostty fallback (`caramos-terminal`) checking `gnome-console` (`kgx`) / `ptyxis` on GNOME and `xfce4-terminal` on XFCE when OpenGL < 4.3 or Ghostty exits early.
5. **Calamares XWayland + Multi-DE Launcher (`run_launch_installer` / `run_calamares`):**
   - Support launching Calamares cleanly on both **GNOME Wayland** (via XWayland `DISPLAY` + `XAUTHORITY` + `xhost +SI:localuser:root`) and **XFCE X11**.
   - Skip `setxkbmap` failure silently on pure Wayland where XKB is managed by Mutter; still clear all `*_IM_MODULE`/`XMODIFIERS` so passwords entered during install are pure ASCII.
   - `run_live_setup` and `run_post_install` configure `gdm3` autologin on `desktop`, `lightdm` autologin (`xfce` session) on `education`, and console/getty autologin on `server` — and cleanly strip autologin post-install.

## Code Style
```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Edition {
    Desktop,
    Education,
    Server,
}
```
- Pure Rust, exhaustive `match` on enums, structured `thiserror` errors, atomic file writes (`temp + fsync + rename`), unit tests in `#[cfg(test)] mod tests`.

## Testing Strategy
- Unit tests for: `Edition` parsing/filenames/package merging, parent block-device derivation for BIOS GRUB (`/dev/nvme0n1p2 -> /dev/nvme0n1`, `/dev/vda2 -> /dev/vda`), `sound-level-guard` sink parser & `pactl` event filter, `apply_gtk_renderer_guard` logic across GPU/RAM matrices, GDM3 & LightDM live-autologin patcher/cleaner.
- Integration: `caramos-ctl build --dry-run --edition <each>` verifies overlay staging, `/etc/caramos-edition`, and `/etc/os-release`.

## Boundaries
- **Always:** Preserve `#![forbid(unsafe_code)]`, strict clippy flags, and offline Calamares install compatibility.
- **Ask first:** Removing `config/packages.txt` symlink/compat fallback or changing external repo URLs.
- **Never:** Hardcode Cinnamon-only paths in shared code paths; run network APT inside Calamares install.

## Success Criteria
- All 3 editions pass `caramos-ctl build --dry-run` with zero warnings and emit distinct `/etc/caramos-edition` and ISO paths.
- `run_install_bootloader` unit tests prove both UEFI and Legacy BIOS disk-target resolution.
- `sound-level-guard` and `gtk_renderer_guard` unit tests pass 100%.

## Out of Scope (Deferred)
- ARM64 (`arm64`) ISO builds (deferred to post-1.0).
- Cinnamon edition maintenance (explicitly replaced by GNOME Wayland for `desktop` and XFCE for `education`).

## Open Questions
- None (all decisions confirmed in Phase 0).
