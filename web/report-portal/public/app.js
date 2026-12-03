(() => {
  const tabSubmit = document.getElementById("tab-submit");
  const tabTrack = document.getElementById("tab-track");
  const panelSubmit = document.getElementById("panel-submit");
  const panelTrack = document.getElementById("panel-track");

  const form = document.getElementById("report-form");
  const msgEl = document.getElementById("message");
  const charCount = document.getElementById("char-count");
  const formHint = document.getElementById("form-hint");
  const submitBtn = document.getElementById("submit-btn");
  const formErr = document.getElementById("form-error");
  const successBox = document.getElementById("submit-success");
  const successTitle = document.getElementById("success-title");
  const successDesc = document.getElementById("success-desc");
  const successTrackLink = document.getElementById("success-track-link");
  const newReportBtn = document.getElementById("new-report-btn");

  const trackForm = document.getElementById("track-form");
  const ticketInput = document.getElementById("ticket-input");
  const trackErr = document.getElementById("track-error");
  const trackResult = document.getElementById("track-result");

  let turnstileSiteKey = null;

  function switchTab(mode) {
    const isTrack = mode === "track";
    tabSubmit.classList.toggle("active", !isTrack);
    tabTrack.classList.toggle("active", isTrack);
    tabSubmit.setAttribute("aria-selected", String(!isTrack));
    tabTrack.setAttribute("aria-selected", String(isTrack));
    panelSubmit.hidden = isTrack;
    panelTrack.hidden = !isTrack;
  }

  tabSubmit.addEventListener("click", () => switchTab("submit"));
  tabTrack.addEventListener("click", () => switchTab("track"));

  function updateValidation() {
    const len = msgEl.value.trim().length;
    charCount.textContent = `${len} / 5000`;
    if (len < 10) {
      formHint.textContent = `Cần thêm ít nhất ${10 - len} ký tự nữa để gửi.`;
      submitBtn.disabled = true;
    } else if (len > 5000) {
      formHint.textContent = "Nội dung vượt quá 5000 ký tự.";
      submitBtn.disabled = true;
    } else {
      formHint.textContent = "Sẵn sàng gửi báo cáo cho CaramOS.";
      submitBtn.disabled = false;
    }
  }
  msgEl.addEventListener("input", updateValidation);
  updateValidation();

  fetch("/api/config")
    .then((r) => (r.ok ? r.json() : null))
    .then((cfg) => {
      if (cfg && cfg.turnstileSiteKey) {
        turnstileSiteKey = cfg.turnstileSiteKey;
        const wrap = document.getElementById("turnstile-wrap");
        wrap.hidden = false;
        const div = document.createElement("div");
        div.className = "cf-turnstile";
        div.dataset.sitekey = turnstileSiteKey;
        wrap.appendChild(div);
        const s = document.createElement("script");
        s.src = "https://challenges.cloudflare.com/turnstile/v0/api.js";
        s.async = true;
        s.defer = true;
        document.head.appendChild(s);
      }
    })
    .catch(() => {});

  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    formErr.hidden = true;
    submitBtn.disabled = true;
    submitBtn.textContent = "Đang gửi...";

    const fd = new FormData(form);
    const payload = {
      source: "web",
      kind: String(fd.get("kind") || "bug"),
      title: String(fd.get("title") || ""),
      message: String(fd.get("message") || ""),
      version: String(fd.get("version") || ""),
      contact: String(fd.get("contact") || ""),
      diagnostics: String(fd.get("diagnostics") || ""),
      website: String(fd.get("website") || ""),
      turnstileToken: String(fd.get("cf-turnstile-response") || ""),
    };

    try {
      const resp = await fetch("/api/report", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok || !data.ok) {
        throw new Error(data.error || `Máy chủ trả về lỗi HTTP ${resp.status}`);
      }
      form.hidden = true;
      successBox.hidden = false;
      successTitle.textContent = `Đã tiếp nhận báo cáo ${data.id}!`;
      successDesc.textContent = `Tiêu đề: ${data.title}. Bạn có thể lưu lại mã ${data.id} để theo dõi phản hồi ngay tại trang này.`;
      successTrackLink.href = `/?ticket=${data.number}`;
      successTrackLink.onclick = (ev) => {
        ev.preventDefault();
        switchTab("track");
        ticketInput.value = String(data.number);
        lookupTicket(String(data.number));
      };
    } catch (err) {
      formErr.textContent = err.message || "Không gửi được báo cáo. Vui lòng thử lại sau.";
      formErr.hidden = false;
      submitBtn.disabled = false;
    } finally {
      submitBtn.textContent = "Gửi báo cáo";
    }
  });

  newReportBtn.addEventListener("click", () => {
    form.reset();
    form.hidden = false;
    successBox.hidden = true;
    formErr.hidden = true;
    updateValidation();
  });

  function formatDate(iso) {
    if (!iso) return "";
    try {
      return new Date(iso).toLocaleString("vi-VN");
    } catch {
      return iso;
    }
  }

  async function lookupTicket(rawId) {
    const clean = String(rawId || "").replace(/^#/, "").trim();
    trackErr.hidden = true;
    trackResult.hidden = true;
    if (!/^[1-9][0-9]{0,6}$/.test(clean)) {
      trackErr.textContent = "Vui lòng nhập mã số hợp lệ (ví dụ: 12).";
      trackErr.hidden = false;
      return;
    }

    try {
      const resp = await fetch(`/api/status?id=${encodeURIComponent(clean)}`);
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok || !data.ok) {
        throw new Error(data.error || `Không tìm thấy mã #${clean}`);
      }

      trackResult.textContent = "";
      const head = document.createElement("div");
      head.className = "ticket-head";
      const h3 = document.createElement("h3");
      h3.style.margin = "0";
      h3.textContent = `${data.id} · ${data.title}`;
      const badge = document.createElement("span");
      const closed = data.status === "CLOSED";
      badge.className = `badge ${closed ? "badge-closed" : "badge-open"}`;
      badge.textContent = closed ? "Đã xử lý / Đóng" : "Đang mở";
      head.append(h3, badge);

      const meta = document.createElement("p");
      meta.className = "muted";
      meta.textContent = closed && data.closed_at
        ? `Tạo lúc: ${formatDate(data.created_at)} · Đóng lúc: ${formatDate(data.closed_at)}`
        : `Tạo lúc: ${formatDate(data.created_at)}`;

      trackResult.append(head, meta);

      if (Array.isArray(data.replies) && data.replies.length > 0) {
        for (const rep of data.replies) {
          const card = document.createElement("div");
          card.className = "reply-card";
          const m = document.createElement("div");
          m.className = "reply-meta";
          m.textContent = `${rep.author} · ${formatDate(rep.created_at)}`;
          const p = document.createElement("p");
          p.className = "reply-body";
          p.textContent = rep.body;
          card.append(m, p);
          trackResult.append(card);
        }
      } else {
        const empty = document.createElement("p");
        empty.className = "muted";
        empty.textContent = "Chưa có phản hồi mới từ nhà phát triển. Hãy quay lại sau nhé.";
        trackResult.append(empty);
      }

      trackResult.hidden = false;
      history.replaceState(null, "", `/?ticket=${encodeURIComponent(clean)}`);
    } catch (err) {
      trackErr.textContent = err.message || "Không tra cứu được mã báo cáo.";
      trackErr.hidden = false;
    }
  }

  trackForm.addEventListener("submit", (e) => {
    e.preventDefault();
    lookupTicket(ticketInput.value);
  });

  const params = new URLSearchParams(window.location.search);
  const ticket = params.get("ticket");
  if (ticket) {
    switchTab("track");
    ticketInput.value = ticket.replace(/^#/, "");
    lookupTicket(ticket);
  } else {
    const kind = params.get("kind");
    if (kind) {
      const radio = form.querySelector(`input[name="kind"][value="${CSS.escape(kind)}"]`);
      if (radio) radio.checked = true;
    }
    const ver = params.get("version");
    if (ver) document.getElementById("version").value = ver;
  }
})();
