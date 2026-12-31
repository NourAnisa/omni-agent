const $ = (id) => document.getElementById(id);
let wsSocket = null;
let pendingAttachments = [];
let speechRecognizer = null;
let activeAbortController = null;
let cancelledCurrentTurn = false;
let currentLang = localStorage.getItem("omniLang") || "id";
let safeMode = localStorage.getItem("omniSafeMode") === "true";
// Intelligence mode: "normal" | "deep" (Pintar+ 2-pass) | "council" (Dewan 3 AI)
let smartMode = localStorage.getItem("omniSmartMode") || "normal";
let lastUserPrompt = "";
let lastPreviewHtml = "";
let handsFreeVoice = false;
let cachedSessions = [];
let activeSessionIdCache = "";

const SLASH_COMMANDS = [
  { cmd: "/plan", desc: "Buat rencana langkah demi langkah (plan.md)", prompt: "Buatkan rencana kerja langkah demi langkah dan simpan sebagai artifact plan.md untuk tugas berikut: " },
  { cmd: "/ringkas", desc: "Ringkas teks atau struktur proyek ini", prompt: "Ringkas poin-poin penting dari proyek atau teks berikut secara jelas: " },
  { cmd: "/fix", desc: "Cari & perbaiki error di proyek ini", prompt: "Periksa proyek ini, temukan penyebab error atau bug, lalu perbaiki: " },
  { cmd: "/email", desc: "Tulis pesan / email profesional", prompt: "Bantu aku menulis pesan atau email yang sopan, rapi, dan profesional tentang: " },
  { cmd: "/dream", desc: "Rangkum ingatan sesi ke MEMORY.md", action: "dream" },
  { cmd: "/new", desc: "Mulai percakapan baru", action: "new" }
];

function getPinnedSet() {
  try {
    return new Set(JSON.parse(localStorage.getItem("omniPinnedSessions") || "[]"));
  } catch (_) {
    return new Set();
  }
}

function togglePinSession(id) {
  const set = getPinnedSet();
  if (set.has(id)) set.delete(id);
  else set.add(id);
  localStorage.setItem("omniPinnedSessions", JSON.stringify([...set]));
  renderSessionsList();
}

async function init() {
  if ("serviceWorker" in navigator) {
    navigator.serviceWorker.register("/sw.js").catch(() => {});
  }
  if (window.innerWidth <= 820) {
    $("sidebar").classList.add("collapsed");
  }
  bindNavigation();
  bindActions();
  bindForms();
  bindSlashAndSearch();
  connectWebSocket();
  await Promise.all([
    loadHealth(),
    loadModels(),
    loadProjects(),
    loadSessions(),
    loadEndpoints(),
    loadMemory(),
    loadJobs(),
    loadArtifacts(),
    loadNodes()
  ]);
  // Re-check once after 3.5s so any background local router (Bansos/Ollama) that just finished starting appears automatically
  setTimeout(() => { loadModels().catch(() => {}); }, 3500);
  // Check GitHub Releases for 1-click Auto-Update in background
  setTimeout(() => { checkAppUpdate().catch(() => {}); }, 2500);
  // Load LAN QR Code for Mobile Pairing
  loadLanQr().catch(() => {});
}

function connectWebSocket() {
  try {
    const proto = location.protocol === "https:" ? "wss:" : "ws:";
    const ws = new WebSocket(`${proto}//${location.host}/ws`);
    ws.onopen = () => {
      wsSocket = ws;
    };
    ws.onclose = () => {
      wsSocket = null;
      setTimeout(connectWebSocket, 4000);
    };
    ws.onmessage = (ev) => {
      try {
        const data = JSON.parse(ev.data);
        if (cancelledCurrentTurn) return;
        if (data.event === "reply") {
          setBusy(false);
          appendToolTrace(data.tool_trace);
          appendChat(
            "assistant",
            data.reply,
            `${data.provider}/${data.model}${data.tool_steps ? ` • ${data.tool_steps} tool step(s)` : ""}`,
            true
          );
          loadSessions();
          loadArtifacts();
        } else if (data.event === "error") {
          setBusy(false);
          appendChat("system", friendlyError(data.error));
        }
      } catch (_) {}
    };
  } catch (_) {}
}

function friendlyError(raw) {
  const s = String(raw || "");
  if (s.includes("tcp connect error") || s.includes("request to") || s.includes("connection refused")) {
    return `Tidak bisa terhubung ke server AI (${s}).\n💡 Solusi: Pastikan 9Router / Bansos Router / Ollama di laptop sudah dinyalakan, atau pilih/tambah endpoint lain di menu ⚙️ Settings & Endpoints.`;
  }
  return `Error: ${s}`;
}

function switchView(viewName, titleText) {
  document.querySelectorAll(".nav-item").forEach((n) => n.classList.remove("active"));
  document.querySelectorAll(".view").forEach((v) => v.classList.remove("active"));
  const nav = document.querySelector(`.nav-item[data-view="${viewName}"]`);
  if (nav) nav.classList.add("active");
  const target = $(`view-${viewName}`);
  if (target) target.classList.add("active");
  if (titleText) $("page-title").textContent = titleText;
  if (window.innerWidth <= 820) $("sidebar").classList.add("collapsed");

  if (viewName === "settings") {
    loadEndpoints();
    loadModels();
  }
  if (viewName === "memory") {
    loadMemory();
    loadGDriveStatus();
  }
  if (viewName === "automations") {
    loadJobs();
    loadNodes();
  }
  if (viewName === "plugins") {
    loadPlugins();
  }
}

function bindNavigation() {
  const titles = {
    chat: "New Conversation",
    swarm: "Swarm — Multi-Agent Paralel",
    automations: "Automations & Omnichannel Hub",
    plugins: "Plugins, Skills & MCP Servers",
    memory: "Memory & Profile",
    settings: "Settings & Endpoints"
  };

  document.querySelectorAll(".nav-item").forEach((btn) => {
    btn.addEventListener("click", () => {
      const v = btn.dataset.view;
      switchView(v, titles[v] || "Omni Agent");
    });
  });

  $("btn-toggle-sidebar").addEventListener("click", () => {
    $("sidebar").classList.toggle("collapsed");
  });

  $("btn-toggle-drawer").addEventListener("click", () => {
    $("right-drawer").classList.toggle("hidden");
  });

  $("btn-close-drawer").addEventListener("click", () => {
    $("right-drawer").classList.add("hidden");
  });

  document.querySelectorAll(".dtab").forEach((tab) => {
    tab.addEventListener("click", () => {
      const target = tab.dataset.drawer;
      document.querySelectorAll(".dtab").forEach((t) => t.classList.remove("active"));
      document.querySelectorAll(".drawer-body").forEach((b) => b.classList.remove("active"));
      tab.classList.add("active");
      $(`drawer-${target}`).classList.add("active");
    });
  });
}

