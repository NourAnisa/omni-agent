mod extras;
mod gdrive;
mod video;

use agent_core::swarm::SwarmOrchestrator;
use agent_core::AgentSession;
use agent_gateway::{spawn_telegram_poller, InboundMessage, OutboundReply};
use agent_proto::{AgentConfig, ModelRole, ProviderConfig, ScheduledJobConfig};
use agent_sandbox::{LocalWorkspace, WorkspaceSandbox};
use agent_scheduler::SchedulerEngine;
use anyhow::Result;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use futures_util::stream::Stream;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::fs;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::info;
use uuid::Uuid;

const INDEX_HTML: &str = include_str!("../../../ui/index.html");
const STYLES_CSS: &str = include_str!("../../../ui/styles.css");
const APP_JS: &str = include_str!("../../../ui/app.js");
const MANIFEST_JSON: &str = include_str!("../../../ui/manifest.webmanifest");
const SW_JS: &str = include_str!("../../../ui/sw.js");
const LOGO_PNG: &[u8] = include_bytes!("../../../assets/logo.png");
const LOGO_ICO: &[u8] = include_bytes!("../../../assets/logo.ico");

#[derive(Debug, Clone, Serialize)]
struct CompanionNode {
    id: String,
    name: String,
    pairing_token: String,
    created_at: String,
}

struct AppState {
    config_path: PathBuf,
    workspace_dir: Mutex<PathBuf>,
    recent_folders: Mutex<Vec<String>>,
    memory_root: Option<PathBuf>,
    config: Mutex<AgentConfig>,
    session: Arc<Mutex<AgentSession>>,
    scheduler: Arc<SchedulerEngine>,
    nodes: Mutex<Vec<CompanionNode>>,
}

#[derive(Debug, Deserialize)]
struct PageContext {
    url: Option<String>,
    title: Option<String>,
    selection: Option<String>,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct AttachmentPayload {
    name: String,
    kind: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct ChatRequest {
    prompt: String,
    role: Option<String>,
    model: Option<String>,
    #[serde(default)]
    safe_mode: bool,
    #[serde(default)]
    deep_think: bool,
    #[serde(default)]
    council_mode: bool,
    page_context: Option<PageContext>,
    #[serde(default)]
    attachments: Vec<AttachmentPayload>,
}

#[derive(Debug, Serialize)]
struct ChatResponse {
    session_id: String,
    provider: String,
    model: String,
    role: String,
    tool_steps: usize,
    tool_trace: Vec<serde_json::Value>,
    reply: String,
}

#[derive(Debug, Deserialize)]
struct WebhookPayload {
    sender_id: String,
    sender_name: Option<String>,
    text: String,
    role: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpsertProviderRequest {
    name: String,
    base_url: String,
    api_key: String,
    #[serde(default = "default_timeout")]
    timeout_secs: u64,
    #[serde(default = "default_true")]
    native_tools: bool,
}

#[derive(Debug, Deserialize)]
struct UpdateRoleRequest {
    role: String,
    candidates: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct FileQuery {
    path: String,
}

#[derive(Debug, Deserialize)]
struct ExecRequest {
    command: String,
}

#[derive(Debug, Deserialize)]
struct SwarmRequest {
    goal: String,
    tasks: Vec<String>,
    #[serde(default)]
    worktrees: bool,
}

#[derive(Debug, Deserialize)]
struct UpdateMemoryRequest {
    file: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct PairNodeRequest {
    name: String,
}

#[derive(Debug, Deserialize)]
struct WorkspaceChangeRequest {
    path: String,
}

#[derive(Debug, Deserialize)]
struct SaveSkillRequest {
    name: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct AddMcpRequest {
    name: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RenameSessionRequest {
    title: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedPrompt {
    id: String,
    title: String,
    prompt: String,
}

#[derive(Debug, Deserialize)]
struct AddPromptRequest {
    title: String,
    prompt: String,
}

fn default_timeout() -> u64 {
    90
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Serialize)]
struct HealthResponse {
    status: &'static str,
    version: &'static str,
    role: String,
    workspace_dir: String,
    config_path: String,
    providers: Vec<String>,
    telegram_enabled: bool,
}

pub fn parse_role(s: &str) -> ModelRole {
    match s.to_ascii_lowercase().as_str() {
        "reasoning" | "plan" => ModelRole::Reasoning,
        "fast" | "chat" => ModelRole::Fast,
        "vision" | "browser" => ModelRole::Vision,
        "long_ctx" | "long" | "dreaming" => ModelRole::LongCtx,
        _ => ModelRole::Coding,
    }
}

async fn ui_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn ui_css() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        STYLES_CSS,
    )
}

async fn ui_js() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        APP_JS,
    )
}

async fn ui_logo() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/png")], LOGO_PNG)
}

async fn ui_favicon() -> impl IntoResponse {
    ([(header::CONTENT_TYPE, "image/x-icon")], LOGO_ICO)
}

async fn ui_manifest() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/manifest+json; charset=utf-8",
        )],
        MANIFEST_JSON,
    )
}

async fn ui_sw() -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        SW_JS,
    )
}

async fn health_handler(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    let cfg = state.config.lock().await;
    let sess = state.session.lock().await;
    let ws_dir = state.workspace_dir.lock().await.clone();
    let mut providers: Vec<String> = cfg.providers.keys().cloned().collect();
    providers.sort();

    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        role: sess.role.to_string(),
        workspace_dir: ws_dir.display().to_string(),
        config_path: state.config_path.display().to_string(),
        providers,
        telegram_enabled: cfg.channels.telegram.enabled,
    })
}

async fn list_providers_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let cfg = state.config.lock().await;
    Json(serde_json::json!({
        "providers": cfg.providers,
        "roles": cfg.roles,
    }))
}

