pub mod swarm;

use agent_llm::ModelRouter;
use agent_mcp::McpStdioClient;
use agent_memory::MemoryStore;
use agent_proto::{AgentConfig, ChatMessage, ModelRole, ToolSchema};
use agent_sandbox::{LocalWorkspace, WorkspaceSandbox};
use agent_tools::{Tool, ToolContext, ToolRegistry};
use anyhow::Result;
use async_trait::async_trait;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use tracing::{info, warn};
use uuid::Uuid;

struct McpToolBridge {
    client: Arc<McpStdioClient>,
    remote_name: String,
    schema: ToolSchema,
}

#[async_trait]
impl Tool for McpToolBridge {
    fn schema(&self) -> ToolSchema {
        self.schema.clone()
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<String> {
        self.client.call_tool(&self.remote_name, args).await
    }
}

pub struct AgentSession {
    pub session_id: String,
    pub role: ModelRole,
    pub model_override: Option<String>,
    pub safe_mode: bool,
    pub deep_think: bool,
    pub max_steps: usize,
    router: ModelRouter,
    tools: ToolRegistry,
    ctx: ToolContext,
    messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone)]
pub struct ToolTraceEntry {
    pub tool: String,
    pub output_preview: String,
}

#[derive(Debug, Clone)]
pub struct TurnResult {
    pub provider: String,
    pub model: String,
    pub reply: String,
    pub tool_steps: usize,
    pub tool_trace: Vec<ToolTraceEntry>,
}

impl AgentSession {
    pub fn new(
        config: AgentConfig,
        workspace_dir: PathBuf,
        memory_root: Option<PathBuf>,
        initial_role: ModelRole,
    ) -> Result<Self> {
        let sandbox = Arc::new(LocalWorkspace::new(workspace_dir.clone()));
        Self::new_with_sandbox(config, workspace_dir, memory_root, initial_role, sandbox)
    }

    pub fn new_with_sandbox(
        config: AgentConfig,
        workspace_dir: PathBuf,
        memory_root: Option<PathBuf>,
        initial_role: ModelRole,
        sandbox: Arc<dyn WorkspaceSandbox>,
    ) -> Result<Self> {
        let session_id = Uuid::new_v4().to_string();
        let memory = MemoryStore::open(memory_root)?;
        let system_prompt = memory.build_system_prompt(&workspace_dir)?;
        let router = ModelRouter::new(config.clone())?;
        let tools = ToolRegistry::with_builtins();

        let sys_msg = ChatMessage::system(system_prompt);
        let _ = memory.append_transcript(&session_id, &sys_msg);

        let ctx = ToolContext {
            workspace_dir,
            session_id: session_id.clone(),
            memory,
            security: config.security,
            sandbox,
        };

        Ok(Self {
            session_id,
            role: initial_role,
            model_override: None,
            safe_mode: false,
            deep_think: false,
            max_steps: 12,
            router,
            tools,
            ctx,
            messages: vec![sys_msg],
        })
    }

    pub fn set_role(&mut self, role: ModelRole) {
        self.role = role;
    }

    pub fn set_safe_mode(&mut self, safe: bool) {
        self.safe_mode = safe;
    }

    pub fn set_deep_think(&mut self, enabled: bool) {
        self.deep_think = enabled;
    }

    pub fn set_model_override(&mut self, model: Option<String>) {
        self.model_override = model.filter(|s| !s.trim().is_empty());
    }

    pub fn update_roles(&mut self, roles: agent_proto::RoleRoutingConfig) {
        self.router.update_roles(roles);
    }

    pub fn memory(&self) -> &MemoryStore {
        &self.ctx.memory
    }

    /// Connects to all enabled MCP stdio servers from config and registers their tools
    /// dynamically into this session's `ToolRegistry`.
    pub async fn connect_mcp_servers(&mut self, config: &AgentConfig) -> usize {
        let mut registered = 0;
        for (server_name, srv_cfg) in &config.mcp_servers {
            if !srv_cfg.enabled {
                continue;
            }
            match McpStdioClient::connect(server_name, srv_cfg).await {
                Ok(client) => {
                    let client = Arc::new(client);
                    match client.list_tools().await {
                        Ok(schemas) => {
                            let prefix = format!("mcp_{server_name}_");
                            for schema in schemas {
                                let remote_name = schema
                                    .name
                                    .strip_prefix(&prefix)
                                    .unwrap_or(&schema.name)
                                    .to_string();
                                self.tools.register(Box::new(McpToolBridge {
                                    client: client.clone(),
                                    remote_name,
                                    schema,
                                }));
                                registered += 1;
                            }
                        }
                        Err(err) => {
                            warn!(server = %server_name, error = %err, "failed to list MCP tools");
                        }
                    }
                }
                Err(err) => {
                    warn!(server = %server_name, error = %err, "failed to connect MCP server");
                }
            }
        }
        registered
    }

    pub async fn health_check(&self) -> Vec<(String, bool, String)> {
        self.router.health_check().await
    }

