<p align="center">
  <img src="assets/CaramOS_logo.png" alt="CaramOS Logo" width="200" />
</p>

<h1 align="center">CaramOS Testing — Debian 13 (Trixie) &amp; 100% Rust Backend</h1>

<p align="center">
  Nhánh tái cấu trúc hạ tầng cho <strong>CaramOS (Vietnam Linux Family)</strong>: dựng hệ thống trực tiếp từ <strong>Debian 13 (Trixie)</strong>, thay thế toàn bộ backend Python/Bash bằng <strong>Cargo Workspace 100% Rust</strong> an toàn bộ nhớ, đồng thời tái hiện trọn vẹn giao diện, màu sắc và trải nghiệm người dùng của CaramOS gốc.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Base-Debian_13_(Trixie)-A81D33?style=for-the-badge&logo=debian&logoColor=white" alt="Debian 13 Trixie" />
  <img src="https://img.shields.io/badge/Backend-100%25_Rust-0F172A?style=for-the-badge&logo=rust&logoColor=white" alt="100% Rust" />
  <img src="https://img.shields.io/badge/Desktop-Cinnamon_%2B_GTK4%2Flibadwaita-1F4F32?style=for-the-badge" alt="Cinnamon + GTK4/libadwaita" />
</p>

> [!NOTE]
> Kho mã nguồn này (`CaramOS-testing`) giải quyết triệt để vấn đề **phái sinh chồng chéo 3 tầng** (`Debian → Ubuntu → Linux Mint → CaramOS`) bằng cách khởi tạo rootfs trực tiếp từ kho chính thức **Debian 13 (`trixie`)** qua `mmdebstrap` + trình cài đặt đồ họa **Calamares**, kết hợp bộ 6 chương trình hệ thống viết hoàn toàn bằng Rust (`#![forbid(unsafe_code)]`, chặn `.unwrap()`/`.expect()`/`panic!`/indexing).

---

## 1. Điểm nhấn trải nghiệm & kiến trúc