function bindActions() {
  $("btn-new-conv").addEventListener("click", async () => {
    switchView("chat", "New Conversation");
    try {
      const res = await fetch("/api/sessions/new", { method: "POST" });
      const data = await res.json();
      $("chat-messages").innerHTML = "";
      appendChat("system", `Percakapan baru dimulai (${data.session_id.slice(0, 8)}).`);
      loadArtifacts();
    } catch (err) {
      appendChat("system", `Gagal membuat sesi baru: ${err.message}`);
    }
  });

  $("btn-open-settings-quick").addEventListener("click", () => {
    switchView("settings", "Settings & Endpoints");
  });

  $("btn-add-folder").addEventListener("click", async () => {
    const folderPath = prompt("Masukkan alamat folder proyek (misal: C:\\Users\\Nor Anisa\\Downloads\\bansos 9router):");
    if (!folderPath || !folderPath.trim()) return;
    try {
      const res = await fetch("/api/workspace", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ path: folderPath.trim() })
      });
      if (!res.ok) throw new Error(await res.text());
      await loadProjects();
      await loadSessions();
    } catch (err) {
      alert(`Gagal membuka folder: ${err.message}`);
    }
  });

  $("btn-reload-sessions").addEventListener("click", loadSessions);
  $("btn-refresh-models").addEventListener("click", async () => {
    await loadModels();
    await loadEndpoints();
  });

  $("btn-dream").addEventListener("click", async () => {
    try {
      const res = await fetch("/api/dream", { method: "POST" });
      const data = await res.json();
      alert(`Dreaming selesai: ${data.sessions_scanned} sesi dipindai, ${data.highlights_saved} poin disimpan ke MEMORY.md.`);
      loadMemory();
    } catch (err) {
      alert(`Dreaming gagal: ${err.message}`);
    }
  });

  document.querySelectorAll(".starter-card").forEach((card) => {
    card.addEventListener("click", () => {
      $("chat-input").value = card.dataset.prompt;
      $("chat-form").requestSubmit();
    });
  });

  document.querySelectorAll(".preset-card").forEach((card) => {
    card.addEventListener("click", () => {
      $("ep-name").value = card.dataset.name || "";
      $("ep-url").value = card.dataset.url || "";
      $("ep-key").value = card.dataset.key || "";
      $("ep-native").checked = card.dataset.native !== "false";
      $("ep-feedback").textContent = "Preset terisi! Klik 'Simpan Endpoint' untuk mengaktifkan.";
    });
  });

  document.querySelectorAll(".mcp-preset-card").forEach((card) => {
    if (card.id === "btn-envkit-install") return;
    card.addEventListener("click", () => {
      $("mcp-name").value = card.dataset.name || "";
      $("mcp-cmd").value = card.dataset.cmd || "";
      $("mcp-args").value = card.dataset.args || "";
      $("mcp-feedback").textContent = "Preset MCP terisi! Klik 'Simpan MCP Plugin'.";
    });
  });

  // 1-Click EnvKit Local Dev Stack installer / status card (inside Plugins & Skills)
  const envkitBtn = $("btn-envkit-install");
  const envkitSub = $("envkit-card-sub");
  if (envkitBtn) {
    fetch("/api/envkit/status").then((r) => r.json()).then((d) => {
      if (d.installed && envkitSub) {
        envkitSub.textContent = "✅ EnvKit terpasang & otomatis terhubung";
      }
    }).catch(() => {});
    envkitBtn.addEventListener("click", async () => {
      if (envkitSub) envkitSub.textContent = "Memeriksa / mengunduh EnvKit terbaru...";
      try {
        const res = await fetch("/api/envkit/install", { method: "POST" });
        const data = await res.json();
        if (envkitSub) envkitSub.textContent = data.already_installed ? "✅ Sudah terpasang & terhubung" : "📥 Installer EnvKit dibuka!";
        if ($("mcp-feedback")) $("mcp-feedback").textContent = data.message || "Selesai.";
      } catch (err) {
        if (envkitSub) envkitSub.textContent = "Gagal: " + err.message;
      }
    });
  }

  // File / Image attach + Drag-and-Drop
  // Clean "+" and "⋯" popovers + close on click outside
  const plusMenu = $("plus-menu");
  const optMenu = $("options-menu");
  $("btn-plus-menu")?.addEventListener("click", (e) => {
    e.stopPropagation();
    optMenu?.classList.add("hidden");
    plusMenu?.classList.toggle("hidden");
  });
  $("btn-options-menu")?.addEventListener("click", (e) => {
    e.stopPropagation();
    plusMenu?.classList.add("hidden");
    optMenu?.classList.toggle("hidden");
  });
  document.addEventListener("click", (e) => {
    if (plusMenu && !plusMenu.contains(e.target) && e.target.id !== "btn-plus-menu") {
      plusMenu.classList.add("hidden");
    }
    if (optMenu && !optMenu.contains(e.target) && e.target.id !== "btn-options-menu") {
      optMenu.classList.add("hidden");
    }
  });
  document.querySelectorAll(".starter-pill").forEach((pill) => {
    pill.addEventListener("click", () => {
      const p = pill.dataset.prompt;
      if (p) {
        $("chat-input").value = p;
        $("chat-form").requestSubmit();
      }
    });
  });

  $("btn-attach").addEventListener("click", () => {
    plusMenu?.classList.add("hidden");
    $("file-attach-input").click();
  });
  $("file-attach-input").addEventListener("change", (e) => handleFilesAdded(e.target.files));
  $("btn-screenshot")?.addEventListener("click", () => {
    plusMenu?.classList.add("hidden");
    captureScreenAttachment();
  });
  $("btn-clipboard")?.addEventListener("click", () => {
    plusMenu?.classList.add("hidden");
    openClipboardAssistant();
  });
  $("btn-handsfree")?.addEventListener("click", () => {
    handsFreeVoice = !handsFreeVoice;
    const b = $("btn-handsfree");
    if (b) {
      b.textContent = handsFreeVoice ? "Aktif" : "Mati";
      b.classList.toggle("safe", handsFreeVoice);
    }
    if (handsFreeVoice) toggleVoiceInput();
  });
  $("btn-backup-export")?.addEventListener("click", exportBrainBackup);
  $("btn-gdrive-sync")?.addEventListener("click", () => syncToGDrive(false));
  $("btn-gdrive-restore")?.addEventListener("click", restoreFromGDrive);
  const autoSyncCb = $("gdrive-auto-sync");
  if (autoSyncCb) {
    autoSyncCb.checked = localStorage.getItem("omni_gdrive_autosync") === "1";
    autoSyncCb.addEventListener("change", () => {
      localStorage.setItem("omni_gdrive_autosync", autoSyncCb.checked ? "1" : "0");
    });
  }
  loadGDriveStatus().then(() => {
    if (localStorage.getItem("omni_gdrive_autosync") === "1") {
      syncToGDrive(true);
    }
  });
  bindSpotlightAndBatch();
  $("btn-backup-restore")?.addEventListener("click", () => $("backup-restore-input")?.click());
  $("backup-restore-input")?.addEventListener("change", restoreBrainBackup);
  $("btn-preview-close")?.addEventListener("click", () => $("preview-modal")?.classList.add("hidden"));
  $("btn-preview-download")?.addEventListener("click", () => {
    if (!lastPreviewHtml) return;
    downloadBlob(lastPreviewHtml, "omni-agent-preview.html", "text/html;charset=utf-8");
  });
  const cbox = $("chat-form");
  cbox.addEventListener("dragover", (e) => {
    e.preventDefault();
    cbox.classList.add("drag-over");
  });
  cbox.addEventListener("dragleave", () => cbox.classList.remove("drag-over"));
  cbox.addEventListener("drop", (e) => {
    e.preventDefault();
    cbox.classList.remove("drag-over");
    if (e.dataTransfer?.files?.length) handleFilesAdded(e.dataTransfer.files);
  });

  // Voice Input (Web Speech API - Indonesian / English)
  $("btn-voice").addEventListener("click", toggleVoiceInput);

  // Stop generation button
  $("btn-stop").addEventListener("click", () => {
    cancelledCurrentTurn = true;
    if (activeAbortController) {
      activeAbortController.abort();
      activeAbortController = null;
    }
    setBusy(false);
    appendChat("system", currentLang === "en" ? "Generation stopped." : "Jawaban dihentikan.");
  });

  // Theme Switcher (Dark / Light)
  const savedTheme = localStorage.getItem("omniTheme") || "dark";
  applyTheme(savedTheme);
  $("btn-theme").addEventListener("click", () => {
    const next = document.documentElement.getAttribute("data-theme") === "light" ? "dark" : "light";
    applyTheme(next);
    localStorage.setItem("omniTheme", next);
  });

  // Language Switcher (ID / EN)
  applyLang(currentLang);
  $("btn-lang").addEventListener("click", () => {
    currentLang = currentLang === "id" ? "en" : "id";
    localStorage.setItem("omniLang", currentLang);
    applyLang(currentLang);
  });

  // Safe / Turbo mode toggle
  applySafeMode(safeMode);
  $("btn-safe-toggle").addEventListener("click", () => {
    safeMode = !safeMode;
    localStorage.setItem("omniSafeMode", String(safeMode));
    applySafeMode(safeMode);
  });

  // Intelligence mode 3-state cycle pill: Normal -> Pintar+ -> Dewan 3 AI
  applySmartMode(smartMode);
  $("btn-deep-toggle")?.addEventListener("click", () => {
    const order = ["normal", "deep", "council"];
    smartMode = order[(order.indexOf(smartMode) + 1) % order.length];
    localStorage.setItem("omniSmartMode", smartMode);
    applySmartMode(smartMode);
  });

  // Favorite Prompts popup (⭐)
  $("btn-prompts").addEventListener("click", async () => {
    const menu = $("prompts-menu");
    if (!menu.classList.contains("hidden")) {
      menu.classList.add("hidden");
      return;
    }
    await renderPromptsMenu();
    menu.classList.remove("hidden");
  });
}

function applySafeMode(isSafe) {
  const btn = $("btn-safe-toggle");
  if (!btn) return;
  btn.textContent = isSafe ? "Aman" : "Turbo";
  btn.classList.toggle("safe", isSafe);
  btn.classList.toggle("turbo", !isSafe);
}

function applySmartMode(mode) {
  const btn = $("btn-deep-toggle");
  if (!btn) return;
  if (mode === "council") {
    btn.textContent = "Dewan 3 AI";
    btn.classList.add("safe");
    btn.title = "3 model top bermusyawarah paralel untuk 1 jawaban paling akurat";
  } else if (mode === "deep") {
    btn.textContent = "Pintar+";
    btn.classList.add("safe");
    btn.title = "Berpikir 2 tahap (Draft -> Verifikasi)";
  } else {
    btn.textContent = "Normal";
    btn.classList.remove("safe");
    btn.title = "Klik untuk ganti mode berpikir (Normal / Pintar+ / Dewan 3 AI)";
  }
}

async function renderPromptsMenu() {
  const menu = $("prompts-menu");
  menu.innerHTML = `<div class="prompt-head"><span>⭐ Prompt Favorit</span><button type="button" id="btn-save-cur-prompt" class="copy-btn">+ Simpan Prompt Saat Ini</button></div>`;
  try {
    const res = await fetch("/api/prompts");
    const data = await res.json();
    for (const item of data.prompts || []) {
      const row = document.createElement("div");
      row.className = "prompt-row";
      row.innerHTML = `<span>${escapeHtml(item.title)}</span><button type="button" class="sess-act-btn" title="Hapus">🗑️</button>`;
      row.querySelector("span").addEventListener("click", () => {
        $("chat-input").value = item.prompt;
        menu.classList.add("hidden");
        $("chat-input").focus();
      });
      row.querySelector("button").addEventListener("click", async (e) => {
        e.stopPropagation();
        await fetch(`/api/prompts/${encodeURIComponent(item.id)}`, { method: "DELETE" });
        renderPromptsMenu();
      });
      menu.appendChild(row);
    }
  } catch (_) {}

  const saveBtn = $("btn-save-cur-prompt");
  if (saveBtn) {
    saveBtn.addEventListener("click", async () => {
      const curText = $("chat-input").value.trim() || prompt("Tulis isi prompt yang ingin disimpan:");
      if (!curText || !curText.trim()) return;
      const title = prompt("Nama singkat untuk prompt favorit ini:", curText.slice(0, 28));
      if (!title || !title.trim()) return;
      await fetch("/api/prompts", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ title: title.trim(), prompt: curText.trim() })
      });
      renderPromptsMenu();
    });
  }
}

let cachedVoices = [];
if ("speechSynthesis" in window) {
  const loadV = () => { cachedVoices = window.speechSynthesis.getVoices() || []; };
  loadV();
  window.speechSynthesis.onvoiceschanged = loadV;
}

function pickBestNaturalVoice(langCode) {
  const voices = cachedVoices.length ? cachedVoices : (window.speechSynthesis.getVoices() || []);
  const prefix = langCode.slice(0, 2).toLowerCase();
  const sameLang = voices.filter((v) => (v.lang || "").toLowerCase().startsWith(prefix));
  if (!sameLang.length) return null;
  // Prefer Microsoft Neural Online voices (Gadis / Ardi / Aria / Jenny) & Google voices over robotic SAPI5
  const scored = sameLang
    .map((v) => {
      const n = (v.name || "").toLowerCase();
      let score = 0;
      if (n.includes("natural") || n.includes("neural")) score += 50;
      if (n.includes("online")) score += 30;
      if (n.includes("gadis") || n.includes("aria") || n.includes("jenny")) score += 25;
      if (n.includes("ardi") || n.includes("guy")) score += 20;
      if (n.includes("google")) score += 22;
      if (n.includes("andika") || n.includes("david") || n.includes("zira")) score -= 15;
      return { v, score };
    })
    .sort((a, b) => b.score - a.score);
  return scored[0]?.v || sameLang[0];
}

