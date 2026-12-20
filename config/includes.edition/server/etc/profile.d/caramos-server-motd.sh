# CaramOS Server — Gọi trình hiển thị bảng chào thuần Rust (`caramos-server motd`)
if [ -n "${PS1:-}" ] && [ -x /usr/local/bin/caramos-server ]; then
    /usr/local/bin/caramos-server motd
fi
