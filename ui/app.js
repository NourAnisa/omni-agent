const $ = (id) => document.getElementById(id);
let wsSocket = null;

async function init() {
  if ("serviceWorker" in navigator) {
    navigator.serviceWorker.register("/sw.js").catch(() => {});
  }
  bindNavigation();
  bindWorkspaceActions();
  bindForms();
  connectWebSocket();
  await Promise.all([
    loadHealth(),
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
            `${data.provider}/${data.model} • live-ws • tool steps: ${data.tool_steps}`
          );
          $("btn-send").disabled = false;
          loadFiles();
          loadArtifacts();
        } else if (data.event === "error") {
          appendChat("system", `Error: ${data.error}`);
          $("btn-send").disabled = false;
        }
      } catch (_) {}
    };
  } catch (_) {}
}

function bindNavigation() {
  document.querySelectorAll(".rail-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = btn.dataset.view;
      document.querySelectorAll(".rail-btn").forEach((b) => b.classList.remove("active"));
      document.querySelectorAll(".view").forEach((v) => v.classList.remove("active"));
      btn.classList.add("active");
      $(`view-${target}`).classList.add("active");
      if (target === "endpoints") loadEndpoints();
      if (target === "memory") loadMemory();
      if (target === "channels") loadJobs();
    });
  });

  document.querySelectorAll(".ptab").forEach((tab) => {
    tab.addEventListener("click", () => {
      const target = tab.dataset.inspector;
      document.querySelectorAll(".ptab").forEach((t) => t.classList.remove("active"));
      document.querySelectorAll(".inspector-body").forEach((b) => b.classList.remove("active"));
      tab.classList.add("active");
      $(`inspector-${target}`).classList.add("active");
    });
  });
}

function bindWorkspaceActions() {
  // Simple (Beginner) vs Pro (Developer) mode toggle
  const savedMode = localStorage.getItem("omniUiMode") || "simple";
  applyUiMode(savedMode);
  $("btn-mode-toggle").addEventListener("click", () => {
    const next = document.body.classList.contains("mode-simple") ? "pro" : "simple";
    applyUiMode(next);
    localStorage.setItem("omniUiMode", next);
  });

  // 1-Click Beginner Starter Cards
  document.querySelectorAll(".starter-card").forEach((card) => {
    card.addEventListener("click", () => {
      $("chat-input").value = card.dataset.prompt;
      $("chat-form").requestSubmit();
    });
  });

  // 1-Click AI Endpoint Presets
  document.querySelectorAll(".preset-btn").forEach((btn) => {
    btn.addEventListener("click", () => {
      $("ep-name").value = btn.dataset.name || "";
      $("ep-url").value = btn.dataset.url || "";
      $("ep-key").value = btn.dataset.key || "local";
      $("ep-native").checked = btn.dataset.native !== "false";
      $("ep-feedback").textContent = "Preset terisi! Klik 'Simpan Koneksi' untuk menyimpan.";
    });
  });

  $("btn-reload-files").addEventListener("click", loadFiles);
  $("btn-new-session").addEventListener("click", async () => {
    try {
      const res = await fetch("/api/sessions/new", { method: "POST" });
      const data = await res.json();
      $("chat-messages").innerHTML = "";
      appendChat("system", `Obrolan baru dimulai (sesi ${data.session_id.slice(0, 8)}).`);
      loadArtifacts();
    } catch (err) {
      appendChat("system", `Gagal memulai sesi baru: ${err.message}`);
    }
  });
  $("btn-refresh").addEventListener("click", () => {
    loadHealth();
    loadFiles();
    loadEndpoints();
    loadMemory();
    loadJobs();
    loadArtifacts();
    loadNodes();
  });

  $("btn-dream").addEventListener("click", async () => {
    appendChat("system", "Merangkum ingatan percakapan...");
    try {
      const res = await fetch("/api/dream", { method: "POST" });
      const data = await res.json();
      appendChat(
        "system",
        `Kurasi ingatan selesai — ${data.sessions_scanned} sesi dipindai, ${data.highlights_saved} poin disimpan.`
      );
      loadMemory();
    } catch (err) {
      appendChat("system", `Gagal merangkum ingatan: ${err.message}`);
    }
  });

  document.querySelectorAll(".chip").forEach((chip) => {
    chip.addEventListener("click", () => {
      $("chat-input").value = chip.dataset.prompt;
      $("chat-form").requestSubmit();
    });
  });
}

function applyUiMode(mode) {
  const isSimple = mode !== "pro";
  document.body.classList.toggle("mode-simple", isSimple);
  $("btn-mode-toggle").textContent = isSimple ? "✨ Mode: Pemula" : "🛠️ Mode: Pro";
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
    $("workspace-pill").textContent = data.workspace_dir || data.config_path;
    $("daemon-status").textContent = `● Online (${data.providers.length} endpoints)`;
    $("daemon-status").className = "status-pill online";
    $("global-role").value = data.role || "coding";
  } catch (_) {
    $("daemon-status").textContent = "● Offline";
    $("daemon-status").className = "status-pill offline";
  }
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
    tree.textContent = `Failed to load files: ${err.message}`;
  }
}