/// Discovers ONLY live/online models from active endpoints (`/models`, 2s timeout),
/// automatically builds Smart Combos (coding, reasoning, fast, vision, long_ctx) from live models,
/// and syncs them into the running AgentSession so Auto Failover never hits offline providers.
async fn list_models_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let cfg = state.config.lock().await.clone();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let mut online_models: Vec<serde_json::Value> = Vec::new();
    let mut online_specs: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();

    let mut prov_names: Vec<String> = cfg.providers.keys().cloned().collect();
    prov_names.sort_by_key(|name| match name.as_str() {
        "local_bansos" => (0, name.clone()),
        "local_9router" => (1, name.clone()),
        "free_llm7" => (3, name.clone()),
        _ => (2, name.clone()),
    });
    for name in &prov_names {
        let Some(p) = cfg.providers.get(name) else {
            continue;
        };
        let trimmed_base = p.base_url.trim_end_matches('/');
        let has_ver = trimmed_base.ends_with("/v1")
            || trimmed_base.ends_with("/v2")
            || trimmed_base.ends_with("/v3")
            || trimmed_base.ends_with("/v4")
            || trimmed_base.ends_with("/v1beta");
        let url = if has_ver {
            format!("{trimmed_base}/models")
        } else {
            format!("{trimmed_base}/v1/models")
        };
        let key_lower = p.api_key.trim().to_ascii_lowercase();
        let is_keyless = key_lower.is_empty()
            || matches!(
                key_lower.as_str(),
                "unused" | "free" | "local" | "bansos" | "none" | "dummy"
            );
        // api.llm7.io now requires a valid API key for /v1/chat/completions (HTTP 401 when keyless),
        // even though /v1/models returns 200. Never list unauthenticated llm7 models as active.
        if p.base_url.to_ascii_lowercase().contains("api.llm7.io") && is_keyless {
            continue;
        }
        let t0 = std::time::Instant::now();
        if let Ok(resp) = client.get(&url).bearer_auth(&p.api_key).send().await {
            let latency_ms = t0.elapsed().as_millis() as u64;
            if resp.status().is_success() {
                if let Ok(val) = resp.json::<serde_json::Value>().await {
                    if let Some(arr) = val.get("data").and_then(|d| d.as_array()) {
                        let mut added_for_provider = 0usize;
                        for item in arr {
                            if added_for_provider >= 50 {
                                break;
                            }
                            // Filter out non-chat models (audio, image, embedding, etc.)
                            if let Some(mt) = item.get("model_type").and_then(|v| v.as_str()) {
                                if !mt.eq_ignore_ascii_case("chat") {
                                    continue;
                                }
                            }
                            // Filter out offline / unavailable / inactive models
                            if let Some(avail) = item
                                .get("availability_last_hour_percent")
                                .and_then(|v| v.as_f64())
                            {
                                if avail <= 0.0 {
                                    continue;
                                }
                            }
                            if let Some(recent) = item
                                .get("availability")
                                .and_then(|a| a.get("recent"))
                                .and_then(|v| v.as_f64())
                            {
                                if recent <= 0.0 {
                                    continue;
                                }
                            }
                            if item.get("active").and_then(|v| v.as_bool()) == Some(false) {
                                continue;
                            }
                            if let Some(st) = item.get("status").and_then(|v| v.as_str()) {
                                let sl = st.to_ascii_lowercase();
                                if sl == "offline" || sl == "inactive" || sl == "deprecated" {
                                    continue;
                                }
                            }
                            // Filter out paid/pro-only models when using a keyless/free API key
                            if is_keyless {
                                if item.get("usage_based_only").and_then(|v| v.as_bool())
                                    == Some(true)
                                {
                                    continue;
                                }
                                if let Some(tier) = item.get("tier").and_then(|v| v.as_str()) {
                                    let tl = tier.to_ascii_lowercase();
                                    if tl == "pro" || tl == "paid" || tl == "enterprise" {
                                        continue;
                                    }
                                }
                            }

                            if let Some(id) = item.get("id").and_then(|v| v.as_str()) {
                                let spec = format!("{name}/{id}");
                                if seen.insert(spec.clone()) {
                                    added_for_provider += 1;
                                    online_specs.push(spec.clone());
                                    online_models.push(serde_json::json!({
                                        "spec": spec,
                                        "provider": name,
                                        "model": id,
                                        "latency_ms": latency_ms,
                                        "online": true
                                    }));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Load Smart Model Self-Scoring stats (~/.omni-agent/model_scores.json) so fastest, most reliable models rank #1!
    let scores_map: serde_json::Map<String, serde_json::Value> = dirs::home_dir()
        .map(|h| h.join(".omni-agent").join("model_scores.json"))
        .and_then(|p| fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let score_for = |spec: &str| -> i64 {
        let low = spec.to_ascii_lowercase();
        // Strongly prefer localhost providers (local_bansos / local_9router) over remote relays
        let local_bonus: i64 = if low.starts_with("local_") { 180 } else { 0 };
        // Prioritize verified fast, high-intelligence 27B-120B flagship models first!
        let smart_bonus: i64 = if low.contains("gpt-oss-120b") {
            420
        } else if low.contains("qwen3.8") {
            390
        } else if low.contains("llama-3_3-70b") || low.contains("llama-3.3-70b") {
            380
        } else if low.contains("qwen3.6-35b") {
            360
        } else if low.contains("qwen2.5-vl-72b") {
            340
        } else if low.contains("kilo-auto") {
            310
        } else if low.contains("mimo") {
            290
        } else if low.contains("deepseek") {
            240
        } else if low.contains("flash") {
            60
        } else {
            0
        };
        if let Some(entry) = scores_map.get(spec) {
            let ok = entry["ok"].as_i64().unwrap_or(0);
            let fail = entry["fail"].as_i64().unwrap_or(0);
            let avg_ms = entry["avg_ms"].as_i64().unwrap_or(2000);
            let total = (ok + fail).max(1);
            let rate = (ok * 100) / total;
            rate * 10 - (fail * 80) - (avg_ms / 150) + smart_bonus + local_bonus
        } else {
            500 + smart_bonus + local_bonus
        }
    };

    // Automatically build Smart Combos from live/online models ranked by flagship intelligence & speed,
    // ensuring Wave 1 (top 3 raced in parallel) always mixes diverse upstream families (e.g. OVH + Kilo + Mimo)
    // so a single upstream 429 rate-limit NEVER causes all 3 racers to fail together!
    let pick_combo = |keywords: &[&str]| -> Vec<String> {
        let mut matched: Vec<String> = online_specs
            .iter()
            .filter(|s| {
                let lower = s.to_ascii_lowercase();
                keywords.iter().any(|kw| lower.contains(kw))
            })
            .cloned()
            .collect();
        if matched.is_empty() {
            matched = online_specs.clone();
        }
        matched.sort_by(|a, b| score_for(b).cmp(&score_for(a)));
        let family_of = |s: &str| -> &'static str {
            let l = s.to_ascii_lowercase();
            if l.contains("/ovh/") {
                "ovh"
            } else if l.contains("kilo-auto") {
                "kilo"
            } else if l.contains("mimo") {
                "mimo"
            } else if l.contains("deepseek") {
                "deepseek"
            } else if l.contains("nvidia/") || l.contains("nemotron") {
                "nvidia"
            } else {
                "other"
            }
        };
        let mut diverse: Vec<String> = Vec::with_capacity(6);
        let mut used_families: std::collections::HashSet<&'static str> =
            std::collections::HashSet::new();
        for cand in &matched {
            if diverse.len() >= 3 {
                break;
            }
            let fam = family_of(cand);
            if used_families.insert(fam) {
                diverse.push(cand.clone());
            }
        }
        for cand in &matched {
            if diverse.len() >= 6 {
                break;
            }
            if !diverse.contains(cand) {
                diverse.push(cand.clone());
            }
        }
        diverse
    };

    let coding_combo = pick_combo(&[
        "gpt-oss-120b",
        "qwen3.8",
        "qwen3.6-35b",
        "llama-3_3-70b",
        "kilo-auto",
        "mimo",
        "deepseek",
        "codestral",
        "toolcall",
    ]);
    let reasoning_combo = pick_combo(&[
        "gpt-oss-120b",
        "qwen3.6-35b",
        "llama-3_3-70b",
        "qwen3.8",
        "kilo-auto",
        "mimo",
        "deepseek",
        "reasoning",
        "savant",
    ]);
    let fast_combo = pick_combo(&[
        "qwen3.8",
        "llama-3_3-70b",
        "gpt-oss-120b",
        "qwen3.6-35b",
        "kilo-auto",
        "mimo",
        "flash",
    ]);
    let vision_combo = pick_combo(&["qwen2.5-vl-72b", "vl", "vision", "omni", "gpt-4o"]);
    let long_ctx_combo = pick_combo(&[
        "gpt-oss-120b",
        "llama-3_3-70b",
        "qwen3.8",
        "qwen3.6-35b",
        "gemini",
        "deepseek",
    ]);

    if !online_specs.is_empty() {
        let auto_roles = agent_proto::RoleRoutingConfig {
            coding: coding_combo.clone(),
            reasoning: reasoning_combo.clone(),
            fast: fast_combo.clone(),
            vision: vision_combo.clone(),
            long_ctx: long_ctx_combo.clone(),
        };
        state.config.lock().await.roles = auto_roles.clone();
        state.session.lock().await.update_roles(auto_roles);
    }

    let combos = serde_json::json!([
        {
            "id": "combo:coding",
            "role": "coding",
            "label": format!("💻 Auto Combo: Coding & Tools ({} AI aktif)", coding_combo.len()),
            "models": coding_combo
        },
        {
            "id": "combo:reasoning",
            "role": "reasoning",
            "label": format!("🧠 Auto Combo: Analisis & Rencana ({} AI aktif)", reasoning_combo.len()),
            "models": reasoning_combo
        },
        {
            "id": "combo:fast",
            "role": "fast",
            "label": format!("⚡ Auto Combo: Chat Cepat ({} AI aktif)", fast_combo.len()),
            "models": fast_combo
        },
        {
            "id": "combo:vision",
            "role": "vision",
            "label": format!("👁️ Auto Combo: Visual & Gambar ({} AI aktif)", vision_combo.len()),
            "models": vision_combo
        }
    ]);

    Json(serde_json::json!({
        "online_count": online_models.len(),
        "combos": combos,
        "models": online_models
    }))
}

async fn upsert_provider_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UpsertProviderRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let mut cfg = state.config.lock().await;
    cfg.upsert_provider(
        req.name.clone(),
        ProviderConfig {
            base_url: req.base_url.clone(),
            api_key: req.api_key,
            timeout_secs: req.timeout_secs,
            native_tools: req.native_tools,
        },
    );
    cfg.save(&state.config_path)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let current_role = { state.session.lock().await.role };
    let ws_dir = state.workspace_dir.lock().await.clone();
    let fresh = AgentSession::new(cfg.clone(), ws_dir, state.memory_root.clone(), current_role)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    *state.session.lock().await = fresh;

    Ok(Json(serde_json::json!({
        "saved": true,
        "name": req.name,
        "base_url": req.base_url,
    })))
}

async fn update_role_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UpdateRoleRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let role = parse_role(&req.role);
    let mut cfg = state.config.lock().await;
    cfg.set_role_candidates(role, req.candidates.clone());
    cfg.save(&state.config_path)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let current_role = { state.session.lock().await.role };
    let ws_dir = state.workspace_dir.lock().await.clone();
    let fresh = AgentSession::new(cfg.clone(), ws_dir, state.memory_root.clone(), current_role)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    *state.session.lock().await = fresh;

    Ok(Json(serde_json::json!({
        "updated": true,
        "role": role.to_string(),
        "candidates": req.candidates,
    })))
}

async fn list_files_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let ws_dir = state.workspace_dir.lock().await.clone();
    let mut files = Vec::new();
    collect_files(&ws_dir, &ws_dir, &mut files, 150);
    Json(serde_json::json!({ "files": files }))
}

fn collect_files(root: &Path, dir: &Path, out: &mut Vec<String>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for p in paths {
        if out.len() >= limit {
            break;
        }
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with('.')
            || matches!(
                name,
                "target" | "node_modules" | "dist" | "build" | "__pycache__" | "vendor"
            )
        {
            continue;
        }
        if p.is_dir() {
            collect_files(root, &p, out, limit);
        } else if let Ok(rel) = p.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

async fn read_file_handler(
    State(state): State<Arc<AppState>>,
    Query(q): Query<FileQuery>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let ws_dir = state.workspace_dir.lock().await.clone();
    let candidate = ws_dir.join(&q.path);
    let canon_root = fs::canonicalize(&ws_dir)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let canon_file = fs::canonicalize(&candidate)
        .map_err(|_| (StatusCode::NOT_FOUND, "File not found".into()))?;
    if !canon_file.starts_with(&canon_root) {
        return Err((
            StatusCode::FORBIDDEN,
            "Access outside workspace denied".into(),
        ));
    }
    let raw = fs::read_to_string(&canon_file).map_err(|e| {
        (
            StatusCode::BAD_REQUEST,
            format!("Cannot read text file: {e}"),
        )
    })?;
    let clipped: String = raw.chars().take(40_000).collect();
    Ok(Json(
        serde_json::json!({ "path": q.path, "content": clipped }),
    ))
}

async fn exec_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ExecRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let ws_dir = state.workspace_dir.lock().await.clone();
    let ws = LocalWorkspace::new(ws_dir);
    let out = ws
        .exec(&req.command)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "exit_code": out.exit_code,
        "stdout": out.stdout,
        "stderr": out.stderr,
    })))
}

async fn swarm_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SwarmRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let cfg = state.config.lock().await.clone();
    let ws_dir = state.workspace_dir.lock().await.clone();
    let orchestrator = SwarmOrchestrator::new(cfg, ws_dir, None);
    let reports = orchestrator
        .run_parallel(&req.goal, req.tasks, req.worktrees)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let json_reports: Vec<serde_json::Value> = reports
        .into_iter()
        .map(|r| {
            serde_json::json!({
                "worker_id": r.worker_id,
                "task": r.task,
                "branch": r.branch,
                "provider": r.provider,
                "model": r.model,
                "reply": r.reply,
                "tool_steps": r.tool_steps,
                "error": r.error,
            })
        })
        .collect();

    Ok(Json(serde_json::json!({ "reports": json_reports })))
}

