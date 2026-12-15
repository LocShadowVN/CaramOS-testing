<p align="center">
  <img src="assets/CaramOS_logo.png" alt="CaramOS Logo" width="200" />
</p>

<h1 align="center">CaramOS Testing (`v0.1.0-rc.2`) — Debian 13 (Trixie) &amp; 100% Rust Backend</h1>

<p align="center">
  Nhánh tái cấu trúc hạ tầng cho <strong>CaramOS (Vietnam Linux Family)</strong>: dựng trực tiếp từ <strong>Debian 13 (Trixie)</strong> với <strong>3 phiên bản chuyên biệt</strong> (Desktop GNOME Wayland, Education XFCE, Server Headless) và <strong>Cargo Workspace 100% Rust</strong> an toàn bộ nhớ (`#![forbid(unsafe_code)]`).
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Version-0.1.0--rc.2-F59F22?style=for-the-badge" alt="0.1.0-rc.2" />
  <img src="https://img.shields.io/badge/Base-Debian_13_(Trixie)-A81D33?style=for-the-badge&logo=debian&logoColor=white" alt="Debian 13 Trixie" />
  <img src="https://img.shields.io/badge/Backend-100%25_Rust-0F172A?style=for-the-badge&logo=rust&logoColor=white" alt="100% Rust" />
  <img src="https://img.shields.io/badge/Desktop-GNOME_Wayland_%7C_XFCE_%7C_Server-1F4F32?style=for-the-badge" alt="3 Editions" />
</p>

---

## 1. Ba phiên bản chính thức (`v0.1.0-rc.2`)

| Phiên bản (`EDITION`) | Môi trường | Trình cài đặt | Đối tượng & điểm nổi bật |
|---|---|---|---|
| `desktop` | **GNOME Wayland** (`gdm3`) | Calamares Qt6 (XWayland) | Máy cá nhân & văn phòng hiện đại: thanh tác vụ 3 đảo nổi (`dash-to-panel` + `caramos-shell@caramos`, đổi Giữa ↔ Trái), `kimpanel` + Fcitx5 Lotus, Nautilus mẫu Office, ảnh chụp gốc GNOME, **Việt Nam mỗi ngày**. |
| `education` | **XFCE 3 cụm đảo** (`lightdm`) | Calamares Qt6 | Máy cấu hình thấp (2 GB RAM) & phòng máy trường học (~610 MB RAM rảnh): `whiskermenu` + `docklike` + `xcape` phím Super, `nemo`, **Veyon** quản lý phòng máy, nút *Khôi phục giao diện CaramOS* và *Chế độ Tiếng Anh (SGK Tin học)*. |
| `server` | **Headless Debian 13** (0 gói GUI) | **`caramos-server-install`** (TUI thuần Rust) | Máy chủ & homelab tinh gọn: OpenSSH hardened, UFW (`22`, `9090`), fail2ban, **Cockpit Web UI (`:9090`)**, ZRAM, `earlyoom`, cập nhật OTA qua CLI (`caramos-ui ota`). |

---

## 2. Cải tiến & đồng bộ CaramOS 1.5.4+

- **Giao diện ứng dụng chuẩn `DESIGN.md` (11/12/2026):** 4 ứng dụng GTK4/libadwaita dùng phong cách libadwaita nguyên bản theo màu nhấn hệ thống (`@accent_bg_color`, `boxed-list`, `Be Vietnam Pro`).
- **Hình nền khởi động hoa sen 1920×1080 + Cứu hộ 30s:** đồng bộ theme GRUB hoa sen vàng (`crop`, `select_*.png`, chữ tiếng Việt cỡ lớn, dòng báo nạp kernel), kèm `caramos-boot-success` tự mở menu cứu hộ 30 giây nếu lần khởi động trước gặp màn hình đen; bổ sung tùy chọn **`--bootloader limine`** thử nghiệm kèm hook kernel Rust (`sync-limine`) & nhận diện Windows EFI.
- **Bảo vệ phần cứng đời cũ & âm thanh:**
  - `GSK_RENDERER=cairo` tự động trên máy không có driver GPU phần cứng hoặc RAM ≤ 8.5 GiB (tránh lỗi OpenGL & giảm ~50% RAM).
  - `caramos-sound-level` tự cân chỉnh PipeWire cho loa HDMI/USB (không còn nổ 100% âm lượng lúc khởi động).
  - Terminal Ghostty tự chuyển mượt sang `gnome-console` (`kgx`) hoặc `xfce4-terminal` trên iGPU cũ (< OpenGL 4.3).
  - Hỗ trợ máy in USB phổ thông & 25 dòng **Canon CAPT** (bao gồm **LBP2900/LBP3000** mã nguồn mở).

---

## 3. Kiến trúc Cargo Workspace (3 Crates — 7 Binary Rust)

| Crate | Binary (`/usr/local/bin/`) | Vai trò chính |
|---|---|---|
| `crates/caramos-ctl` | `caramos-ctl`<br>`caramos-server-install` | Điều phối `mmdebstrap` đa phiên bản (`--edition`, `--bootloader grub\|limine`), RAII chroot, xuất ISO Hybrid BIOS+UEFI; và trình cài đặt TUI thuần Rust cho CaramOS Server. |
| `crates/caramos-ui` | `caramos-ui` | Dựng overlay thương hiệu GRUB/Limine/Plymouth/Calamares, điều khiển đa DE (GNOME/XFCE/Server), vòng đời Live/Post-Install, `boot-success`, `sound-level-guard`, `sync-limine`, `daily-wallpaper`, `restore-look`, `education-lang` và OTA CLI. |
| `crates/caramos-desktop` | `caramos-app-center`<br>`caramos-driver-check`<br>`caramos-update-center`<br>`caramos-help` | 4 ứng dụng GTK4 + libadwaita (`CHITUP Office`, `Veyon`, kiểm tra Driver/máy in, cập nhật OTA tách theo `/etc/caramos-edition` với kiểm tra pin/mạng metered/đĩa, và Góp ý & Hỗ trợ). |

---

## 4. Biên dịch & kiểm thử cục bộ

```bash
# Kiểm tra Clippy nghiêm ngặt + chạy toàn bộ Unit Test + biên dịch 7 binary release
make all

# Kiểm thử dry-run đủ cả 3 phiên bản + Limine
make dry-run-all

# Hoặc dựng ISO cho từng bản cụ thể (EDITION=desktop|education|server, BOOTLOADER=grub|limine)
make build EDITION=desktop
make build EDITION=education
make build EDITION=server
make build EDITION=desktop BOOTLOADER=limine LIMINE_DIR=/path/to/limine
```

Ảnh ISO xuất tại `./build/CaramOS-0.1.0-rc.2-<EDITION>-debian-trixie-amd64.iso` kèm tệp `.sha256`.

---

## 5. Ghi nhận & Giấy phép

- Dự án gốc: **CaramOS — Vietnam Linux Family (VNLF)** ([caramos.vietnamlinuxfamily.net](https://caramos.vietnamlinuxfamily.net)).
- Phân phối theo giấy phép **GNU General Public License v3.0** ([LICENSE](LICENSE)).