async function openFilePreview(rel, el) {
  document.querySelectorAll(".file-item").forEach((i) => i.classList.remove("selected"));
  el.classList.add("selected");
  $("preview-path").textContent = rel;
  try {
    const res = await fetch(`/api/file?path=${encodeURIComponent(rel)}`);
    const data = await res.json();
    $("preview-code").textContent = data.content || "";
  } catch (err) {
    $("preview-code").textContent = `Error reading file: ${err.message}`;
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
      row.innerHTML = `<div><strong>${name}</strong> — ${p.base_url}</div><div>native_tools: ${p.native_tools}</div>`;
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
      box.textContent = "No artifacts generated in this session yet.";
      return;
    }
    box.innerHTML = "";
    for (const art of list) {
      const card = document.createElement("div");
      card.className = "card";
      card.style.marginBottom = "10px";
      card.innerHTML = `<h3>${art.name}</h3><pre class="code-box" style="max-height:220px"></pre>`;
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
      card.innerHTML = `<h3>${title}</h3><textarea rows="10" style="font-family:var(--mono);font-size:12px"></textarea><div style="display:flex;justify-content:space-between;align-items:center"><span class="feedback"></span><button type="button" class="btn-primary">Save ${title}</button></div>`;
      const ta = card.querySelector("textarea");
      const fb = card.querySelector(".feedback");
      ta.value = content || "";
      card.querySelector("button").addEventListener("click", async () => {
        fb.textContent = "Saving...";
        try {
          const r = await fetch("/api/memory", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({ file: title, content: ta.value })
          });
          if (!r.ok) throw new Error(await r.text());
          fb.textContent = "Saved!";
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

async function loadNodes() {
  const list = $("nodes-list");
  try {
    const res = await fetch("/api/nodes");
    const data = await res.json();
    const nodes = data.nodes || [];
    if (!nodes.length) {
      list.textContent = "No companion nodes paired yet.";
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

async function loadJobs() {
  const list = $("jobs-list");
  try {
    const res = await fetch("/api/jobs");
    const data = await res.json();
    const jobs = data.jobs || [];
    if (!jobs.length) {
      list.textContent = "No scheduled jobs yet.";
      return;
    }
    list.innerHTML = "";
    for (const j of jobs) {
      const row = document.createElement("div");
      row.className = "ep-row";
      row.innerHTML = `<div><strong>${j.name}</strong> (every ${j.interval_secs}s)</div><div>runs: ${j.run_count}</div>`;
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

    if (wsSocket && wsSocket.readyState === WebSocket.OPEN) {
      wsSocket.send(JSON.stringify({ prompt, role: $("global-role").value }));
      return;
    }

    try {
      const res = await fetch("/api/chat", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ prompt, role: $("global-role").value })
      });
      if (!res.ok) {
        appendChat("system", `Error: ${await res.text()}`);
      } else {
        const data = await res.json();
        appendChat(
          "assistant",
          data.reply,
          `${data.provider}/${data.model} • role: ${data.role} • tool steps: ${data.tool_steps}`
        );
        loadFiles();
        loadArtifacts();
      }
    } catch (err) {
      appendChat("system", `Request failed: ${err.message}`);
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
    const tasks = $("swarm-tasks")
      .value.split("\n")
      .map((s) => s.trim())
      .filter(Boolean);
    const worktrees = $("swarm-worktrees").checked;
    if (!goal || !tasks.length) return;

    $("btn-launch-swarm").disabled = true;
    $("swarm-results").innerHTML = `<div class="card">Running ${tasks.length} parallel worker(s)...</div>`;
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
        card.innerHTML = `<h3>${r.worker_id}${r.branch ? ` (${r.branch})` : ""}</h3><div class="msg-meta">${r.task}</div><pre class="code-box" style="max-height:240px"></pre>`;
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
    $("ep-feedback").textContent = "Saving...";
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
      $("ep-feedback").textContent = "Saved endpoint to ~/.omni-agent/config.toml!";
      $("ep-name").value = "";
      $("ep-url").value = "";
      loadEndpoints();
      loadHealth();
    } catch (err) {
      $("ep-feedback").textContent = `Error: ${err.message}`;
    }
  });

  $("role-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    $("role-feedback").textContent = "Saving...";
    try {
      const candidates = $("role-candidates")
        .value.split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      const res = await fetch("/api/roles", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ role: $("role-name").value, candidates })
      });
      if (!res.ok) throw new Error(await res.text());
      $("role-feedback").textContent = "Updated role routing chain!";
      loadEndpoints();
    } catch (err) {
      $("role-feedback").textContent = `Error: ${err.message}`;
    }
  });

  $("job-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    $("job-feedback").textContent = "Saving...";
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
      $("job-feedback").textContent = "Job registered!";
      $("job-name").value = "";
      $("job-prompt").value = "";
      loadJobs();
    } catch (err) {
      $("job-feedback").textContent = `Error: ${err.message}`;
    }
  });

  $("node-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    $("node-feedback").textContent = "Pairing...";
    try {
      const res = await fetch("/api/nodes/pair", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ name: $("node-name").value.trim() })
      });
      if (!res.ok) throw new Error(await res.text());
      const data = await res.json();
      $("node-feedback").textContent = `Paired! Token: ${data.node.pairing_token}`;
      $("node-name").value = "";
      loadNodes();
    } catch (err) {
      $("node-feedback").textContent = `Error: ${err.message}`;
    }
  });
}

init();
