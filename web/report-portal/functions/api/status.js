// Cloudflare Pages Function: GET /api/status?id=<number>
// Trả về trạng thái & phản hồi công khai của các phiếu được tạo qua cổng CaramOS
// (chỉ trả về Issue có dấu `<!-- caramos-report -->` để không bao giờ lộ Issue nội bộ của repo Private).

const REPORT_MARKER = "<!-- caramos-report -->";

function jsonResponse(status, payload) {
  return new Response(JSON.stringify(payload), {
    status,
    headers: {
      "Content-Type": "application/json; charset=utf-8",
      "Access-Control-Allow-Origin": "*",
      "Cache-Control": "no-store",
    },
  });
}

export async function onRequestGet({ request, env }) {
  const token = (env.GITHUB_TOKEN || "").trim();
  const repo = (env.GITHUB_REPO || "LocShadowVN/CaramOS-testing").trim();
  if (!token) {
    return jsonResponse(503, {
      ok: false,
      error: "Cổng báo lỗi chưa được cấu hình GITHUB_TOKEN.",
    });
  }

  const url = new URL(request.url);
  const rawId = (url.searchParams.get("id") || "").replace(/^#/, "").trim();
  if (!/^[1-9][0-9]{0,6}$/.test(rawId)) {
    return jsonResponse(400, {
      ok: false,
      error: "Mã báo cáo không hợp lệ (chỉ gồm chữ số, ví dụ: 12).",
    });
  }

  const ghHeaders = {
    Authorization: `Bearer ${token}`,
    Accept: "application/vnd.github+json",
    "X-GitHub-Api-Version": "2022-11-28",
    "User-Agent": "caramos-report-portal/1.0",
  };

  const issueResp = await fetch(`https://api.github.com/repos/${repo}/issues/${rawId}`, {
    headers: ghHeaders,
  });
  if (issueResp.status === 404) {
    return jsonResponse(404, { ok: false, error: "Không tìm thấy mã báo cáo này." });
  }
  if (!issueResp.ok) {
    return jsonResponse(502, {
      ok: false,
      error: `Không kiểm tra được trạng thái (HTTP ${issueResp.status}).`,
    });
  }

  const issue = await issueResp.json();
  if (issue.pull_request || typeof issue.body !== "string" || !issue.body.includes(REPORT_MARKER)) {
    return jsonResponse(404, {
      ok: false,
      error: "Không tìm thấy mã báo cáo này trong cổng CaramOS.",
    });
  }

  let replies = [];
  if (Number(issue.comments) > 0) {
    const commentsResp = await fetch(
      `https://api.github.com/repos/${repo}/issues/${rawId}/comments?per_page=20`,
      { headers: ghHeaders }
    );
    if (commentsResp.ok) {
      const rawComments = await commentsResp.json();
      if (Array.isArray(rawComments)) {
        replies = rawComments.map((c) => ({
          author: c.author_association === "OWNER" || c.author_association === "MEMBER"
            ? "Đội ngũ CaramOS"
            : "Phản hồi",
          body: typeof c.body === "string" ? c.body.slice(0, 4000) : "",
          created_at: c.created_at || "",
        }));
      }
    }
  }

  return jsonResponse(200, {
    ok: true,
    id: `#${issue.number}`,
    number: Number(issue.number),
    title: issue.title || "",
    status: String(issue.state || "open").toUpperCase() === "CLOSED" ? "CLOSED" : "OPEN",
    created_at: issue.created_at || null,
    closed_at: issue.closed_at || null,
    comments: replies.length,
    replies,
  });
}