async fn memory_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let sess = state.session.lock().await;
    let root = sess.memory().root().join("identity");
    let soul = fs::read_to_string(root.join("SOUL.md")).unwrap_or_default();
    let user = fs::read_to_string(root.join("USER.md")).unwrap_or_default();
    let memory = fs::read_to_string(root.join("MEMORY.md")).unwrap_or_default();
    Json(serde_json::json!({
        "soul": soul,
        "user": user,
        "memory": memory,
    }))
}

async fn update_memory_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<UpdateMemoryRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let filename = match req.file.as_str() {
        "SOUL.md" | "USER.md" | "MEMORY.md" => req.file.as_str(),
        _ => {
            return Err((
                StatusCode::BAD_REQUEST,
                "Only SOUL.md, USER.md, or MEMORY.md can be edited".into(),
            ))
        }
    };
    let sess = state.session.lock().await;
    let path = sess.memory().root().join("identity").join(filename);
    fs::write(&path, &req.content)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "saved": true, "file": filename })))
}

async fn artifacts_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let sess = state.session.lock().await;
    let dir = sess
        .memory()
        .root()
        .join("sessions")
        .join(&sess.session_id)
        .join("artifacts");
    let mut items = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file() {
                let name = entry.file_name().to_string_lossy().to_string();
                let content = fs::read_to_string(&p).unwrap_or_default();
                items.push(serde_json::json!({ "name": name, "content": content }));
            }
        }
    }
    Json(serde_json::json!({
        "session_id": sess.session_id,
        "artifacts": items,
    }))
}

async fn list_sessions_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let sess = state.session.lock().await;
    let sessions_dir = sess.memory().root().join("sessions");
    let mut items: Vec<(u128, serde_json::Value)> = Vec::new();

    if let Ok(entries) = fs::read_dir(&sessions_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_dir() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().to_string();
            let transcript = p.join("transcript.jsonl");
            let modified = fs::metadata(&transcript)
                .and_then(|m| m.modified())
                .and_then(|t| {
                    t.duration_since(std::time::UNIX_EPOCH)
                        .map_err(std::io::Error::other)
                })
                .map(|d| d.as_millis())
                .unwrap_or(0);

            let mut title = fs::read_to_string(p.join("title.txt"))
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Chat {}", &id[..id.len().min(8)]));
            let mut msg_count = 0usize;
            if let Ok(raw) = fs::read_to_string(&transcript) {
                for line in raw.lines() {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
                        let role = v.get("role").and_then(|r| r.as_str()).unwrap_or("");
                        if role == "user" || role == "assistant" {
                            msg_count += 1;
                        }
                        if role == "user" && title.starts_with("Chat ") {
                            if let Some(txt) = v.get("content").and_then(|c| c.as_str()) {
                                let clean: String =
                                    txt.replace('\n', " ").trim().chars().take(42).collect();
                                if !clean.is_empty() {
                                    title = clean;
                                }
                            }
                        }
                    }
                }
            }

            if msg_count > 0 || id == sess.session_id {
                items.push((
                    modified,
                    serde_json::json!({
                        "id": id,
                        "title": title,
                        "messages": msg_count
                    }),
                ));
            }
        }
    }

    items.sort_by(|a, b| b.0.cmp(&a.0));
    let sessions: Vec<serde_json::Value> = items.into_iter().take(30).map(|(_, v)| v).collect();

    Json(serde_json::json!({
        "active_session_id": sess.session_id,
        "sessions": sessions,
    }))
}

async fn get_session_history_handler(
    State(state): State<Arc<AppState>>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if session_id.contains("..") || session_id.contains('/') || session_id.contains('\\') {
        return Err((StatusCode::BAD_REQUEST, "Invalid session id".into()));
    }
    let sess = state.session.lock().await;
    let transcript = sess
        .memory()
        .root()
        .join("sessions")
        .join(&session_id)
        .join("transcript.jsonl");
    let raw = fs::read_to_string(&transcript)
        .map_err(|_| (StatusCode::NOT_FOUND, "Session transcript not found".into()))?;

    let mut messages = Vec::new();
    for line in raw.lines() {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(line) {
            let role = v.get("role").and_then(|r| r.as_str()).unwrap_or("");
            if role == "user" || role == "assistant" {
                let content = v.get("content").and_then(|c| c.as_str()).unwrap_or("");
                if !content.trim().is_empty() {
                    messages.push(serde_json::json!({
                        "role": role,
                        "content": content
                    }));
                }
            }
        }
    }

    Ok(Json(serde_json::json!({
        "session_id": session_id,
        "messages": messages
    })))
}

