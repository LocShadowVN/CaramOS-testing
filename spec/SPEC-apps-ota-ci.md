# Spec: `apps-ota-ci` — V1 (`0.1.0-rc.2`)

## Objective
Align all 4 CaramOS Rust GTK4/libadwaita desktop applications with upstream CaramOS's **11/12/2026 `DESIGN.md`** (near-native libadwaita style), bring App Center & Update Center up to **CaramOS 1.5.4+** parity (CHITUP Office, Veyon, smart background auto-update guard, edition-aware OTA bundles), upgrade GitHub Actions CI to a parallel 3-edition matrix (`desktop`, `education`, `server`), and bump workspace & release metadata to `0.1.0-rc.2`.

## Tech Stack
- Rust `gtk4` + `libadwaita` (`crates/caramos-desktop`), `reqwest` + `sha2` + `flate2`/`tar`, GitHub Actions (`ubuntu-latest` + `debian:trixie` container).

## Commands
- Workspace verification: `make all` (`clippy` strict + `cargo test --workspace` + release build)
- Dry-run all editions:
  - `make dry-run VERSION=0.1.0-rc.2 EDITION=desktop`
  - `make dry-run VERSION=0.1.0-rc.2 EDITION=education`
  - `make dry-run VERSION=0.1.0-rc.2 EDITION=server`

## Project Structure
- `crates/caramos-desktop/src/lib.rs`:
  - Overhaul `CARAMOS_CSS` to follow upstream `DESIGN.md` (11/12/2026): remove custom `#1f4f32` forest green, `#f7f3e9` cream backgrounds, gradient hero cards, and decorative pill badges; adopt native libadwaita `@accent_bg_color`, `@window_bg_color`, `@success_color`, `@warning_color`, `@error_color`, and subtle `@caramos_line_color` (`rgba(0,0,0,0.09)` light / `rgba(255,255,255,0.08)` dark) with `boxed-list` (`border-radius: 12px`, zero drop shadow).
  - Add **CHITUP Office** (`AppCategory::Office`) and **Veyon (Quản lý phòng máy)** (`AppCategory::Education`) to `CARAMOS_APP_CATALOG`.
  - Add edition-aware catalog defaults (on `education`, surface Education & School-Lab section prominently).
- `crates/caramos-desktop/src/bin/{caramos_app_center,caramos_driver_check,caramos_update_center,caramos_help}.rs`:
  - Call `apply_gtk_renderer_guard()` before GTK init.
  - Refresh UI chrome (intro row 48–64px app icon + `.page-title` + 1 plain Vietnamese sentence, `AdwClamp`, `AdwPreferencesGroup` + `AdwActionRow` without jargon, expandable "Chi tiết" for technical logs, plain status words instead of pill spam).
  - `caramos_update_center.rs`:
    - Read `/etc/caramos-edition` (`desktop` | `education` | `server`) and fetch edition-specific OTA bundle `caramos-ota-bundle-<edition>-amd64.tar.gz` (with fallback to `caramos-ota-bundle-amd64.tar.gz` for backward compat).
    - Add `--auto-check` smart background policy guard: skip auto-install when on battery `<50%` (not charging), on metered NetworkManager connection, or `<2 GiB` free disk space on `/`, deferring visual/shell refreshes until next login.
- `Makefile` & `.github/workflows/ci.yml`:
  - Default `VERSION ?= 0.1.0-rc.2`, `EDITION ?= desktop`, `BOOTLOADER ?= grub`.
  - CI `verify-rust-workspace` builds all 7 Rust binaries (`caramos-ctl`, `caramos-ui`, `caramos-server-install`, `caramos-app-center`, `caramos-driver-check`, `caramos-update-center`, `caramos-help`), tests & dry-runs all 3 editions + Limine dry-run.
  - CI `build-debian-iso` runs `strategy.matrix.edition: [desktop, education, server]` in parallel (`fail-fast: false`), building each edition's ISO (`CaramOS-<ver>-<edition>-debian-trixie-amd64.iso` + `.sha256`) and edition-scoped OTA bundle (`caramos-ota-bundle-<edition>-amd64.tar.gz` + `.sha256`), then a final `publish-release` job uploads all artifacts to the GitHub Release on `v*` tags!
