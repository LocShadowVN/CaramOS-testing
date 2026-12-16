# Hướng dẫn đóng góp — CaramOS (Debian 13 + Pure-Rust Backend)

Cảm ơn bạn đã quan tâm và đóng góp cho **CaramOS**! Tài liệu này hướng dẫn quy trình phát triển, tiêu chuẩn an toàn mã nguồn Rust và cách kiểm thử trên nhánh kiến trúc **Debian 13 (Trixie) + 100% Rust Workspace**.

> [Xem giới thiệu tổng quan tại README.md](README.md)

---

## 1. Cấu trúc dự án

```text
CaramOS-testing/
├── .github/workflows/ci.yml        # CI tự động: rustfmt, Clippy, Unit Test, Dry-Run, Build ISO & OTA
├── Cargo.toml                      # Khai báo Cargo Workspace cho 3 crate Rust
├── Makefile                        # Các lệnh chuẩn hóa: all, fmt, check, test, captdriver, dry-run, build, release
├── assets/                         # Biểu tượng khế vàng, splash GRUB2, phông chữ .pf2 và ảnh chụp giao diện mẫu
├── config/
│   ├── packages/                   # Danh sách gói Debian 13 tách theo phiên bản (base, desktop, education, server)
│   ├── includes.chroot/            # Lớp phủ hệ thống dùng chung (systemd, udev, polkit, grub, mẫu văn phòng)
│   └── includes.edition/           # Lớp phủ riêng từng bản (desktop GNOME, education XFCE, server Headless)
├── crates/
│   ├── caramos-ctl/                # Trình đóng gói Hybrid ISO, Server TUI Installer, caramos-server & LAN PXE caramos-netboot
│   ├── caramos-ui/                 # Đồng bộ branding, điều khiển đa DE, Calamares hooks & các daemon bảo vệ hệ thống
│   └── caramos-desktop/            # 6 ứng dụng GTK4/libadwaita: App Center, Driver Check, Update Center, Help, Freeze, Netboot GUI
├── web/
│   ├── site/                       # Trang giới thiệu tĩnh CaramOS Debian Edition (Cloudflare Pages)
│   └── report-portal/              # Cổng Báo lỗi & Góp ý không cần tài khoản GitHub (Cloudflare Pages Functions)
└── packages/
    └── printer-driver-captdriver/  # Mã nguồn C gói trình điều khiển nguồn mở cho máy in Canon LBP2900/3000
```

---

## 2. Tiêu chuẩn bắt buộc cho mã nguồn Rust

Mọi crate trong `crates/` đều bật bộ kiểm định nghiêm ngặt ngay đầu tệp gốc:

```rust
#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::todo,
    clippy::unimplemented,
    clippy::indexing_slicing,
    unreachable_patterns,
    unused_must_use
)]
```

Khi viết hoặc sửa mã Rust, vui lòng tuân thủ:

1. **Không dùng `unsafe`, `.unwrap()`, `.expect()`, `panic!`, `todo!`, `unimplemented!`** trong mã chạy thật (chỉ cho phép trong khối `#[cfg(test)]`).
2. **Không truy cập chỉ mục trực tiếp `slice[i]` hay `str[a..b]`**: luôn dùng `.get(...)`, `.first()`, `.strip_prefix(...)`, `.split_once(...)` để loại bỏ hoàn toàn nguy cơ sập ứng dụng do tràn chỉ mục hoặc cắt giữa ký tự UTF-8 tiếng Việt.
3. **Không gọi `sh -c` hay ghép chuỗi lệnh shell**: truyền từng đối số tường minh qua `std::process::Command` và kiểm định chặt mọi tham số chạy qua `pkexec`.
4. **Không commit tệp nhị phân hoặc sản phẩm biên dịch** (`target/`, `*.iso`, `*.deb`, `*.squashfs`, `.debhelper/`) vào Git.

---

## 3. Quy trình kiểm tra trước khi mở Pull Request

```bash
# 1. Định dạng mã nguồn chuẩn rustfmt
make fmt

# 2. Chạy Clippy nghiêm ngặt trên toàn bộ workspace
make check

# 3. Chạy toàn bộ Unit Test
make test

# 4. Kiểm tra tạo overlay thương hiệu và mô phỏng pipeline đóng gói cả 3 phiên bản + Limine
make dry-run-all
```

---

## 4. Quy ước thông điệp Commit

Ưu tiên dùng tiền tố ngắn gọn để dễ theo dõi lịch sử thay đổi:

- `feat:` thêm tính năng mới cho ứng dụng hoặc hệ thống
- `fix:` sửa lỗi logic, giao diện hoặc cấu hình phần cứng
- `config:` cập nhật `config/packages/`, `includes.edition/`, `dconf`, `udev`, `polkit`, `mimeapps.list`
- `ci:` chỉnh sửa GitHub Actions hoặc `Makefile`
- `docs:` cập nhật `README.md`, `CONTRIBUTING.md` hoặc tài liệu kỹ thuật