function cleanSpeechText(text) {
  return String(text || "")
    .replace(/```[\s\S]*?```/g, " (blok kode) ")
    .replace(/!\[[^\]]*\]\([^)]+\)/g, " ")
    .replace(/https?:\/\/\S+/g, " ")
    .replace(/[\u{1F300}-\u{1FAFF}\u{2600}-\u{27BF}]/gu, " ")
    .replace(/[#*_`>|~]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

function speakText(text, btn) {
  if (!("speechSynthesis" in window)) {
    alert("Browser ini belum mendukung Text-to-Speech.");
    return;
  }
  if (window.speechSynthesis.speaking) {
    window.speechSynthesis.cancel();
    btn.textContent = "🔊 Bacakan";
    return;
  }
  const clean = cleanSpeechText(text).slice(0, 1400);
  if (!clean) return;
  const lang = currentLang === "en" ? "en-US" : "id-ID";
  const utter = new SpeechSynthesisUtterance(clean);
  utter.lang = lang;
  const bestVoice = pickBestNaturalVoice(lang);
  if (bestVoice) utter.voice = bestVoice;
  utter.rate = 1.04;
  utter.pitch = 1.0;
  utter.onstart = () => (btn.textContent = "⏹ Stop Suara");
  utter.onend = () => (btn.textContent = "🔊 Bacakan");
  utter.onerror = () => (btn.textContent = "🔊 Bacakan");
  window.speechSynthesis.speak(utter);
}

function applyTheme(theme) {
  const btn = $("btn-theme");
  if (theme === "light") {
    document.documentElement.setAttribute("data-theme", "light");
    if (btn) btn.innerHTML = `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41"/></svg>`;
  } else {
    document.documentElement.removeAttribute("data-theme");
    if (btn) btn.innerHTML = `<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>`;
  }
}

function applyLang(lang) {
  $("btn-lang").textContent = lang.toUpperCase();
  const isEn = lang === "en";
  $("btn-new-conv").textContent = isEn ? "+ New Conversation" : "+ Percakapan Baru";
  $("chat-input").placeholder = isEn
    ? "Ask anything... (Enter to send, drop files/images here)"
    : "Ketik pesan apa saja... (Enter untuk kirim, seret file/gambar ke sini)";
  const heroH1 = document.querySelector("#welcome-hero h1");
  if (heroH1) heroH1.textContent = isEn ? "How can I help today?" : "Ada yang bisa dibantu?";
}

function setBusy(isBusy) {
  $("btn-send").classList.toggle("hidden", isBusy);
  $("btn-stop").classList.toggle("hidden", !isBusy);
  $("btn-send").disabled = isBusy;
  if (isBusy) showThinking();
  else hideThinking();
}

async function checkAppUpdate() {
  try {
    const res = await fetch("/api/update-check");
    if (!res.ok) return;
    const info = await res.json();
    const pill = $("btn-update-pill");
    if (!pill || !info.has_update) return;
    pill.textContent = `✨ Update v${info.latest_version}`;
    pill.classList.remove("hidden");
    pill.onclick = async () => {
      if (!info.download_url) {
        window.open(info.release_url, "_blank");
        return;
      }
      const prev = pill.textContent;
      pill.textContent = "⏳ Mengunduh...";
      pill.disabled = true;
      try {
        const r = await fetch("/api/update-install", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ download_url: info.download_url })
        });
        if (!r.ok) throw new Error(await r.text());
        pill.textContent = "✓ Installer dibuka!";
      } catch (err) {
        pill.textContent = prev;
        pill.disabled = false;
        alert(`Gagal mengunduh update: ${err.message}`);
      }
    };
  } catch (_) {}
}

async function captureScreenAttachment() {
  const btn = $("btn-screenshot");
  if (!btn) return;
  const prev = btn.textContent;
  btn.textContent = "⏳";
  btn.disabled = true;
  try {
    const res = await fetch("/api/screenshot", { method: "POST" });
    if (!res.ok) throw new Error(await res.text());
    const data = await res.json();
    pendingAttachments.push({
      name: data.name || "screenshot_desktop.jpg",
      kind: "image",
      content: data.data_url
    });
    renderAttachments();
    if ($("role-picker")) $("role-picker").value = "vision";
    $("chat-input").focus();
  } catch (err) {
    appendChat("system", `Gagal mengambil screenshot: ${err.message}`);
  } finally {
    btn.textContent = prev;
    btn.disabled = false;
  }
}

function handleFilesAdded(fileList) {
  for (const file of Array.from(fileList || [])) {
    const reader = new FileReader();
    const lower = file.name.toLowerCase();
    const isImage = file.type.startsWith("image/");
    const isBinaryDoc =
      lower.endsWith(".pdf") ||
      lower.endsWith(".docx") ||
      lower.endsWith(".xlsx") ||
      lower.endsWith(".pptx");

    reader.onload = async () => {
      const raw = String(reader.result || "");
      if (isImage) {
        pendingAttachments.push({
          name: file.name,
          kind: "image",
          content: raw
        });
        renderAttachments();
        if ($("role-picker")) $("role-picker").value = "vision";
        // Silently run local Windows OCR in background so even text-only free models can read receipts/screenshots!
        fetch("/api/extract-doc", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ name: file.name, data_base64: raw })
        })
          .then((r) => (r.ok ? r.json() : null))
          .then((d) => {
            if (d && d.text && d.text.trim().length >= 4) {
              pendingAttachments.push({
                name: `${file.name} (OCR ${d.chars} teks)`,
                kind: "doc",
                content: `[Hasil OCR Lokal dari ${file.name}]\n${d.text}`
              });
              renderAttachments();
            }
          })
          .catch(() => {});
      } else if (isBinaryDoc) {
        const idx = pendingAttachments.length;
        pendingAttachments.push({
          name: `${file.name} (membaca...)`,
          kind: "doc",
          content: ""
        });
        renderAttachments();
        try {
          const res = await fetch("/api/extract-doc", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ name: file.name, data_base64: raw })
          });
          if (!res.ok) throw new Error(await res.text());
          const data = await res.json();
          pendingAttachments[idx] = {
            name: `${file.name} (${data.chars} teks)`,
            kind: "doc",
            content: data.text
          };
        } catch (err) {
          pendingAttachments.splice(idx, 1);
          appendChat("system", `Gagal membaca ${file.name}: ${err.message}`);
        }
        renderAttachments();
      } else {
        pendingAttachments.push({
          name: file.name,
          kind: "text",
          content: raw.slice(0, 18000)
        });
        renderAttachments();
      }
    };

    if (isImage || isBinaryDoc) reader.readAsDataURL(file);
    else reader.readAsText(file);
  }
  $("file-attach-input").value = "";
}

function renderAttachments() {
  const bar = $("attachment-bar");
  bar.innerHTML = "";
  pendingAttachments.forEach((att, idx) => {
    const chip = document.createElement("span");
    chip.className = "att-chip";
    chip.innerHTML = `${att.kind === "image" ? "🖼️" : "📄"} ${escapeHtml(att.name)} <button type="button" title="Hapus">×</button>`;
    chip.querySelector("button").addEventListener("click", () => {
      pendingAttachments.splice(idx, 1);
      renderAttachments();
    });
    bar.appendChild(chip);
  });
}

function toggleVoiceInput() {
  const SR = window.SpeechRecognition || window.webkitSpeechRecognition;
  if (!SR) {
    appendChat("system", "Browser ini belum mendukung Voice Input (gunakan Chrome/Edge).");
    return;
  }
  if (speechRecognizer) {
    speechRecognizer.stop();
    speechRecognizer = null;
    $("btn-voice").classList.remove("recording");
    return;
  }
  const rec = new SR();
  rec.lang = "id-ID";
  rec.interimResults = false;
  rec.onstart = () => $("btn-voice").classList.add("recording");
  rec.onresult = (ev) => {
    const transcript = ev.results?.[0]?.[0]?.transcript || "";
    if (transcript) {
      $("chat-input").value = ($("chat-input").value + " " + transcript).trim();
      $("chat-input").focus();
    }
  };
  rec.onend = () => {
    $("btn-voice").classList.remove("recording");
    speechRecognizer = null;
  };
  rec.onerror = () => {
    $("btn-voice").classList.remove("recording");
    speechRecognizer = null;
  };
  speechRecognizer = rec;
  rec.start();
}

function showThinking() {
  hideThinking();
  const el = document.createElement("div");
  el.id = "thinking-indicator";
  el.className = "thinking-msg";
  el.innerHTML = `<span class="dot-pulse"></span><span>AI sedang berpikir & memproses...</span>`;
  $("chat-messages").appendChild(el);
  $("chat-messages").scrollTop = $("chat-messages").scrollHeight;
}

function hideThinking() {
  const el = $("thinking-indicator");
  if (el) el.remove();
}

