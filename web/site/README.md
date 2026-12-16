# Trang giới thiệu tĩnh CaramOS — Debian Edition (Cloudflare Pages)

Trang web giới thiệu chính thức cho **CaramOS Debian Edition** (Debian 13 Trixie · 100% Backend Rust · 3 phiên bản Desktop / Education / Server), thiết kế đồng bộ với hệ nhận diện **CaramOS gốc** (Vietnam Linux Family) và tối ưu triển khai miễn phí trên **Cloudflare Pages** (không cần bước build Node.js).

## Triển khai lên Cloudflare Pages

### Cách 1: Nối trực tiếp GitHub trong Cloudflare Dashboard
1. Mở **Cloudflare Dashboard → Workers & Pages → Create → Pages → Connect to Git**.
2. Chọn kho mã nguồn và điền cấu hình:
   - **Production branch:** `main`
   - **Build command:** *(để trống)*
   - **Build output directory:** `web/site/public`
3. Nhấn **Save and Deploy** — mỗi lần push lên `main`, trang tự cập nhật trong ~15 giây.

### Cách 2: Triển khai từ dòng lệnh bằng Wrangler
```bash
cd web/site
npx wrangler pages deploy public --project-name=caramos-debian
```

### Xem thử cục bộ (Local Preview)
```bash
python3 -m http.server 8788 --directory web/site/public
```
Mở `http://localhost:8788` trên trình duyệt.
