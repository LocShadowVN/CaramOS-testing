# Hướng dẫn chạy thử ISO CaramOS trên máy ảo QEMU/KVM (UEFI)

Hướng dẫn này dùng để chạy thử nhanh cả 3 bản **Desktop**, **Education** và **Server** trên máy tính Linux có hỗ trợ tăng tốc phần cứng **KVM**, đặc biệt khắc phục lỗi rơi vào màn hình `UEFI Interactive Shell` khi dùng lại tệp `OVMF_VARS_4M.fd` cũ.

---

## 1. Cài đặt QEMU & OVMF (trên Debian / Ubuntu / CaramOS)

```bash
sudo apt update
sudo apt install -y qemu-system-x86 qemu-utils ovmf
```

---

## 2. Chuẩn bị thư mục thử nghiệm (làm 1 lần)

```bash
mkdir -p ~/qemu-caramos && cd ~/qemu-caramos

# Tạo ổ cứng ảo 30 GB (chỉ chiếm dung lượng thật khi ghi dữ liệu)
qemu-img create -f qcow2 caramos-desktop.qcow2 30G

# Sao chép bản biến UEFI sạch (tránh lỗi NVRAM cũ làm rơi vào UEFI Shell)
cp /usr/share/OVMF/OVMF_VARS_4M.fd ./OVMF_VARS_caramos.fd
```

---

## 3. Chạy CaramOS Desktop (GNOME 48 Wayland + OpenGL + 4 GB RAM)

Thay đường dẫn `ISO=` bằng nơi bạn tải tệp `.iso`:

```bash
cd ~/qemu-caramos
ISO="$HOME/Downloads/CaramOS-0.1.2-testing.2-desktop-debian-trixie-amd64.iso"

qemu-system-x86_64 \
  -name "CaramOS Desktop" \
  -machine q35,accel=kvm \
  -cpu host \
  -smp 4 \
  -m 4G \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
  -drive if=pflash,format=raw,file=./OVMF_VARS_caramos.fd \
  -drive file=./caramos-desktop.qcow2,if=virtio,format=qcow2,bootindex=2 \
  -drive file="$ISO",media=cdrom,readonly=on,bootindex=1 \
  -device virtio-vga-gl \
  -display gtk,gl=on \
  -device qemu-xhci \
  -device usb-tablet \
  -device virtio-net-pci,netdev=net0 \
  -netdev user,id=net0 \
  -device virtio-rng-pci
```

> **Mẹo sau khi cài xong vào ổ ảo `caramos-desktop.qcow2`:** Chỉ cần bỏ dòng `-drive file="$ISO",...` (hoặc đổi `bootindex=1` sang ổ `.qcow2`) để boot thẳng từ hệ thống đã cài thay vì Live USB!

---

## 4. Chạy thử CaramOS Education ở cấu hình máy yếu (2 GB RAM)

```bash
cd ~/qemu-caramos
qemu-img create -f qcow2 caramos-edu.qcow2 25G
cp /usr/share/OVMF/OVMF_VARS_4M.fd ./OVMF_VARS_edu.fd
ISO="$HOME/Downloads/CaramOS-0.1.2-testing.2-education-debian-trixie-amd64.iso"

qemu-system-x86_64 \
  -name "CaramOS Education (2GB)" \
  -machine q35,accel=kvm -cpu host -smp 2 -m 2G \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
  -drive if=pflash,format=raw,file=./OVMF_VARS_edu.fd \
  -drive file=./caramos-edu.qcow2,if=virtio,format=qcow2,bootindex=2 \
  -drive file="$ISO",media=cdrom,readonly=on,bootindex=1 \
  -device virtio-vga -display gtk \
  -device qemu-xhci -device usb-tablet \
  -device virtio-net-pci,netdev=net0 -netdev user,id=net0 \
  -device virtio-rng-pci
```

---

## 5. Chạy thử CaramOS Server (1 GB RAM + chuyển tiếp cổng SSH & Cockpit)

Chuyển tiếp sẵn cổng `2222 → 22` (SSH) và `9090 → 9090` (Cockpit Web UI) về máy thật của bạn:

```bash
cd ~/qemu-caramos
qemu-img create -f qcow2 caramos-server.qcow2 20G
cp /usr/share/OVMF/OVMF_VARS_4M.fd ./OVMF_VARS_server.fd
ISO="$HOME/Downloads/CaramOS-0.1.2-testing.2-server-debian-trixie-amd64.iso"

qemu-system-x86_64 \
  -name "CaramOS Server" \
  -machine q35,accel=kvm -cpu host -smp 2 -m 1G \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd \
  -drive if=pflash,format=raw,file=./OVMF_VARS_server.fd \
  -drive file=./caramos-server.qcow2,if=virtio,format=qcow2,bootindex=2 \
  -drive file="$ISO",media=cdrom,readonly=on,bootindex=1 \
  -device virtio-net-pci,netdev=net0 \
  -netdev user,id=net0,hostfwd=tcp::2222-:22,hostfwd=tcp::9090-:9090 \
  -device virtio-rng-pci
```

Sau khi cài xong và khởi động lại Server:
- SSH từ máy thật: `ssh -p 2222 <user>@127.0.0.1`
- Mở Cockpit trên trình duyệt máy thật: `https://127.0.0.1:9090`
