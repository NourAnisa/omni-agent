const $ = (id) => document.getElementById(id);

let daemonUrl = "http://127.0.0.1:18790";

async function init() {
  const stored = await chrome.storage.local.get(["omniDaemonUrl", "omniPendingPrompt"]);
  if (stored.omniDaemonUrl) {
    daemonUrl = stored.omniDaemonUrl;
    $("daemon-url").value = daemonUrl;
  }

  bindTabs();
  bindForms();
  await checkHealth();
  await refreshProviders();

  if (stored.omniPendingPrompt) {
    $("prompt-input").value = stored.omniPendingPrompt;
    await chrome.storage.local.remove("omniPendingPrompt");
  }
}

function bindTabs() {
  $("tab-chat").addEventListener("click", () => switchTab("chat"));
  $("tab-settings").addEventListener("click", () => {
    switchTab("settings");
    refreshProviders();
  });
}

function switchTab(name) {
  $("tab-chat").classList.toggle("active", name === "chat");
  $("tab-settings").classList.toggle("active", name === "settings");
  $("view-chat").classList.toggle("active", name === "chat");
  $("view-settings").classList.toggle("active", name === "settings");
}

function appendMessage(role, text, meta = "") {
  const el = document.createElement("div");
  el.className = `msg ${role}`;
  if (meta) {
    const m = document.createElement("div");
    m.className = "meta";
    m.textContent = meta;
    el.appendChild(m);
  }
  const body = document.createElement("div");
  body.textContent = text;
  el.appendChild(body);
  $("messages").appendChild(el);
  $("messages").scrollTop = $("messages").scrollHeight;
}

async function checkHealth() {
  const badge = $("status-badge");
  try {
    const res = await fetch(`${daemonUrl}/health`);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const data = await res.json();
    badge.textContent = `Online (${data.providers.length} endpoints)`;
    badge.className = "status online";
  } catch (_) {
    badge.textContent = "Daemon offline — run omni-server";
    badge.className = "status offline";
  }
}

async function refreshProviders() {
  const container = $("provider-list");
  try {
    const res = await fetch(`${daemonUrl}/api/providers`);
    const data = await res.json();
    const providers = data.providers || {};
    const names = Object.keys(providers).sort();
    if (!names.length) {
      container.textContent = "No endpoints configured.";
      return;
    }
    container.innerHTML = "";
    for (const name of names) {
      const p = providers[name];
      const item = document.createElement("div");
      item.className = "provider-item";
      const strong = document.createElement("strong");
      strong.textContent = name;
      item.appendChild(strong);
      item.appendChild(document.createElement("br"));
      item.appendChild(document.createTextNode(`${p.base_url} (tools: ${p.native_tools})`));
      container.appendChild(item);
    }
  } catch (_) {
    container.textContent = "Start local omni-server to view/edit endpoints.";
  }
}

async function getActiveTabContext() {
  try {
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    if (!tab?.id) return null;
    return await new Promise((resolve) => {
      chrome.tabs.sendMessage(tab.id, { type: "OMNI_GET_PAGE_CONTEXT" }, (resp) => {
        if (chrome.runtime.lastError) {
          resolve({ url: tab.url, title: tab.title, selection: "", text: "" });
        } else {
          resolve(resp || null);
        }
      });
    });
  } catch (_) {
    return null;
  }
}

async function runQuickPageAction(kind) {
  const ctx = await getActiveTabContext();
  if (!ctx || !ctx.url) {
    appendMessage("system", "Tidak dapat membaca tab aktif saat ini.");
    return;
  }
  let prompt = "";
  if (kind === "youtube") {
    prompt = `Ringkas video YouTube ini secara terstruktur dengan poin-poin penting dan timestamp: ${ctx.url}`;
  } else if (kind === "translate") {
    prompt = `Terjemahkan poin-poin utama halaman "${ctx.title || ctx.url}" ke Bahasa Indonesia yang rapi dan mudah dipahami.`;
  } else {
    prompt = `Ringkas isi utama halaman "${ctx.title || ctx.url}" dalam 5 poin penting yang singkat dan jelas.`;
  }
  $("prompt-input").value = prompt;
  $("chat-form").requestSubmit();
}

function bindForms() {
  $("btn-ext-summarize")?.addEventListener("click", () => runQuickPageAction("summarize"));
  $("btn-ext-youtube")?.addEventListener("click", () => runQuickPageAction("youtube"));
  $("btn-ext-translate")?.addEventListener("click", () => runQuickPageAction("translate"));

  $("prompt-input").addEventListener("keydown", (e) => {
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
      e.preventDefault();
      $("chat-form").requestSubmit();
    }
  });

  $("chat-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const prompt = $("prompt-input").value.trim();
    if (!prompt) return;

    $("prompt-input").value = "";
    appendMessage("user", prompt);
    $("send-btn").disabled = true;

    try {
      const pageContext = $("include-context").checked ? await getActiveTabContext() : null;
      const res = await fetch(`${daemonUrl}/api/chat`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          prompt,
          message: prompt,
          role: $("role-select").value,
          page_context: pageContext
        })
      });

      if (!res.ok) {
        const errText = await res.text();
        appendMessage("system", `Error: ${errText}`);
      } else {
        const data = await res.json();
        appendMessage(
          "assistant",
          data.reply,
          `${data.provider}/${data.model} • role: ${data.role} • tools: ${data.tool_steps}`
        );
      }
    } catch (err) {
      appendMessage("system", `Failed to reach ${daemonUrl}: ${err.message}`);
    } finally {
      $("send-btn").disabled = false;
    }
  });

  $("save-daemon-btn").addEventListener("click", async () => {
    daemonUrl = $("daemon-url").value.trim().replace(/\/$/, "");
    await chrome.storage.local.set({ omniDaemonUrl: daemonUrl });
    await checkHealth();
    await refreshProviders();
  });

  $("provider-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const feedback = $("provider-feedback");
    feedback.textContent = "Saving...";
    try {
      const res = await fetch(`${daemonUrl}/api/providers`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name: $("prov-name").value.trim(),
          base_url: $("prov-url").value.trim(),
          api_key: $("prov-key").value.trim() || "local",
          native_tools: $("prov-native-tools").checked
        })
      });
      if (!res.ok) throw new Error(await res.text());
      feedback.textContent = "Saved endpoint to config.toml!";
      $("prov-name").value = "";
      $("prov-url").value = "";
      await checkHealth();
      await refreshProviders();
    } catch (err) {
      feedback.textContent = `Error: ${err.message}`;
    }
  });
}

init();
