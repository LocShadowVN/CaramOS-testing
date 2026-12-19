(() => {
  "use strict";

  const REPO = "LocShadowVN/CaramOS-testing";
  const RELEASES_API = `https://api.github.com/repos/${REPO}/releases?per_page=15`;
  const FALLBACK_URL = `https://github.com/${REPO}/releases`;

  // 1. Chuyển đổi Sáng / Tối (lưu vào localStorage, tôn trọng prefers-color-scheme)
  const htmlEl = document.documentElement;
  const themeBtn = document.getElementById("theme-toggle");
  const themeIcon = document.getElementById("theme-icon");

  function applyTheme(theme) {
    htmlEl.setAttribute("data-theme", theme);
    if (themeIcon) {
      themeIcon.textContent = theme === "dark" ? "☀️" : "🌙";
    }
  }

  const savedTheme = localStorage.getItem("caramos-site-theme");
  const prefersDark =
    window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
  applyTheme(savedTheme || (prefersDark ? "dark" : "light"));

  if (themeBtn) {
    themeBtn.addEventListener("click", () => {
      const next = htmlEl.getAttribute("data-theme") === "dark" ? "light" : "dark";
      applyTheme(next);
      localStorage.setItem("caramos-site-theme", next);
    });
  }

  // 2. Menu di động
  const menuToggle = document.getElementById("menu-toggle");
  const primaryNav = document.getElementById("primary-nav");
  if (menuToggle && primaryNav) {
    menuToggle.addEventListener("click", () => {
      const open = primaryNav.classList.toggle("open");
      menuToggle.setAttribute("aria-expanded", String(open));
    });
    primaryNav.querySelectorAll("a").forEach((link) => {
      link.addEventListener("click", () => {
        primaryNav.classList.remove("open");
        menuToggle.setAttribute("aria-expanded", "false");
      });
    });
  }

  // 3. Xem trước màn hình Hero (Sáng / Tối)
  const heroLightBtn = document.getElementById("hero-light-btn");
  const heroDarkBtn = document.getElementById("hero-dark-btn");
  const heroPreviewImg = document.getElementById("hero-preview-img");
  const heroCaption = document.getElementById("hero-preview-caption");

  function setHeroPreview(mode) {
    if (!heroPreviewImg || !heroLightBtn || !heroDarkBtn) return;
    const isDark = mode === "dark";
    heroLightBtn.classList.toggle("active", !isDark);
    heroLightBtn.setAttribute("aria-selected", String(!isDark));
    heroDarkBtn.classList.toggle("active", isDark);
    heroDarkBtn.setAttribute("aria-selected", String(isDark));
    heroPreviewImg.src = isDark
      ? "/assets/screenshots/desktop-dark.webp"
      : "/assets/screenshots/first-login.webp";
    heroPreviewImg.alt = isDark
      ? "Màn hình CaramOS chế độ Tối với Control Center và 3 cụm đảo nổi"
      : "Màn hình CaramOS lần đăng nhập đầu tiên với App Center và Kiểm tra Driver";
    if (heroCaption) {
      heroCaption.textContent = isDark
        ? "Chế độ Tối sang trọng: 3 cụm đảo nổi kính mờ & bảng Điều khiển nhanh"
        : "Lần đăng nhập đầu tiên: App Center 1 chạm & Kiểm tra Driver tự động";
    }
  }

  if (heroLightBtn) heroLightBtn.addEventListener("click", () => setHeroPreview("light"));
  if (heroDarkBtn) heroDarkBtn.addEventListener("click", () => setHeroPreview("dark"));

  // 4. Trình khám phá bộ ứng dụng bản địa CaramOS
  const GALLERY_DATA = {
    "app-center": {
      img: "/assets/screenshots/app-center.webp",
      alt: "Giao diện App Center CaramOS",
      title: "App Center CaramOS — Cài ứng dụng 1 chạm",
      desc: "Màn hình chào mừng hướng dẫn chọn nhanh bộ văn phòng, trình duyệt, ứng dụng liên lạc (Zalo, Telegram) và phần mềm học tập ngay sau khi cài đặt.",
      bullets: [
        "So sánh ưu/nhược điểm trung thực (ONLYOFFICE, CHITUP Office, WPS, LibreOffice)",
        "Hiển thị rõ nguồn cài đặt (Flathub / Debian / Nhà phát triển) và dung lượng",
        "Xác thực mật khẩu quản trị đúng 1 lần cho toàn bộ hàng đợi cài đặt",
      ],
    },
    "task-manager": {
      img: "/assets/screenshots/task-manager.svg",
      alt: "Trình quản lý tác vụ thuần Rust CaramOS kiểu Windows 10/11",
      title: "Trình quản lý tác vụ CaramOS (Ctrl+Shift+Esc) — 100% Rust",
      desc: "Giao diện trực quan kiểu Windows 10/11 với biểu đồ 60 giây thời gian thực cho CPU (hỗ trợ từng nhân), Bộ nhớ & ZRAM, Ổ đĩa (SMART/nhiệt độ), Mạng và GPU.",
      bullets: [
        "Gom nhóm tiến trình thông minh theo ứng dụng (Firefox ESR, GNOME Shell...), đo RAM thực (PSS) và kết thúc tác vụ an toàn",
        "Quản lý ứng dụng khởi động cùng máy (Autostart) và kiểm tra dịch vụ nền ZRAM / earlyoom / PipeWire / CUPS",
        "Nút Dồn RAM ngay 1 chạm cùng gói cảm biến lm-sensors & smartmontools tích hợp sẵn",
      ],
    },
    "driver-check": {
      img: "/assets/screenshots/driver-check.webp",
      alt: "Giao diện Kiểm tra Driver CaramOS",
      title: "Kiểm tra Driver & Máy in tự động",
      desc: "Tự động rà soát 6 nhóm phần cứng cốt lõi (Wi-Fi, Mạng dây, Đồ họa, Âm thanh, Bluetooth, Webcam) cùng máy in USB và đầu đọc vân tay.",
      bullets: [
        "Nhận diện tức thì GPU NVIDIA/AMD/Intel, Wi-Fi Broadcom/Realtek và Secure Boot",
        "Hỗ trợ cắm-là-in cho 25 dòng máy in Canon CAPT (bao gồm LBP2900/3000)",
        "Tự động xuất báo cáo phần cứng ẩn danh gửi thẳng đội ngũ hỗ trợ",
      ],
    },
    "update-center": {
      img: "/assets/screenshots/update-center.webp",
      alt: "Giao diện Trung tâm Cập nhật CaramOS",
      title: "Trung tâm Cập nhật OTA hợp nhất",
      desc: "Cập nhật đồng bộ bản vá CaramOS theo đúng phiên bản (Desktop / Education / Server), gói bảo mật Debian 13 và ứng dụng Flathub trong 1 giao diện.",
      bullets: [
        "Bắt buộc kiểm tra mã băm SHA-256 trước khi giải nén bản cập nhật OTA",
        "Cơ chế kiểm tra nền thông minh: tôn trọng pin, mạng 4G đo lưu lượng và dung lượng đĩa",
        "Hỗ trợ chuyển đổi kênh Ổn định (stable) và Thử nghiệm (testing)",
      ],
    },
    "control-center": {
      img: "/assets/screenshots/control-center-dark.webp",
      alt: "Bảng điều khiển nhanh Control Center CaramOS",
      title: "Bảng điều khiển nhanh & Đổi chế độ Sáng/Tối",
      desc: "Gom gọn âm lượng, Wi-Fi, mạng dây, Bluetooth, chế độ Tối, Ánh sáng đêm, Chế độ nguồn và bố cục thanh tác vụ ngay góc phải màn hình.",
      bullets: [
        "Chuyển Sáng ↔ Tối tức thì đồng bộ toàn bộ thanh tác vụ 3 cụm đảo nổi và ứng dụng",
        "Chuyển bố cục thanh tác vụ Giữa ↔ Trái và tùy chỉnh màu nhấn CaramOS",
        "Chụp màn hình, khóa máy và tắt nguồn nhanh chỉ bằng 1 cú nhấp",
      ],
    },
    help: {
      img: "/assets/screenshots/help-form.webp",
      alt: "Ứng dụng Góp ý và Hỗ trợ CaramOS",
      title: "Góp ý & Hỗ trợ (?) — Không cần tài khoản GitHub",
      desc: "Gửi báo lỗi, nhờ hỗ trợ driver hoặc đề xuất tính năng ngay từ biểu tượng ? trên thanh tác vụ và theo dõi phản hồi ngay trong máy.",
      bullets: [
        "Tự động đính kèm thông số phần cứng & nhật ký đã ẩn danh thông tin cá nhân",
        "Cấp mã phiếu theo dõi (ví dụ #12) và tự báo thông báo khi có phản hồi mới",
        "Kết nối bảo mật qua Cổng Báo lỗi CaramOS trên Cloudflare Pages",
      ],
    },
    boot: {
      img: "/assets/screenshots/boot-menu.webp",
      alt: "Màn hình khởi động GRUB và Limine CaramOS",
      title: "Khởi động đồ họa Hoa Sen & Terminal Ghostty",
      desc: "Giao diện khởi động tiếng Việt đồng bộ với nền tối hoa sen vàng (hỗ trợ GRUB2 và Limine thử nghiệm) cùng Terminal Ghostty tối ưu tiếng Việt.",
      bullets: [
        "Hỗ trợ Hybrid BIOS + UEFI và tự nhận phân vùng Windows chạy song song",
        "Terminal Ghostty tăng tốc GPU, tự dự phòng mượt sang GNOME Console / xfce4-terminal",
        "Tự tắt bộ gõ Telex khi gõ mật khẩu sudo / su / passwd để không bao giờ sai dấu",
      ],
    },
  };

  const galleryBtns = document.querySelectorAll("[data-gallery]");
  const galleryImg = document.getElementById("gallery-img");
  const galleryTitle = document.getElementById("gallery-title");
  const galleryDesc = document.getElementById("gallery-desc");
  const galleryBullets = document.getElementById("gallery-bullets");

  galleryBtns.forEach((btn) => {
    btn.addEventListener("click", () => {
      const key = btn.getAttribute("data-gallery");
      const item = key && GALLERY_DATA[key];
      if (!item || !galleryImg || !galleryTitle || !galleryDesc || !galleryBullets) return;

      galleryBtns.forEach((b) => {
        const active = b === btn;
        b.classList.toggle("active", active);
        b.setAttribute("aria-selected", String(active));
      });
      galleryImg.src = item.img;
      galleryImg.alt = item.alt;
      galleryTitle.textContent = item.title;
      galleryDesc.textContent = item.desc;
      galleryBullets.textContent = "";
      item.bullets.forEach((text) => {
        const li = document.createElement("li");
        li.textContent = text;
        galleryBullets.appendChild(li);
      });
    });
  });

  // 5. Tabs hướng dẫn cài đặt
  const installBtns = document.querySelectorAll("[data-install-tab]");
  const installPanels = {
    usb: document.getElementById("install-panel-usb"),
    lan: document.getElementById("install-panel-lan"),
    sha: document.getElementById("install-panel-sha"),
  };

  installBtns.forEach((btn) => {
    btn.addEventListener("click", () => {
      const key = btn.getAttribute("data-install-tab");
      installBtns.forEach((b) => {
        const active = b === btn;
        b.classList.toggle("active", active);
        b.setAttribute("aria-selected", String(active));
      });
      Object.entries(installPanels).forEach(([k, panel]) => {
        if (panel) panel.hidden = k !== key;
      });
    });
  });

  // 6. Nút sao chép câu lệnh 1 chạm
  document.querySelectorAll("[data-copy-target]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const targetId = btn.getAttribute("data-copy-target");
      const codeEl = targetId && document.getElementById(targetId);
      if (!codeEl) return;
      try {
        await navigator.clipboard.writeText(codeEl.textContent || "");
        const prev = btn.textContent;
        btn.textContent = "Đã chép ✓";
        setTimeout(() => {
          btn.textContent = prev || "Sao chép";
        }, 1800);
      } catch {
        btn.textContent = "Hãy bôi đen chép";
      }
    });
  });

  // 7. Tự động đồng bộ liên kết tải ISO & SHA-256 từ GitHub Releases mới nhất
  function formatGiB(bytes) {
    if (!Number.isFinite(bytes) || bytes <= 0) return "";
    const gib = bytes / (1024 * 1024 * 1024);
    if (gib >= 1) return `${gib.toFixed(2)} GiB`;
    return `${Math.round(bytes / (1024 * 1024))} MiB`;
  }

  async function hydrateLatestRelease() {
    try {
      const resp = await fetch(RELEASES_API, {
        headers: { Accept: "application/vnd.github+json" },
      });
      if (!resp.ok) return;
      const list = await resp.json();
      if (!Array.isArray(list) || list.length === 0) return;
      const published = list.filter((r) => r && !r.draft);
      const data =
        published.find((r) => Array.isArray(r.assets) && r.assets.length > 0) || published[0];
      if (!data) return;
      const tag = String(data.tag_name || "").replace(/^v/i, "") || "0.1.1";
      const isTesting =
        Boolean(data.prerelease) || /-/i.test(tag) || tag === "0.1.0" || tag === "0.1.1";
      const assets = Array.isArray(data.assets) ? data.assets : [];

      const pill = document.getElementById("release-pill-text");
      if (pill) {
        pill.textContent = isTesting
          ? `CaramOS ${tag} · Đang thử nghiệm (Testing) · Debian 13`
          : `CaramOS ${tag} · Debian 13 · 100% Rust`;
      }
      const verLabel = document.getElementById("download-version-label");
      if (verLabel) verLabel.textContent = isTesting ? `${tag} (Testing)` : tag;
      const statusNote = document.getElementById("download-status-note");
      if (statusNote) {
        const label = isTesting ? "Bản thử nghiệm mới nhất" : "Bản phát hành mới nhất";
        statusNote.textContent = isTesting
          ? `${label}: ${tag} (Pre-release). Khuyên dùng trên máy ảo hoặc Live USB, chưa khuyến nghị cài làm máy chính. Luôn kiểm tra mã .sha256 trước khi ghi USB.`
          : `${label}: ${tag}. Luôn kiểm tra mã .sha256 trước khi ghi USB.`;
      }
      const cmdLan = document.getElementById("cmd-lan");
      if (cmdLan) {
        cmdLan.textContent = `sudo caramos-netboot serve --iso ./CaramOS-${tag}-education-debian-trixie-amd64.iso --lab-prefix phongmay-`;
      }
      const cmdSha = document.getElementById("cmd-sha");
      if (cmdSha) {
        cmdSha.textContent = `sha256sum -c CaramOS-${tag}-desktop-debian-trixie-amd64.iso.sha256`;
      }

      ["desktop", "education", "server"].forEach((ed) => {
        const isoAsset = assets.find(
          (a) =>
            typeof a.name === "string" &&
            a.name.includes(`-${ed}-`) &&
            a.name.endsWith(".iso")
        );
        const shaAsset = assets.find(
          (a) =>
            typeof a.name === "string" &&
            a.name.includes(`-${ed}-`) &&
            a.name.endsWith(".iso.sha256")
        );
        const dlBtn = document.getElementById(`dl-btn-${ed}`);
        const shaBtn = document.getElementById(`dl-sha-${ed}`);
        const sizeEl = document.getElementById(`dl-size-${ed}`);
        const metaEl = document.querySelector(`[data-iso-meta="${ed}"]`);
        const cardLink = document.querySelector(`[data-iso-link="${ed}"]`);

        if (isoAsset && isoAsset.browser_download_url) {
          if (dlBtn) dlBtn.href = isoAsset.browser_download_url;
          if (cardLink) {
            cardLink.href = isoAsset.browser_download_url;
            cardLink.target = "_blank";
            cardLink.rel = "noopener";
          }
          if (metaEl) metaEl.textContent = isoAsset.name;
          if (sizeEl) {
            const sz = formatGiB(Number(isoAsset.size));
            sizeEl.textContent = sz ? `${isoAsset.name} · ${sz}` : isoAsset.name;
          }
        }
        if (shaAsset && shaAsset.browser_download_url && shaBtn) {
          shaBtn.href = shaAsset.browser_download_url;
        } else if (shaBtn && data.html_url) {
          shaBtn.href = data.html_url;
        }
      });
    } catch {
      // Giữ liên kết dự phòng tới GitHub Releases khi ngoại tuyến
      ["desktop", "education", "server"].forEach((ed) => {
        const dlBtn = document.getElementById(`dl-btn-${ed}`);
        if (dlBtn && !dlBtn.href) dlBtn.href = FALLBACK_URL;
      });
    }
  }

  hydrateLatestRelease();
})();
