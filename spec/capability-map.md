# Capability Map: CaramOS Testing v0.1.0-rc.2 (Multi-Edition & CaramOS 1.5.4+ Parity)

> Approved scope for upgrading `CaramOS-testing` (Debian 13 Trixie + 100% Rust backend) from `0.1.0-rc.1` to `0.1.0-rc.2` across three editions, GNOME Wayland desktop, updated boot branding/recovery, optional Limine bootloader, and CaramOS 1.5.4+ design & reliability parity.

## Modules

| Module ID | Responsibility | Depends on | Spec |
|---|---|---|---|
| `edition-core` | Multi-edition CLI/build architecture (`--edition desktop\|education\|server`), `/etc/caramos-edition`, split package lists (`config/packages/*.txt`), `DesktopEnv` abstraction in `caramos-ui`, rc.1 critical bugfixes (Legacy BIOS GRUB install, PipeWire HDMI/USB volume guard, GTK4 Cairo low-RAM/legacy-GPU guard, XWayland Calamares launcher). | — | [SPEC-edition-core.md](SPEC-edition-core.md) |
| `boot-branding` | Sync upstream CaramOS 1920x1080 lotus GRUB theme (`background.png`, `select_*.png`, Vietnamese fonts, loading line), 30s auto-recovery boot-success guard (`caramos-ui boot-success`), Plymouth sync, plus experimental `--bootloader limine` (ISO + installed `limine.conf` Rust kernel hook). | `edition-core` | [SPEC-boot-branding.md](SPEC-boot-branding.md) |
| `desktop-gnome` | **CaramOS Desktop (GNOME Wayland)** replacing Cinnamon: `gnome-core`, `gdm3`, `dash-to-panel` 3-island layout (Center/Left toggle), `appindicator`, `kimpanel` + Fcitx5 Lotus Wayland, CaramOS GNOME Shell Extension (`?` Help/Feedback, Dark/Light, accent color, dock alignment), native GNOME screenshot, "Việt Nam mỗi ngày" daily wallpaper. | `edition-core`, `boot-branding` | [SPEC-desktop-gnome.md](SPEC-desktop-gnome.md) |
| `education-xfce` | **CaramOS Education (XFCE)** for 2 GB RAM / school labs: `xfce4` + `lightdm`/`slick-greeter`, 3-island XFCE panel (`whiskermenu`, `docklike`, `panel-islands.css`, `xcape` Super key), `nemo`, centered `xfwm4` windows, `Restore CaramOS Look`, school-lab Veyon + education catalog, English textbook UI toggle. | `edition-core`, `boot-branding` | [SPEC-education-xfce.md](SPEC-education-xfce.md) |
| `server-edition` | **CaramOS Server (Headless)**: minimal Debian 13 server stack (OpenSSH, UFW, fail2ban, Cockpit Web UI `:9090`, zram, earlyoom, tmux/htop/btop), zero desktop packages, pure-Rust interactive TUI installer (`caramos-server-install`) for disk partitioning, LUKS/ext4/btrfs, user/SSH/network setup, and bootloader install. | `edition-core`, `boot-branding` | [SPEC-server-edition.md](SPEC-server-edition.md) |
| `apps-ota-ci` | Port all 4 GTK4/libadwaita Rust apps to upstream CaramOS `DESIGN.md` (11/12/2026 near-native libadwaita), add CHITUP Office & Veyon to App Center, edition-aware OTA bundles + smart background auto-update (battery/metered/disk guard), parallel CI matrix for 3 editions, bump version to `0.1.0-rc.2`. | `desktop-gnome`, `education-xfce`, `server-edition` | [SPEC-apps-ota-ci.md](SPEC-apps-ota-ci.md) |

## Build Order

```text
edition-core
  └── boot-branding
        ├── desktop-gnome
        ├── education-xfce
        └── server-edition
              └── apps-ota-ci
```

## Global Invariants (All Modules)

- **Pure-Rust backend:** `#![forbid(unsafe_code)]`, zero `.unwrap()`, `.expect()`, `panic!`, or unchecked indexing across all crates.
- **Debian 13 (`trixie`) native:** Direct `mmdebstrap --variant=minbase` build; no Ubuntu/Mint/Ubiquity dependencies.
- **Verification gate:** `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings -D clippy::unwrap_used -D clippy::expect_used -D clippy::panic`, `cargo test --workspace`, and `--dry-run` for all 3 editions (`desktop`, `education`, `server`) + both bootloaders (`grub`, `limine`).