function escapeHtml(str) {
  return String(str || "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}

function renderMarkdown(rawText) {
  const parts = String(rawText || "").split(/```(\w*)\n?([\s\S]*?)```/g);
  let html = "";
  for (let i = 0; i < parts.length; i += 3) {
    const prose = parts[i] || "";
    if (prose) {
      let safe = escapeHtml(prose);
      // Render Markdown images ![alt](https://... or data:image/png;base64,...) with 1-click Download button
      safe = safe.replace(
        /!\[([^\]]*)\]\(((?:https?:\/\/|data:image\/(?:png|jpeg|webp);base64,)[^\s)]+)\)/g,
        '<div class="gen-img-wrap"><img src="$2" alt="$1" class="gen-img" loading="lazy" /><a href="$2" target="_blank" download="omni-gambar.png" class="copy-btn">💾 Download Gambar</a></div>'
      );
      safe = safe.replace(/^### (.+)$/gm, "<h3>$1</h3>");
      safe = safe.replace(/^## (.+)$/gm, "<h2>$1</h2>");
      safe = safe.replace(/^# (.+)$/gm, "<h1>$1</h1>");
      safe = safe.replace(/\*\*(.+?)\*\*/g, "<strong>$1</strong>");
      safe = safe.replace(/`([^`]+)`/g, '<code class="inline-code">$1</code>');
      safe = safe.replace(/\n\n+/g, "</p><p>");
      safe = safe.replace(/\n/g, "<br/>");
      html += `<p>${safe}</p>`;
    }
    if (i + 2 < parts.length) {
      const lang = escapeHtml(parts[i + 1] || "code");
      const code = escapeHtml(parts[i + 2] || "");
      html += `<div class="code-block"><div class="code-head"><span>${lang}</span><button type="button" class="copy-btn">Copy</button></div><pre><code>${code}</code></pre></div>`;
    }
  }
  return html;
}

function appendChat(role, text, meta = "", animate = false) {
  const hero = $("welcome-hero");
  if (hero) hero.remove();
  const el = document.createElement("div");
  el.className = `msg ${role}`;
  if (meta) {
    const m = document.createElement("div");
    m.className = "msg-meta";
    m.textContent = meta;
    el.appendChild(m);
  }
  const body = document.createElement("div");
  if (role === "assistant") {
    body.className = "md-body";
    const renderFinal = () => {
      body.innerHTML = renderMarkdown(text);
      body.querySelectorAll(".copy-btn").forEach((btn) => {
        btn.addEventListener("click", () => {
          const code = btn.closest(".code-block")?.querySelector("code")?.textContent || "";
          navigator.clipboard?.writeText(code);
          btn.textContent = "Copied!";
          setTimeout(() => (btn.textContent = "Copy"), 1500);
        });
      });
      if (!el.querySelector(".msg-actions")) {
        attachAssistantActions(el, text, meta);
      }
      $("chat-messages").scrollTop = $("chat-messages").scrollHeight;
    };

    if (animate && text.length > 0 && text.length < 3500) {
      let idx = 0;
      const step = Math.max(8, Math.ceil(text.length / 35));
      const timer = setInterval(() => {
        if (cancelledCurrentTurn || idx >= text.length) {
          clearInterval(timer);
          renderFinal();
          return;
        }
        idx += step;
        body.textContent = text.slice(0, idx);
        $("chat-messages").scrollTop = $("chat-messages").scrollHeight;
      }, 18);
    } else {
      renderFinal();
    }
  } else {
    body.textContent = text;
  }
  el.appendChild(body);
  if (role === "user") {
    const actions = document.createElement("div");
    actions.className = "msg-actions";
    const editBtn = document.createElement("button");
    editBtn.type = "button";
    editBtn.className = "msg-act-btn";
    editBtn.textContent = "✏️ Edit";
    editBtn.onclick = () => {
      $("chat-input").value = text;
      $("chat-input").focus();
    };
    actions.appendChild(editBtn);
    el.appendChild(actions);
  }
  $("chat-messages").appendChild(el);
  $("chat-messages").scrollTop = $("chat-messages").scrollHeight;
}

async function loadHealth() {
  try {
    const res = await fetch("/health");
    const data = await res.json();
    $("status-dot").textContent = `● Online (${data.providers.length} endpoints)`;
    $("status-dot").className = "status-pill online";
  } catch (_) {
    $("status-dot").textContent = "● Offline";
    $("status-dot").className = "status-pill offline";
  }
}

async function loadModels() {
  const picker = $("model-picker");
  const current = picker.value;
  try {
    const res = await fetch("/api/models");
    const data = await res.json();
    const models = data.models || [];
    const combos = data.combos || [];
    const onlineCount = data.online_count || models.length;

    picker.innerHTML = "";
    const autoOpt = document.createElement("option");
    autoOpt.value = "";
    autoOpt.textContent = onlineCount > 0
      ? `✦ Auto Combo — Semua Tugas (${onlineCount} AI aktif)`
      : "⚠ Belum ada AI aktif — klik + Endpoint";
    picker.appendChild(autoOpt);

    if (onlineCount > 0 && combos.length) {
      const grpCombo = document.createElement("optgroup");
      grpCombo.label = "⚡ Smart Auto Combos (Failover Otomatis)";
      for (const c of combos) {
        const opt = document.createElement("option");
        opt.value = c.id;
        opt.textContent = c.label;
        grpCombo.appendChild(opt);
      }
      picker.appendChild(grpCombo);
    }

    if (models.length) {
      const grpOnline = document.createElement("optgroup");
      grpOnline.label = `● AI Aktif Online (${models.length})`;
      for (const m of models) {
        const opt = document.createElement("option");
        opt.value = m.spec;
        opt.textContent = m.latency_ms != null
          ? `● ${m.provider} / ${m.model} (${m.latency_ms}ms)`
          : `● ${m.provider} / ${m.model}`;
        grpOnline.appendChild(opt);
      }
      picker.appendChild(grpOnline);
    }

    if (current) picker.value = current;
  } catch (_) {}
}

async function loadProjects() {
  const box = $("project-list");
  try {
    const res = await fetch("/api/workspace");
    const data = await res.json();
    const current = data.current || "";
    const folders = data.folders || [];
    box.innerHTML = "";
    for (const f of folders) {
      const parts = f.replace(/\\/g, "/").split("/").filter(Boolean);
      const shortName = parts[parts.length - 1] || f;
      const item = document.createElement("div");
      item.className = `file-item${f === current ? " selected" : ""}`;
      item.title = f;
      item.textContent = `📁 ${shortName}`;
      item.addEventListener("click", async () => {
        await fetch("/api/workspace", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ path: f })
        });
        loadProjects();
        loadSessions();
      });
      box.appendChild(item);
    }
  } catch (err) {
    box.textContent = `Error: ${err.message}`;
  }
}

function appendToolTrace(trace) {
  if (!Array.isArray(trace) || !trace.length) return;
  const det = document.createElement("details");
  det.className = "tool-trace";
  const summary = document.createElement("summary");
  summary.textContent = `⚡ ${trace.length} aktivitas tool dijalankan (${trace.map((t) => t.tool).join(", ")}) ›`;
  det.appendChild(summary);
  for (const t of trace) {
    const item = document.createElement("div");
    item.className = "trace-item";
    item.innerHTML = `<strong>${escapeHtml(t.tool)}</strong><pre></pre>`;
    item.querySelector("pre").textContent = t.preview || "";
    det.appendChild(item);
  }
  $("chat-messages").appendChild(det);
}

function bindSlashAndSearch() {
  const input = $("chat-input");
  const menu = $("slash-menu");
  const search = $("session-search");

  if (search) {
    search.addEventListener("input", () => renderSessionsList());
  }

  document.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
      e.preventDefault();
      $("sidebar").classList.remove("collapsed");
      search?.focus();
    }
  });

  if (input && menu) {
    input.addEventListener("input", () => {
      const val = input.value;
      if (!val.startsWith("/") || val.includes(" ")) {
        menu.classList.add("hidden");
        return;
      }
      const q = val.toLowerCase();
      const matches = SLASH_COMMANDS.filter((c) => c.cmd.startsWith(q));
      if (!matches.length) {
        menu.classList.add("hidden");
        return;
      }
      menu.innerHTML = "";
      for (const item of matches) {
        const div = document.createElement("div");
        div.className = "slash-item";
        div.innerHTML = `<code>${item.cmd}</code><span>${item.desc}</span>`;
        div.addEventListener("click", () => {
          menu.classList.add("hidden");
          if (item.action === "dream") {
            input.value = "";
            $("btn-dream").click();
          } else if (item.action === "new") {
            input.value = "";
            $("btn-new-conv").click();
          } else {
            input.value = item.prompt;
            input.focus();
          }
        });
        menu.appendChild(div);
      }
      menu.classList.remove("hidden");
    });

    input.addEventListener("keydown", (e) => {
      if (e.key === "Escape") menu.classList.add("hidden");
    });
  }
}

async function loadSessions() {
  const box = $("session-list");
  try {
    const res = await fetch("/api/sessions");
    const data = await res.json();
    activeSessionIdCache = data.active_session_id || "";
    cachedSessions = data.sessions || [];
    renderSessionsList();
  } catch (err) {
    box.textContent = `Error: ${err.message}`;
  }
}

function renderSessionsList() {
  const box = $("session-list");
  const q = ($("session-search")?.value || "").trim().toLowerCase();
  const pinned = getPinnedSet();

  const filtered = cachedSessions
    .filter((s) => !q || (s.title || "").toLowerCase().includes(q))
    .sort((a, b) => Number(pinned.has(b.id)) - Number(pinned.has(a.id)));

  if (!filtered.length) {
    box.textContent = q ? "Tidak ada chat cocok." : "Belum ada riwayat chat.";
    return;
  }

  box.innerHTML = "";
  for (const s of filtered) {
    const isPinned = pinned.has(s.id);
    const row = document.createElement("div");
    row.className = `session-row${s.id === activeSessionIdCache ? " selected" : ""}`;
    row.innerHTML = `<span class="session-title" title="${escapeHtml(s.title)}">${isPinned ? "📌" : "💬"} ${escapeHtml(s.title)}</span>
      <span class="session-actions">
        <button type="button" class="sess-act-btn act-pin" title="${isPinned ? "Lepas Pin" : "Sematkan (Pin)"}">📌</button>
        <button type="button" class="sess-act-btn act-rename" title="Ganti Nama">✏️</button>
        <button type="button" class="sess-act-btn act-export" title="Export Markdown (.md)">⬇️</button>
        <button type="button" class="sess-act-btn act-del" title="Hapus">🗑️</button>
      </span>`;

    row.querySelector(".session-title").addEventListener("click", () => openSessionHistory(s.id, s.title, row));
    row.querySelector(".act-pin").addEventListener("click", (e) => {
      e.stopPropagation();
      togglePinSession(s.id);
    });

    row.querySelector(".act-rename").addEventListener("click", async (e) => {
      e.stopPropagation();
      const nextTitle = prompt("Nama baru untuk percakapan ini:", s.title);
      if (!nextTitle || !nextTitle.trim()) return;
      await fetch(`/api/sessions/${encodeURIComponent(s.id)}/rename`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ title: nextTitle.trim() })
      });
      loadSessions();
    });

    row.querySelector(".act-export").addEventListener("click", async (e) => {
      e.stopPropagation();
      const r = await fetch(`/api/sessions/${encodeURIComponent(s.id)}`);
      const d = await r.json();
      const md = [`# ${s.title}\n`]
        .concat((d.messages || []).map((m) => `### ${m.role.toUpperCase()}\n\n${m.content}\n`))
        .join("\n---\n\n");
      const blob = new Blob([md], { type: "text/markdown;charset=utf-8" });
      const a = document.createElement("a");
      a.href = URL.createObjectURL(blob);
      a.download = `${s.title.replace(/[^a-zA-Z0-9_-]+/g, "_").slice(0, 40) || "chat"}.md`;
      a.click();
    });

    row.querySelector(".act-del").addEventListener("click", async (e) => {
      e.stopPropagation();
      if (!confirm(`Hapus riwayat "${s.title}"?`)) return;
      await fetch(`/api/sessions/${encodeURIComponent(s.id)}`, { method: "DELETE" });
      loadSessions();
    });

    box.appendChild(row);
  }
}

async function openSessionHistory(sessionId, title, el) {
  document.querySelectorAll("#session-list .file-item").forEach((i) => i.classList.remove("selected"));
  el.classList.add("selected");
  switchView("chat", title);
  try {
    const res = await fetch(`/api/sessions/${encodeURIComponent(sessionId)}`);
    const data = await res.json();
    $("chat-messages").innerHTML = "";
    const msgs = data.messages || [];
    if (!msgs.length) {
      appendChat("system", "Belum ada pesan di percakapan ini.");
    } else {
      for (const m of msgs) {
        appendChat(m.role, m.content);
      }
    }
  } catch (err) {
    appendChat("system", `Gagal membuka riwayat chat: ${err.message}`);
  }
}

async function loadEndpoints() {
  const list = $("endpoints-list");
  try {
    const res = await fetch("/api/providers");
    const data = await res.json();
    const providers = data.providers || {};
    const roles = data.roles || {};
    list.innerHTML = "";

    for (const name of Object.keys(providers).sort()) {
      const p = providers[name];
      const row = document.createElement("div");
      row.className = "ep-row";
      row.innerHTML = `<div><strong>${escapeHtml(name)}</strong> — ${escapeHtml(p.base_url || "")}</div><div>tools: ${escapeHtml(String(p.native_tools))}</div>`;
      list.appendChild(row);
    }

    for (const [role, chain] of Object.entries(roles)) {
      const row = document.createElement("div");
      row.className = "ep-row";
      row.innerHTML = `<div><strong>role:${escapeHtml(role)}</strong></div><div>${escapeHtml((chain || []).join(" → "))}</div>`;
      list.appendChild(row);
    }
  } catch (err) {
    list.textContent = `Error: ${err.message}`;
  }
}

async function loadArtifacts() {
  const box = $("artifacts-list");
  try {
    const res = await fetch("/api/artifacts");
    const data = await res.json();
    const list = data.artifacts || [];
    if (!list.length) {
      box.textContent = "Belum ada artifact di sesi ini.";
      return;
    }
    box.innerHTML = "";
    for (const art of list) {
      const card = document.createElement("div");
      card.className = "card";
      card.style.marginBottom = "10px";
      card.innerHTML = `<h3>${escapeHtml(art.name || "")}</h3><pre class="code-view" style="max-height:220px"></pre>`;
      card.querySelector("pre").textContent = art.content || "";
      box.appendChild(card);
    }
  } catch (err) {
    box.textContent = `Error: ${err.message}`;
  }
}

async function loadMemory() {
  const grid = $("memory-grid");
  try {
    const res = await fetch("/api/memory");
    const data = await res.json();
    grid.innerHTML = "";
    for (const [title, content] of [
      ["SOUL.md", data.soul],
      ["USER.md", data.user],
      ["MEMORY.md", data.memory]
    ]) {
      const card = document.createElement("div");
      card.className = "card stack";
      card.innerHTML = `<h3>${title}</h3><textarea rows="9" style="font-family:var(--mono);font-size:12px"></textarea><div style="display:flex;justify-content:space-between;align-items:center"><span class="feedback"></span><button type="button" class="btn-primary">Simpan</button></div>`;
      const ta = card.querySelector("textarea");
      const fb = card.querySelector(".feedback");
      ta.value = content || "";
      card.querySelector("button").addEventListener("click", async () => {
        fb.textContent = "Menyimpan...";
        try {
          const r = await fetch("/api/memory", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ file: title, content: ta.value })
          });
          if (!r.ok) throw new Error(await r.text());
          fb.textContent = "Tersimpan!";
        } catch (e) {
          fb.textContent = `Error: ${e.message}`;
        }
      });
      grid.appendChild(card);
    }
  } catch (err) {
    grid.textContent = `Error: ${err.message}`;
  }
}

