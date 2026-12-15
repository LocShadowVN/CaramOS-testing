# Spec: `boot-branding` — V1 (`0.1.0-rc.2`)

## Objective
Upgrade CaramOS boot aesthetics and boot resilience to match upstream CaramOS 1.5.4+ (new 1920x1080 golden lotus GRUB theme + full-screen loading message + 30-second auto-recovery after failed boot), keep GRUB2 + Secure Boot as default, and add an experimental `--bootloader limine` path (ISO + installed system + Rust kernel sync hook).

## Tech Stack
- GRUB2 (`grub-pc-bin`, `grub-efi-amd64-bin`, `grub-efi-amd64-signed`, `shim-signed`, `grub-mkrescue`, `os-prober`).
- Plymouth (`two-step` CaramOS 36-frame animation + Vietnamese upgrade screens).
- Optional Limine (`--bootloader limine`): Limine v8+/v9+ BIOS/UEFI binary assets + `xorriso` El Torito hybrid ISO + Rust `limine.conf` generator & `/etc/kernel/postinst.d/` / `postrm.d/` hook.

## Commands
- Stage branding: `make stage-ui VERSION=0.1.0-rc.2 EDITION=desktop`
- Dry-run GRUB: `make dry-run EDITION=desktop BOOTLOADER=grub`
- Dry-run Limine: `make dry-run EDITION=desktop BOOTLOADER=limine`

## Project Structure
- `assets/grub/` → Synced from upstream `VN-Linux-Family/CaramOS`: `background.png` (1920x1080 golden lotus on `#0b0d12`), `select_c.png`, `select_w.png`, `dejavu-sans-18.pf2`, `dejavu-sans-bold-24.pf2`, `dejavu-sans-mono-20.pf2`, `live-theme.txt`.
- `config/includes.chroot/usr/lib/systemd/system/caramos-boot-success.{service,timer}` + `grub-common.service.d/caramos-boot-success.conf` → Boot-success guard units.
- `config/includes.chroot/etc/default/grub.d/60-caramos.cfg` → GRUB branding + `GRUB_RECORDFAIL_TIMEOUT=30` + `os-prober`.
- `config/includes.chroot/etc/kernel/postinst.d/99-caramos-limine` & `postrm.d/99-caramos-limine` → Delegates to `/usr/local/bin/caramos-ui sync-limine` when Limine is installed.
- `crates/caramos-ui/src/main.rs` → Update `build_caramos_branding_overlay` to emit the new lotus GRUB theme (`background.png`, `select_*.png`, `dejavu-sans-mono-20.pf2`, full-screen terminal) and Limine theme/config template.
- `crates/caramos-ui/src/control.rs` → Add `boot-success`, `sync-limine`, and `--bootloader <grub|limine>` support in `install-bootloader`.
- `crates/caramos-ctl/src/main.rs` → Add `Bootloader` enum (`Grub`, `Limine`) and `--bootloader` flag in `caramos-ctl build`.

## Requirements
1. **Sync Upstream Lotus GRUB Theme (1920x1080):**
   - Copy `assets/grub/{background.png,select_c.png,select_w.png,dejavu-sans-18.pf2,dejavu-sans-bold-24.pf2,dejavu-sans-mono-20.pf2,live-theme.txt}` from upstream `VN-Linux-Family/CaramOS` into repo `assets/grub/`.
   - Live ISO `grub.cfg`:
     - Uses edition-aware menu title (`Bắt đầu CaramOS <ver> <Desktop GNOME|Education XFCE|Server> 64-bit`).
     - Prints `"  Đang nạp CaramOS, có thể mất chừng nửa phút..."` before loading `vmlinuz`/`initrd.img` on full-screen terminal (`terminal-width: "100%"`, `DejaVu Sans Mono Regular 20`).
     - Sets `timeout_style=menu`, `timeout=10`, Vietnamese countdown label `"CaramOS tự khởi động sau %d giây"`.
     - Provides Compatibility (`nomodeset`) and UEFI Firmware Settings entries.
     - For `server` edition, adds serial-friendly & text-mode boot entry without `splash`.
