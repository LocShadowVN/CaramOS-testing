# Tasks: CaramOS Testing v0.1.0-rc.2

## Task 1: Multi-Edition Package Lists & `caramos-ctl` Edition/Bootloader Core (`edition-core`)
- [x] Split `config/packages.txt` into `config/packages/{base,desktop,education,server}.txt`
- [x] Add `Edition` (`desktop|education|server`) & `Bootloader` (`grub|limine`) CLI options to `crates/caramos-ctl/src/main.rs`
- [x] Stage edition overlays (`config/includes.edition/<edition>`), emit `/etc/caramos-edition`, `/etc/caramos-bootloader`, and edition-aware `/etc/os-release`
- [x] Guard desktop-specific chroot configuration by edition (GNOME vs XFCE vs Server)
- **Verify:** `cargo clippy -p caramos-ctl --all-targets -- -D warnings -D clippy::unwrap_used -D clippy::expect_used -D clippy::panic && cargo test -p caramos-ctl`

## Task 2: `caramos-ui` Multi-DE Abstraction & Critical rc.1 Bugfixes (`edition-core`)
- [x] Fix Legacy BIOS GRUB install in `run_install_bootloader` (parent disk detection + `grub-install --target=i386-pc`)
- [x] Add `DesktopEnv` runtime detection (`Gnome`, `Xfce`, `Cinnamon`, `Headless`) across `control.rs` & `theme_apply.rs`
- [x] Support GDM3 (Desktop), LightDM XFCE (Education), and Console Getty (Server) in `run_live_setup` / `run_post_install`
- [x] Make Calamares launcher (`run_launch_installer` / `run_calamares`) XWayland-safe + update terminal fallback (`kgx`/`ptyxis` on GNOME, `xfce4-terminal` on XFCE)
- [x] Implement `caramos-ui sound-level-guard`, `boot-success`, `sync-limine`, `daily-wallpaper`, `restore-look`, and `control toggle-panel-layout`
- [x] Add shared systemd units (`caramos-sound-level.service`, `caramos-boot-success.{service,timer}`, `grub-common.service.d/caramos-boot-success.conf`, `caramos-daily-wallpaper.{service,timer}`, `/etc/kernel/{postinst,postrm}.d/99-caramos-limine`)
- **Verify:** `cargo clippy -p caramos-ui --all-targets -- -D warnings -D clippy::unwrap_used -D clippy::expect_used -D clippy::panic && cargo test -p caramos-ui`

## Task 3: Sync Upstream Lotus Boot Branding & Experimental Limine ISO Pipeline (`boot-branding`)
- [x] Sync upstream `assets/grub/{background.png,select_c.png,select_w.png,dejavu-sans-18.pf2,dejavu-sans-bold-24.pf2,dejavu-sans-mono-20.pf2,live-theme.txt}`
- [x] Update `crates/caramos-ui/src/main.rs` (`build_caramos_branding_overlay`) for new 1920x1080 lotus GRUB theme & Limine assets
- [x] Update `crates/caramos-ctl/src/main.rs` (`build_squashfs_and_iso`) for edition-aware GRUB + loading line + `--bootloader limine` ISO staging
- [x] Update `config/includes.chroot/etc/default/grub.d/60-caramos.cfg` with `GRUB_RECORDFAIL_TIMEOUT=30`
- **Verify:** `cargo test -p caramos-ui -p caramos-ctl`

## Checkpoint 1 (After Tasks 1–3)
- [x] `caramos-ctl` and `caramos-ui` compile cleanly under strict clippy and all unit tests pass

## Task 4: CaramOS Desktop — GNOME Wayland Overlay & Shell Extension (`desktop-gnome`)
- [x] Create `config/includes.edition/desktop/` dconf profiles (`00-caramos-gnome-theme`, `01-caramos-gnome-panel`), `etc/gdm3/daemon.conf`, `etc/environment.d/60-caramos-im.conf`
- [x] Implement `config/includes.edition/desktop/usr/share/gnome-shell/extensions/caramos-shell@caramos/{metadata.json,extension.js,stylesheet.css}` (GNOME 46–48 ESM)
- **Verify:** JS syntax check + `caramos-ctl build --dry-run --edition desktop`

## Task 5: CaramOS Education — XFCE 3-Island Overlay & School-Lab Tools (`education-xfce`)
- [x] Create `config/includes.edition/education/` XFCE xfconf XMLs, `whiskermenu-1.rc`, `docklike.rc`, `61caramos-xfce` (`xcape`), `panel-islands{,-dark}.css`, `lightdm/slick-greeter.conf`, and desktop entries (`caramos-restore-look`, `caramos-education-lang`)
- [x] Wire `caramos-ctl` XFCE theme CSS imports & Veyon/school-lab setup
- **Verify:** `caramos-ctl build --dry-run --edition education` + XFCE config/restore unit tests

## Task 6: CaramOS Server — Headless Overlay & Pure-Rust TUI Installer (`server-edition`)
- [x] Create `config/includes.edition/server/` (`60-caramos-server.conf`, `caramos-server-motd.sh`, `caramos-server-firstboot.service`)
- [x] Implement `crates/caramos-ctl/src/bin/caramos_server_install.rs` (`#![forbid(unsafe_code)]`, TUI wizard, GPT UEFI/BIOS, ext4/btrfs, DHCP/Static IP, SSH key, RAII mount guard, `--dry-run`)
- **Verify:** `cargo test -p caramos-ctl --bin caramos-server-install` + `caramos-ctl build --dry-run --edition server`

## Checkpoint 2 (After Tasks 4–6)
- [x] Dry-run builds pass for `desktop`, `education`, `server`, and `BOOTLOADER=limine`

## Task 7: `DESIGN.md` Libadwaita App Overhaul, CHITUP/Veyon, Edition OTA, CI Matrix & `0.1.0-rc.2` (`apps-ota-ci`)
- [x] Add `apply_gtk_renderer_guard()` in `crates/caramos-desktop/src/lib.rs` and invoke in all 4 GUI binaries
- [x] Update `CARAMOS_CSS` and UI chrome in `caramos-desktop` to upstream 11/12/2026 `DESIGN.md` (native libadwaita)
- [x] Add CHITUP Office & Veyon to `CARAMOS_APP_CATALOG`
- [x] Update `caramos_update_center.rs` for edition-aware OTA bundles, expanded allowlist, and `--auto-check` battery/metered/disk guard
- [x] Update `Makefile`, `.github/workflows/ci.yml` (3-edition matrix + release aggregator), `Cargo.toml` (`0.1.0-rc.2`), and `README.md`
- **Verify:** `make all` + `make dry-run EDITION=desktop`, `EDITION=education`, `EDITION=server`, `BOOTLOADER=limine`

## Checkpoint 3 (Final Gate)
- [x] `cargo fmt --all --check`
- [x] `make all` (clippy strict + full workspace tests + release build)
- [x] All 3 editions + Limine pass `make dry-run`
- [x] Clean `git status` / `git diff --stat` review