async function loadJobs() {
  const list = $("jobs-list");
  try {
    const res = await fetch("/api/jobs");
    const data = await res.json();
    const jobs = data.jobs || [];
    if (!jobs.length) {
      list.textContent = "Belum ada jadwal otomatis.";
      return;
    }
    list.innerHTML = "";
    for (const j of jobs) {
      const row = document.createElement("div");
      row.className = "ep-row";
      row.innerHTML = `<div><strong>${escapeHtml(j.name || "")}</strong> (tiap ${Number(j.interval_secs) || 0}s)</div><div>runs: ${Number(j.run_count) || 0}</div>`;
      list.appendChild(row);
    }
  } catch (err) {
    list.textContent = `Error: ${err.message}`;
  }
}

async function loadPlugins() {
  const mcpList = $("mcp-list");
  const skillsList = $("skills-list");
  try {
    const [r1, r2] = await Promise.all([fetch("/api/mcp"), fetch("/api/skills")]);
    const d1 = await r1.json();
    const d2 = await r2.json();

    const servers = d1.mcp_servers || {};
    const names = Object.keys(servers).sort();
    if (!names.length) {
      mcpList.textContent = "Belum ada MCP plugin terpasang.";
    } else {
      mcpList.innerHTML = "";
      for (const n of names) {
        const s = servers[n];
        const row = document.createElement("div");
        row.className = "ep-row";
        row.innerHTML = `<div><strong>${escapeHtml(n)}</strong> — ${escapeHtml(s.command)} ${escapeHtml((s.args || []).join(" "))}</div><div>${s.enabled ? "ON" : "OFF"}</div>`;
        mcpList.appendChild(row);
      }
    }

    const skills = d2.skills || [];
    if (!skills.length) {
      skillsList.textContent = "Belum ada skill tersimpan.";
    } else {
      skillsList.innerHTML = "";
      for (const sk of skills) {
        const row = document.createElement("div");
        row.className = "ep-row";
        row.innerHTML = `<div><strong>${escapeHtml(sk.name)}</strong></div><div>saved</div>`;
        skillsList.appendChild(row);
      }
    }
  } catch (err) {
    mcpList.textContent = `Error: ${err.message}`;
  }
}

async function loadNodes() {
  const list = $("nodes-list");
  try {
    const res = await fetch("/api/nodes");
    const data = await res.json();
    const nodes = data.nodes || [];
    if (!nodes.length) {
      list.textContent = "Belum ada perangkat terhubung.";
      return;
    }
    list.innerHTML = "";
    for (const n of nodes) {
      const row = document.createElement("div");
      row.className = "ep-row";
      row.innerHTML = `<div><strong>${escapeHtml(n.name || "")}</strong></div><div>${escapeHtml(n.pairing_token || "")}</div>`;
      list.appendChild(row);
    }
  } catch (err) {
    list.textContent = `Error: ${err.message}`;
  }
}