- `README.md` & `Cargo.toml` workspace version (`0.1.0-rc.2`).

## Requirements
1. **CaramOS `DESIGN.md` (11/12/2026) Visual Parity:**
   - All 4 desktop apps respect GNOME/XFCE system dark/light mode and user accent color automatically without hardcoded `#1f4f32` / `#f7f3e9` overrides.
   - Clean Vietnamese wording without user-facing jargon (`migration`, `systemd`, `timer`, `PPA`) outside collapsed "Chi tiết" sections.
2. **App Center Parity (1.5.4+):**
   - Includes **CHITUP Office** in Office category and **Veyon** in Education category alongside existing apps (ONLYOFFICE, WPS, LibreOffice, Chrome, Cốc Cốc, Zalo, GCompris, TurboWarp, GeoGebra, Thonny, KTurtle, Tux Paint, Klavaro, Stellarium).
3. **Edition-Aware OTA & Smart Auto-Update:**
   - OTA bundle selection matches `/etc/caramos-edition` so updating a GNOME Desktop never overwrites XFCE Education or Server configs.
   - Auto-update eligibility check evaluates battery percentage + AC status, metered network state, and available disk space before applying background updates.
   - OTA tar allowlist permits GNOME extension (`/usr/share/gnome-shell/extensions/caramos-shell@caramos/`), XFCE CaramOS config (`/usr/share/caramos/xfce/`, `/etc/xdg/caramos-xfce/`), Limine kernel hooks (`/etc/kernel/postinst.d/99-caramos-limine`), and `caramos-server-install` while continuing to block arbitrary system paths & path traversal.
4. **CI Matrix & `0.1.0-rc.2` Release Readiness:**
   - Parallel matrix builds 3 independent ISOs + 3 edition OTA bundles cleanly within runner disk/time budgets.
   - Separate `publish-release` job consolidates artifacts from all 3 matrix jobs into a single GitHub Release without race conditions (`gh release create` / `upload`).

## Code Style
- Pure Rust, zero `.unwrap()`/`.expect()`/`panic!`, clean CSS variables from libadwaita (`@accent_bg_color`, `@window_bg_color`, `@card_bg_color`).

## Testing Strategy
- Unit tests for: edition-scoped OTA asset selector, updated OTA tar path validator (accepts GNOME/XFCE/Server CaramOS paths, still rejects `/bin`, `/usr/bin`, traversal, symlinks), smart auto-update deferral predicate (battery <50% unplugged, metered network, disk <2 GiB), App Center catalog invariants (CHITUP + Veyon entries valid, unique IDs, valid URLs/sources).
- CI YAML syntax & dry-run check across all 3 editions.

## Boundaries
- **Always:** Keep backward-compatible fallback when `/etc/caramos-edition` is missing (defaults to `desktop`); preserve strict OTA SHA-256 verification and tar path allowlist.
- **Ask first:** Publishing or pushing a git tag `v0.1.0-rc.2` (only create/push when user explicitly asks).
- **Never:** Relax OTA tar path traversal protections or drop Clippy `-D clippy::unwrap_used`.

## Success Criteria
- `make all` passes with zero warnings and all unit tests green.
- All 4 GTK4 apps follow native libadwaita `DESIGN.md` styling and invoke `apply_gtk_renderer_guard()`.
- All 3 editions (`desktop`, `education`, `server`) + both bootloaders (`grub`, `limine`) pass `caramos-ctl build --dry-run`.
- `ci.yml` cleanly models `verify-rust-workspace` → parallel 3-edition `build-debian-iso` matrix → `publish-release`.

## Out of Scope (Deferred)
- Upstream `CaramOS-app-center` v1.2 remote 1,000-app web catalog search index (deferred to V2).
- `caramos-business` / `caramos-ky-so` (enterprise management & USB digital signature suite, deferred to V2).

## Open Questions
- None.
