# Hướng dẫn cài đặt CaramOS Desktop (GNOME 48 Wayland)

**CaramOS Desktop** là phiên bản tiêu chuẩn cho máy tính cá nhân, laptop và văn phòng, chạy **GNOME 48 Wayland** tinh gọn (đã lược bỏ các daemon nền ngốn RAM), giao diện 3 cụm đảo nổi quen thuộc kiểu Windows 11 với **ArcMenu**, **Desktop Icons NG**, bộ gõ Tiếng Việt **Fcitx5 Lotus** và bộ công cụ hệ thống 100% viết bằng Rust.

---

## 1. Yêu cầu cấu hình

| Thành phần | Tối thiểu | Khuyên dùng |
| :--- | :--- | :--- |
| **CPU** | 64-bit (`amd64` / `x86_64`), 2 nhân | 4 nhân trở lên |
| **RAM** | **4 GB** (ZRAM nén `zstd` + `earlyoom` bật sẵn) | **8 GB trở lên** |
| **Ổ cứng** | 25 GB trống | SSD từ 64 GB trở lên |
| **Chuẩn khởi động** | Hỗ trợ cả **UEFI** và **Legacy BIOS** (ISO Hybrid) | UEFI 64-bit |
| **USB cài đặt** | USB trống ≥ 4 GB | USB 3.0 từ 8 GB trở lên |

> **Mẹo chọn bản cho máy yếu:** Nếu máy tính chỉ có **2 GB RAM** hoặc CPU/iGPU rất cũ, hãy dùng [CaramOS Education (XFCE)](./Huong-dan-cai-dat-Education.md) — vẫn giữ nguyên thanh 3 cụm đảo nổi, App Center, Trình quản lý tác vụ Rust và bộ gõ Tiếng Việt nhưng chỉ chiếm ~450–650 MB RAM sau cài đặt.

---

## 2. Tải ISO & Kiểm tra toàn vẹn SHA-256