function bindForms() {
  $("chat-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) {
      e.preventDefault();
      $("chat-form").requestSubmit();
    }
  });

  $("chat-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const prompt = $("chat-input").value.trim();
    if (!prompt) return;
    lastUserPrompt = prompt;
    $("chat-input").value = "";
    appendChat("user", prompt);
    $("btn-send").disabled = true;

    const selectedVal = $("model-picker").value;
    let roleToUse = $("role-picker").value;
    let explicitModel = null;
    if (selectedVal.startsWith("combo:")) {
      roleToUse = selectedVal.slice("combo:".length);
      $("role-picker").value = roleToUse;
    } else if (selectedVal) {
      explicitModel = selectedVal;
    }

    const attachmentsToSend = [...pendingAttachments];
    pendingAttachments = [];
    renderAttachments();

    const payload = {
      prompt,
      role: roleToUse,
      model: explicitModel,
      safe_mode: safeMode,
      deep_think: smartMode === "deep",
      council_mode: smartMode === "council",
      attachments: attachmentsToSend
    };

    cancelledCurrentTurn = false;
    setBusy(true);

    // Real-time SSE Streaming (kata-per-kata) with instant AbortController Stop support
    activeAbortController = new AbortController();
    let streamBubble = null;
    let streamBodyEl = null;
    let streamMetaEl = null;
    let accumulated = "";

    const ensureStreamBubble = () => {
      if (streamBubble) return;
      hideThinking();
      const box = $("chat-messages");
      const hero = $("welcome-hero");
      if (hero) hero.style.display = "none";
      streamBubble = document.createElement("div");
      streamBubble.className = "msg assistant";
      streamMetaEl = document.createElement("div");
      streamMetaEl.className = "meta";
      streamMetaEl.textContent = "✦ Sedang mengalirkan jawaban...";
      streamBodyEl = document.createElement("div");
      streamBodyEl.className = "msg-body";
      streamBubble.appendChild(streamMetaEl);
      streamBubble.appendChild(streamBodyEl);
      box.appendChild(streamBubble);
    };

    try {
      const res = await fetch("/api/chat/stream", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
        signal: activeAbortController.signal
      });
      if (!res.ok || !res.body) {
        setBusy(false);
        appendChat("system", friendlyError(await res.text()));
        return;
      }

      const reader = res.body.getReader();
      const decoder = new TextDecoder("utf-8");
      let buf = "";
      let currentEvent = "message";

      while (true) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += decoder.decode(value, { stream: true });
        const lines = buf.split("\n");
        buf = lines.pop() || "";

        for (const rawLine of lines) {
          const line = rawLine.trimEnd();
          if (line.startsWith("event:")) {
            currentEvent = line.slice(6).trim();
          } else if (line.startsWith("data:")) {
            const jsonStr = line.slice(5).trim();
            if (!jsonStr) continue;
            let ev = null;
            try { ev = JSON.parse(jsonStr); } catch (_) { continue; }

            if (currentEvent === "status" && ev.text) {
              const tEl = document.querySelector("#thinking-row .thinking-text");
              if (tEl) tEl.textContent = ev.text;
            } else if (currentEvent === "delta" && ev.text) {
              ensureStreamBubble();
              accumulated += ev.text;
              if (!window.__omniStreamRaf) {
                window.__omniStreamRaf = requestAnimationFrame(() => {
                  window.__omniStreamRaf = null;
                  if (streamBodyEl) {
                    streamBodyEl.innerHTML = renderMarkdown(accumulated);
                    const box = $("chat-messages");
                    if (box) box.scrollTop = box.scrollHeight;
                  }
                });
              }
            } else if (currentEvent === "done") {
              if (window.__omniStreamRaf) {
                cancelAnimationFrame(window.__omniStreamRaf);
                window.__omniStreamRaf = null;
              }
              setBusy(false);
              if (ev.tool_trace && ev.tool_trace.length) {
                appendToolTrace(ev.tool_trace);
              }
              if (streamBubble) {
                const metaLabel = `${ev.provider}/${ev.model}${ev.tool_steps ? ` • ${ev.tool_steps} tool step(s)` : ""}`;
                streamMetaEl.textContent = metaLabel;
                streamBodyEl.innerHTML = renderMarkdown(ev.reply || accumulated);
                attachAssistantActions(streamBubble, ev.reply || accumulated, `${ev.provider}/${ev.model}`);
              } else {
                appendChat(
                  "assistant",
                  ev.reply || accumulated,
                  `${ev.provider}/${ev.model}${ev.tool_steps ? ` • ${ev.tool_steps} tool step(s)` : ""}`,
                  true
                );
              }
              if (handsFreeVoice && (ev.reply || accumulated)) {
                speakHandsFree(ev.reply || accumulated);
              }
              loadSessions();
              loadArtifacts();
              if (localStorage.getItem("omni_gdrive_autosync") === "1") {
                syncToGDrive(true);
              }
            } else if (currentEvent === "error") {
              setBusy(false);
              appendChat("system", friendlyError(ev.message || "Terjadi kesalahan."));
            }
          }
        }
      }
      setBusy(false);
    } catch (err) {
      setBusy(false);
      if (err.name !== "AbortError") {
        appendChat("system", friendlyError(err.message));
      } else if (streamBubble && streamMetaEl) {
        streamMetaEl.textContent += " (dihentikan)";
      }
    } finally {
      activeAbortController = null;
    }
  });

  $("term-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const command = $("term-input").value.trim();
    if (!command) return;
    $("term-input").value = "";
    const out = $("term-output");
    out.textContent += `\n$ ${command}\n`;
    try {
      const res = await fetch("/api/exec", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ command })
      });
      const data = await res.json();
      out.textContent += `${data.stdout || ""}${data.stderr || ""}\n[exit ${data.exit_code}]\n`;
    } catch (err) {
      out.textContent += `ERROR: ${err.message}\n`;
    }
    out.scrollTop = out.scrollHeight;
  });

  $("swarm-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const goal = $("swarm-goal").value.trim();
    const tasks = $("swarm-tasks").value.split("\n").map((s) => s.trim()).filter(Boolean);
    const worktrees = $("swarm-worktrees").checked;
    if (!goal || !tasks.length) return;

    $("btn-launch-swarm").disabled = true;
    $("swarm-results").innerHTML = `<div class="card">Menjalankan ${tasks.length} worker paralel...</div>`;
    try {
      const res = await fetch("/api/swarm", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ goal, tasks, worktrees })
      });
      const data = await res.json();
      $("swarm-results").innerHTML = "";
      for (const r of data.reports || []) {
        const card = document.createElement("div");
        card.className = "card";
        card.innerHTML = `<h3>${r.worker_id}${r.branch ? ` (${r.branch})` : ""}</h3><div class="msg-meta">${r.task}</div><pre class="code-view" style="max-height:220px"></pre>`;
        card.querySelector("pre").textContent = r.error ? `ERROR: ${r.error}` : r.reply;
        $("swarm-results").appendChild(card);
      }
    } catch (err) {
      $("swarm-results").innerHTML = `<div class="card">Error: ${err.message}</div>`;
    } finally {
      $("btn-launch-swarm").disabled = false;
    }
  });

  $("endpoint-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    $("ep-feedback").textContent = "Menyimpan...";
    try {
      const res = await fetch("/api/providers", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: $("ep-name").value.trim(),
          base_url: $("ep-url").value.trim(),
          api_key: $("ep-key").value.trim() || "local",
          native_tools: $("ep-native").checked
        })
      });
      if (!res.ok) throw new Error(await res.text());
      $("ep-feedback").textContent = "Tersimpan! Daftar model di kotak chat sudah diperbarui.";
      await loadEndpoints();
      await loadModels();
      await loadHealth();
    } catch (err) {
      $("ep-feedback").textContent = `Error: ${err.message}`;
    }
  });

  $("role-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    $("role-feedback").textContent = "Menyimpan...";
    try {
      const candidates = $("role-candidates").value.split(",").map((s) => s.trim()).filter(Boolean);
      const res = await fetch("/api/roles", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ role: $("role-name").value, candidates })
      });
      if (!res.ok) throw new Error(await res.text());
      $("role-feedback").textContent = "Urutan role tersimpan!";
      loadEndpoints();
      loadModels();
    } catch (err) {
      $("role-feedback").textContent = `Error: ${err.message}`;
    }
  });

  $("job-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    $("job-feedback").textContent = "Menyimpan...";
    try {
      const res = await fetch("/api/jobs", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: $("job-name").value.trim(),
          interval_secs: Number($("job-interval").value) || 3600,
          prompt: $("job-prompt").value.trim(),
          role: "fast",
          enabled: true
        })
      });
      if (!res.ok) throw new Error(await res.text());
      $("job-feedback").textContent = "Jadwal tersimpan!";
      $("job-name").value = "";
      $("job-prompt").value = "";
      loadJobs();
    } catch (err) {
      $("job-feedback").textContent = `Error: ${err.message}`;
    }
  });

  $("node-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    $("node-feedback").textContent = "Membuat kode...";
    try {
      const res = await fetch("/api/nodes/pair", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ name: $("node-name").value.trim() })
      });
      if (!res.ok) throw new Error(await res.text());
      const data = await res.json();
      $("node-feedback").textContent = `Kode Pairing: ${data.node.pairing_token}`;
      $("node-name").value = "";
      loadNodes();
    } catch (err) {
      $("node-feedback").textContent = `Error: ${err.message}`;
    }
  });

  $("mcp-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    $("mcp-feedback").textContent = "Menyimpan...";
    try {
      const args = $("mcp-args").value.split(",").map((s) => s.trim()).filter(Boolean);
      const res = await fetch("/api/mcp", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: $("mcp-name").value.trim(),
          command: $("mcp-cmd").value.trim(),
          args
        })
      });
      if (!res.ok) throw new Error(await res.text());
      $("mcp-feedback").textContent = "MCP Plugin tersimpan! Restart daemon untuk mengaktifkan tool-nya.";
      $("mcp-name").value = "";
      $("mcp-cmd").value = "";
      $("mcp-args").value = "";
      loadPlugins();
    } catch (err) {
      $("mcp-feedback").textContent = `Error: ${err.message}`;
    }
  });

  $("skill-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    $("skill-feedback").textContent = "Menyimpan...";
    try {
      const res = await fetch("/api/skills", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: $("skill-name").value.trim(),
          content: $("skill-content").value.trim()
        })
      });
      if (!res.ok) throw new Error(await res.text());
      $("skill-feedback").textContent = "Skill tersimpan di ~/.omni-agent/skills/learned/!";
      $("skill-name").value = "";
      $("skill-content").value = "";
      loadPlugins();
    } catch (err) {
      $("skill-feedback").textContent = `Error: ${err.message}`;
    }
  });
}

init();

// ===== v1.3.0 Everyday Power Features (Export Word/PDF/CSV, Live HTML Preview, Clipboard, Retry, QR) =====

function downloadBlob(content, filename, mime) {
  const blob = new Blob([content], { type: mime });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

function exportWordDoc(markdownText) {
  const htmlBody = renderMarkdown(markdownText);
  const doc = `<!DOCTYPE html><html><head><meta charset="utf-8"><title>Omni Agent Document</title>
  <style>body{font-family:Calibri,Arial,sans-serif;line-height:1.6;color:#111;max-width:780px;margin:24px auto;}
  pre{background:#f4f4f6;padding:10px;border-radius:6px;font-family:Consolas,monospace;}
  table{border-collapse:collapse;width:100%;}th,td{border:1px solid #ccc;padding:6px 8px;text-align:left;}</style>
  </head><body>${htmlBody}</body></html>`;
  downloadBlob("\ufeff" + doc, "omni-agent-dokumen.doc", "application/msword;charset=utf-8");
}

function exportPrintPdf(markdownText) {
  const htmlBody = renderMarkdown(markdownText);
  const w = window.open("", "_blank", "width=860,height=700");
  if (!w) {
    exportWordDoc(markdownText);
    return;
  }
  w.document.write(`<!DOCTYPE html><html><head><meta charset="utf-8"><title>Omni Agent — PDF</title>
  <style>body{font-family:system-ui,-apple-system,Segoe UI,sans-serif;line-height:1.65;color:#111;max-width:760px;margin:32px auto;padding:0 16px;}
  pre{background:#f5f5f7;padding:12px;border-radius:8px;overflow:auto;}code{font-family:Consolas,monospace;font-size:13px;}
  @media print{button{display:none;}}</style></head>
  <body>${htmlBody}<script>setTimeout(()=>window.print(),250);</script></body></html>`);
  w.document.close();
}

function extractMarkdownTableCsv(text) {
  const lines = text.split("\n").map((l) => l.trim());
  const rows = [];
  for (const l of lines) {
    if (l.startsWith("|") && l.endsWith("|")) {
      const cells = l.slice(1, -1).split("|").map((c) => c.trim());
      if (cells.every((c) => /^:?-{2,}:?$/.test(c))) continue;
      rows.push(cells.map((c) => `"${c.replace(/"/g, '""')}"`).join(","));
    }
  }
  return rows.length >= 2 ? rows.join("\n") : null;
}

function extractPreviewHtml(text) {
  const htmlMatch = text.match(/```(?:html|htm|svg)\s*\n([\s\S]*?)```/i);
  if (htmlMatch && htmlMatch[1].trim().length > 20) return htmlMatch[1].trim();
  if (text.includes("<!DOCTYPE html>") || text.includes("<html")) {
    const start = text.indexOf("<!DOCTYPE html>") >= 0 ? text.indexOf("<!DOCTYPE html>") : text.indexOf("<html");
    const end = text.lastIndexOf("</html>");
    if (end > start) return text.slice(start, end + 7);
  }
  return null;
}

function openLivePreview(htmlCode) {
  lastPreviewHtml = htmlCode;
  const modal = $("preview-modal");
  const frame = $("preview-iframe");
  if (!modal || !frame) return;
  frame.srcdoc = htmlCode;
  modal.classList.remove("hidden");
}

function retryWithAnotherModel() {
  if (!lastUserPrompt) return;
  const picker = $("model-picker");
  if (picker && picker.options.length > 2) {
    const curIdx = picker.selectedIndex;
    let nextIdx = curIdx + 1;
    if (nextIdx >= picker.options.length) nextIdx = 1;
    picker.selectedIndex = nextIdx;
  }
  $("chat-input").value = lastUserPrompt;
  $("chat-form").requestSubmit();
}

function sendModelFeedback(spec, rating, btn) {
  if (!spec) return;
  fetch("/api/feedback", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ spec, rating })
  }).catch(() => {});
  if (rating > 0) {
    btn.textContent = "👍 Disukai!";
    btn.disabled = true;
  } else {
    btn.textContent = "👎 Dicatat";
    btn.disabled = true;
    retryWithAnotherModel();
  }
}