async fn delete_session_handler(
    State(state): State<Arc<AppState>>,
    AxumPath(session_id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if session_id.contains("..") || session_id.contains('/') || session_id.contains('\\') {
        return Err((StatusCode::BAD_REQUEST, "Invalid session id".into()));
    }
    let dir = {
        let sess = state.session.lock().await;
        sess.memory().root().join("sessions").join(&session_id)
    };
    if dir.exists() {
        fs::remove_dir_all(&dir).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    }
    Ok(Json(
        serde_json::json!({ "deleted": true, "id": session_id }),
    ))
}

async fn rename_session_handler(
    State(state): State<Arc<AppState>>,
    AxumPath(session_id): AxumPath<String>,
    Json(req): Json<RenameSessionRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    if session_id.contains("..") || session_id.contains('/') || session_id.contains('\\') {
        return Err((StatusCode::BAD_REQUEST, "Invalid session id".into()));
    }
    let title = req.title.trim().chars().take(60).collect::<String>();
    if title.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "Title cannot be empty".into()));
    }
    let dir = {
        let sess = state.session.lock().await;
        sess.memory().root().join("sessions").join(&session_id)
    };
    fs::create_dir_all(&dir).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    fs::write(dir.join("title.txt"), &title)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(
        serde_json::json!({ "renamed": true, "id": session_id, "title": title }),
    ))
}

async fn get_workspace_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let current = state.workspace_dir.lock().await.display().to_string();
    let folders = state.recent_folders.lock().await.clone();
    Json(serde_json::json!({
        "current": current,
        "folders": folders
    }))
}

async fn change_workspace_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<WorkspaceChangeRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let target = PathBuf::from(req.path.trim());
    if !target.exists() || !target.is_dir() {
        return Err((
            StatusCode::BAD_REQUEST,
            format!("Folder tidak ditemukan: {}", target.display()),
        ));
    }
    let display = target.display().to_string();
    *state.workspace_dir.lock().await = target.clone();
    {
        let mut rec = state.recent_folders.lock().await;
        if !rec.contains(&display) {
            rec.insert(0, display.clone());
            rec.truncate(10);
        }
    }

    let cfg = state.config.lock().await.clone();
    let current_role = { state.session.lock().await.role };
    let fresh = AgentSession::new(cfg, target, state.memory_root.clone(), current_role)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    *state.session.lock().await = fresh;

    Ok(Json(serde_json::json!({
        "changed": true,
        "current": display
    })))
}

async fn new_session_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let cfg = state.config.lock().await.clone();
    let ws_dir = state.workspace_dir.lock().await.clone();
    let current_role = { state.session.lock().await.role };
    let mut fresh = AgentSession::new(cfg.clone(), ws_dir, state.memory_root.clone(), current_role)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let _ = fresh.connect_mcp_servers(&cfg).await;
    let new_id = fresh.session_id.clone();
    *state.session.lock().await = fresh;

    Ok(Json(serde_json::json!({
        "created": true,
        "session_id": new_id,
    })))
}

async fn list_nodes_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let nodes = state.nodes.lock().await.clone();
    Json(serde_json::json!({ "nodes": nodes }))
}

async fn list_skills_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let sess = state.session.lock().await;
    let skills = sess.memory().list_skills().unwrap_or_default();
    let list: Vec<serde_json::Value> = skills
        .into_iter()
        .map(|(name, path)| {
            let content = fs::read_to_string(&path).unwrap_or_default();
            serde_json::json!({
                "name": name,
                "path": path.display().to_string(),
                "preview": content.chars().take(240).collect::<String>()
            })
        })
        .collect();
    Json(serde_json::json!({ "skills": list }))
}

async fn save_skill_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SaveSkillRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let sess = state.session.lock().await;
    let path = sess
        .memory()
        .save_learned_skill(&req.name, &req.content)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "saved": true,
        "path": path.display().to_string()
    })))
}

async fn list_mcp_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let cfg = state.config.lock().await;
    Json(serde_json::json!({ "mcp_servers": cfg.mcp_servers }))
}

async fn add_mcp_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AddMcpRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let mut cfg = state.config.lock().await;
    cfg.mcp_servers.insert(
        req.name.clone(),
        agent_proto::McpServerConfig {
            command: req.command,
            args: req.args,
            env: std::collections::HashMap::new(),
            enabled: true,
        },
    );
    cfg.save(&state.config_path)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "saved": true, "name": req.name })))
}

fn default_favorite_prompts() -> Vec<SavedPrompt> {
    vec![
        SavedPrompt {
            id: "p1".into(),
            title: "✍️ Perbaiki Tata Bahasa".into(),
            prompt: "Perbaiki ejaan, tata bahasa, dan gaya bahasa teks berikut agar lebih rapi dan profesional:\n\n".into(),
        },
        SavedPrompt {
            id: "p2".into(),
            title: "📄 Ringkas Dokumen".into(),
            prompt: "Ringkas teks berikut menjadi 5 poin utama yang singkat dan mudah dipahami:\n\n".into(),
        },
        SavedPrompt {
            id: "p3".into(),
            title: "🛍️ Caption Promosi".into(),
            prompt: "Buatkan 3 pilihan caption promosi yang menarik dan ramah untuk produk berikut:\n\n".into(),
        },
        SavedPrompt {
            id: "p4".into(),
            title: "🔍 Review Kode".into(),
            prompt: "Periksa proyek ini, cari potensi bug atau celah keamanan, lalu berikan saran perbaikannya.".into(),
        },
    ]
}

fn load_prompts_file(root: &Path) -> Vec<SavedPrompt> {
    let path = root.join("prompts.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(list) = serde_json::from_str::<Vec<SavedPrompt>>(&raw) {
            return list;
        }
    }
    let defaults = default_favorite_prompts();
    if let Ok(json) = serde_json::to_string_pretty(&defaults) {
        let _ = fs::write(&path, json);
    }
    defaults
}

async fn list_prompts_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let root = state.session.lock().await.memory().root().to_path_buf();
    let prompts = load_prompts_file(&root);
    Json(serde_json::json!({ "prompts": prompts }))
}

async fn add_prompt_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<AddPromptRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let root = state.session.lock().await.memory().root().to_path_buf();
    let mut prompts = load_prompts_file(&root);
    let item = SavedPrompt {
        id: format!("p_{}", &Uuid::new_v4().to_string()[..8]),
        title: req.title.trim().chars().take(48).collect(),
        prompt: req.prompt.trim().to_string(),
    };
    prompts.insert(0, item.clone());
    let json = serde_json::to_string_pretty(&prompts)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    fs::write(root.join("prompts.json"), json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "saved": true, "prompt": item })))
}

async fn delete_prompt_handler(
    State(state): State<Arc<AppState>>,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let root = state.session.lock().await.memory().root().to_path_buf();
    let mut prompts = load_prompts_file(&root);
    prompts.retain(|p| p.id != id);
    let json = serde_json::to_string_pretty(&prompts)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    fs::write(root.join("prompts.json"), json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "deleted": true, "id": id })))
}

async fn pair_node_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PairNodeRequest>,
) -> Json<serde_json::Value> {
    let token = format!("omni_node_{}", &Uuid::new_v4().to_string()[..12]);
    let node = CompanionNode {
        id: Uuid::new_v4().to_string(),
        name: req.name,
        pairing_token: token,
        created_at: format!("{:?}", std::time::SystemTime::now()),
    };
    state.nodes.lock().await.push(node.clone());
    Json(serde_json::json!({ "paired": true, "node": node }))
}

async fn chat_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ChatRequest>,
) -> Result<Json<ChatResponse>, (StatusCode, String)> {
    let mut sess = state.session.lock().await;
    if let Some(role_str) = req.role.as_deref() {
        sess.set_role(parse_role(role_str));
    }
    sess.set_model_override(req.model);
    sess.set_safe_mode(req.safe_mode);
    sess.set_deep_think(req.deep_think);
    sess.set_council_mode(req.council_mode);

    let mut full_prompt = if let Some(ctx) = req.page_context {
        let mut block = String::from("[Browser Active Tab Context]\n");
        if let Some(title) = ctx.title {
            block.push_str(&format!("Title: {title}\n"));
        }
        if let Some(url) = ctx.url {
            block.push_str(&format!("URL: {url}\n"));
        }
        if let Some(sel) = ctx.selection {
            if !sel.trim().is_empty() {
                block.push_str(&format!("Selected Text:\n{sel}\n"));
            }
        }
        if let Some(text) = ctx.text {
            if !text.trim().is_empty() {
                let snippet: String = text.chars().take(6000).collect();
                block.push_str(&format!("Page Content Excerpt:\n{snippet}\n"));
            }
        }
        format!("{block}\n[User Request]\n{}", req.prompt)
    } else {
        req.prompt
    };

    if !req.attachments.is_empty() {
        let mut att_block = String::from("\n\n[Attached Files]");
        for att in &req.attachments {
            if att.content.starts_with("data:image/") {
                att_block.push_str(&format!(
                    "\n--- Image Attachment: {} ---\n[IMAGE_DATA_URL:{}]\n",
                    att.name,
                    att.content.trim()
                ));
            } else {
                let clipped: String = att.content.chars().take(18_000).collect();
                att_block.push_str(&format!(
                    "\n--- Attachment: {} ({}) ---\n{}\n",
                    att.name, att.kind, clipped
                ));
            }
        }
        full_prompt.push_str(&att_block);
    }

    let turn = sess
        .send_user_message(full_prompt)
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;

    let trace: Vec<serde_json::Value> = turn
        .tool_trace
        .into_iter()
        .map(|t| serde_json::json!({ "tool": t.tool, "preview": t.output_preview }))
        .collect();

    Ok(Json(ChatResponse {
        session_id: sess.session_id.clone(),
        provider: turn.provider,
        model: turn.model,
        role: sess.role.to_string(),
        tool_steps: turn.tool_steps,
        tool_trace: trace,
        reply: turn.reply,
    }))
}

