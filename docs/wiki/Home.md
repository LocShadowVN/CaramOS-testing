# Wiki CaramOS Debian Edition (Debian 13 Trixie · 100% Rust)

Chào mừng bạn đến với tài liệu hướng dẫn chính thức của **CaramOS Debian Edition** — hệ điều hành Linux tiếng Việt mã nguồn mở (GPL-3.0) kế thừa giao diện thân thiện của **CaramOS gốc (Vietnam Linux Family)**, phát triển trên nền **Debian 13 (Trixie)** với toàn bộ 12 công cụ hệ thống viết **100% bằng Rust** (`#![forbid(unsafe_code)]`).

> **Lưu ý kênh Testing:** Các bản phát hành hiện tại thuộc kênh **Thử nghiệm (Testing / Pre-release)** để kiểm thử và tinh chỉnh giao diện GNOME 48, công cụ phòng máy và máy chủ. Nên trải nghiệm trước trên Live USB hoặc máy ảo QEMU/VirtualBox và gửi góp ý trực tiếp qua nút **?** trên thanh tác vụ hoặc [Cổng Báo lỗi CaramOS](https://caramos-report.pages.dev).

---

## Chọn phiên bản phù hợp

| Phiên bản | Môi trường | Cấu hình tối thiểu | Dành cho ai? | Hướng dẫn chi tiết |
| :--- | :--- | :--- | :--- | :--- |
| **CaramOS Desktop** | GNOME 48 Wayland + ArcMenu + 3 cụm đảo nổi | CPU 64-bit, **RAM ≥ 4 GB**, ổ cứng ≥ 25 GB | Máy cá nhân, laptop, văn phòng, chuyển từ Windows 10/11 | [Hướng dẫn cài đặt Desktop](./Huong-dan-cai-dat-Desktop.md) |
| **CaramOS Education** | XFCE 3 cụm đảo nổi siêu nhẹ + Veyon | CPU 64-bit, **RAM ≥ 2 GB**, ổ cứng ≥ 20 GB | Phòng máy Tin học trường học, máy tính cấu hình cũ (có Đóng băng ổ đĩa & Cài LAN không cần USB) | [Hướng dẫn cài đặt Education](./Huong-dan-cai-dat-Education.md) |
| **CaramOS Server** | Headless (không GUI) + Cockpit Web (:9090) | CPU 64-bit, **RAM ≥ 512 MB**, ổ cứng ≥ 10 GB | Máy chủ trường học, máy chủ phát cài LAN PXE, container Podman, VPN, lưu trữ nội bộ | [Hướng dẫn cài đặt Server](./Huong-dan-cai-dat-Server.md) |

---

## Danh mục tài liệu

1. [Hướng dẫn cài đặt CaramOS Desktop (GNOME Wayland)](./Huong-dan-cai-dat-Desktop.md)
2. [Hướng dẫn cài đặt CaramOS Education & Triển khai phòng máy (XFCE, Đóng băng, LAN PXE)](./Huong-dan-cai-dat-Education.md)
3. [Hướng dẫn cài đặt & Quản trị CaramOS Server (Headless, TUI, Cockpit, Podman)](./Huong-dan-cai-dat-Server.md)
4. [Hướng dẫn chạy thử ISO trên máy ảo QEMU/KVM (UEFI)](./QEMU-KVM-Testing-Guide.md)

---

## Phím tắt & Công cụ nhanh dùng chung (Desktop & Education)

| Phím tắt / Thao tác | Chức năng |
| :--- | :--- |
| `Super` (phím Windows) | Mở Start Menu quả khế (ArcMenu trên Desktop / Whisker Menu trên Education) |
| `Ctrl + Shift` | Bật / tắt gõ Tiếng Việt (Fcitx5 Lotus Telex/VNI) |
| `Ctrl + Shift + Esc` | Mở **Trình quản lý tác vụ CaramOS** (`caramos-task-manager` thuần Rust) |
| `Ctrl + Alt + T` | Mở Terminal CaramOS (Ghostty, tự dự phòng GNOME Console / xfce4-terminal; tự tắt Telex khi gõ mật khẩu `sudo`) |
| `Print` hoặc `Super + Shift + S` | Chụp ảnh màn hình nhanh (khoanh vùng / cửa sổ) |
| `Super + E` | Mở Trình quản lý tệp (Files / Nemo) |
| `Super + L` | Khóa màn hình |
| `Chuột phải → Tạo mới` | Tạo nhanh tài liệu Word (`.docx`), Excel (`.xlsx`), PowerPoint (`.pptx`) |
| Nút **?** góc phải thanh tác vụ | Mở nhanh Báo lỗi/Góp ý, Kiểm tra Driver, Trình quản lý tác vụ và Hướng dẫn làm quen |

---

## Đồng bộ tài liệu này lên GitHub Wiki

Sau khi bật tab **Wiki** trên kho `LocShadowVN/CaramOS-testing` (bấm **Create the first page** một lần trên giao diện GitHub), có thể đẩy toàn bộ các trang trong `docs/wiki/` lên GitHub Wiki bằng 3 lệnh:

```bash
git clone https://github.com/LocShadowVN/CaramOS-testing.wiki.git /tmp/caramos-wiki
cp docs/wiki/*.md /tmp/caramos-wiki/
cd /tmp/caramos-wiki && git add . && git commit -m "docs(wiki): add Vietnamese install guides for Desktop, Education, Server" && git push
```
