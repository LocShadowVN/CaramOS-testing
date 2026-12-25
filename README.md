<p align="center">
  <img src="assets/CaramOS_logo.png" alt="CaramOS Logo" width="200" />
</p>

<h1 align="center">CaramOS Testing — Debian 13 (Trixie) &amp; 100% Rust Backend</h1>

<p align="center">
  Nhánh tái cấu trúc hạ tầng cho <strong>CaramOS (Vietnam Linux Family)</strong>: dựng trực tiếp từ <strong>Debian 13 (Trixie)</strong> với <strong>3 phiên bản chuyên biệt</strong> (Desktop GNOME Wayland, Education XFCE, Server Headless) và <strong>Cargo Workspace 100% Rust</strong> an toàn bộ nhớ (<code>#![forbid(unsafe_code)]</code>).
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Status-Testing_(Pre--release)-F59F22?style=for-the-badge" alt="Testing Pre-release" />
  <img src="https://img.shields.io/badge/Base-Debian_13_(Trixie)-A81D33?style=for-the-badge&logo=debian&logoColor=white" alt="Debian 13 Trixie" />
  <img src="https://img.shields.io/badge/Backend-100%25_Rust-0F172A?style=for-the-badge&logo=rust&logoColor=white" alt="100% Rust" />
  <img src="https://img.shields.io/badge/Editions-GNOME_Wayland_%7C_XFCE_%7C_Server-1F4F32?style=for-the-badge" alt="3 Editions" />
  <img src="https://img.shields.io/badge/License-GPLv3-2F7148?style=for-the-badge" alt="GPLv3" />
</p>

> [!NOTE]
> **Trạng thái hiện tại: Đang trong giai đoạn thử nghiệm (Testing / Pre-release).**
> Giao diện **GNOME 48 Wayland** và các công cụ hệ thống vẫn đang được rà soát, sửa lỗi và hoàn thiện (các bản phát hành `v0.1.0` và `v0.1.1` đã được chuyển về kênh **Testing / Pre-release**, không gắn nhãn ổn định). Khuyên dùng trên **máy ảo (QEMU/VirtualBox)** hoặc **Live USB**; chưa khuyến nghị cài làm hệ điều hành chính. Nếu cần bản ổn định để dùng hằng ngày, hãy chọn **CaramOS gốc (VNLF)**.

---

## 1. Ba phiên bản chính

| Phiên bản (`EDITION`) | Môi trường | Trình cài đặt | Đối tượng & điểm nổi bật |
|---|---|---|---|
| `desktop` | **GNOME Wayland** (`gdm3`) | Calamares Qt6 (XWayland) | Máy cá nhân & văn phòng hiện đại: thanh tác vụ 3 đảo nổi thích ứng Sáng/Tối, **CaramOS Looks (6 phong cách + Hoàn tác + `.caramos-look`)**, **Hành chính – Văn phòng VN 1 chạm** (USB Token PKCS#11/Firefox ESR, chuyển mã TCVN3/VNI ↔ Unicode, mẫu Nghị định 30, máy in Xprinter/POS), **Chuyển dữ liệu từ Windows (chỉ-đọc, phát hiện BitLocker)**, `caramos-settings` & `caramos-task-manager` thuần Rust. |
| `education` | **XFCE 3 cụm đảo** (`lightdm`) | Calamares Qt6 | Máy cấu hình thấp (RAM 2 GB) & phòng máy trường học: **Đóng băng ổ đĩa (`caramos-freeze` overlayfs)**, **Cài đặt đồng loạt qua mạng LAN (`caramos-netboot` Proxy-DHCP)**, **CaramOS Looks**, **Veyon (cài 1 chạm trong App Center để giữ RAM nhẹ)**, *Khôi phục giao diện CaramOS* và chuyển đổi nhanh *Tiếng Việt ↔ Tiếng Anh (SGK Tin học)*. |
| `server` | **Headless Debian 13** (0 gói GUI) | **`caramos-server-install`** (TUI thuần Rust) | Máy chủ & hạ tầng doanh nghiệp: CLI **`caramos-server`**, OpenSSH hardened (tự sinh khóa riêng), UFW, fail2ban, **Cockpit Web UI (`:9090`) + Podman**, WireGuard, Restic, SMART/NVMe và máy chủ phát cài LAN PXE (`caramos-netboot`). |

---

## 2. Điểm nổi bật về trải nghiệm & độ ổn định

- **Giao diện đồng bộ 100% CaramOS gốc:** toàn bộ ứng dụng GTK4/libadwaita dùng bảng màu xanh rừng `#1f4f32`, nền giấy kem ấm `#f8f3e9`, thẻ trắng ngà `#fefdf7`, biểu tượng khế vàng `caramos-logo` (`CaramOS_only_icon`) và phông `Be Vietnam Pro`.
- **Khởi động hoa sen & Cứu hộ tự động:** giao diện boot GRUB2 hoa sen vàng 1920×1080 hỗ trợ Secure Boot (BIOS + UEFI), kèm `caramos-boot-success` tự mở menu cứu hộ 30 giây nếu lần khởi động trước bị lỗi; hỗ trợ thêm **`--bootloader limine`** (UEFI ESP sync & BIOS) kèm hook kernel Rust (`sync-limine`) & tự nhận Windows EFI.
- **Tối ưu phần cứng cũ & thiết bị ngoại vi:**
  - Tự chuyển `GSK_RENDERER=cairo` trên máy thiếu GPU phần cứng hoặc RAM ≤ 8.5 GiB để tránh lỗi OpenGL và tiết kiệm RAM.
  - `caramos-sound-level` bảo vệ mức âm lượng PipeWire cho loa HDMI/USB, tránh nhảy 100% âm lượng khi khởi động.
  - Terminal Ghostty tự chuyển mượt sang `gnome-console` (`kgx`) hoặc `xfce4-terminal` trên iGPU đời cũ không đủ chuẩn OpenGL (hỗ trợ cả Wayland `eglinfo` & X11 `glxinfo`).
  - Hỗ trợ máy in USB phổ thông, máy in hóa đơn nhiệt **Xprinter/POS**, **USB Token chữ ký số (CCID/PKCS#11)** & 25 dòng **Canon CAPT** (bao gồm **LBP2900/LBP3000** mã nguồn mở).
- **Cập nhật OTA thông minh & Trang web tĩnh Cloudflare Pages:**
  - Tự tách gói OTA riêng cho từng phiên bản (`/etc/caramos-edition`), kiểm tra SHA-256 nghiêm ngặt và không bao giờ ghi đè chéo giữa các bản.
  - Trang web giới thiệu tĩnh tại [web/site/](web/site/README.md) và Cổng Báo lỗi tại [web/report-portal/](web/report-portal/README.md) sẵn sàng triển khai miễn phí trên **Cloudflare Pages**.

---

## 3. Kiến trúc Cargo Workspace (4 Crates — 100% Rust, không Python)

| Crate | Binary (`/usr/local/bin/`) | Vai trò chính |
|---|---|---|
| `crates/caramos-ctl` | `caramos-ctl`<br>`caramos-server-install`<br>`caramos-server`<br>`caramos-netboot` | Điều phối `mmdebstrap` đa phiên bản (`--edition`, `--bootloader grub\|limine`), trình cài TUI Server, CLI quản trị máy chủ `caramos-server` và máy chủ phát cài LAN PXE/iPXE Proxy-DHCP + HTTP thuần Rust. |
| `crates/caramos-ui` | `caramos-ui` | Dựng overlay thương hiệu GRUB/Limine/Plymouth/Calamares, điều khiển đa DE (GNOME/XFCE/Server), vòng đời Live/Post-Install, `boot-success`, `sound-level-guard`, `sync-limine`, `daily-wallpaper`, `restore-look`, `education-lang` và OTA CLI. |
| `crates/caramos-desktop` | `caramos-app-center`<br>`caramos-driver-check`<br>`caramos-update-center`<br>`caramos-help`<br>`caramos-task-manager`<br>`caramos-settings`<br>`caramos-freeze`<br>`caramos-netboot-gui` | 8 ứng dụng GTK4 + libadwaita thuần Rust: App Center (kèm cài `.deb` đồ họa & Quản lý gói APT/Flatpak), Kiểm tra Driver/máy in, Trung tâm cập nhật OTA, Góp ý & Hỗ trợ, Trình quản lý tác vụ, Trung tâm Tùy biến & Phân tích ổ đĩa (`caramos-settings` thay `gnome-tweaks` & `baobab`), Đóng băng ổ đĩa phòng máy (`overlayfs`) và Giao diện phát cài qua mạng LAN. |
| `crates/caramos-capt` | `caramos-capt` *(công cụ dev/test)* | Thay thế hoàn toàn các script Python cũ cho `printer-driver-captdriver`: giả lập máy in USB/IP Canon LBP2900 (CAPT + Hi-SCoA), khớp PPD IEEE 1284 và theo dõi upstream. |

---

## 4. Biên dịch & kiểm thử cục bộ

```bash
# Kiểm tra Clippy nghiêm ngặt + chạy toàn bộ Unit Test + biên dịch 11 binary release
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