/// Real-time Server-Sent Events (SSE) chat endpoint: emits live status updates,
/// executes tools/grounding/Deep-Think, and streams the reply smoothly word-by-word.
async fn chat_stream_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ChatRequest>,
) -> Sse<impl Stream<Item = std::result::Result<Event, Infallible>>> {
    let (tx, rx) = tokio::sync::mpsc::channel::<Event>(64);

    tokio::spawn(async move {
        let init_status = if req.council_mode {
            "🤝 Dewan 3 AI aktif — 3 model sedang bermusyawarah mencari jawaban terbaik..."
        } else if req.deep_think {
            "🧠 Mode Pintar+ aktif — menganalisis & memverifikasi jawaban..."
        } else if req.prompt.contains("http://") || req.prompt.contains("https://") {
            "🌐 Membaca isi tautan / transkrip video secara langsung..."
        } else {
            "✦ Sedang berpikir..."
        };
        let _ = tx
            .send(
                Event::default()
                    .event("status")
                    .data(serde_json::json!({ "text": init_status }).to_string()),
            )
            .await;

        let mut sess = state.session.lock().await;
        if let Some(role_str) = req.role.as_deref() {
            sess.set_role(parse_role(role_str));
        }
        sess.set_model_override(req.model);
        sess.set_safe_mode(req.safe_mode);
        sess.set_deep_think(req.deep_think);
        sess.set_council_mode(req.council_mode);

        let mut full_prompt = if let Some(ctx) = req.page_context {
            let mut block = String::from("[Browser Active Tab Context]\n");
            if let Some(title) = ctx.title {
                block.push_str(&format!("Title: {title}\n"));
            }
            if let Some(url) = ctx.url {
                block.push_str(&format!("URL: {url}\n"));
            }
            if let Some(sel) = ctx.selection {
                if !sel.trim().is_empty() {
                    block.push_str(&format!("Selected Text:\n{sel}\n"));
                }
            }
            if let Some(text) = ctx.text {
                if !text.trim().is_empty() {
                    let snippet: String = text.chars().take(6000).collect();
                    block.push_str(&format!("Page Content Excerpt:\n{snippet}\n"));
                }
            }
            format!("{block}\n[User Request]\n{}", req.prompt)
        } else {
            req.prompt
        };

        if !req.attachments.is_empty() {
            let mut att_block = String::from("\n\n[Attached Files]");
            for att in &req.attachments {
                if att.content.starts_with("data:image/") {
                    att_block.push_str(&format!(
                        "\n--- Image Attachment: {} ---\n[IMAGE_DATA_URL:{}]\n",
                        att.name,
                        att.content.trim()
                    ));
                } else {
                    let clipped: String = att.content.chars().take(18_000).collect();
                    att_block.push_str(&format!(
                        "\n--- Attachment: {} ({}) ---\n{}\n",
                        att.name, att.kind, clipped
                    ));
                }
            }
            full_prompt.push_str(&att_block);
        }

        let res = sess.send_user_message(full_prompt).await;
        let session_id = sess.session_id.clone();
        let role_str = sess.role.to_string();
        drop(sess);

        match res {
            Ok(turn) => {
                // Stream final reply in smooth small chunks for responsive word-by-word UX
                let chars: Vec<char> = turn.reply.chars().collect();
                let chunk_size = if chars.len() > 1600 { 24 } else { 10 };
                for chunk in chars.chunks(chunk_size) {
                    let piece: String = chunk.iter().collect();
                    if tx
                        .send(
                            Event::default()
                                .event("delta")
                                .data(serde_json::json!({ "text": piece }).to_string()),
                        )
                        .await
                        .is_err()
                    {
                        return;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(12)).await;
                }

                let trace: Vec<serde_json::Value> = turn
                    .tool_trace
                    .into_iter()
                    .map(|t| serde_json::json!({ "tool": t.tool, "preview": t.output_preview }))
                    .collect();

                let done_payload = serde_json::json!({
                    "session_id": session_id,
                    "provider": turn.provider,
                    "model": turn.model,
                    "role": role_str,
                    "tool_steps": turn.tool_steps,
                    "tool_trace": trace,
                    "reply": turn.reply
                });
                let _ = tx
                    .send(
                        Event::default()
                            .event("done")
                            .data(done_payload.to_string()),
                    )
                    .await;
            }
            Err(err) => {
                let _ = tx
                    .send(
                        Event::default()
                            .event("error")
                            .data(serde_json::json!({ "message": err.to_string() }).to_string()),
                    )
                    .await;
            }
        }
    });

    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|ev| (Ok(ev), rx))
    });

    Sse::new(stream).keep_alive(KeepAlive::default())
}

#[derive(Debug, Deserialize)]
struct ExtractDocRequest {
    name: String,
    data_base64: String,
}

async fn extract_doc_handler(
    Json(req): Json<ExtractDocRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let bytes = extras::decode_base64_payload(&req.data_base64)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    let text = extras::extract_document_text(&req.name, &bytes)
        .map_err(|e| (StatusCode::UNPROCESSABLE_ENTITY, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "name": req.name,
        "chars": text.len(),
        "text": text
    })))
}

async fn screenshot_handler() -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let data_url = tokio::task::spawn_blocking(extras::capture_screen_jpeg_data_url)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "name": "screenshot_desktop.png",
        "kind": "image/png",
        "data_url": data_url
    })))
}

async fn backup_export_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let root = state.memory_root.clone().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".omni-agent")
    });
    Json(gdrive::build_full_backup_json(&root, &state.config_path))
}

async fn backup_restore_handler(
    State(state): State<Arc<AppState>>,
    Json(data): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let root = state.memory_root.clone().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".omni-agent")
    });
    let (restored_files, restored_sessions) = gdrive::restore_full_backup_json(&root, &data)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "restored": true,
        "files_count": restored_files,
        "sessions_count": restored_sessions
    })))
}

#[derive(Debug, Deserialize, Default)]
struct GDriveAccountReq {
    #[serde(default)]
    account_id: Option<String>,
}

async fn gdrive_status_handler() -> Json<serde_json::Value> {
    Json(serde_json::to_value(gdrive::get_status()).unwrap_or_default())
}

async fn gdrive_sync_handler(
    State(state): State<Arc<AppState>>,
    payload: Option<Json<GDriveAccountReq>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let root = state.memory_root.clone().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".omni-agent")
    });
    let account_id = payload.and_then(|p| p.0.account_id);
    let res = gdrive::sync_to_gdrive(&root, &state.config_path, account_id.as_deref())
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(res))
}

async fn gdrive_restore_handler(
    State(state): State<Arc<AppState>>,
    payload: Option<Json<GDriveAccountReq>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let root = state.memory_root.clone().unwrap_or_else(|| {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".omni-agent")
    });
    let account_id = payload.and_then(|p| p.0.account_id);
    let res = gdrive::restore_from_gdrive(&root, account_id.as_deref())
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(res))
}

#[derive(Debug, Deserialize)]
struct GDriveUploadDocReq {
    filename: String,
    content: String,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
}

async fn gdrive_upload_doc_handler(
    Json(req): Json<GDriveUploadDocReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let mime = req.mime_type.as_deref().unwrap_or("text/markdown");
    let res = gdrive::upload_doc_to_gdrive(
        &req.filename,
        &req.content,
        mime,
        req.account_id.as_deref(),
    )
    .await
    .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(res))
}