    /// Keeps RAM usage bounded on long-running sessions (full history stays on disk in transcript.jsonl).
    fn prune_in_memory_history(&mut self) {
        const MAX_RAM_MESSAGES: usize = 40;
        if self.messages.len() > MAX_RAM_MESSAGES + 1 {
            let drain_end = self.messages.len() - MAX_RAM_MESSAGES;
            self.messages.drain(1..drain_end);
        }
    }

    /// Runs a full ReAct turn: automatic live web/YouTube grounding -> smart intent routing ->
    /// LLM (+ tool loop with self-correction) -> optional Deep-Think 2-pass refinement -> final reply.
    pub async fn send_user_message(&mut self, input: impl Into<String>) -> Result<TurnResult> {
        let raw_input = input.into();
        let mut tool_steps = 0;
        let mut tool_trace = Vec::new();

        // 1. Automatic Live URL / YouTube & Web-Search Grounding (works even for free models without native tools!)
        let mut enriched_input = raw_input.clone();
        let urls = extract_urls(&raw_input);
        if !urls.is_empty() {
            let mut web_ctx = String::new();
            for url in urls.into_iter().take(2) {
                if let Ok(out) = self
                    .tools
                    .execute(&self.ctx, "fetch_url", serde_json::json!({ "url": url }))
                    .await
                {
                    tool_steps += 1;
                    tool_trace.push(ToolTraceEntry {
                        tool: format!("auto:fetch_url ({url})"),
                        output_preview: out.chars().take(280).collect(),
                    });
                    let clipped: String = out.chars().take(6000).collect();
                    web_ctx.push_str(&format!("\n--- Live Content from {url} ---\n{clipped}\n"));
                }
            }
            if !web_ctx.is_empty() {
                enriched_input = format!(
                    "{raw_input}\n\n[LIVE WEB / YOUTUBE CONTEXT — ALREADY FETCHED FOR YOU]\nUse the live content below directly to answer the user accurately; do NOT claim you cannot access links:{web_ctx}"
                );
            }
        } else if needs_live_web_search(&raw_input) {
            let query: String = raw_input.chars().take(180).collect();
            if let Ok(out) = self
                .tools
                .execute(
                    &self.ctx,
                    "web_search",
                    serde_json::json!({ "query": query }),
                )
                .await
            {
                tool_steps += 1;
                tool_trace.push(ToolTraceEntry {
                    tool: "auto:web_search".to_string(),
                    output_preview: out.chars().take(280).collect(),
                });
                let clipped: String = out.chars().take(5000).collect();
                enriched_input = format!(
                    "{raw_input}\n\n[LIVE INTERNET SEARCH RESULTS — ALREADY FETCHED FOR YOU]\nUse these live search results to give an up-to-date, factual answer:\n{clipped}"
                );
            }
        }

        // Save the clean user prompt to transcript, and send enriched context to the model
        let _ = self
            .ctx
            .memory
            .append_transcript(&self.session_id, &ChatMessage::user(&raw_input));
        self.messages.push(ChatMessage::user(enriched_input));
        self.prune_in_memory_history();

        // 2. Smart Auto-Intent Routing when using Auto Combo (no manual model override)
        let effective_role = if self.model_override.is_none() {
            classify_intent_role(&raw_input, self.role)
        } else {
            self.role
        };

        let schemas = self.tools.schemas();

        for step in 0..self.max_steps {
            let resp = self
                .router
                .complete_with_override(
                    effective_role,
                    self.model_override.as_deref(),
                    &self.messages,
                    &schemas,
                )
                .await?;

            if resp.tool_calls.is_empty() {
                let mut final_reply = resp.content;
                let mut final_provider = resp.provider;
                let mut final_model = resp.model;

                // 3. Optional Deep-Think ("🧠 Pintar+") 2-Pass Self-Critique & Synthesis
                if self.deep_think && !final_reply.trim().is_empty() {
                    let refine_messages = vec![
                        ChatMessage::system(
                            "You are Omni Agent's Deep-Think Verifier. Review the user's request and the draft answer below. Fix any factual errors, logic gaps, bugs, or missing nuances, and rewrite it into a sharper, clearer, well-structured final response in the same language as the user. Output ONLY the improved final response.",
                        ),
                        ChatMessage::user(format!(
                            "User request:\n{raw_input}\n\nDraft answer:\n{final_reply}"
                        )),
                    ];
                    if let Ok(refined) = self
                        .router
                        .complete_with_override(ModelRole::Reasoning, None, &refine_messages, &[])
                        .await
                    {
                        if !refined.content.trim().is_empty() {
                            tool_trace.push(ToolTraceEntry {
                                tool: format!(
                                    "deep_think:verify ({}/{})",
                                    refined.provider, refined.model
                                ),
                                output_preview:
                                    "Draft diverifikasi & disempurnakan otomatis (2-tahap)."
                                        .to_string(),
                            });
                            final_reply = refined.content;
                            final_provider = refined.provider;
                            final_model = refined.model;
                        }
                    }
                }

                let assistant_msg = ChatMessage::assistant(final_reply.clone(), vec![]);
                let _ = self
                    .ctx
                    .memory
                    .append_transcript(&self.session_id, &assistant_msg);
                self.messages.push(assistant_msg);

                return Ok(TurnResult {
                    provider: final_provider,
                    model: final_model,
                    reply: final_reply,
                    tool_steps,
                    tool_trace,
                });
            }

            let assistant_msg =
                ChatMessage::assistant(resp.content.clone(), resp.tool_calls.clone());
            let _ = self
                .ctx
                .memory
                .append_transcript(&self.session_id, &assistant_msg);
            self.messages.push(assistant_msg);

            tool_steps += 1;
            for call in resp.tool_calls {
                info!(step = step + 1, tool = %call.name, "executing tool");
                let is_mutating =
                    matches!(call.name.as_str(), "run_shell" | "write_file" | "edit_file");
                let output = if self.safe_mode && is_mutating {
                    format!(
                        "SAFE_MODE_BLOCKED: Tool '{}' requires ⚡ Turbo mode. Explain the proposed change to the user and ask them to switch to ⚡ Turbo mode if they want you to execute it.",
                        call.name
                    )
                } else {
                    match self
                        .tools
                        .execute(&self.ctx, &call.name, call.arguments.clone())
                        .await
                    {
                        Ok(out) => out,
                        Err(err) => {
                            warn!(tool = %call.name, error = %err, "tool execution error");
                            format!(
                                "ERROR: {err}\n[SELF-CORRECTION HINT: Diagnose why this failed and retry with corrected arguments or an alternative approach.]"
                            )
                        }
                    }
                };
                tool_trace.push(ToolTraceEntry {
                    tool: call.name.clone(),
                    output_preview: output.chars().take(300).collect(),
                });
                let tool_msg = ChatMessage::tool_result(call.id, call.name, output);
                let _ = self
                    .ctx
                    .memory
                    .append_transcript(&self.session_id, &tool_msg);
                self.messages.push(tool_msg);
            }
        }

        Ok(TurnResult {
            provider: "router".into(),
            model: self.role.to_string(),
            reply: "Reached maximum tool-execution steps for this turn.".into(),
            tool_steps,
            tool_trace,
        })
    }
}

