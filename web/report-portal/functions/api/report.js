// Cloudflare Pages Function: POST /api/report
// Nhận báo lỗi / hỗ trợ driver / góp ý từ ứng dụng `caramos-help` hoặc form web
// và tạo GitHub Issue trên repo đích bằng Secret `GITHUB_TOKEN` (chạy được cả khi repo Private).

const KIND_META = {
  bug: { prefix: "[Báo lỗi]", label: "bug", display: "Báo lỗi" },
  driver: { prefix: "[Driver]", label: "driver", display: "Hỗ trợ driver" },
  os: { prefix: "[Hỗ trợ]", label: "question", display: "Hỏi đáp / Hỗ trợ" },
  feedback: { prefix: "[Góp ý]", label: "enhancement", display: "Góp ý / Đề xuất" },
};

const MAX_TITLE = 120;
const MAX_MESSAGE = 5000;
const MAX_CONTACT = 200;
const MAX_DIAGNOSTICS = 25000;
const REPORT_MARKER = "<!-- caramos-report -->";

function corsHeaders(request) {
  const origin = request.headers.get("Origin") || "*";
  return {
    "Access-Control-Allow-Origin": origin,
    "Access-Control-Allow-Methods": "POST, OPTIONS",
    "Access-Control-Allow-Headers": "Content-Type, X-CaramOS-Client, X-CaramOS-Token",
    "Cache-Control": "no-store",
  };
}

function jsonResponse(request, status, payload) {
  return new Response(JSON.stringify(payload), {
    status,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      ...corsHeaders(request),
    },
  });
}

function cleanText(raw, maxLen) {
  if (typeof raw !== "string") return "";
  return raw.replace(/\r\n?/g, "\n").replace(/\0/g, "").trim().slice(0, maxLen);
}

