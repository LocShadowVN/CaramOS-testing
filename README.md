<p align="center">
  <img src="assets/CaramOS_logo.png" alt="CaramOS Logo" width="200" />
</p>

<h1 align="center">CaramOS Testing — Debian 13 (Trixie) &amp; 100% Rust Backend</h1>

<p align="center">
  Nhánh tái cấu trúc hạ tầng cho <strong>CaramOS (Vietnam Linux Family)</strong>: dựng trực tiếp từ <strong>Debian 13 (Trixie)</strong> với <strong>3 phiên bản chuyên biệt</strong> (Desktop GNOME Wayland, Education XFCE, Server Headless) và <strong>Cargo Workspace 100% Rust</strong> an toàn bộ nhớ (<code>#![forbid(unsafe_code)]</code>).
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Base-Debian_13_(Trixie)-A81D33?style=for-the-badge&logo=debian&logoColor=white" alt="Debian 13 Trixie" />
  <img src="https://img.shields.io/badge/Backend-100%25_Rust-0F172A?style=for-the-badge&logo=rust&logoColor=white" alt="100% Rust" />
  <img src="https://img.shields.io/badge/Editions-GNOME_Wayland_%7C_XFCE_%7C_Server-1F4F32?style=for-the-badge" alt="3 Editions" />
  <img src="https://img.shields.io/badge/License-GPLv3-F59F22?style=for-the-badge" alt="GPLv3" />
</p>

---

## 1. Ba phiên bản chính

| Phiên bản (`EDITION`) | Môi trường | Trình cài đặt | Đối tượng & điểm nổi bật |
|---|---|---|---|
| `desktop` | **GNOME Wayland** (`gdm3`) | Calamares Qt6 (XWayland) | Máy cá nhân & văn phòng hiện đại: thanh tác vụ 3 đảo nổi (`dash-to-panel` + `caramos-shell@caramos`, đổi Giữa ↔ Trái), `kimpanel` + Fcitx5 Lotus, mẫu tài liệu Office, ảnh chụp gốc GNOME và **Việt Nam mỗi ngày**. |
| `education` | **XFCE 3 cụm đảo** (`lightdm`) | Calamares Qt6 | Máy cấu hình thấp (RAM 2 GB) & phòng máy trường học: `whiskermenu` + `docklike` + `xcape` phím Super, `nemo`, **Veyon** quản lý phòng máy, nút *Khôi phục giao diện CaramOS* và *Chế độ Tiếng Anh (SGK Tin học)*. |
| `server` | **Headless Debian 13** (0 gói GUI) | **`caramos-server-install`** (TUI thuần Rust) | Máy chủ & homelab tinh gọn: OpenSSH hardened, UFW (`22`, `9090`), fail2ban, **Cockpit Web UI (`:9090`)**, ZRAM, `earlyoom`, cập nhật OTA qua CLI (`caramos-ui ota`). |

---

## 2. Điểm nổi bật về trải nghiệm & độ ổn định

- **Giao diện ứng dụng chuẩn libadwaita:** 4 ứng dụng GTK4/libadwaita đồng bộ màu nhấn hệ thống (`@accent_bg_color`, `boxed-list`, phông `Be Vietnam Pro`).
- **Khởi động hoa sen & Cứu hộ tự động:** giao diện boot GRUB2 hoa sen vàng 1920×1080 hỗ trợ Secure Boot (BIOS + UEFI), kèm `caramos-boot-success` tự mở menu cứu hộ 30 giây nếu lần khởi động trước bị lỗi; hỗ trợ thêm **`--bootloader limine`** thử nghiệm kèm hook kernel Rust (`sync-limine`) & tự nhận Windows EFI.
- **Tối ưu phần cứng cũ & thiết bị ngoại vi:**
  - Tự chuyển `GSK_RENDERER=cairo` trên máy thiếu GPU phần cứng hoặc RAM ≤ 8.5 GiB để tránh lỗi OpenGL và tiết kiệm RAM.
  - `caramos-sound-level` bảo vệ mức âm lượng PipeWire cho loa HDMI/USB, tránh nhảy 100% âm lượng khi khởi động.
  - Terminal Ghostty tự chuyển mượt sang `gnome-console` (`kgx`) hoặc `xfce4-terminal` trên iGPU đời cũ không đủ chuẩn OpenGL.
  - Hỗ trợ máy in USB phổ thông & các dòng **Canon CAPT** (bao gồm **LBP2900/LBP3000** mã nguồn mở).
- **Cập nhật OTA thông minh:** tự tách gói OTA theo từng phiên bản (`/etc/caramos-edition`) và kiểm tra điều kiện pin/nguồn, mạng giới hạn dữ liệu và dung lượng đĩa trước khi thông báo nền.

---

## 3. Kiến trúc Cargo Workspace (3 Crates — 7 Binary Rust)

| Crate | Binary (`/usr/local/bin/`) | Vai trò chính |
|---|---|---|
| `crates/caramos-ctl` | `caramos-ctl`<br>`caramos-server-install` | Điều phối `mmdebstrap` đa phiên bản (`--edition`, `--bootloader grub\|limine`), RAII chroot, xuất ISO Hybrid BIOS+UEFI; và trình cài đặt TUI thuần Rust cho CaramOS Server. |
| `crates/caramos-ui` | `caramos-ui` | Dựng overlay thương hiệu GRUB/Limine/Plymouth/Calamares, điều khiển đa DE (GNOME/XFCE/Server), vòng đời Live/Post-Install, `boot-success`, `sound-level-guard`, `sync-limine`, `daily-wallpaper`, `restore-look`, `education-lang` và OTA CLI. |
| `crates/caramos-desktop` | `caramos-app-center`<br>`caramos-driver-check`<br>`caramos-update-center`<br>`caramos-help` | 4 ứng dụng GTK4 + libadwaita (App Center, Kiểm tra Driver/máy in, Trung tâm cập nhật OTA và Góp ý & Hỗ trợ). |

---

## 4. Biên dịch & kiểm thử cục bộ

```bash
# Kiểm tra Clippy nghiêm ngặt + chạy toàn bộ Unit Test + biên dịch 7 binary release
make all

# Kiểm thử dry-run đủ cả 3 phiên bản + Limine
make dry-run-all

# Dựng ISO cho từng phiên bản (EDITION=desktop|education|server, BOOTLOADER=grub|limine)
make build EDITION=desktop
make build EDITION=education
make build EDITION=server
make build EDITION=desktop BOOTLOADER=limine LIMINE_DIR=/path/to/limine
```

Ảnh ISO xuất tại `./build/CaramOS-<VERSION>-<EDITION>-debian-trixie-amd64.iso` kèm tệp kiểm tổng `.sha256`. Các bản phát hành mới nhất xem tại mục [Releases](../../releases).

---

## 5. Đóng góp, Ghi nhận & Giấy phép

- Hướng dẫn phát triển & tiêu chuẩn mã nguồn Rust: xem [CONTRIBUTING.md](CONTRIBUTING.md).
- Dự án gốc: **CaramOS — Vietnam Linux Family (VNLF)** ([caramos.vietnamlinuxfamily.net](https://caramos.vietnamlinuxfamily.net)).
- Phân phối theo giấy phép **GNU General Public License v3.0** ([LICENSE](LICENSE)).
