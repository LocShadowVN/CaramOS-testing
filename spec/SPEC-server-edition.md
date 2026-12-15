# Spec: `server-edition` — V1 (`0.1.0-rc.2`)

## Objective
Create **CaramOS Server (Headless Debian 13)** — a lean, secure, zero-GUI Linux server edition with OpenSSH, UFW firewall, fail2ban, Cockpit Web UI (`:9090`), ZRAM, `earlyoom`, and a pure-Rust interactive TUI installer (**`caramos-server-install`**) so admins can install cleanly to bare metal or VM without X11/Wayland/Calamares.

## Tech Stack
- Headless Debian 13 (`trixie`) kernel + systemd + `openssh-server`, `ufw`, `fail2ban`, `cockpit`, `cockpit-storaged`, `cockpit-networkmanager`, `network-manager`, `systemd-resolved`, `curl`, `rsync`, `tmux`, `htop`, `btop`, `jq`, `unattended-upgrades`, `parted`, `gdisk`, `dosfstools`, `e2fsprogs`, `btrfs-progs`, `cryptsetup`.
- Pure-Rust TUI binary: `crates/caramos-ctl/src/bin/caramos_server_install.rs` (or subcommand `caramos-ctl server-install` / thin binary `caramos-server-install`), `#![forbid(unsafe_code)]`, zero heavy GUI deps (clean ANSI/dialog-style terminal UI or `ratatui`/`crossterm` — prefer lightweight stdlib/ANSI or minimal `dialoguer`/`console` to keep compile & musl static build tiny!).

## Commands
- Build binary: `cargo build --release --bin caramos-server-install`
- Unit tests: `cargo test --bin caramos-server-install`
- Dry-run Server ISO: `make dry-run EDITION=server`

## Project Structure
- `config/packages/server.txt` → Headless server package list (zero `xorg`, `wayland`, `gtk`, `qt`, `calamares`, `gnome`, `xfce`, `plymouth-themes` heavy deps).
- `config/includes.edition/server/`:
  - `etc/ssh/sshd_config.d/60-caramos-server.conf` → Hardened SSH (`PermitRootLogin no`, `MaxAuthTries 4`, `X11Forwarding no`, keep password auth enabled initially until admin adds SSH key).
  - `etc/issue` & `etc/motd` / `etc/profile.d/caramos-server-motd.sh` → Clean Vietnamese/English server welcome showing IP address, Cockpit URL (`https://<ip>:9090`), and `sudo caramos-server-install` hint when running on Live ISO.
  - `usr/lib/systemd/system/caramos-server-firstboot.service` → Applies default UFW rules (`allow 22/tcp`, `allow 9090/tcp`, default deny incoming) and enables `cockpit.socket`, `ssh.service`, `fail2ban.service` cleanly on installed system.
- `crates/caramos-ctl/src/bin/caramos_server_install.rs` (new 7th Rust binary staged to `/usr/local/bin/caramos-server-install` on Server edition) → Pure-Rust interactive TUI installer with `--dry-run` simulation mode.

## Requirements
1. **Zero-GUI Headless Server Stack:**
   - Strictly zero desktop environment, display manager, X11, Wayland, or Calamares packages in `config/packages/server.txt`.
   - Live ISO boots straight into text console (`tty1`) with auto-logged-in live user (`caram`/`user`), displaying IP addresses, SSH status, and command `sudo caramos-server-install` (plus optional automatic prompt on tty1).
   - Installed system boots headless with **OpenSSH** (port 22), **Cockpit Web UI** (`https://<ip>:9090`), **UFW** active (`22/tcp`, `9090/tcp` open; incoming denied by default), **fail2ban**, `systemd-zram-generator`, `earlyoom`, and `caramos-boot-success` (server uptime mode).
2. **Pure-Rust TUI Installer (`caramos-server-install`):**
   - Guided step-by-step terminal wizard (Vietnamese with English labels, keyboard-only navigation, `--dry-run` safe testing mode):
     1. **Target Disk Selection:** Lists physical disks via `lsblk -J -b -d -o NAME,SIZE,MODEL,TRAN,RM` (excluding loop/live boot medium).
     2. **Filesystem & Layout:** Auto-partition GPT (UEFI: 512 MiB FAT32 ESP + root; Legacy BIOS: 2 MiB `bios_grub` + root) with choice of **`ext4`** (default) or **`btrfs`**, optional swapfile/zram.
     3. **Identity & Access:** Hostname (default `caramos-server`), admin username, password (confirmed twice, hidden input via termios/rpassword or `stty -echo` safe helper — `#![forbid(unsafe_code)]`), optional SSH public key (paste or fetch `https://github.com/<user>.keys`).
     4. **Network & Services:** DHCP (default) or Static IPv4/CIDR/Gateway/DNS; toggle Cockpit `:9090` and UFW defaults.
     5. **Confirmation & Execution:** Shows full destructive summary before touching disk; formats partitions, unsquashes `/run/live/medium/live/filesystem.squashfs` to `/target`, writes `/etc/fstab` (by UUID), `/etc/hostname`, `/etc/hosts`, creates sudo user & SSH `authorized_keys`, removes `live-boot`/`live-config`, runs `caramos-ui install-bootloader` (supports both GRUB2 BIOS/UEFI and Limine!) + `caramos-ui post-install`, and cleanly unmounts with RAII mount guard.
3. **CLI-First Management:**
   - `caramos-ui ota` (already exists in `caramos-ui`!) provides terminal OTA update checks/applies for Server edition without GTK4.

## Code Style
- Strict `#![forbid(unsafe_code)]`, zero `.unwrap()`/`.expect()`/`panic!`, RAII `TargetMountGuard` so target mounts (`/target/dev`, `/target/proc`, `/target/sys`, `/target/boot/efi`, `/target`) always unmount on error or Ctrl+C.
- Keep `caramos-server-install` zero-GTK dependency so it compiles cleanly for `x86_64-unknown-linux-musl` too if desired, and never links `libgtk-4`/`libadwaita`.

## Testing Strategy
- Unit tests for: `lsblk` JSON disk parser & live-disk exclusion, partition plan generator (UEFI GPT & BIOS GPT, NVMe `p1`/`p2` vs SATA/VirtIO `1`/`2` naming), `/etc/fstab` UUID renderer, hostname/username/CIDR/SSH-key validator, full `--dry-run` end-to-end plan output without touching any block device.
- `caramos-ctl build --dry-run --edition server` verifies zero desktop packages (`gnome`, `xfce`, `cinnamon`, `xorg`, `calamares`) appear in the resolved package list and all server configs + `caramos-server-install` are staged.

## Boundaries
- **Always:** Require explicit confirmation (typing `YES` or disk name) before any `wipefs`/`parted`/`mkfs` call; provide `--dry-run`.
- **Ask first:** Adding Docker/Podman/K3s pre-installed into the base Server ISO (keep base ISO clean and small; offer optional post-install profile later).
- **Never:** Format or mount disks during `cargo test` or `--dry-run`; pull desktop libraries into `server.txt`.

## Success Criteria
- `server` edition builds cleanly in `--dry-run` with zero GUI packages.
- `caramos-server-install --dry-run` executes full validation & install plan generation cleanly and passes all unit tests (UEFI + BIOS + NVMe + SATA + static IP + SSH key).

## Out of Scope (Deferred)
- Full-disk LUKS2 encryption with remote Tang/Dropbear unlock in TUI installer (deferred to V2).
- RAID/LVM/ZFS interactive builder (deferred to V2).

## Open Questions
- None.