function attachAssistantActions(el, text, modelSpec = "") {
  if (el.querySelector(".msg-actions")) return;
  const actions = document.createElement("div");
  actions.className = "msg-actions";

  const addBtn = (label, onClick) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "msg-act-btn";
    b.textContent = label;
    b.addEventListener("click", () => onClick(b));
    actions.appendChild(b);
  };

  addBtn("🔊 Bacakan", (b) => speakText(text, b));
  addBtn("📋 Salin", (b) => {
    navigator.clipboard?.writeText(text);
    b.textContent = "✓ Tersalin";
    setTimeout(() => (b.textContent = "📋 Salin"), 1500);
  });
  addBtn("📄 Word", () => exportWordDoc(text));
  addBtn("🖨️ PDF", () => exportPrintPdf(text));

  const csvData = extractMarkdownTableCsv(text);
  if (csvData) {
    addBtn("📊 CSV", () => downloadBlob("\ufeff" + csvData, "omni-agent-tabel.csv", "text/csv;charset=utf-8"));
  }

  const previewHtml = extractPreviewHtml(text);
  if (previewHtml) {
    addBtn("▶ Preview Langsung", () => openLivePreview(previewHtml));
  }

  if (modelSpec) {
    addBtn("👍", (b) => sendModelFeedback(modelSpec, 1, b));
    addBtn("👎", (b) => sendModelFeedback(modelSpec, -1, b));
  }

  if (lastUserPrompt) {
    addBtn("↻ Coba Model Lain", retryWithAnotherModel);
  }

  el.appendChild(actions);
}

async function openClipboardAssistant() {
  const menu = $("clip-menu");
  if (!menu) return;
  if (!menu.classList.contains("hidden")) {
    menu.classList.add("hidden");
    return;
  }
  let clipText = "";
  try {
    clipText = (await navigator.clipboard.readText()) || "";
  } catch (_) {}
  if (!clipText.trim()) {
    clipText = prompt("Tempel teks yang ingin dibantu AI:") || "";
  }
  if (!clipText.trim()) return;

  const preview = clipText.trim().slice(0, 70).replace(/\s+/g, " ");
  const items = [
    { label: "🌐 Terjemahkan (ID ↔ EN)", prefix: "Terjemahkan teks berikut secara natural (jika Inggris ke Indonesia, jika Indonesia ke Inggris):\n\n" },
    { label: "📝 Ringkas Poin Penting", prefix: "Ringkas teks berikut menjadi poin-poin penting yang jelas dan singkat:\n\n" },
    { label: "✨ Perbaiki Bahasa & Ejaan", prefix: "Perbaiki tata bahasa, ejaan, dan alur kalimat berikut agar lebih rapi dan profesional:\n\n" },
    { label: "💬 Buat Balasan Sopan", prefix: "Buatkan balasan yang sopan, hangat, dan profesional untuk pesan berikut:\n\n" }
  ];

  menu.innerHTML = `<div class="prompt-head"><span>📋 Clipboard: "${escapeHtml(preview)}..."</span></div>`;
  for (const it of items) {
    const row = document.createElement("div");
    row.className = "slash-item";
    row.innerHTML = `<strong>${it.label}</strong>`;
    row.addEventListener("click", () => {
      menu.classList.add("hidden");
      $("chat-input").value = it.prefix + clipText;
      $("chat-form").requestSubmit();
    });
    menu.appendChild(row);
  }
  menu.classList.remove("hidden");
}

async function loadLanQr() {
  const box = $("qr-pairing-box");
  if (!box) return;
  try {
    const res = await fetch("/api/lan-info");
    if (!res.ok) return;
    const info = await res.json();
    const url = info.lan_url || `http://${info.ip}:${info.port}/`;
    const qrSrc = `https://api.qrserver.com/v1/create-qr-code/?size=160x160&data=${encodeURIComponent(url)}`;
    box.innerHTML = `
      <img src="${qrSrc}" alt="QR Code Wi-Fi Lokal" />
      <div>
        <div><strong>Scan pakai kamera HP Android / iPhone</strong></div>
        <div class="muted" style="margin:4px 0;">Pastikan HP & laptop di Wi-Fi yang sama:</div>
        <code>${escapeHtml(url)}</code>
        <div style="margin-top:6px;"><button type="button" id="btn-copy-lan" class="copy-btn">📋 Salin Link</button></div>
      </div>`;
    $("btn-copy-lan")?.addEventListener("click", () => {
      navigator.clipboard?.writeText(url);
      $("btn-copy-lan").textContent = "✓ Tersalin";
      setTimeout(() => ($("btn-copy-lan").textContent = "📋 Salin Link"), 1500);
    });
  } catch (_) {
    box.textContent = "Jalankan dengan mode LAN (--lan) untuk akses dari HP.";
  }
}

// ===== v1.4.0 Hands-Free Voice & 1-Click Brain Backup/Restore =====

function speakHandsFree(text) {
  if (!("speechSynthesis" in window)) return;
  try {
    window.speechSynthesis.cancel();
    const clean = cleanSpeechText(text).slice(0, 800);
    if (!clean) return;
    const lang = currentLang === "en" ? "en-US" : "id-ID";
    const u = new SpeechSynthesisUtterance(clean);
    u.lang = lang;
    const bestVoice = pickBestNaturalVoice(lang);
    if (bestVoice) u.voice = bestVoice;
    u.rate = 1.04;
    u.pitch = 1.0;
    u.onend = () => {
      if (handsFreeVoice) {
        setTimeout(() => {
          try { toggleVoiceInput(); } catch (_) {}
        }, 450);
      }
    };
    window.speechSynthesis.speak(u);
  } catch (_) {}
}

async function exportBrainBackup() {
  try {
    const res = await fetch("/api/backup");
    if (!res.ok) throw new Error(await res.text());
    const data = await res.json();
    const fname = `omni-agent-backup-${new Date().toISOString().slice(0, 10)}.json`;
    downloadBlob(JSON.stringify(data, null, 2), fname, "application/json;charset=utf-8");
  } catch (err) {
    alert(`Gagal export backup: ${err.message}`);
  }
}

async function restoreBrainBackup(e) {
  const file = e.target.files?.[0];
  if (!file) return;
  try {
    const raw = await file.text();
    const parsed = JSON.parse(raw);
    const res = await fetch("/api/restore", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(parsed)
    });
    if (!res.ok) throw new Error(await res.text());
    const d = await res.json();
    alert(`Restore berhasil! ${d.files_count} file memori & ${d.sessions_count || 0} riwayat chat dipulihkan.`);
    loadMemory();
    loadSessions();
    loadSkills();
  } catch (err) {
    alert(`Gagal restore backup: ${err.message}`);
  } finally {
    e.target.value = "";
  }
}

async function loadGDriveStatus() {
  const stEl = $("gdrive-status-text");
  const sel = $("gdrive-account-select");
  if (!stEl || !sel) return;
  try {
    const res = await fetch("/api/gdrive/status");
    const d = await res.json();
    stEl.textContent = d.message || (d.connected ? "Terhubung ke Google Drive." : "Belum terhubung.");
    sel.innerHTML = "";
    const accounts = d.accounts || [];
    if (!accounts.length) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = "Belum ada akun gdrive-rust";
      sel.appendChild(opt);
    } else {
      const savedAcc = localStorage.getItem("omni_gdrive_account") || d.active_account_id || "";
      for (const acc of accounts) {
        const opt = document.createElement("option");
        opt.value = acc.id;
        opt.textContent = acc.email;
        if (acc.id === savedAcc) opt.selected = true;
        sel.appendChild(opt);
      }
      sel.onchange = () => localStorage.setItem("omni_gdrive_account", sel.value);
    }
  } catch (err) {
    stEl.textContent = `Gagal cek Google Drive: ${err.message}`;
  }
}

async function syncToGDrive(silent = false) {
  const stEl = $("gdrive-status-text");
  const sel = $("gdrive-account-select");
  const accountId = sel?.value || localStorage.getItem("omni_gdrive_account") || null;
  if (!silent && stEl) stEl.textContent = "Menyinkronkan riwayat chat & memori ke Google Drive...";
  try {
    const res = await fetch("/api/gdrive/sync", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ account_id: accountId })
    });
    if (!res.ok) throw new Error(await res.text());
    const d = await res.json();
    const kb = Math.max(1, Math.round((d.bytes || 0) / 1024));
    if (stEl) {
      stEl.textContent = `Tersinkron ke ${d.email} (${d.folder}/${d.file} — ${d.sessions_count} chat, ${kb} KB)`;
    }
  } catch (err) {
    if (!silent && stEl) stEl.textContent = `Gagal sync Google Drive: ${err.message}`;
  }
}

