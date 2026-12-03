// Cloudflare Pages Function: GET /api/config
// Trả về cấu hình công khai tối thiểu cho giao diện web (không lộ token bí mật).

export async function onRequestGet({ env }) {
  return Response.json(
    {
      ok: true,
      service: "caramos-report-portal",
      configured: Boolean(env.GITHUB_TOKEN),
      turnstileSiteKey: env.TURNSTILE_SITE_KEY || null,
    },
    {
      headers: {
        "Cache-Control": "public, max-age=300",
      },
    }
  );
}