function escapeFence(raw) {
  return raw.replace(/```/g, "`\u200b``");
}

function buildTitle(kindKey, explicitTitle, message) {
  const meta = KIND_META[kindKey] || KIND_META.bug;
  const firstLine = message
    .split("\n")
    .map((l) => l.trim())
    .find((l) => l.length > 0) || "Báo cáo từ CaramOS";
  const chosen = (explicitTitle || firstLine).slice(0, 96);
  return chosen.startsWith("[") ? chosen : `${meta.prefix} ${chosen}`;
}

async function verifyTurnstile(secret, token, remoteIp) {
  if (!secret) return true;
  if (!token) return false;
  const form = new URLSearchParams();
  form.set("secret", secret);
  form.set("response", token);
  if (remoteIp) form.set("remoteip", remoteIp);
  const res = await fetch("https://challenges.cloudflare.com/turnstile/v0/siteverify", {
    method: "POST",
    body: form,
  });
  if (!res.ok) return false;
  const data = await res.json();
  return Boolean(data && data.success);
}

export async function onRequestOptions({ request }) {
  return new Response(null, { status: 204, headers: corsHeaders(request) });
}

export async function onRequestPost({ request, env }) {
  const token = (env.GITHUB_TOKEN || "").trim();
  const repo = (env.GITHUB_REPO || "LocShadowVN/CaramOS-testing").trim();
  if (!token) {
    return jsonResponse(request, 503, {
      ok: false,
      error: "Cổng báo lỗi chưa được cấu hình GITHUB_TOKEN trên Cloudflare Pages.",
    });
  }
  if (!/^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(repo)) {
    return jsonResponse(request, 500, {
      ok: false,
      error: "Cấu hình GITHUB_REPO không hợp lệ.",
    });
  }

  let body;
  try {
    body = await request.json();
  } catch {
    return jsonResponse(request, 400, {
      ok: false,
      error: "Dữ liệu JSON không hợp lệ.",
    });
  }

  // Trường bẫy chống bot (honeypot)
  if (typeof body.website === "string" && body.website.trim().length > 0) {
    return jsonResponse(request, 400, { ok: false, error: "Yêu cầu bị từ chối." });
  }

  const clientHeader = (request.headers.get("X-CaramOS-Client") || "").trim().toLowerCase();
  const isDesktopClient = clientHeader === "caramos-help" || body.source === "caramos-help";

  // Nếu cấu hình Turnstile trên Cloudflare, yêu cầu xác thực cho biểu mẫu web công khai
  if (!isDesktopClient && env.TURNSTILE_SECRET_KEY) {
    const ip = request.headers.get("CF-Connecting-IP") || "";
    const okCaptcha = await verifyTurnstile(
      env.TURNSTILE_SECRET_KEY,
      typeof body.turnstileToken === "string" ? body.turnstileToken : "",
      ip
    );
    if (!okCaptcha) {
      return jsonResponse(request, 403, {
        ok: false,
        error: "Vui lòng hoàn tất bước xác minh chống spam (Turnstile).",
      });
    }
  }

  const kindKey = typeof body.kind === "string" && KIND_META[body.kind.toLowerCase()]
    ? body.kind.toLowerCase()
    : "bug";
  const meta = KIND_META[kindKey];

  const explicitTitle = cleanText(body.title, MAX_TITLE);
  const message = cleanText(body.message, MAX_MESSAGE);
  const contact = cleanText(body.contact, MAX_CONTACT);
  const version = cleanText(body.version, 80) || "Không rõ";
  const kernel = cleanText(body.kernel, 120) || "Không rõ";
  const environment = cleanText(body.environment, 120) || (isDesktopClient ? "CaramOS Desktop" : "Gửi qua Web");
  const language = cleanText(body.language, 32) || "vi";
  const diagnostics = cleanText(body.diagnostics, MAX_DIAGNOSTICS);

  if (message.length < 10) {
    return jsonResponse(request, 400, {
      ok: false,
      error: "Mô tả chi tiết cần ít nhất 10 ký tự.",
    });
  }

  const issueTitle = buildTitle(kindKey, explicitTitle, message);
  const lines = [
    REPORT_MARKER,
    "### Mô tả chi tiết",
    message,
    "",
    "### Thông tin hệ thống",
    `- **Loại báo cáo:** ${meta.display}`,
    `- **Nguồn gửi:** ${isDesktopClient ? "Ứng dụng caramos-help" : "Cổng web caramos-report"}`,
    `- **Phiên bản:** ${version}`,
    `- **Nhân Linux:** \`${kernel.replace(/`/g, "")}\``,
    `- **Môi trường:** ${environment}`,
    `- **Ngôn ngữ:** \`${language.replace(/`/g, "")}\``,
  ];
  if (contact) {
    lines.push(`- **Liên hệ:** ${contact}`);
  }
  if (diagnostics) {
    lines.push(
      "",
      "<details>",
      "<summary>Báo cáo phần cứng & Nhật ký (đã ẩn danh)</summary>",
      "",
      "```text",
      escapeFence(diagnostics),
      "```",
      "</details>"
    );
  }
  const issueBody = lines.join("\n") + "\n";

  const ghEndpoint = `https://api.github.com/repos/${repo}/issues`;
  const ghHeaders = {
    Authorization: `Bearer ${token}`,
    Accept: "application/vnd.github+json",
    "X-GitHub-Api-Version": "2022-11-28",
    "User-Agent": "caramos-report-portal/1.0",
    "Content-Type": "application/json",
  };

  let ghResp = await fetch(ghEndpoint, {
    method: "POST",
    headers: ghHeaders,
    body: JSON.stringify({
      title: issueTitle,
      body: issueBody,
      labels: [meta.label, "caramos-portal"],
    }),
  });

  // Dự phòng: nếu token fine-grained chưa có quyền tạo label mới, gửi lại không kèm labels
  if (ghResp.status === 422) {
    ghResp = await fetch(ghEndpoint, {
      method: "POST",
      headers: ghHeaders,
      body: JSON.stringify({
        title: issueTitle,
        body: issueBody,
      }),
    });
  }

  if (!ghResp.ok) {
    const detail = await ghResp.text().catch(() => "");
    return jsonResponse(request, 502, {
      ok: false,
      error: `Không tạo được báo cáo trên GitHub (HTTP ${ghResp.status}).`,
      detail: detail.slice(0, 300),
    });
  }

  const created = await ghResp.json();
  const number = Number(created.number);
  const reqUrl = new URL(request.url);
  const trackingUrl = `${reqUrl.origin}/?ticket=${number}`;

  return jsonResponse(request, 201, {
    ok: true,
    id: `#${number}`,
    number,
    title: created.title || issueTitle,
    status: "OPEN",
    tracking_url: trackingUrl,
    created_at: created.created_at || new Date().toISOString(),
  });
}