2. **Smart 30s Boot Recovery (`caramos-ui boot-success`):**
   - Drop-in `/usr/lib/systemd/system/grub-common.service.d/caramos-boot-success.conf` prevents Debian's `grub-common.service` from prematurely clearing `recordfail` before user session succeeds.
   - `caramos-boot-success.timer` runs every 30s calling `/usr/local/bin/caramos-ui boot-success`.
   - For graphical editions (`desktop`, `education`): verifies via `loginctl` that a local graphical session (`x11`/`wayland`) has lasted ≥ 60s.
   - For `server` edition: verifies `multi-user.target` is active and system uptime ≥ 60s (and `sshd` active).
   - Once verified: ensures `/boot/grub/grubenv` exists, runs `grub-editenv /boot/grub/grubenv unset recordfail`, creates `/run/caramos-boot-success`, and stops the timer with `--no-block`.
   - If the previous boot failed/hung before 60s, GRUB automatically displays its menu for 30s (`GRUB_RECORDFAIL_TIMEOUT=30`) with recovery entries.
3. **Experimental Limine Bootloader (`--bootloader limine`):**
   - **ISO staging:** When `--bootloader limine` is passed to `caramos-ctl build`, stages Limine binaries (`limine-bios.sys`, `limine-bios-cd.bin`, `limine-uefi-cd.bin`, `BOOTX64.EFI`) from configurable `--limine-dir` (or auto-downloaded pinned release archive verified by SHA-256 into work cache), writes `/boot/limine/limine.conf` with CaramOS lotus wallpaper (`wallpaper: boot():/boot/limine/background.png`, dark palette `#0b0d12`, accent `#f6a623`), builds hybrid BIOS+UEFI ISO via `xorriso` + `limine bios-install`, and records `/etc/caramos-bootloader` (`limine`).
   - **Installed system (`caramos-ui install-bootloader` & `sync-limine`):**
     - Detects `/etc/caramos-bootloader == "limine"`: copies `BOOTX64.EFI` to ESP (`/boot/efi/EFI/BOOT/BOOTX64.EFI` + `/boot/efi/EFI/caramos/BOOTX64.EFI`), registers UEFI entry via `efibootmgr` (or installs `limine-bios.sys` on BIOS disk), and runs `caramos-ui sync-limine`.
     - `sync-limine` scans `/boot/vmlinuz-*` paired with `/boot/initrd.img-*` sorted newest-first, preserves root `UUID=` / `cryptdevice=` from `/proc/cmdline` or `/etc/fstab`, detects `/EFI/Microsoft/Boot/bootmgfw.efi` on ESP to add a Windows dual-boot chainload entry, and atomically writes `/boot/limine/limine.conf` (and ESP copy).
   - Default remains `--bootloader grub` so Secure Boot (`shim-signed` + `grub-efi-amd64-signed`) works out-of-the-box on all machines.

## Code Style
- `limine.conf` uses Limine v8+ syntax (`timeout: 10`, `wallpaper:`, `/CaramOS ...`, `protocol: linux`, `path: boot():/...`).
- Pure-Rust session & kernel version sorting (no shell pipelines).

## Testing Strategy
- Unit tests for: `boot-success` session duration parser (`loginctl` output + server uptime mode), `limine.conf` generator (multi-kernel ordering, root UUID extraction, Windows EFI chainload entry, recovery entry), GRUB `live-theme.txt` & `grub.cfg` generation for all 3 editions.
- `caramos-ui branding` test verifies `background.png`, `select_c.png`, `select_w.png`, `dejavu-sans-mono-20.pf2`, and `theme.txt` (`crop` scaling + full-screen terminal).

## Boundaries
- **Always:** Default `--bootloader` to `grub`; verify SHA-256 for any downloaded Limine release tarball.
- **Ask first:** Switching CI default ISO releases from GRUB to Limine.
- **Never:** Break `shim-signed` Secure Boot chain when `--bootloader grub` is active.

## Success Criteria
- `caramos-ui branding` stages the new 1920x1080 lotus theme with zero fallback to old 640x480 padding layout.
- `caramos-ui boot-success` tests prove 60s threshold behavior for both graphical and server editions.
- Both `--bootloader grub` and `--bootloader limine` pass `--dry-run` and emit valid `grub.cfg` / `limine.conf`.

## Out of Scope (Deferred)
- Custom MOK / self-signed Secure Boot key enrollment for Limine (deferred to V2).
- Btrfs snapshot boot menu integration in Limine (deferred to V2).

## Open Questions
- None.
