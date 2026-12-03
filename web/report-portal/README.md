# Cổng Báo lỗi & Góp ý CaramOS (Cloudflare Pages)

Ứng dụng tĩnh + Cloudflare Pages Functions miễn phí 100% giúp người dùng CaramOS gửi báo lỗi, hỗ trợ driver và góp ý **không cần tài khoản GitHub** — đồng thời hoạt động ổn định **kể cả khi kho mã nguồn `LocShadowVN/CaramOS-testing` ở chế độ Private**.

## Kiến trúc
- `public/`: giao diện web gửi báo cáo và tra cứu trạng thái phiếu (`/?ticket=<số>`).
- `functions/api/report.js` (`POST /api/report`): nhận JSON từ ứng dụng `caramos-help` trên desktop hoặc trình duyệt, kiểm tra dữ liệu & chống spam, rồi tạo Issue trực tiếp trên GitHub bằng Secret `GITHUB_TOKEN`.
- `functions/api/status.js` (`GET /api/status?id=<số>`): trả trạng thái (`OPEN`/`CLOSED`) và phản hồi cho **riêng** các phiếu có dấu `<!-- caramos-report -->` (không làm lộ Issue nội bộ khác của repo Private).
- `functions/api/config.js` (`GET /api/config`): trả cấu hình công khai (tùy chọn bật Cloudflare Turnstile cho bản web).

## Triển khai miễn phí lên `*.pages.dev` (5 phút)

### 1. Tạo GitHub Fine-Grained Personal Access Token
1. Vào **GitHub → Settings → Developer settings → Personal access tokens → Fine-grained tokens → Generate new token**.
2. Chọn **Only select repositories** → `LocShadowVN/CaramOS-testing`.
3. Mục **Repository permissions** → chỉ cấp **Issues: Read and write** (không cần quyền đọc mã nguồn).
4. Sao chép token vừa tạo.

### 2. Deploy lên Cloudflare Pages
- **Cách 1 (Cloudflare Dashboard — tự động deploy khi push):**
  1. Vào **Workers & Pages → Create → Pages → Connect to Git** → chọn repo `LocShadowVN/CaramOS-testing`.
  2. **Project name:** `caramos-report` (sẽ có địa chỉ mặc định `https://caramos-report.pages.dev`).
  3. **Root directory (Advanced):** `web/report-portal`.
  4. **Build command:** để trống.
  5. **Build output directory:** `public`.
  6. Vào **Settings → Variables and Secrets** → thêm Secret:
     - `GITHUB_TOKEN` (Encrypt / Secret): dán token ở bước 1.
     - `GITHUB_REPO` (Text, mặc định `LocShadowVN/CaramOS-testing`).
     - *(Tùy chọn cho bản web)* `TURNSTILE_SITE_KEY` & `TURNSTILE_SECRET_KEY`.
  7. Bấm **Save and Deploy** (hoặc **Retry deployment** sau khi thêm Secret).

- **Cách 2 (CLI bằng Wrangler):**
  ```bash
  cd web/report-portal
  npx wrangler pages deploy public --project-name caramos-report
  npx wrangler pages secret put GITHUB_TOKEN --project-name caramos-report
  ```

### 3. Đổi tên miền (nếu dùng tên khác `caramos-report.pages.dev`)
Chỉ cần sửa 1 dòng trong [etc/caramos-report-url](../../config/includes.chroot/etc/caramos-report-url) (hoặc đặt biến môi trường `CARAMOS_REPORT_URL=https://...` khi thử nghiệm cục bộ).
