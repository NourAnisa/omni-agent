<p align="center">
  <img src="assets/logo.png" alt="Omni Agent — Unified Rust Autonomous AI Agent" width="460" />
</p>

<h1 align="center">Omni Agent (Unified Rust Autonomous AI Agent)</h1>

<p align="center">
  <strong>Local-first, modular Rust Autonomous AI Agent</strong><br/>
  Combining the best ideas from <code>omp.sh</code>, <code>Antigravity</code>, <code>OpenHands</code>, <code>Hermes Agent</code>, and <code>OpenClaw</code>.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/Rust-2021-orange?logo=rust" alt="Rust" />
  <img src="https://img.shields.io/badge/License-MIT-blue" alt="MIT License" />
  <img src="https://img.shields.io/badge/LLM-OpenAI%20Compatible-green" alt="OpenAI Compatible" />
  <img src="https://img.shields.io/badge/Architecture-Local--First-purple" alt="Local-First" />
</p>

---

A **local-first, modular Rust Autonomous AI Agent** combining the strongest architectural ideas from:
- **[omp.sh](https://omp.sh/)** — Fast CLI/TUI, **Model Roles** routing, hashline-anchored file edits, LSP/DAP & Git worktree subagents.
- **[Google Antigravity](https://antigravity.google/)** — Agent-first planning, structured **Artifacts**, Swarm orchestration, and browser verification.
- **[OpenHands](https://www.openhands.dev/)** — Decoupled Agent Server & swappable execution sandboxes (`Local`, `Docker`, `Worktree`).
- **[Hermes Agent](https://hermes-ai.net/id/)** — Self-improving Markdown skill loop, checkpoint/rollback, and cron automation.
- **[OpenClaw](https://openclaw.ai/)** — Local-first identity & memory (`SOUL.md`, `USER.md`, `MEMORY.md`, JSONL transcripts), write-time provenance guards, and loopback-first hub gateway.

---

## Features (`v1.0.0`)

- **Lightweight Native Rust Desktop App (`omni-desktop`, ~5 MB)**: True native Windows WebView2 window (`tao` + `wry`) with dedicated taskbar logo — zero Edge/Chrome browser bloat!
- **Smart Auto Combos & Live Failover (`agent-llm`)**: Automatically discovers live online models from local **Bansos Router** (`127.0.0.1:17070/v1`), **9Router** (`127.0.0.1:20128/v1`), **Ollama**, **LM Studio**, **OpenRouter**, **Groq**, **Gemini**, **OpenAI**, or **DeepSeek** and builds automatic failover combos (`Coding`, `Reasoning`, `Fast`, `Vision`).
- **13 Built-In Autonomous Tools (`agent-tools`)**: Hashline `read_file`, `write_file`, anchored `edit_file`, `list_dir`, `repo_map`, `search_text`, guarded `run_shell`, `git_checkpoint`, `save_memory`, `save_skill`, `write_artifact`, **`fetch_url` (Web + YouTube reader)**, and keyless **`web_search`**.
- **Antigravity-Style Clean Desktop & Mobile PWA UI**:
  - Clean `PROJECTS` & `CONVERSATIONS` sidebar with **Search (`Ctrl+K`)**, **Pin (`📌`)**, **Rename**, **Export `.md`**, and **Delete**.
  - **Markdown + Copy Code Blocks**, **Slash Commands Popup (`/`)**, **Collapsible Tool-Trace Cards**, **`+` File/Image Upload & Drag-and-Drop**, **Voice Input (`🎤`) + Text-to-Speech (`🔊`)**, **Favorite Prompts (`⭐`)**, **Safe (`🛡️`) / Turbo (`⚡`) Mode**, **Dark / Light Theme**, and **ID / EN Switcher**.
- **Extensible & Omnichannel**: Dynamic **MCP stdio Plugins** (`agent-mcp`), **Parallel Swarm** with Git Worktrees (`agent-sandbox`), **Docker Sandbox**, **Chrome/Edge MV3 Browser Extension**, **Telegram & Webhook Gateway**, **Autonomous Scheduler + Background Dreaming**, and **Auto-Start on Boot**.

---

## Quick Start

### 1. Run Anywhere (Desktop, Mobile, Website, Browser Extension, CLI)

| Platform | How to Run |
|---|---|
| **Desktop (Windows / macOS / Linux)** | `cargo run -p agent-server --bin omni-desktop` — starts local daemon & opens the native 3-pane App window. Pre-built releases for Windows, Linux, and macOS are built automatically via `.github/workflows/release.yml`. |
| **Mobile (Android & iPhone / iOS)** | Run `cargo run -p agent-server --bin omni-server -- --lan`, open `http://<your-laptop-ip>:18790/` on Chrome (Android) or Safari (iPhone), and tap **Install App / Add to Home Screen** (PWA with responsive mobile bottom navigation). |
| **Website (Self-Hosted / Cloud / Docker)** | `docker compose up -d` (exposes `http://0.0.0.0:18790/` with embedded Web UI, PWA, REST API, Webhooks & WebSocket). |
| **Browser Extension (Chrome / Edge / Brave)** | Load `omni-agent/browser-extension/` via `chrome://extensions` → **Load unpacked** (Manifest V3 Side Panel). |
| **Auto-Start on Boot (Windows / Linux / macOS)** | Run `Install_Autostart.bat` (Windows silent Startup) or `./install_autostart.sh` (Linux `systemd --user` / macOS `LaunchAgent`) so the local daemon is always online automatically. |
| **Terminal CLI** | `cargo run -p agent-cli -- chat` (fast interactive REPL + `ask`, `swarm`, `provider`, `role`, `mcp`). |

### 2. Build & Test Workspace
```bash
cargo test --workspace
cargo build --release --workspace
```

### 3. Configure Your Endpoints (Local 9Router, Local Bansos, Ollama, or Cloud)
On first run, `omni` automatically creates `~/.omni-agent/config.toml` with local defaults (`local_9router` & `local_bansos`). You can add or update any endpoint directly from the CLI:

```bash
# List configured endpoints
cargo run -p agent-cli -- provider list

# Add or update a local 9Router endpoint
cargo run -p agent-cli -- provider add local_9router --url http://127.0.0.1:20128/v1 --api-key local

# Add or update a local Bansos Router endpoint
cargo run -p agent-cli -- provider add local_bansos --url http://127.0.0.1:3000/v1 --api-key bansos --native-tools=false

# Add Ollama (optional)
cargo run -p agent-cli -- provider add ollama --url http://127.0.0.1:11434/v1 --api-key ollama

# Customize a role's failover chain
cargo run -p agent-cli -- role set coding "local_9router/Super_Fast_Coding,local_bansos/codestral-latest,ollama/qwen2.5-coder"

# Check endpoint health
cargo run -p agent-cli -- health
```

### 3. Run the Agent, Swarm, or Sandboxed Execution
```bash
# Interactive REPL (local sandbox)
cargo run -p agent-cli -- chat

# Interactive REPL with Docker sandbox isolation
cargo run -p agent-cli -- --sandbox docker --docker-image rust:slim chat

# One-shot prompt with a specific role
cargo run -p agent-cli -- --role reasoning ask "Use repo_map to summarize the workspace crates"

# Parallel Swarm mode (with isolated Git worktrees per worker)
cargo run -p agent-cli -- swarm "Audit workspace" --tasks "Review agent-llm,Review agent-tools" --worktrees

# Register an external MCP stdio server
cargo run -p agent-cli -- mcp add filesystem --command npx --args "-y,@modelcontextprotocol/server-filesystem,."
cargo run -p agent-cli -- mcp list
```

### 4. Browser Extension (Chrome / Edge / Brave — Manifest V3)
Omni Agent includes a **Side Panel browser extension** (inspired by `omp.sh`) that connects to your local Rust daemon (`http://127.0.0.1:18790`), reads active-tab context/selection, supports right-click context menus, and lets you add/edit LLM endpoints right from the browser:

1. Start the local Rust loopback daemon:
   ```bash
   cargo run -p agent-server
   ```
2. Open `chrome://extensions` (or `edge://extensions`), enable **Developer mode**, and click **Load unpacked**.
3. Select the `omni-agent/browser-extension/` folder.
4. Click the **Omni Agent** toolbar icon to open the Side Panel.

### 5. Omnichannel Gateway, WebSocket Hub & Background "Dreaming"
When `omni-server` is running (`http://127.0.0.1:18790`), it also exposes:
- `GET /ws` — Real-time WebSocket hub for Web UI / Companion Nodes.
- `POST /api/webhook/:channel` — Unified webhook bridge for WhatsApp (Baileys), Discord, Slack, or n8n (`{"sender_id":"...","text":"..."}`).
- `GET/POST /api/jobs` — Inspect or add scheduled autonomous tasks.
- `POST /api/dream` — Run OpenClaw-style background memory curation ("Dreaming") from session transcripts into `MEMORY.md`.
- **Telegram Long-Polling**: Enable `[channels.telegram]` in `~/.omni-agent/config.toml` with your bot token and optional `allowed_chat_ids`.

---

## Workspace Architecture

```text
omni-agent/
├── assets/logo.png
├── ui/                  # Embedded 3-pane OpenHands + Antigravity Desktop Manager UI
├── browser-extension/   # Chrome/Edge MV3 Side Panel extension + active-tab context + endpoint manager
├── crates/
│   ├── agent-proto/     # Shared protocol types, ModelRole, McpServerConfig, AgentConfig
│   ├── agent-llm/       # OpenAI-compatible router, failover, dual tool-calling, compaction
│   ├── agent-memory/    # SOUL/USER/MEMORY.md, learned skills, transcripts, artifacts
│   ├── agent-sandbox/   # Swappable WorkspaceSandbox: Local, Docker, Git Worktree
│   ├── agent-mcp/       # Model Context Protocol (MCP) JSON-RPC 2.0 stdio client
│   ├── agent-tools/     # Hashline file tools, repo_map, search_text, sandboxed shell, git checkpoint
│   ├── agent-core/      # ReAct agent session loop + parallel SwarmOrchestrator
│   ├── agent-scheduler/ # Periodic job scheduler + background "Dreaming" memory curation
│   ├── agent-gateway/   # Telegram Bot long-polling + omnichannel webhook normalization
│   ├── agent-server/    # `omni-server` daemon + `omni-desktop` native App-window launcher
│   └── agent-cli/       # `omni` CLI binary (chat, ask, swarm, provider, role, mcp, health)
├── config.example.toml
└── .github/workflows/ci.yml
```

## Roadmap
- **Phase 1 (Done):** Core CLI, local-first memory & skills, 9 built-in tools, Model Roles router with failover & CLI endpoint manager.
- **Phase 2 (Done):** Swappable sandboxes (`Local`, `Docker`, `Git Worktree`), parallel `SwarmOrchestrator`, `repo_map` & `search_text` code intelligence, MCP stdio client (`agent-mcp`).
- **Phase 3 (Done):** Loopback Axum HTTP + WebSocket Hub (`omni-server`), Chrome/Edge MV3 Browser Extension, Telegram & Omnichannel Webhook Gateway (`agent-gateway`), Scheduler & Background "Dreaming" (`agent-scheduler`).
- **Phase 4 (Done):** 3-Pane **Omni Agent Desktop App** (`omni-desktop`) with Workspace Explorer, Code Preview, Sandboxed Terminal, Parallel Swarm UI, Endpoint/Role Manager, and Local-First Memory Viewer.

## License
MIT — see [LICENSE](LICENSE).
