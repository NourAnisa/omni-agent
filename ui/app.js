const $ = (id) => document.getElementById(id);
let wsSocket = null;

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
  connectWebSocket();
  await Promise.all([
    loadHealth(),
    loadModels(),
    loadFiles(),
    loadEndpoints(),
    loadMemory(),
    loadJobs(),
    loadArtifacts(),
    loadNodes()
  ]);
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
        if (data.event === "reply") {
          appendChat(
            "assistant",
            data.reply,
            `${data.provider}/${data.model}${data.tool_steps ? ` • ${data.tool_steps} tool step(s)` : ""}`
          );
          $("btn-send").disabled = false;
          loadFiles();
          loadArtifacts();
        } else if (data.event === "error") {
          appendChat("system", friendlyError(data.error));
          $("btn-send").disabled = false;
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
  if (viewName === "memory") loadMemory();
  if (viewName === "automations") {
    loadJobs();
    loadNodes();
  }
}

function bindNavigation() {
  const titles = {
    chat: "New Conversation",
    swarm: "Swarm — Multi-Agent Paralel",
    automations: "Automations & Omnichannel Hub",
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

  $("btn-reload-files").addEventListener("click", loadFiles);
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
}

function appendChat(role, text, meta = "") {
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
  body.textContent = text;
  el.appendChild(body);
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
    picker.innerHTML = `<option value="">✦ Auto (Failover Role)</option>`;
    for (const m of models) {
      const opt = document.createElement("option");
      opt.value = m.spec;
      opt.textContent = `${m.online ? "● " : "○ "}${m.provider} / ${m.model}`;
      picker.appendChild(opt);
    }
    if (current) picker.value = current;
  } catch (_) {}
}

async function loadFiles() {
  const tree = $("file-tree");
  try {
    const res = await fetch("/api/files");
    const data = await res.json();
    const files = data.files || [];
    tree.innerHTML = "";
    for (const rel of files) {
      const item = document.createElement("div");
      item.className = "file-item";
      item.textContent = rel;
      item.addEventListener("click", () => openFilePreview(rel, item));
      tree.appendChild(item);
    }
  } catch (err) {
    tree.textContent = `Gagal memuat file: ${err.message}`;
  }
}

async function openFilePreview(rel, el) {
  document.querySelectorAll(".file-item").forEach((i) => i.classList.remove("selected"));
  el.classList.add("selected");
  switchView("chat");
  $("right-drawer").classList.remove("hidden");
  $("preview-path").textContent = rel;
  try {
    const res = await fetch(`/api/file?path=${encodeURIComponent(rel)}`);
    const data = await res.json();
    $("preview-code").textContent = data.content || "";
  } catch (err) {
    $("preview-code").textContent = `Gagal membaca file: ${err.message}`;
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
      row.innerHTML = `<div><strong>${name}</strong> — ${p.base_url}</div><div>tools: ${p.native_tools}</div>`;
      list.appendChild(row);
    }

    for (const [role, chain] of Object.entries(roles)) {
      const row = document.createElement("div");
      row.className = "ep-row";
      row.innerHTML = `<div><strong>role:${role}</strong></div><div>${(chain || []).join(" → ")}</div>`;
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
      card.innerHTML = `<h3>${art.name}</h3><pre class="code-view" style="max-height:220px"></pre>`;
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
      row.innerHTML = `<div><strong>${j.name}</strong> (tiap ${j.interval_secs}s)</div><div>runs: ${j.run_count}</div>`;
      list.appendChild(row);
    }
  } catch (err) {
    list.textContent = `Error: ${err.message}`;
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
      row.innerHTML = `<div><strong>${n.name}</strong></div><div>${n.pairing_token}</div>`;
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
    $("chat-input").value = "";
    appendChat("user", prompt);
    $("btn-send").disabled = true;

    const payload = {
      prompt,
      role: $("role-picker").value,
      model: $("model-picker").value || null
    };

    if (wsSocket && wsSocket.readyState === WebSocket.OPEN) {
      wsSocket.send(JSON.stringify(payload));
      return;
    }

    try {
      const res = await fetch("/api/chat", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload)
      });
      if (!res.ok) {
        appendChat("system", friendlyError(await res.text()));
      } else {
        const data = await res.json();
        appendChat(
          "assistant",
          data.reply,
          `${data.provider}/${data.model}${data.tool_steps ? ` • ${data.tool_steps} tool step(s)` : ""}`
        );
        loadFiles();
        loadArtifacts();
      }
    } catch (err) {
      appendChat("system", friendlyError(err.message));
    } finally {
      $("btn-send").disabled = false;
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
}

init();