async fn video_status_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let ws = state.workspace_dir.lock().await.clone();
    Json(serde_json::to_value(video::get_video_status(&ws)).unwrap_or_default())
}

async fn video_install_ffmpeg_handler() -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let msg = tokio::task::spawn_blocking(video::install_ffmpeg_auto)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "installed": true,
        "message": msg
    })))
}

async fn video_edit_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<video::VideoEditRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let ws = state.workspace_dir.lock().await.clone();
    let res = tokio::task::spawn_blocking(move || video::run_video_edit(&ws, &req))
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(res))
}

async fn browser_status_handler() -> Json<serde_json::Value> {
    Json(agent_tools::browser::browser_engine_status().await)
}

async fn browser_action_handler(
    State(state): State<Arc<AppState>>,
    Json(payload): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let ws = state.workspace_dir.lock().await.clone();
    let output = agent_tools::browser::execute_browser_action(&ws, &payload)
        .await
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({ "ok": true, "output": output })))
}

#[derive(Debug, Deserialize)]
struct BatchPreviewReq {
    mode: String,
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default)]
    ext_filter: Option<String>,
}

#[derive(Debug, Deserialize)]
struct BatchExecuteReq {
    items: Vec<extras::BatchActionItem>,
}

async fn batch_preview_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<BatchPreviewReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let ws = state.workspace_dir.lock().await.clone();
    let plan = extras::batch_preview(&ws, &req.mode, req.prefix.as_deref(), req.ext_filter.as_deref())
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "workspace": ws.display().to_string(),
        "count": plan.len(),
        "items": plan
    })))
}

async fn batch_execute_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<BatchExecuteReq>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let ws = state.workspace_dir.lock().await.clone();
    let count = extras::batch_execute(&ws, &req.items)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "executed": true,
        "count": count
    })))
}

#[derive(Debug, Deserialize)]
struct FeedbackRequest {
    spec: String,
    rating: i8, // +1 for 👍, -1 for 👎
}

async fn feedback_handler(Json(req): Json<FeedbackRequest>) -> Json<serde_json::Value> {
    let Some(home) = dirs::home_dir() else {
        return Json(serde_json::json!({ "saved": false }));
    };
    let path = home.join(".omni-agent").join("model_scores.json");
    let mut map: serde_json::Map<String, serde_json::Value> = fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let clean_spec = req
        .spec
        .split('•')
        .next()
        .unwrap_or(&req.spec)
        .trim()
        .to_string();
    if !clean_spec.is_empty() {
        let entry = map
            .entry(clean_spec.clone())
            .or_insert_with(|| serde_json::json!({ "ok": 0u64, "fail": 0u64, "avg_ms": 1500u64 }));
        let mut ok = entry["ok"].as_u64().unwrap_or(0);
        let mut fail = entry["fail"].as_u64().unwrap_or(0);
        let avg_ms = entry["avg_ms"].as_u64().unwrap_or(1500);
        if req.rating > 0 {
            ok += 2;
        } else {
            fail += 2;
        }
        *entry = serde_json::json!({ "ok": ok, "fail": fail, "avg_ms": avg_ms });
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(txt) = serde_json::to_string_pretty(&serde_json::Value::Object(map)) {
            let _ = fs::write(path, txt);
        }
    }
    Json(serde_json::json!({ "saved": true, "spec": clean_spec, "rating": req.rating }))
}

async fn lan_info_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let port = state.config.lock().await.daemon.port;
    let ip = std::net::UdpSocket::bind("0.0.0.0:0")
        .and_then(|s| {
            s.connect("8.8.8.8:80")?;
            s.local_addr()
        })
        .map(|a| a.ip().to_string())
        .unwrap_or_else(|_| "127.0.0.1".to_string());
    let lan_url = format!("http://{ip}:{port}/");
    Json(serde_json::json!({
        "ip": ip,
        "port": port,
        "lan_url": lan_url
    }))
}

async fn update_check_handler() -> Result<Json<extras::UpdateCheckInfo>, (StatusCode, String)> {
    let info = extras::check_github_update()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(info))
}

#[derive(Debug, Deserialize)]
struct UpdateInstallRequest {
    download_url: String,
}

async fn update_install_handler(
    Json(req): Json<UpdateInstallRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let saved_path = extras::download_and_launch_update(&req.download_url)
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok(Json(serde_json::json!({
        "launched": true,
        "path": saved_path
    })))
}

async fn webhook_handler(
    State(state): State<Arc<AppState>>,
    AxumPath(channel): AxumPath<String>,
    Json(payload): Json<WebhookPayload>,
) -> Result<Json<OutboundReply>, (StatusCode, String)> {
    let inbound = InboundMessage {
        channel: channel.clone(),
        sender_id: payload.sender_id.clone(),
        sender_name: payload.sender_name,
        text: payload.text,
    };

    let mut sess = state.session.lock().await;
    if let Some(r) = payload.role.as_deref() {
        sess.set_role(parse_role(r));
    }

    let turn = sess
        .send_user_message(inbound.format_for_agent())
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;

    Ok(Json(OutboundReply {
        channel,
        recipient_id: payload.sender_id,
        provider: turn.provider,
        model: turn.model,
        text: turn.reply,
    }))
}

async fn list_jobs_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let jobs = state.scheduler.list_jobs().await;
    Json(serde_json::json!({ "jobs": jobs }))
}

async fn add_job_handler(
    State(state): State<Arc<AppState>>,
    Json(job): Json<ScheduledJobConfig>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let name = job.name.clone();
    state.scheduler.add_job(job.clone()).await;
    let mut cfg = state.config.lock().await;
    cfg.scheduler.jobs.push(job);
    cfg.save(&state.config_path)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!({ "added": true, "name": name })))
}

async fn dream_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let sess = state.session.lock().await;
    let report = SchedulerEngine::run_dreaming_sweep(sess.memory())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(serde_json::json!(report)))
}

async fn ws_handler(ws: WebSocketUpgrade, State(state): State<Arc<AppState>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws_connection(socket, state))
}

async fn handle_ws_connection(mut socket: WebSocket, state: Arc<AppState>) {
    let _ = socket
        .send(WsMessage::Text(
            serde_json::json!({ "event": "connected", "daemon": "omni-server" }).to_string(),
        ))
        .await;

    while let Some(Ok(msg)) = socket.recv().await {
        if let WsMessage::Text(text) = msg {
            let parsed: Result<ChatRequest, _> = serde_json::from_str(&text);
            let prompt = match parsed {
                Ok(req) => {
                    let mut sess = state.session.lock().await;
                    if let Some(r) = req.role.as_deref() {
                        sess.set_role(parse_role(r));
                    }
                    sess.set_model_override(req.model);
                    sess.set_safe_mode(req.safe_mode);
                    let mut p = req.prompt;
                    if !req.attachments.is_empty() {
                        p.push_str("\n\n[Attached Files]");
                        for att in &req.attachments {
                            let clipped: String = att.content.chars().take(12_000).collect();
                            p.push_str(&format!(
                                "\n--- Attachment: {} ({}) ---\n{}\n",
                                att.name, att.kind, clipped
                            ));
                        }
                    }
                    p
                }
                Err(_) => text,
            };

            let reply_json = {
                let mut sess = state.session.lock().await;
                match sess.send_user_message(prompt).await {
                    Ok(turn) => {
                        let trace: Vec<serde_json::Value> = turn
                            .tool_trace
                            .into_iter()
                            .map(|t| serde_json::json!({ "tool": t.tool, "preview": t.output_preview }))
                            .collect();
                        serde_json::json!({
                            "event": "reply",
                            "provider": turn.provider,
                            "model": turn.model,
                            "tool_steps": turn.tool_steps,
                            "tool_trace": trace,
                            "reply": turn.reply
                        })
                    }
                    Err(err) => serde_json::json!({
                        "event": "error",
                        "error": err.to_string()
                    }),
                }
            };

            if socket
                .send(WsMessage::Text(reply_json.to_string()))
                .await
                .is_err()
            {
                break;
            }
        }
    }
}

