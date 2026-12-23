# CaramOS-debian (`dev`) — Lộ trình Full Rust-First Debian 13

> **Chiến lược nhánh:** `main` đóng băng cho bản phát hành & sửa lỗi ổn định; toàn bộ tính năng đột phá và rewrite sâu bằng Rust phát triển theo 6 chặng độc lập trên nhánh `dev`, kiểm định xanh (`clippy` nghiêm ngặt + `cargo test --workspace`) từng chặng rồi mới merge về `main`.

## 6 Chặng triển khai

- [x] **Chặng 1 — Dọn sạch Python/Shell ở tầng DE (100% Pure Rust DE tools):**
  - `caramos-settings --page bluetooth` thay thế `blueman` / `blueman-applet`.
  - `caramos-settings --page printers` thay thế GUI `system-config-printer` / `print-applet` (giữ nguyên `system-config-printer-udev` + `system-config-printer-common` headless cho Canon CAPT).
  - `caramos-task-manager --tab logs` thay thế `gnome-logs` (đọc `journalctl -o json`, xuất nhật ký đã ẩn danh).
  - `caramos-ui nemo-action` (`copy-path` | `create-shortcut`) thay thế Nemo Spices `.py`/`.sh` tải từ GitHub.
  - `caramos-server firstboot` thay thế inline `/bin/sh` trong `caramos-server-firstboot.service`.

- [ ] **Chặng 2 — Hướng 1: Hành chính – Văn phòng Việt Nam 1 chạm:**
  - Nút 1 chạm "Gói Hành chính – Văn phòng VN" trong `caramos-app-center` (`pcscd`, `libccid`, `opensc`, `opensc-pkcs11`, `libnss3-tools` + tự đăng ký PKCS#11 vào hồ sơ Firefox ESR + phông hành chính chuẩn Nghị định 30).
  - Tự nhận diện USB Token Chữ ký số (CCID) và máy in hóa đơn nhiệt Xprinter/POS trong `caramos-driver-check`.

- [ ] **Chặng 3 — Hướng 2: `CaramOS Time-Capsule` (Snapshot Btrfs chống hỏng):**
  - Mặc định Btrfs với subvolume `@`, `@home`, `@snapshots` trong trình cài đặt.
  - Engine thuần Rust `caramos-ui snapshot` (tự chụp trước OTA & trước cài driver, giữ tối đa 5 bản, sinh mục boot rollback cho cả GRUB và Limine).
  - Trang quản lý & khôi phục trực quan ngay trong `caramos-settings --page snapshots`.

- [ ] **Chặng 4 — Hướng 3: Triển khai phòng máy tự động 1 chạm (`caramos-netboot`):**
  - Endpoint `/claim-seat` theo địa chỉ MAC tự cấp tên máy `phongmay-01..40`.
  - Nối kín `caramos-ui post-install` đọc `lab-config.json` (tự đặt hostname, tách subvolume `@data` không bị đóng băng, tự bật `caramos-freeze` nếu chọn `--auto-freeze`).
  - Lệnh `caramos-netboot pack-golden` đóng gói máy mẫu đã cài sẵn phần mềm thành `filesystem.squashfs` để phát cài LAN.

- [ ] **Chặng 5 — `caramos-migrate` & `caramos-installer` thuần Rust GTK4:**
  - `caramos-migrate`: 2 chế độ (sao lưu trước khi xóa Windows trên Live USB ra ổ/USB ngoài + nhập trực tiếp read-only từ phân vùng NTFS sau cài) cho Tài liệu/Ảnh/Desktop/Downloads, Dấu trang Chrome/Edge, `C:\Windows\Fonts`, và cấu hình Wi-Fi.
  - `caramos-installer`: Trình cài đặt OS thuần Rust GTK4/libadwaita thay thế hoàn toàn Calamares + cụm Qt6/QML (~180 MB nhẹ hơn), tích hợp sẵn Btrfs Time-Capsule và `caramos-migrate`.

- [ ] **Chặng 6 — Lõi hệ thống Rust Cấp 3 (Full Rust-First Debian 13):**
  - Chuyển sang `sudo-rs`, `uutils-coreutils` (kèm kiểm định chroot smoke-test với `dpkg`/maintainer scripts), `ntpd-rs` (khi có trong kho Debian 13).
  - Nhị phân Rust tĩnh thay thế script BusyBox `init-bottom/caramos-freeze`.
