# CaramOS Server — Hiển thị thông tin IP, Cockpit Web UI & công cụ quản trị Rust khi đăng nhập console/SSH
if [ -n "${PS1:-}" ]; then
    _caramos_ver="$(cat /etc/caramos-version 2>/dev/null || echo '0.1.0')"
    _caramos_ip="$(hostname -I 2>/dev/null | awk '{print $1}')"
    printf '\n\033[1;33m  CaramOS %s — Server (Debian 13 Trixie · 100%% Rust)\033[0m\n' "$_caramos_ver"
    if [ -n "$_caramos_ip" ]; then
        printf '  • Địa chỉ IP:       \033[1;32m%s\033[0m\n' "$_caramos_ip"
        printf '  • SSH:              ssh %s@%s\n' "$(whoami)" "$_caramos_ip"
        printf '  • Cockpit Web UI:   https://%s:9090 (Storage · Network · Podman)\n' "$_caramos_ip"
    fi
    if grep -q 'boot=live' /proc/cmdline 2>/dev/null; then
        printf '  • Cài lên ổ cứng:   \033[1;36msudo caramos-server-install\033[0m\n'
    else
        printf '  • Quản trị nhanh:   caramos-server status | firewall | storage | backup\n'
        printf '  • Phát cài qua LAN: sudo caramos-netboot serve --iso <file.iso>\n'
        printf '  • Kiểm tra OTA:     caramos-server ota\n'
    fi
    printf '\n'
    unset _caramos_ver _caramos_ip
fi