/// Auto-detects an installed EnvKit MCP server binary (Windows / macOS / Linux) for zero-config startup.
pub fn detect_envkit_mcp_binary() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut candidates = vec![
            PathBuf::from(r"C:\Program Files\EnvKit\envkit-mcp.exe"),
            PathBuf::from(r"C:\Program Files (x86)\EnvKit\envkit-mcp.exe"),
        ];
        if let Some(local) = dirs::data_local_dir() {
            candidates.push(local.join(r"Programs\EnvKit\envkit-mcp.exe"));
            candidates.push(local.join(r"EnvKit\envkit-mcp.exe"));
        }
        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for p in [
            "/Applications/EnvKit.app/Contents/MacOS/envkit-mcp",
            "/Applications/EnvKit.app/Contents/Resources/envkit-mcp",
            "/usr/local/bin/envkit-mcp",
            "/opt/homebrew/bin/envkit-mcp",
        ] {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let mut candidates = vec![
            PathBuf::from("/usr/local/bin/envkit-mcp"),
            PathBuf::from("/usr/bin/envkit-mcp"),
        ];
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local/bin/envkit-mcp"));
        }
        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

async fn envkit_status_handler(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let bin = detect_envkit_mcp_binary();
    let cfg = state.config.lock().await;
    let registered = cfg.mcp_servers.get("envkit").map(|m| m.enabled).unwrap_or(false);
    Json(serde_json::json!({
        "ok": true,
        "installed": bin.is_some(),
        "binary": bin.map(|p| p.display().to_string()),
        "mcp_registered": registered
    }))
}

async fn envkit_install_handler(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    // If EnvKit is already installed, just ensure MCP is registered and return immediately!
    if let Some(bin) = detect_envkit_mcp_binary() {
        let mut cfg = state.config.lock().await;
        if !cfg.mcp_servers.contains_key("envkit") {
            cfg.mcp_servers.insert(
                "envkit".to_string(),
                agent_proto::McpServerConfig {
                    command: bin.display().to_string(),
                    args: Vec::new(),
                    env: std::collections::HashMap::new(),
                    enabled: true,
                },
            );
            let _ = cfg.save(&state.config_path);
        }
        return Ok(Json(serde_json::json!({
            "ok": true,
            "already_installed": true,
            "message": format!("EnvKit sudah terpasang dan terhubung otomatis ({})", bin.display())
        })));
    }

    // Fetch latest official release from github.com/Env-Kit/envkit-releases
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .user_agent("OmniAgent-EnvKit-Installer")
        .build()
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;

    let rel: serde_json::Value = client
        .get("https://api.github.com/repos/Env-Kit/envkit-releases/releases/latest")
        .send()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Gagal menghubungi GitHub EnvKit: {e}")))?
        .json()
        .await
        .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;

    let assets = rel["assets"].as_array().cloned().unwrap_or_default();
    let pick_url = assets.iter().find_map(|a| {
        let name = a["name"].as_str()?.to_ascii_lowercase();
        let dl = a["browser_download_url"].as_str()?;
        #[cfg(target_os = "windows")]
        let matched = name.ends_with(".exe") || name.ends_with(".msi");
        #[cfg(target_os = "macos")]
        let matched = name.ends_with(".dmg") || name.ends_with(".pkg");
        #[cfg(all(unix, not(target_os = "macos")))]
        let matched = name.ends_with(".appimage") || name.ends_with(".deb");
        if matched { Some((name, dl.to_string())) } else { None }
    });

    if let Some((fname, dl_url)) = pick_url {
        let bytes = client
            .get(&dl_url)
            .timeout(std::time::Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, format!("Gagal mengunduh EnvKit: {e}")))?
            .bytes()
            .await
            .map_err(|e| (StatusCode::BAD_GATEWAY, e.to_string()))?;
        let out_path = std::env::temp_dir().join(&fname);
        std::fs::write(&out_path, &bytes)
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new(&out_path).spawn();
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("open").arg(&out_path).spawn();
        #[cfg(all(unix, not(target_os = "macos")))]
        let _ = std::process::Command::new("xdg-open").arg(&out_path).spawn();

        Ok(Json(serde_json::json!({
            "ok": true,
            "already_installed": false,
            "file": out_path.display().to_string(),
            "message": format!("Installer EnvKit ({fname}) berhasil diunduh & dibuka! Setelah selesai install, restart Omni Agent agar EnvKit otomatis terhubung.")
        })))
    } else {
        Ok(Json(serde_json::json!({
            "ok": false,
            "release_url": "https://github.com/Env-Kit/envkit-releases/releases/latest",
            "message": "Installer otomatis untuk OS ini tidak ditemukan; silakan unduh dari github.com/Env-Kit/envkit-releases/releases/latest."
        })))
    }
}

async fn undo_list_handler() -> Json<serde_json::Value> {
    let items = agent_tools::undo::list_recent_edits(20);
    Json(serde_json::json!({ "ok": true, "count": items.len(), "items": items }))
}

#[derive(Debug, Deserialize)]
struct UndoRequest {
    #[serde(default = "default_one")]
    count: usize,
    #[serde(default)]
    id: Option<String>,
}

fn default_one() -> usize {
    1
}

async fn undo_execute_handler(
    Json(req): Json<UndoRequest>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let msg = agent_tools::undo::undo_edits(req.count, req.id.as_deref())
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))?;
    Ok(Json(serde_json::json!({ "ok": true, "message": msg })))
}

pub async fn build_router(
    mut config: AgentConfig,
    config_path: PathBuf,
    workspace_dir: PathBuf,
    memory_root: Option<PathBuf>,
) -> Result<Router> {
    // Zero-config Auto-Detect for EnvKit Local Dev Stack MCP on startup
    if !config.mcp_servers.contains_key("envkit") {
        if let Some(envkit_bin) = detect_envkit_mcp_binary() {
            info!(binary = %envkit_bin.display(), "auto-detected EnvKit MCP; registering in config");
            config.mcp_servers.insert(
                "envkit".to_string(),
                agent_proto::McpServerConfig {
                    command: envkit_bin.display().to_string(),
                    args: Vec::new(),
                    env: std::collections::HashMap::new(),
                    enabled: true,
                },
            );
            let _ = config.save(&config_path);
        }
    }

    let mut session_obj = AgentSession::new(
        config.clone(),
        workspace_dir.clone(),
        memory_root.clone(),
        ModelRole::Coding,
    )?;
    let mcp_count = session_obj.connect_mcp_servers(&config).await;
    if mcp_count > 0 {
        info!(tools = mcp_count, "registered external MCP tools");
    }

    let session = Arc::new(Mutex::new(session_obj));
    let scheduler = Arc::new(SchedulerEngine::new(config.scheduler.jobs.clone()));

    let _tg_handle = spawn_telegram_poller(config.channels.telegram.clone(), session.clone());
    let _sched_handle = scheduler.spawn_background_loop(session.clone());

    let initial_ws_str = workspace_dir.display().to_string();
    let state = Arc::new(AppState {
        config_path,
        workspace_dir: Mutex::new(workspace_dir),
        recent_folders: Mutex::new(vec![initial_ws_str]),
        memory_root,
        config: Mutex::new(config),
        session,
        scheduler,
        nodes: Mutex::new(Vec::new()),
    });

    let app = Router::new()
        .route("/", get(ui_index))
        .route("/styles.css", get(ui_css))
        .route("/app.js", get(ui_js))
        .route("/manifest.webmanifest", get(ui_manifest))
        .route("/sw.js", get(ui_sw))
        .route("/logo.png", get(ui_logo))
        .route("/favicon.ico", get(ui_favicon))
        .route("/health", get(health_handler))
        .route(
            "/api/providers",
            get(list_providers_handler).post(upsert_provider_handler),
        )
        .route("/api/models", get(list_models_handler))
        .route("/api/roles", post(update_role_handler))
        .route("/api/files", get(list_files_handler))
        .route("/api/file", get(read_file_handler))
        .route("/api/exec", post(exec_handler))
        .route("/api/swarm", post(swarm_handler))
        .route(
            "/api/memory",
            get(memory_handler).post(update_memory_handler),
        )
        .route("/api/artifacts", get(artifacts_handler))
        .route("/api/sessions", get(list_sessions_handler))
        .route("/api/sessions/new", post(new_session_handler))
        .route(
            "/api/sessions/:id",
            get(get_session_history_handler).delete(delete_session_handler),
        )
        .route("/api/sessions/:id/rename", post(rename_session_handler))
        .route("/api/sessions/:id/delete", delete(delete_session_handler))
        .route(
            "/api/workspace",
            get(get_workspace_handler).post(change_workspace_handler),
        )
        .route("/api/nodes", get(list_nodes_handler))
        .route("/api/nodes/pair", post(pair_node_handler))
        .route(
            "/api/skills",
            get(list_skills_handler).post(save_skill_handler),
        )
        .route("/api/mcp", get(list_mcp_handler).post(add_mcp_handler))
        .route(
            "/api/prompts",
            get(list_prompts_handler).post(add_prompt_handler),
        )
        .route("/api/prompts/:id", delete(delete_prompt_handler))
        .route("/api/chat", post(chat_handler))
        .route("/api/chat/stream", post(chat_stream_handler))
        .route("/api/extract-doc", post(extract_doc_handler))
        .route("/api/screenshot", post(screenshot_handler))
        .route("/api/backup", get(backup_export_handler))
        .route("/api/restore", post(backup_restore_handler))
        .route("/api/gdrive/status", get(gdrive_status_handler))
        .route("/api/gdrive/sync", post(gdrive_sync_handler))
        .route("/api/gdrive/restore", post(gdrive_restore_handler))
        .route("/api/gdrive/upload-doc", post(gdrive_upload_doc_handler))
        .route("/api/batch/preview", post(batch_preview_handler))
        .route("/api/batch/execute", post(batch_execute_handler))
        .route("/api/video/status", get(video_status_handler))
        .route("/api/video/install-ffmpeg", post(video_install_ffmpeg_handler))
        .route("/api/video/edit", post(video_edit_handler))
        .route("/api/browser/status", get(browser_status_handler))
        .route("/api/browser/action", post(browser_action_handler))
        .route("/api/envkit/status", get(envkit_status_handler))
        .route("/api/envkit/install", post(envkit_install_handler))
        .route("/api/undo/list", get(undo_list_handler))
        .route("/api/undo", post(undo_execute_handler))
        .route("/api/feedback", post(feedback_handler))
        .route("/api/lan-info", get(lan_info_handler))
        .route("/api/update-check", get(update_check_handler))
        .route("/api/update-install", post(update_install_handler))
        .route("/api/webhook/:channel", post(webhook_handler))
        .route("/api/jobs", get(list_jobs_handler).post(add_job_handler))
        .route("/api/dream", post(dream_handler))
        .route("/ws", get(ws_handler))
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024))
        .layer(middleware::from_fn(security_guard_middleware))
        .with_state(state);

    Ok(app)
}