/// Extracts clean http/https URLs from user text so even non-tool models get live web/YouTube context.
fn extract_urls(text: &str) -> Vec<String> {
    let mut urls = Vec::new();
    for token in text.split_whitespace() {
        let trimmed = token.trim_matches(|c: char| {
            matches!(
                c,
                '(' | ')' | '[' | ']' | '<' | '>' | '"' | '\'' | ',' | '.' | ';' | '!' | '?'
            )
        });
        if (trimmed.starts_with("http://") || trimmed.starts_with("https://"))
            && trimmed.len() > 10
            && !urls.contains(&trimmed.to_string())
        {
            urls.push(trimmed.to_string());
        }
    }
    urls
}

/// Detects when the user is explicitly asking for live / up-to-date web information.
fn needs_live_web_search(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const TRIGGERS: &[&str] = &[
        "cari di internet",
        "cari di google",
        "berita terbaru",
        "harga hari ini",
        "cuaca hari ini",
        "kurs hari ini",
        "kurs dollar",
        "search web",
        "latest news",
        "today's news",
        "terbaru 2026",
        "update terbaru",
    ];
    TRIGGERS.iter().any(|k| lower.contains(k))
}

/// Smart Auto-Intent Classifier: automatically picks Coding, Reasoning, or Fast role
/// when the user uses Auto Combo without manually pinning a model.
fn classify_intent_role(text: &str, fallback: ModelRole) -> ModelRole {
    let lower = text.to_ascii_lowercase();
    const CODE_HINTS: &[&str] = &[
        "kode",
        "code",
        "bug",
        "error",
        "fix",
        "refactor",
        "rust",
        "python",
        "javascript",
        "typescript",
        "html",
        "css",
        "sql",
        "api",
        "script",
        "function",
        "compile",
        "cargo",
        "git",
        "docker",
        "buatkan program",
        "buatkan web",
        "buatkan aplikasi",
    ];
    const REASONING_HINTS: &[&str] = &[
        "analisis",
        "bandingkan",
        "strategi",
        "arsitektur",
        "rencana",
        "mengapa",
        "kenapa",
        "hitung",
        "matematika",
        "prove",
        "compare",
        "analyze",
        "architecture",
        "deep dive",
        "evaluasi",
        "kesimpulan",
        "riset",
    ];

    if CODE_HINTS.iter().any(|k| lower.contains(k)) {
        return ModelRole::Coding;
    }
    if REASONING_HINTS.iter().any(|k| lower.contains(k)) || text.len() > 260 {
        return ModelRole::Reasoning;
    }
    if text.trim().len() <= 45 && !lower.contains("http") {
        return ModelRole::Fast;
    }
    fallback
}
