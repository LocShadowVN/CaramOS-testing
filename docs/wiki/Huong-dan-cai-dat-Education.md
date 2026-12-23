# Hướng dẫn cài đặt CaramOS Education & Triển khai Phòng máy Trường học

**CaramOS Education** sử dụng môi trường **XFCE 3 cụm đảo nổi** siêu nhẹ (chạy mượt từ **2 GB RAM**), thiết kế cho cả **máy tính cấu hình cũ/yếu** lẫn phòng máy Tin học phổ thông tại Việt Nam. Tích hợp sẵn công cụ **Đóng băng ổ đĩa (`caramos-freeze`)**, **Cài đồng loạt qua mạng LAN (`caramos-netboot`)**, cùng nút đổi nhanh ngôn ngữ **Tiếng Việt ↔ Tiếng Anh (SGK Tin học)**. Phần mềm quản lý phòng máy **Veyon** được giữ ở dạng cài đặt tùy chọn 1 chạm trong **Kho ứng dụng CaramOS (App Center)** để máy cá nhân cấu hình yếu không phải gỡ bỏ.

---

## 1. Yêu cầu cấu hình

| Thành phần | Tối thiểu (Máy học sinh cũ) | Khuyên dùng |
| :--- | :--- | :--- |
| **CPU** | 64-bit (`x86_64`), Intel Core 2 Duo / Pentium / Celeron trở lên | Core i3 trở lên |
| **RAM** | **2 GB** (ZRAM nén `zstd` + `earlyoom` bật sẵn) | **4 GB trở lên** |
| **Ổ cứng** | 20 GB trống (HDD hoặc SSD) | SSD ≥ 60 GB |
| **Mạng LAN (cho cài PXE)** | Card mạng dây hỗ trợ PXE/Network Boot (hầu hết mọi máy bàn từ 2008 trở lại đây) | Switch Gigabit LAN |

---

## 2. Hai cách cài đặt CaramOS Education