async function restoreFromGDrive() {
  const stEl = $("gdrive-status-text");
  const sel = $("gdrive-account-select");
  const accountId = sel?.value || localStorage.getItem("omni_gdrive_account") || null;
  if (!confirm("Gabungkan (Smart Merge) riwayat chat & memori dari Google Drive ke PC ini?")) return;
  if (stEl) stEl.textContent = "Mengunduh & menggabungkan backup dari Google Drive...";
  try {
    const res = await fetch("/api/gdrive/restore", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ account_id: accountId })
    });
    if (!res.ok) throw new Error(await res.text());
    const d = await res.json();
    if (stEl) {
      stEl.textContent = `Smart Merge berhasil dari ${d.email} (${d.sessions_count} riwayat chat digabung, ${d.files_count} file memori).`;
    }
    loadMemory();
    loadSessions();
  } catch (err) {
    if (stEl) stEl.textContent = `Gagal pulihkan dari Google Drive: ${err.message}`;
  }
}

let currentBatchPlan = [];

function openSpotlight(forceState) {
  const m = $("spotlight-modal");
  if (!m) return;
  const shouldOpen = typeof forceState === "boolean" ? forceState : m.classList.contains("hidden");
  m.classList.toggle("hidden", !shouldOpen);
  if (shouldOpen) {
    setTimeout(() => $("spotlight-input")?.focus(), 40);
  }
}
window.__omniOpenSpotlight = openSpotlight;

function bindSpotlightAndBatch() {
  $("btn-spotlight-open")?.addEventListener("click", () => {
    $("plus-menu")?.classList.add("hidden");
    openSpotlight(true);
  });
  $("btn-export-chat-md")?.addEventListener("click", () => {
    $("options-menu")?.classList.add("hidden");
    exportFullChatMarkdown(false);
  });
  $("btn-export-chat-gdrive")?.addEventListener("click", () => {
    $("options-menu")?.classList.add("hidden");
    exportFullChatMarkdown(true);
  });
  $("btn-spotlight-close")?.addEventListener("click", () => openSpotlight(false));
  $("btn-spotlight-copy")?.addEventListener("click", () => {
    const txt = $("spotlight-answer")?.textContent || "";
    if (txt) navigator.clipboard?.writeText(txt).catch(() => {});
  });
  $("spotlight-form")?.addEventListener("submit", async (e) => {
    e.preventDefault();
    const inp = $("spotlight-input");
    const ans = $("spotlight-answer");
    const q = inp?.value.trim();
    if (!q || !ans) return;
    ans.textContent = "Memproses...";
    try {
      const res = await fetch("/api/chat", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ message: q, role: "fast" })
      });
      if (!res.ok) throw new Error(await res.text());
      const d = await res.json();
      ans.textContent = d.reply || "(Tidak ada jawaban)";
      inp.value = "";
    } catch (err) {
      ans.textContent = `Error: ${err.message}`;
    }
  });

  $("btn-batch-modal")?.addEventListener("click", () => {
    $("plus-menu")?.classList.add("hidden");
    $("batch-modal")?.classList.remove("hidden");
  });
  $("btn-video-modal")?.addEventListener("click", () => {
    $("plus-menu")?.classList.add("hidden");
    $("video-modal")?.classList.remove("hidden");
    loadVideoStatus();
  });
  $("btn-video-close")?.addEventListener("click", () => $("video-modal")?.classList.add("hidden"));
  $("btn-install-ffmpeg")?.addEventListener("click", installFfmpegAuto);
  $("btn-video-run")?.addEventListener("click", runVideoEditFromModal);
  $("btn-batch-close")?.addEventListener("click", () => $("batch-modal")?.classList.add("hidden"));

  $("btn-batch-preview")?.addEventListener("click", async () => {
    const mode = $("batch-mode")?.value || "organize_by_type";
    const prefix = $("batch-prefix")?.value.trim() || null;
    const extFilter = $("batch-ext")?.value.trim() || null;
    const box = $("batch-preview-list");
    const st = $("batch-status");
    const execBtn = $("btn-batch-execute");
    if (st) st.textContent = "Memindai folder aktif...";
    try {
      const res = await fetch("/api/batch/preview", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ mode, prefix, ext_filter: extFilter })
      });
      if (!res.ok) throw new Error(await res.text());
      const d = await res.json();
      currentBatchPlan = d.items || [];
      if (st) st.textContent = `${currentBatchPlan.length} file siap diproses di ${d.workspace}`;
      if (!currentBatchPlan.length) {
        if (box) box.textContent = "Tidak ada file yang cocok untuk diproses di folder aktif.";
        if (execBtn) execBtn.disabled = true;
      } else {
        if (box) {
          box.innerHTML = currentBatchPlan
            .map((it) => `<div>[${escapeHtml(it.action)}] ${escapeHtml(it.from)} → <strong>${escapeHtml(it.to)}</strong></div>`)
            .join("");
        }
        if (execBtn) execBtn.disabled = false;
      }
    } catch (err) {
      if (st) st.textContent = `Error: ${err.message}`;
    }
  });

  $("btn-batch-execute")?.addEventListener("click", async () => {
    if (!currentBatchPlan.length) return;
    if (!confirm(`Terapkan ${currentBatchPlan.length} perubahan file di folder aktif?`)) return;
    const st = $("batch-status");
    const execBtn = $("btn-batch-execute");
    if (execBtn) execBtn.disabled = true;
    if (st) st.textContent = "Menjalankan perubahan...";
    try {
      const res = await fetch("/api/batch/execute", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ items: currentBatchPlan })
      });
      if (!res.ok) throw new Error(await res.text());
      const d = await res.json();
      if (st) st.textContent = `Selesai! ${d.count} file berhasil diproses.`;
      currentBatchPlan = [];
    } catch (err) {
      if (st) st.textContent = `Gagal: ${err.message}`;
    }
  });

  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      openSpotlight(false);
      $("batch-modal")?.classList.add("hidden");
      $("video-modal")?.classList.add("hidden");
    }
  });
}

async function loadVideoStatus() {
  const st = $("video-ffmpeg-status");
  const btnInst = $("btn-install-ffmpeg");
  const sel = $("video-file-select");
  if (!st || !sel) return;
  try {
    const res = await fetch("/api/video/status");
    const d = await res.json();
    if (d.ffmpeg_installed) {
      st.textContent = "FFmpeg siap digunakan.";
      btnInst?.classList.add("hidden");
    } else {
      st.textContent = "FFmpeg belum terpasang di PC ini.";
      btnInst?.classList.remove("hidden");
    }
    sel.innerHTML = "";
    const vids = d.workspace_videos || [];
    if (!vids.length) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = "Belum ada file video di folder aktif";
      sel.appendChild(opt);
    } else {
      for (const v of vids) {
        const opt = document.createElement("option");
        opt.value = v;
        opt.textContent = v;
        sel.appendChild(opt);
      }
    }
  } catch (err) {
    st.textContent = `Gagal cek FFmpeg: ${err.message}`;
  }
}

async function installFfmpegAuto() {
  const st = $("video-ffmpeg-status");
  const btn = $("btn-install-ffmpeg");
  if (btn) btn.disabled = true;
  if (st) st.textContent = "Memasang FFmpeg otomatis (mohon tunggu 30-60 detik)...";
  try {
    const res = await fetch("/api/video/install-ffmpeg", { method: "POST" });
    if (!res.ok) throw new Error(await res.text());
    const d = await res.json();
    if (st) st.textContent = d.message || "FFmpeg berhasil dipasang!";
    await loadVideoStatus();
  } catch (err) {
    if (st) st.textContent = `Gagal pasang FFmpeg: ${err.message}`;
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function runVideoEditFromModal() {
  const st = $("video-result-status");
  const btn = $("btn-video-run");
  const action = $("video-action-select")?.value || "trim";
  const inputFile = $("video-file-select")?.value || "";
  if (action !== "concat" && !inputFile) {
    if (st) st.textContent = "Pilih folder yang berisi file video (.mp4/.mov/.mkv) terlebih dahulu.";
    return;
  }
  if (btn) btn.disabled = true;
  if (st) st.textContent = "Memproses video dengan FFmpeg...";
  try {
    const res = await fetch("/api/video/edit", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        action,
        input_file: inputFile,
        start: $("video-start")?.value.trim() || null,
        end: $("video-end")?.value.trim() || null,
        speed: parseFloat($("video-speed")?.value || "1.5")
      })
    });
    if (!res.ok) throw new Error(await res.text());
    const d = await res.json();
    const kb = Math.max(1, Math.round((d.bytes || 0) / 1024));
    if (st) st.textContent = `Selesai! Disimpan ke ${d.output_file} (${kb} KB).`;
    await loadVideoStatus();
  } catch (err) {
    if (st) st.textContent = `Gagal: ${err.message}`;
  } finally {
    if (btn) btn.disabled = false;
  }
}

async function exportFullChatMarkdown(uploadToDrive = false) {
  const rows = [...document.querySelectorAll("#chat-messages .msg")];
  if (!rows.length) {
    alert("Belum ada percakapan untuk diexport.");
    return;
  }
  const title = $("topbar-title")?.textContent?.trim() || "Percakapan Omni Agent";
  const lines = [`# ${title}`, `_Diekspor dari Omni Agent pada ${new Date().toLocaleString()}_`, ""];
  for (const r of rows) {
    const isUser = r.classList.contains("user");
    const isAsst = r.classList.contains("assistant");
    if (!isUser && !isAsst) continue;
    const label = isUser ? "## Anda" : "## Omni Agent";
    const bodyEl = r.querySelector(".msg-body") || r;
    const text = (bodyEl.innerText || bodyEl.textContent || "").trim();
    if (!text) continue;
    lines.push(label, "", text, "");
  }
  const md = lines.join("\n");
  const stamp = new Date().toISOString().slice(0, 19).replace(/[:T]/g, "-");
  const fname = `omni-chat-${stamp}.md`;

  if (!uploadToDrive) {
    downloadBlob(md, fname, "text/markdown;charset=utf-8");
    return;
  }

  try {
    const accountId = $("gdrive-account-select")?.value || localStorage.getItem("omni_gdrive_account") || null;
    const res = await fetch("/api/gdrive/upload-doc", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        filename: fname,
        content: md,
        mime_type: "text/markdown",
        account_id: accountId
      })
    });
    if (!res.ok) throw new Error(await res.text());
    const d = await res.json();
    alert(`Percakapan tersimpan ke Google Drive (${d.email}) di folder ${d.folder}/${d.file}!`);
  } catch (err) {
    alert(`Gagal simpan ke Google Drive: ${err.message}`);
  }
}
