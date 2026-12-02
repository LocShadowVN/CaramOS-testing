# CaramOS — Bảo vệ gõ lệnh & mật khẩu sudo trong Terminal khỏi bộ gõ Tiếng Việt Telex
# Terminal luôn khởi đầu ở chế độ tiếng Anh (ASCII), người dùng vẫn có thể nhấn Ctrl+Shift
# bất cứ lúc nào nếu cần gõ tiếng Việt trong terminal; riêng sudo/su/passwd tự tắt Telex tạm thời.
case "$-" in
  *i*)
    if [ -n "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ] && command -v fcitx5-remote >/dev/null 2>&1; then
      if [ -n "${GHOSTTY_RESOURCES_DIR:-}${TERM_PROGRAM:-}${VTE_VERSION:-}${COLORTERM:-}" ]; then
        fcitx5-remote -c >/dev/null 2>&1 || true
      fi

      _caramos_run_ascii_auth() {
        _caramos_im_was="$(fcitx5-remote 2>/dev/null || echo 0)"
        if [ "$_caramos_im_was" = "2" ]; then
          fcitx5-remote -c >/dev/null 2>&1 || true
        fi
        command "$@"
        _caramos_rc=$?
        if [ "$_caramos_im_was" = "2" ]; then
          fcitx5-remote -o >/dev/null 2>&1 || true
        fi
        return "$_caramos_rc"
      }

      sudo() { _caramos_run_ascii_auth sudo "$@"; }
      su() { _caramos_run_ascii_auth su "$@"; }
      passwd() { _caramos_run_ascii_auth passwd "$@"; }
    fi
    ;;
esac