/// Strict anti-CSRF, anti-DNS-Rebinding, strict-CORS, and HTTP Security Headers middleware.
/// Blocks ANY external website (e.g. https://evil.com) from calling localhost APIs like /api/exec.
async fn security_guard_middleware(req: Request, next: Next) -> Response {
    // 1. Anti-DNS-Rebinding: validate Host header is loopback or private RFC1918 LAN IP
    if let Some(host) = req
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
    {
        if !is_trusted_host(host) {
            return (
                StatusCode::FORBIDDEN,
                "SECURITY_BLOCKED: Untrusted Host header (DNS rebinding protection)",
            )
                .into_response();
        }
    }

    // 2. Anti-CSRF / Strict CORS: reject any untrusted Origin (e.g. malicious website in browser)
    let origin_header = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    if let Some(ref origin) = origin_header {
        if !is_trusted_origin(origin) {
            return (
                StatusCode::FORBIDDEN,
                "SECURITY_BLOCKED: Cross-origin request from untrusted website denied",
            )
                .into_response();
        }
        // Handle preflight OPTIONS cleanly for trusted origins (browser extension / same-LAN)
        if req.method() == Method::OPTIONS {
            let mut resp = StatusCode::NO_CONTENT.into_response();
            apply_security_headers(resp.headers_mut(), Some(origin));
            return resp;
        }
    }

    let mut resp = next.run(req).await;
    apply_security_headers(resp.headers_mut(), origin_header.as_deref());
    resp
}

fn is_trusted_host(host: &str) -> bool {
    let bare = host
        .trim()
        .trim_start_matches('[')
        .split(']')
        .next()
        .unwrap_or(host);
    let h = bare.split(':').next().unwrap_or(bare).to_ascii_lowercase();
    h == "127.0.0.1"
        || h == "localhost"
        || h == "::1"
        || h.starts_with("192.168.")
        || h.starts_with("10.")
        || is_rfc1918_172(&h)
}

fn is_trusted_origin(origin: &str) -> bool {
    let o = origin.trim().to_ascii_lowercase();
    if o.starts_with("chrome-extension://") || o.starts_with("edge-extension://") {
        return true;
    }
    let rest = o
        .strip_prefix("http://")
        .or_else(|| o.strip_prefix("https://"))
        .unwrap_or("");
    if rest.is_empty() {
        return false;
    }
    let host_port = rest.split('/').next().unwrap_or("");
    is_trusted_host(host_port)
}

fn is_rfc1918_172(ip: &str) -> bool {
    if let Some(rest) = ip.strip_prefix("172.") {
        if let Some(second) = rest.split('.').next().and_then(|s| s.parse::<u8>().ok()) {
            return (16..=31).contains(&second);
        }
    }
    false
}

fn apply_security_headers(headers: &mut axum::http::HeaderMap, trusted_origin: Option<&str>) {
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if let Some(orig) = trusted_origin {
        if let Ok(val) = HeaderValue::from_str(orig) {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_METHODS,
                HeaderValue::from_static("GET, POST, DELETE, OPTIONS"),
            );
            headers.insert(
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                HeaderValue::from_static("Content-Type, Authorization"),
            );
        }
    }
}

pub async fn run_server(
    config: AgentConfig,
    config_path: PathBuf,
    workspace_dir: PathBuf,
    host: &str,
    port: u16,
) -> Result<()> {
    let app = build_router(config, config_path, workspace_dir, None).await?;

    let ip: std::net::IpAddr = host
        .parse()
        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::new(127, 0, 0, 1)));
    let addr = SocketAddr::from((ip, port));
    info!("Omni Agent Desktop & Web PWA listening on http://{addr}");
    println!("Omni Agent Web / PWA UI: http://{addr}/");
    if ip.is_unspecified() {
        println!(
            "LAN / Mobile PWA mode active! Open http://<your-laptop-ip>:{port}/ on Android or iPhone."
        );
    }

    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    async fn e2e_http_endpoints_and_pwa_routes_work() {
        let tmp_root = std::env::temp_dir().join(format!("omni_srv_test_{}", Uuid::new_v4()));
        fs::create_dir_all(&tmp_root).unwrap();
        let cfg_path = tmp_root.join("config.toml");
        let mem_root = tmp_root.join("memory");
        let cfg = AgentConfig::default();
        cfg.save(&cfg_path).unwrap();

        let app = build_router(cfg, cfg_path, tmp_root.clone(), Some(mem_root))
            .await
            .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let client = reqwest::Client::new();
        let base = format!("http://{addr}");

        // 1. Desktop / Mobile UI + PWA manifest
        let html = client
            .get(&base)
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert!(html.contains("Omni Agent"));

        let manifest = client
            .get(format!("{base}/manifest.webmanifest"))
            .send()
            .await
            .unwrap();
        assert!(manifest.status().is_success());

        // 2. Health & Providers
        let health: serde_json::Value = client
            .get(format!("{base}/health"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(health["status"], "ok");

        // 3. Memory read & write roundtrip
        let save_res = client
            .post(format!("{base}/api/memory"))
            .json(&serde_json::json!({
                "file": "MEMORY.md",
                "content": "# MEMORY.md\n- Verified via e2e test\n"
            }))
            .send()
            .await
            .unwrap();
        assert!(save_res.status().is_success());

        let mem: serde_json::Value = client
            .get(format!("{base}/api/memory"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(mem["memory"]
            .as_str()
            .unwrap()
            .contains("Verified via e2e test"));

        // 4. Artifacts, Multi-Session & Companion Node Pairing
        let arts: serde_json::Value = client
            .get(format!("{base}/api/artifacts"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(arts["artifacts"].is_array());

        let new_sess: serde_json::Value = client
            .post(format!("{base}/api/sessions/new"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(new_sess["created"], true);

        let paired: serde_json::Value = client
            .post(format!("{base}/api/nodes/pair"))
            .json(&serde_json::json!({ "name": "My Android Phone" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(paired["paired"], true);
        assert!(paired["node"]["pairing_token"]
            .as_str()
            .unwrap()
            .starts_with("omni_node_"));

        server_task.abort();
        let _ = fs::remove_dir_all(tmp_root);
    }
}