### Cách A: Cài từng máy bằng USB (cho 1–5 máy hoặc máy cá nhân cũ)
1. Tải `CaramOS-<phiên-bản>-education-debian-trixie-amd64.iso` và tệp `.sha256` tại [Releases](https://github.com/LocShadowVN/CaramOS-debian/releases), kiểm tra `sha256sum -c`.
2. Ghi ra USB bằng **Ventoy**, **Rufus (DD mode)** hoặc `dd` (giống hướng dẫn bản Desktop).
3. Boot từ USB → thử nghiệm trực tiếp → nhấp đúp **Cài đặt CaramOS** (Calamares).
4. **Mẹo chia phân vùng cho phòng máy:** Nếu muốn bật **Đóng băng ổ đĩa** mà học sinh vẫn lưu được bài thực hành qua các buổi học, ở bước phân vùng thủ công hãy tạo thêm một phân vùng riêng (ví dụ `ext4`) gắn tại **`/data`** (phân vùng `/data` không bị đóng băng!).

### Cách B: Cài đặt đồng loạt 30–50 máy qua mạng LAN (Không cần USB!)
Thay vì đi cắm USB từng máy, giáo viên chỉ cần **1 máy phát** (một máy đang chạy CaramOS Education, Live USB Education, hoặc CaramOS Server) nối chung dây mạng LAN với các máy học sinh.

#### Bước 1 — Trên máy giáo viên (máy phát)
- **Cách dùng giao diện đồ họa (1 chạm):**
  1. Mở Start Menu → tìm **Cài đặt qua mạng LAN (PXE)** (`caramos-netboot-gui`).
  2. Chọn tệp ISO `CaramOS-...-education-debian-trixie-amd64.iso` (hoặc chọn dùng trực tiếp USB Live đang chạy).
  3. Chọn đúng card mạng dây LAN (ví dụ `enp2s0`, `eth0`) và đặt tiền tố tên máy (ví dụ `phongmay-`).
  4. Bấm **Bắt đầu phát cài qua LAN** → nhập mật khẩu giáo viên.
- **Cách dùng dòng lệnh (trên máy giáo viên hoặc CaramOS Server):**
  ```bash
  sudo caramos-netboot serve \
    --iso ./CaramOS-0.1.2-testing.2-education-debian-trixie-amd64.iso \
    --lab-prefix phongmay-
  ```

> **An toàn với mạng trường học:** `caramos-netboot` mặc định chạy ở chế độ **Proxy-DHCP** — hoàn toàn KHÔNG xung đột với Router/Modem cấp IP Internet hiện có của nhà trường, đồng thời tự động hỗ trợ cả máy cũ **Legacy BIOS (`undionly.kpxe`)** lẫn máy mới **UEFI x64 (`ipxe.efi`)** và phát ảnh hệ thống đa luồng qua HTTP thuần Rust tốc độ cao.

#### Bước 2 — Trên các máy học sinh
1. Đảm bảo đã cắm dây mạng LAN vào cùng switch với máy giáo viên.
2. Bật máy học sinh → nhấn phím **Boot Menu** (`F12`, `F8`, `F11` hoặc `Esc`) → chọn **Network Boot / PXE IPv4** (trên một số máy cũ cần bật tùy chọn *Network Stack / PXE Boot ROM* trong BIOS).
3. Máy học sinh sẽ tự nạp CaramOS Education qua mạng Gigabit (nhanh hơn USB 2.0) và mở sẵn trình cài đặt!

---

## 3. Cấu hình Phòng máy chuẩn sau khi cài đặt

**Thứ tự chuẩn khuyên làm cho 1 phòng máy:**
1. **Cài phần mềm học tập (App Center):** Cài sẵn **LibreOffice / ONLYOFFICE**, **Scratch 3**, **Thonny (Python)**, **GeoGebra**, **Free Pascal / Code::Blocks** theo chương trình Tin học của trường.
2. **Cài & Thiết lập Veyon (tùy chọn, chỉ khi dùng làm phòng máy trường học):**
   - **Cài đặt 1 chạm:** Mở **Kho ứng dụng CaramOS (App Center)** → tìm **Veyon** → bấm **Cài đặt** (hoặc `sudo apt install veyon-master veyon-service`). Trên bản ISO mặc định, Veyon không cài sẵn để tiết kiệm ~200–300 MB RAM cho máy cá nhân yếu.
   - **Trên máy giáo viên:** Mở `Veyon Configurator` → tạo cặp khóa xác thực (**Key file authentication**), xuất tệp khóa công khai (`public key`), và thêm danh sách máy học sinh trong phòng.
   - **Trên máy học sinh:** Bật `sudo systemctl enable --now veyon.service` và nạp tệp khóa công khai của giáo viên vào `Veyon Configurator`.
3. **Đổi ngôn ngữ giao diện Tiếng Việt ↔ Tiếng Anh (khớp SGK Tin học):**
   - Trong Start Menu hoặc Control Center có công cụ chuyển nhanh ngôn ngữ hiển thị giúp học sinh làm quen thuật ngữ tiếng Anh theo sách giáo khoa khi cần.
4. **Kiểm tra Trình quản lý tác vụ (`Ctrl + Shift + Esc`):** Kiểm tra RAM tiêu thụ, tắt bớt ứng dụng khởi động không cần thiết ở thẻ **Khởi động cùng máy**.
5. **Bật Đóng băng ổ đĩa (`caramos-freeze`) — bước cuối cùng sau khi mọi thứ đã hoàn hảo!**

---

## 4. Sử dụng Đóng băng ổ đĩa (`caramos-freeze`)

`caramos-freeze` hoạt động giống Deep Freeze trên Windows nhưng dựa hoàn toàn vào **Linux OverlayFS ở tầng initramfs** — miễn phí 100%, không cần phần mềm bên thứ ba, tương thích cả `ext4` và `btrfs`.

- **Mặc định sau cài đặt: ĐANG TẮT**, để giáo viên thoải mái cài phần mềm, máy in, Veyon trước.
- **Bật đóng băng (GUI hoặc CLI):**
  - Mở Start Menu → **Đóng băng ổ đĩa CaramOS** (`caramos-freeze`) → bấm **Bật Đóng băng** → nhập mật khẩu quản trị (Polkit khóa chặt, học sinh không tự tắt được) → khởi động lại máy.
  - Hoặc qua dòng lệnh:
    ```bash
    sudo caramos-freeze enable
    sudo reboot
    ```
- **Khi đang đóng băng:** Mọi tệp học sinh xóa nhầm, cài linh tinh hay thay đổi hình nền đều nằm trên RAM tạm và **tự biến mất sạch sẽ** ngay khi khởi động lại máy. Riêng phân vùng `/data` (nếu bạn gắn riêng) vẫn giữ nguyên dữ liệu!
- **Mở băng 1 lần để cập nhật phần mềm (`thaw-once`):**
  Khi giáo viên cần cập nhật OTA hoặc cài thêm phần mềm mới mà không sợ quên bật lại đóng băng:
  ```bash
  sudo caramos-freeze thaw-once
  sudo reboot
  ```
  Máy sẽ khởi động ở chế độ mở băng **đúng 1 phiên này** để lưu thay đổi lên ổ cứng; lần khởi động kế tiếp hệ thống **tự động đóng băng trở lại**!
- **Tắt đóng băng hoàn toàn:**
  ```bash
  sudo caramos-freeze disable
  sudo reboot
  ```
- **Kiểm tra trạng thái đóng băng hiện tại:**
  ```bash
  caramos-freeze status
  ```

---

## 5. Mẹo bảo trì phòng máy nhanh

- **Học sinh lỡ kéo mất thanh tác vụ XFCE:** Mở Start Menu → **Khôi phục giao diện CaramOS** (`caramos-ui restore-look`) để khôi phục 3 cụm đảo nổi về mặc định trong 2 giây.
- **Mở nhanh Trình quản lý tác vụ:** Nhấn `Ctrl + Shift + Esc` để kiểm tra máy chậm, đóng tiến trình treo hoặc dồn RAM ngay.
- **Đặt mật khẩu BIOS/UEFI cho máy học sinh:** Sau khi cài xong, nên đặt mật khẩu BIOS và khóa thứ tự boot từ ổ cứng để học sinh không cắm USB ngoài làm thay đổi phân vùng.