1. Truy cập [Trang phát hành CaramOS Releases](https://github.com/LocShadowVN/CaramOS-testing/releases) hoặc trang chủ [caramos-debian.pages.dev](https://caramos-debian.pages.dev).
2. Tải cùng lúc 2 tệp của phiên bản mới nhất:
   - `CaramOS-<phiên-bản>-desktop-debian-trixie-amd64.iso`
   - `CaramOS-<phiên-bản>-desktop-debian-trixie-amd64.iso.sha256`
3. Kiểm tra mã băm SHA-256 để bảo đảm tệp không bị lỗi đường truyền:
   - **Trên Linux:**
     ```bash
     sha256sum -c CaramOS-*-desktop-debian-trixie-amd64.iso.sha256
     ```
     Kết quả hiển thị `OK` là đạt.
   - **Trên Windows (PowerShell):**
     ```powershell
     Get-FileHash .\CaramOS-*-desktop-debian-trixie-amd64.iso -Algorithm SHA256
     ```
     So sánh chuỗi ký tự với nội dung trong tệp `.sha256`.

---

## 3. Tạo USB cài đặt (Ventoy / Rufus / dd)

### Cách 1: Ventoy (Khuyên dùng — dễ nhất)
1. Tải và cài **Ventoy** lên USB trống (chỉ cần format USB một lần duy nhất).
2. Chép thẳng tệp `CaramOS-...-desktop-debian-trixie-amd64.iso` vào phân vùng USB Ventoy là xong. Có thể chép chung cả 3 bản Desktop, Education, Server trên cùng 1 USB.

### Cách 2: Rufus (Trên Windows)
1. Chọn USB và chọn tệp ISO CaramOS Desktop.
2. Chọn **GPT** (nếu máy dùng UEFI) hoặc **MBR** (nếu máy dùng Legacy BIOS).
3. Nếu Rufus hỏi giữa *ISO Image mode* và *DD Image mode*, khuyên chọn **DD Image mode** để giữ nguyên cấu trúc Hybrid BIOS+UEFI.

### Cách 3: Lệnh `dd` (Trên Linux)
Thay `/dev/sdX` bằng đúng thiết bị USB kiểm tra bằng `lsblk` (cẩn thận không chọn nhầm ổ cứng chính):
```bash
sudo dd if=CaramOS-0.1.2-testing.2-desktop-debian-trixie-amd64.iso of=/dev/sdX bs=4M status=progress oflag=sync
```

---

## 4. Khởi động vào Live USB & Dùng thử không ảnh hưởng ổ cứng

1. Cắm USB vào máy, khởi động lại và nhấn liên tục phím **Boot Menu** theo hãng máy:
   - **Dell / Lenovo / Acer / Gigabyte:** `F12`
   - **HP:** `F9` hoặc `Esc`
   - **ASUS:** `F8` hoặc `Esc`
   - **MSI:** `F11`
2. Chọn thiết bị USB (ưu tiên dòng có chữ `UEFI:` nếu máy chạy Windows 10/11 UEFI).
3. Tại màn hình khởi động Hoa Sen CaramOS, chọn **CaramOS Live (Tiếng Việt)**.
4. Hệ thống sẽ tự đăng nhập vào phiên dùng thử Live. Trước khi cài đặt, bạn nên thử nhanh:
   - Kết nối Wi-Fi / mạng dây ở góc phải thanh tác vụ.
   - Mở **Firefox ESR** kiểm tra âm thanh loa/tai nghe.
   - Bấm `Ctrl + Shift` gõ thử tiếng Việt Telex.
   - Mở **Trình quản lý tác vụ** (`Ctrl + Shift + Esc`) xem nhận diện CPU, RAM, GPU, ổ đĩa.

> **Lưu ý về RAM trong phiên Live USB:** Phiên chạy thử trên USB lưu lớp thay đổi hệ thống vào RAM (`overlayfs` trong mục `Shmem/tmpfs`, chiếm thêm ~250–350 MiB). Sau khi cài thực tế lên ổ cứng SSD/HDD, mức RAM sử dụng sẽ nhẹ hơn đáng kể.

---

## 5. Cài đặt lên ổ cứng bằng Trình cài đặt Calamares

Nhấp đúp vào biểu tượng **Cài đặt CaramOS** trên màn hình nền để khởi chạy Calamares:

1. **Ngôn ngữ:** Mặc định chọn sẵn **Tiếng Việt** → bấm **Tiếp theo**.
2. **Múi giờ:** Mặc định **Asia/Ho_Chi_Minh (UTC+7)** → bấm **Tiếp theo**.
3. **Bàn phím:** Mặc định **English (US)** (bộ gõ tiếng Việt dùng Fcitx5 Lotus Telex/VNI chuẩn hơn layout bàn phím cứng) → bấm **Tiếp theo**.
4. **Phân vùng ổ đĩa (Quan trọng):**
   - **Cài song song với Windows (Dual-boot):** Chọn **Cài đặt song song (Install alongside)** và kéo thanh chia dung lượng (khuyên dành ít nhất 35–50 GB cho CaramOS). GRUB/Limine sẽ tự nhận Windows Boot Manager để chọn khi bật máy.
   - **Xóa toàn bộ đĩa cài riêng CaramOS:** Chọn **Xóa ổ đĩa (Erase disk)** (chú ý sao lưu dữ liệu quan trọng trước!). Có thể chọn hệ thống tệp `ext4` (ổn định phổ biến) hoặc `btrfs`.
   - **Phân vùng thủ công (Nâng cao):**
     - Phân vùng EFI (nếu UEFI): `300–512 MiB`, định dạng `FAT32`, điểm gắn `/boot/efi`, cờ `boot, esp` (nếu dual-boot Windows, **chọn lại phân vùng EFI có sẵn, KHÔNG format!**).
     - Phân vùng hệ thống `/`: ≥ 25 GB, định dạng `ext4` hoặc `btrfs`.
     - *(Không bắt buộc tạo phân vùng Swap riêng vì CaramOS đã cấu hình sẵn ZRAM nén `zstd` tự động.)*
5. **Tạo tài khoản người dùng:** Nhập họ tên, tên đăng nhập, tên máy và mật khẩu đăng nhập (cũng là mật khẩu quản trị `sudo`).
6. **Tóm tắt & Cài đặt:** Kiểm tra kỹ danh sách phân vùng một lần nữa → bấm **Cài đặt ngay**.
7. Sau khi hoàn tất (~3–7 phút trên SSD), chọn **Khởi động lại ngay** và rút USB khi màn hình nhắc.

---

## 6. Thiết lập sau lần khởi động đầu tiên

Khi đăng nhập vào CaramOS vừa cài trên ổ cứng:

1. **Hướng dẫn làm quen CaramOS (`caramos-help --guide`):** Tự mở ở lần đầu giúp chọn giao diện Sáng/Tối và xem nhanh phím tắt.
2. **Kiểm tra Driver (`caramos-driver-check`):** Tự quét Wi-Fi, GPU NVIDIA/AMD/Intel, âm thanh, Bluetooth và máy in USB (hỗ trợ sẵn 25 dòng **Canon CAPT LBP2900/3000/3300...**, HP, Epson, Brother, Samsung). Nếu có gói khuyến nghị (ví dụ driver NVIDIA hoặc Canon CAPT chính hãng), chỉ cần bấm cài 1 lần.
3. **App Center & Quản lý gói CaramOS (`caramos-app-center`):** Chọn cài 1 chạm **ONLYOFFICE / CHITUP Office / LibreOffice**, **Google Chrome / Cốc Cốc**, **Zalo**, **Phông chữ Microsoft** và kích hoạt kho **Flathub**. Hỗ trợ **bấm đúp trực tiếp mọi tệp `.deb`** để mở giao diện cài đặt đồ họa (tự kiểm tra & tải phụ thuộc), cùng tab **Quản lý gói** để tìm/cài/gỡ phần mềm APT & Flatpak và dọn gói thừa mà không cần dùng Terminal.
4. **Cập nhật hệ thống (`caramos-update-center`):** Kiểm tra và cập nhật đồng bộ bản vá CaramOS OTA (có xác thực SHA-256) và gói bảo mật Debian 13.
5. **Trình quản lý tác vụ (`Ctrl + Shift + Esc`):**
   - Thẻ **Tiến trình**: xem mức dùng CPU/RAM thực (PSS), gom nhóm ứng dụng (như Firefox ESR), tìm kiếm tiếng Việt không dấu, kết thúc tác vụ an toàn.
   - Thẻ **Hiệu năng**: biểu đồ thời gian thực 60 giây kiểu Windows 10/11 cho CPU (có chế độ xem từng nhân logic), Bộ nhớ & ZRAM (có nút **Dồn RAM ngay**), Ổ đĩa (I/O + SMART + nhiệt độ), Mạng (RX/TX + IPv4), GPU.
   - Thẻ **Khởi động cùng máy**: bật/tắt ứng dụng chạy nền khi đăng nhập.
   - Thẻ **Dịch vụ & Tối ưu**: kiểm tra nhanh `ZRAM`, `earlyoom`, `PipeWire`, `CUPS`, dọn thùng rác và dồn RAM 1 chạm.
6. **Tùy biến & Điều khiển CaramOS (`caramos-settings` — thay `gnome-tweaks` & `baobab`):**
   - **Giao diện & Màu sắc:** chuyển nhanh Sáng/Tối, 8 màu nhấn thực vật Việt Nam + mã `#RRGGBB`, bộ hình nền 2K CaramOS & **Việt Nam mỗi ngày**, phông chữ `Be Vietnam Pro` / cỡ chữ / tỷ lệ / khử răng cưa.
   - **Thanh tác vụ & Cửa sổ:** chuyển 3 cụm đảo Giữa ↔ Trái, cỡ thanh, biểu tượng Màn hình nền (Home/Thùng rác/Ổ đĩa), nút cửa sổ Windows ↔ macOS, khôi phục mặc định 1 chạm.
   - **Đồ họa & Hiệu năng:** xem phần cứng & tùy chỉnh chế độ kết xuất GTK4 (`Tự động` / `An toàn Cairo` / `Tăng tốc OpenGL`), chế độ nguồn và Ánh sáng đêm.
   - **Ổ đĩa & Dọn dẹp:** tổng quan dung lượng phân vùng, phân tích thư mục chiếm chỗ nhất (đi sâu từng cấp) và dọn Thùng rác / ảnh thu nhỏ thuần Rust.

---

## 7. Khắc phục nhanh sự cố thường gặp

- **Máy bật Secure Boot không boot được USB hoặc driver NVIDIA không nạp:** Vào BIOS/UEFI tắt tạm **Secure Boot** (hoặc đăng ký MOK key nếu cài driver NVIDIA DKMS).
- **Máy laptop Windows không thấy ổ cứng NVMe trong Calamares:** Vào BIOS đổi chế độ lưu trữ từ **Intel RST / RAID / VMD** sang **AHCI** (lưu ý chỉnh Windows về Safe Mode trước nếu giữ dual-boot).
- **Lỡ chỉnh hỏng thanh tác vụ / giao diện:** Nhấn biểu tượng **?** góc phải thanh tác vụ → chọn **Khôi phục giao diện CaramOS** (hoặc chạy `caramos-ui restore-look`).
- **Kiểm tra RAM & cấu hình đồ họa tự động (máy BIOS cũ / RAM 4 GB):** Chạy `caramos-ui memory --top 10` và `caramos-ui graphics-env`. Từ bản `0.1.2-testing.3`, bộ sinh môi trường đồ họa thuần Rust (`60-caramos-graphics`) tự động đặt `GSK_RENDERER=cairo` + `GDK_DISABLE=vulkan` cho toàn bộ phiên `systemd --user` (kể cả Nautilus) trên máy BIOS truyền thống, iGPU/driver đời cũ (`nouveau`/`radeon`/`i915` BIOS) hoặc máy ≤ 8.5 GiB RAM để chống treo phiên Wayland.