- **Trải nghiệm 1:1 với CaramOS gốc của VNLF**:
  - **Thanh tác vụ 3 cụm đảo nổi (`border-radius: 999px`)** cùng chủ đề **Cinnamon-Delight-Dark**, bộ biểu tượng **Tela-circle**, con trỏ **Bibata-Modern-Classic**, phông chữ **Be Vietnam Pro**, 5 hình nền 2K chính thức của CaramOS và màn hình khởi động **Plymouth 36 khung hình** + **GRUB2 splash** gốc.
  - **Applet Control Center & Góp ý/Hỗ trợ (`caramos-control-center@caramos` & `caramos-help@caramos`)** nguyên bản trên thanh tác vụ kèm bản dịch tiếng Việt `.mo` đầy đủ: bật/tắt nhanh Wi-Fi, Bluetooth, Chế độ tối, Ánh sáng đêm, Không làm phiền, cấu hình hiệu năng, chọn màu nhấn tùy chỉnh và theo dõi phản hồi hỗ trợ từ cộng đồng VNLF.
  - **Gõ tiếng Việt từ lần đăng nhập đầu tiên** với **Fcitx5 + Lotus** (`Ctrl + Shift` chuyển Việt/Anh, phím `` ` `` mở bảng nhanh, tự động cấp quyền `uinput`/`lotus` cho mọi người dùng mới).
  - **Thân thiện với trường học & văn phòng Việt Nam**: chuột phải **Mới ▸ Văn bản Word / Bảng tính Excel / Trình chiếu PowerPoint** trong Nemo (`~/Mẫu`), tự mở tài liệu văn phòng hoặc gợi ý cài bộ Office ngay khi nhấp đúp tệp `.docx`/`.xlsx`/`.pptx`, phím chụp ảnh màn hình `Print` & `Super + Shift + S` (`Flameshot`), nén RAM tự động `zram` (`zstd`), hỗ trợ sẵn **25 dòng máy in Canon CAPT** (bao gồm **Canon LBP2900 / LBP3000** nguồn mở không cần thư viện 32-bit).

---

## 2. Kiến trúc Cargo Workspace (3 Crates — 6 Binary Rust)

| Crate | Binary xuất ra (`/usr/local/bin/`) | Vai trò chính |
|---|---|---|
| `crates/caramos-ctl` | `caramos-ctl` | Điều phối `mmdebstrap` Debian 13, quản lý chroot bằng RAII (`ChrootMountGuard`, `ChrootPolicyRcGuard`), biên dịch `.po` → `.mo` bằng Rust thuần, cài `fcitx5-lotus` xác thực SHA-256, tùy biến dock 3 cụm đảo & xuất ảnh **Hybrid BIOS + UEFI ISO** kèm `.sha256`. |
| `crates/caramos-ui` | `caramos-ui` | Đóng gói nhận diện thương hiệu GRUB2 / Plymouth / Slick Greeter / Calamares (`branding`), áp giao diện & đồng bộ thư mục tiếng Việt lần đầu (`apply-theme`), điều khiển hệ thống (`control`), vòng đời Calamares (`live-setup`, `install-bootloader`, `post-install`, `ensure-lotus-users`) và kiểm tra OTA trên terminal (`ota`). |
| `crates/caramos-desktop` | `caramos-app-center`<br>`caramos-driver-check`<br>`caramos-update-center`<br>`caramos-help` | Bộ 4 ứng dụng đồ họa **GTK4 + libadwaita** mang bảng màu xanh rừng `#1f4f32` & giấy kem `#f7f3e9` chuẩn VNLF: Trung tâm Ứng dụng 1 trang 6 nhóm, Kiểm tra Driver (lưới 6 nhóm chính + máy in Canon CAPT & vân tay), Trung tâm Cập nhật (OTA + Debian + Flathub trong 1 lần nhập mật khẩu) và Góp ý & Hỗ trợ VNLF + Bộ chọn màu nhấn Control Center. |

---

## 3. Hướng dẫn biên dịch & kiểm thử cục bộ

### Bước 1: Cài đặt thư viện phát triển & công cụ tạo ISO (Debian 13 / Ubuntu)

```bash
sudo apt-get update && sudo apt-get install -y \
    rustc cargo rust-clippy rustfmt pkg-config \
    libgtk-4-dev libadwaita-1-dev \
    mmdebstrap debian-archive-keyring squashfs-tools xorriso \
    grub-common grub2-common grub-pc-bin grub-efi-amd64-bin \
    mtools dosfstools ca-certificates
```

### Bước 2: Kiểm định mã nguồn, chạy Unit Test & mô phỏng pipeline ISO

```bash
# Kiểm tra Clippy nghiêm ngặt + chạy toàn bộ Unit Test + biên dịch 6 binary release
make all

# Dựng overlay thương hiệu vào ./build/ui_overlay và kiểm tra dry-run toàn tuyến
make dry-run
```

### Bước 3: (Tùy chọn) Đóng gói sẵn driver máy in Canon LBP2900 & tạo ảnh Live ISO

```bash
# Biên dịch gói printer-driver-captdriver (.deb) cục bộ để nhúng sẵn vào ISO
make captdriver

# Đóng gói Live ISO Hybrid BIOS + UEFI (Zstd nhanh để thử nghiệm, hoặc XZ tối ưu dung lượng)
make build      # Nén SquashFS Zstandard nhanh
make release    # Nén SquashFS XZ tối ưu kích thước phát hành
```

Ảnh ISO và mã kiểm tra toàn vẹn được xuất tại `./build/CaramOS-0.1.0-debian-trixie-amd64.iso` và `.iso.sha256`.

---

## 4. Ghi nhận & Giấy phép

- Dự án gốc: **CaramOS — Vietnam Linux Family (VNLF)** ([caramos.vietnamlinuxfamily.net](https://caramos.vietnamlinuxfamily.net)).
- Xem hướng dẫn đóng góp kỹ thuật tại [CONTRIBUTING.md](CONTRIBUTING.md).
- Phân phối theo giấy phép **GNU General Public License v3.0** ([LICENSE](LICENSE)).
