# Hướng dẫn cài đặt & Quản trị CaramOS Server (Headless · Debian 13 · 100% Rust)

**CaramOS Server** là phiên bản máy chủ tối giản **không cài bất kỳ gói đồ họa GUI nào (0 GUI)**, thiết kế cho máy chủ nội bộ trường học, máy chủ phát cài phòng máy LAN PXE, máy chủ container **Podman**, **WireGuard VPN** hoặc lưu trữ doanh nghiệp. Toàn bộ trình cài đặt TUI (`caramos-server-install`) và công cụ quản trị (`caramos-server`, `caramos-netboot`) được viết thuần Rust.

---

## 1. Yêu cầu cấu hình

| Thành phần | Tối thiểu | Khuyên dùng |
| :--- | :--- | :--- |
| **CPU** | 64-bit (`x86_64`), 1 nhân | 2–4 nhân trở lên |
| **RAM** | **512 MB** (nhàn rỗi ~200–350 MB RAM) | **2 GB trở lên** (nếu chạy Podman / Cockpit / PXE) |
| **Ổ cứng** | 10 GB trống | SSD / NVMe hoặc RAID ≥ 40 GB |
| **Mạng** | Card mạng dây Ethernet (hoặc VirtIO NIC trên máy ảo/VPS) | Gigabit Ethernet |

---

## 2. Tải ISO, Kiểm tra SHA-256 & Khởi động

1. Tải `CaramOS-<phiên-bản>-server-debian-trixie-amd64.iso` và tệp `.sha256` tại [Releases](https://github.com/LocShadowVN/CaramOS-testing/releases).
2. Xác thực `sha256sum -c CaramOS-*-server-debian-trixie-amd64.iso.sha256` → bảo đảm ra `OK`.
3. Ghi ra USB bằng **Ventoy**, **Rufus (DD mode)** hoặc `dd`, hoặc gắn trực tiếp vào máy ảo Proxmox / QEMU / KVM / ESXi.
4. Boot máy chủ từ USB/ISO → chọn **CaramOS Server Live** → hệ thống tự vào môi trường dòng lệnh sẵn sàng cài đặt.

---

## 3. Cài đặt nhanh bằng Trình cài đặt TUI thuần Rust (`caramos-server-install`)

Chạy lệnh sau tại màn hình console Live:

```bash
sudo caramos-server-install
```

Trình cài đặt TUI tương tác sẽ dẫn qua từng bước an toàn (có kiểm tra và xác nhận rõ ràng trước khi ghi ổ đĩa):

1. **Chọn ổ đĩa đích:** Tự liệt kê toàn bộ ổ đĩa (`lsblk`) kèm dung lượng và model.
2. **Chọn hệ thống tệp:**
   - `ext4` — ổn định, phổ biến, tối ưu I/O cho cơ sở dữ liệu và máy ảo.
   - `btrfs` — hỗ trợ snapshot nhanh, nén zstd minh bạch.
3. **Đặt tên máy chủ (`hostname`):** Ví dụ `caramos-srv01`.
4. **Tạo tài khoản quản trị (`sudo`):** Nhập tên người dùng và mật khẩu mạnh (CaramOS Server **cấm đăng nhập `root` trực tiếp qua SSH** theo mặc định).
5. **Nhập khóa công khai SSH từ GitHub (Tùy chọn cực tiện):** Chỉ cần nhập tên tài khoản GitHub của bạn, trình cài đặt sẽ tự tải khóa `https://github.com/<user>.keys` vào `~/.ssh/authorized_keys` ngay trong quá trình cài.
6. **Xác nhận & Cài đặt:** Hệ thống tự phân vùng (hỗ trợ cả **UEFI** và **Legacy BIOS**), tự sinh `machine-id` và **SSH Host Key độc nhất** cho từng máy chủ, kích hoạt `UFW`, `Fail2ban`, `Cockpit`, `Podman` và `unattended-upgrades`.
7. Sau khi hoàn tất, gõ `sudo reboot` và rút USB cài đặt.

---

## 4. Quản trị hằng ngày với `caramos-server` & Cockpit Web UI

### Truy cập từ xa ngay sau khi khởi động lại
- **Qua SSH:**
  ```bash
  ssh <ten-tai-khoan>@<dia-chi-ip-server>
  ```
- **Qua giao diện Web Cockpit (trực quan trên trình duyệt):**
  Mở trình duyệt ở máy tính bất kỳ trong mạng LAN và truy cập:
  ```text
  https://<dia-chi-ip-server>:9090
  ```
  Đăng nhập bằng chính tài khoản quản trị vừa tạo (chấp nhận chứng chỉ tự ký ở lần đầu). Trong Cockpit bạn có thể theo dõi CPU/RAM/Disk, quản lý ổ cứng LVM/RAID, mạng, nhật ký hệ thống, Terminal web và **container Podman**.

### Các lệnh cốt lõi của `caramos-server` (thuần Rust)

| Lệnh | Công dụng |
| :--- | :--- |
| `caramos-server status` | Xem nhanh nhân Linux, uptime, tải CPU, RAM, IPv4, link Cockpit và trạng thái dịch vụ lõi (`ssh`, `cockpit`, `ufw`, `fail2ban`, `podman`) |
| `sudo caramos-server firewall allow-web` | Mở nhanh cổng HTTP/HTTPS (`80/tcp`, `443/tcp`) trên UFW |
| `sudo caramos-server firewall allow-lan-pxe` | Mở đúng các cổng cần thiết cho dịch vụ phát cài phòng máy LAN PXE/iPXE |
| `sudo caramos-server firewall lockdown` | Siết chặt tường lửa, chỉ giữ SSH (`22`) và Cockpit (`9090`) |
| `sudo caramos-server smart` | Kiểm tra nhanh sức khỏe SMART & nhiệt độ ổ đĩa HDD/SSD/NVMe |
| `sudo caramos-server backup ...` | Thiết lập và chạy sao lưu mã hóa với **Restic** |
| `caramos-ui memory --top 10` | Phân tích chi tiết bộ nhớ RAM / ZRAM và top 10 tiến trình theo PSS |

---

## 5. Dùng CaramOS Server làm Máy chủ phát cài Phòng máy Trường học (LAN PXE)

Nếu trường học có sẵn 1 máy chủ chạy CaramOS Server nối vào switch phòng máy Tin học, bạn có thể phát cài **CaramOS Education** cho cả phòng máy mà không cần USB:

```bash
# 1. Mở cổng tường lửa LAN PXE
sudo caramos-server firewall allow-lan-pxe

# 2. Chép tệp ISO Education lên server rồi phát cài đặt qua LAN (Proxy-DHCP không xung đột router)
sudo caramos-netboot serve \
  --iso /srv/iso/CaramOS-0.1.2-testing.2-education-debian-trixie-amd64.iso \
  --lab-prefix phongmay-
```

Các máy học sinh trong cùng mạng LAN chỉ cần bật máy → nhấn `F12` → chọn **Network Boot (PXE IPv4)**.

---

## 6. Kiểm tra bảo mật & Cập nhật tự động

- **Tường lửa UFW:** Mặc định `deny incoming`, chỉ mở `22/tcp` (SSH) và `9090/tcp` (Cockpit).
- **Fail2ban:** Đã kích hoạt sẵn chống dò mật khẩu SSH tự động.
- **Cập nhật bảo mật Debian 13:** `unattended-upgrades` tự động tải vá lỗi bảo mật hằng ngày.
- **Cập nhật thủ công & OTA:**
  ```bash
  sudo apt update && sudo apt upgrade -y
  ```
