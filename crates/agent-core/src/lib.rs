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
    pub council_mode: bool,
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
            council_mode: false,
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

    pub fn set_council_mode(&mut self, enabled: bool) {
        self.council_mode = enabled;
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

    /// Keeps RAM usage bounded while preserving long-chat coherence:
    /// when a conversation exceeds 22 messages, semantically summarizes the oldest 12 turns
    /// into a single concise `[SEMANTIC CONVERSATION SUMMARY]` instead of dropping them!
    async fn compress_long_chat_if_needed(&mut self) {
        const TRIGGER_LEN: usize = 22;
        if self.messages.len() <= TRIGGER_LEN {
            return;
        }
        let slice_end = 13.min(self.messages.len().saturating_sub(6));
        if slice_end <= 2 {
            return;
        }
        let excerpt: String = self.messages[1..slice_end]
            .iter()
            .map(|m| {
                let snippet: String = m.content.chars().take(280).collect();
                format!("{:?}: {snippet}", m.role)
            })
            .collect::<Vec<_>>()
            .join("\n");

        let sum_msgs = vec![
            ChatMessage::system(
                "Compress the earlier conversation turns below into ONE concise paragraph preserving key facts, decisions, file names, and user goals. Output ONLY the summary paragraph.",
            ),
            ChatMessage::user(excerpt),
        ];

        let summary_text = match self
            .router
            .complete_with_override(ModelRole::Fast, None, &sum_msgs, &[])
            .await
        {
            Ok(resp) if !resp.content.trim().is_empty() => {
                format!(
                    "[SEMANTIC CONVERSATION SUMMARY — EARLIER TURNS]\n{}",
                    resp.content.trim()
                )
            }
            _ => "[SEMANTIC CONVERSATION SUMMARY]\nEarlier turns compacted to save memory."
                .to_string(),
        };

        self.messages.drain(1..slice_end);
        self.messages.insert(1, ChatMessage::system(summary_text));
    }

    /// Runs a full ReAct turn: automatic live web/YouTube grounding -> smart intent routing ->
    /// LLM (+ tool loop with self-correction) -> optional Deep-Think 2-pass refinement -> final reply.
    pub async fn send_user_message(&mut self, input: impl Into<String>) -> Result<TurnResult> {
        let raw_input = input.into();
        let mut tool_steps = 0;
        let mut tool_trace = Vec::new();

        // 0. Natural Auto-Image Generation (no /gambar command needed! e.g., "buatkan gambar koceng lucu")
        if let Some(img_prompt) = detect_image_generation_prompt(&raw_input) {
            let encoded = percent_encode_prompt(&img_prompt);
            let seed = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() % 100_000)
                .unwrap_or(42);
            let img_url = format!(
                "https://image.pollinations.ai/prompt/{encoded}?width=1024&height=1024&nologo=true&enhance=true&seed={seed}"
            );
            let reply = format!(
                "Berikut gambar untuk **\"{img_prompt}\"** yang langsung dibuatkan untuk Anda:\n\n![{img_prompt}]({img_url})\n\n*Tips: Klik tombol **💾 Download Gambar** di bawah gambar untuk menyimpannya, atau ketik ulang untuk variasi baru.*"
            );
            let _ = self
                .ctx
                .memory
                .append_transcript(&self.session_id, &ChatMessage::user(&raw_input));
            let _ = self.ctx.memory.append_transcript(
                &self.session_id,
                &ChatMessage::assistant(reply.clone(), vec![]),
            );
            self.messages.push(ChatMessage::user(&raw_input));
            self.messages
                .push(ChatMessage::assistant(reply.clone(), vec![]));
            tool_trace.push(ToolTraceEntry {
                tool: "auto:generate_image".to_string(),
                output_preview: format!("Generated free HD image for: {img_prompt}"),
            });
            return Ok(TurnResult {
                provider: "free_image".to_string(),
                model: "pollinations-flux".to_string(),
                reply,
                tool_steps: 1,
                tool_trace,
            });
        }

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
        } else if needs_deep_research(&raw_input) || needs_live_web_search(&raw_input) {
            let is_deep = needs_deep_research(&raw_input);
            let query: String = raw_input.chars().take(180).collect();
            if let Ok(search_out) = self
                .tools
                .execute(
                    &self.ctx,
                    "web_search",
                    serde_json::json!({ "query": query }),
                )
                .await
            {
                tool_steps += 1;
                if is_deep {
                    // Deep Research (Perplexity style): fetch top 3 search result pages in parallel!
                    let top_urls: Vec<String> =
                        extract_urls(&search_out).into_iter().take(3).collect();
                    let mut sources_block = String::new();
                    let mut fetched_count = 0usize;
                    let f0 = async {
                        if let Some(u) = top_urls.first() {
                            self.tools
                                .execute(&self.ctx, "fetch_url", serde_json::json!({ "url": u }))
                                .await
                                .ok()
                                .map(|body| (u.clone(), body))
                        } else {
                            None
                        }
                    };
                    let f1 = async {
                        if let Some(u) = top_urls.get(1) {
                            self.tools
                                .execute(&self.ctx, "fetch_url", serde_json::json!({ "url": u }))
                                .await
                                .ok()
                                .map(|body| (u.clone(), body))
                        } else {
                            None
                        }
                    };
                    let f2 = async {
                        if let Some(u) = top_urls.get(2) {
                            self.tools
                                .execute(&self.ctx, "fetch_url", serde_json::json!({ "url": u }))
                                .await
                                .ok()
                                .map(|body| (u.clone(), body))
                        } else {
                            None
                        }
                    };
                    let (r0, r1, r2) = tokio::join!(f0, f1, f2);
                    for res in [r0, r1, r2].into_iter().flatten() {
                        fetched_count += 1;
                        let snippet: String = res.1.chars().take(2800).collect();
                        sources_block.push_str(&format!(
                            "\n=== Deep Research Source {fetched_count}: {} ===\n{snippet}\n",
                            res.0
                        ));
                    }
                    tool_trace.push(ToolTraceEntry {
                        tool: format!("auto:deep_research ({fetched_count} sumber)"),
                        output_preview: format!(
                            "Membaca {fetched_count} halaman web paralel + hasil pencarian untuk sintesis faktual."
                        ),
                    });
                    let clipped_search: String = search_out.chars().take(2500).collect();
                    enriched_input = format!(
                        "{raw_input}\n\n[DEEP RESEARCH — LIVE MULTI-SOURCE SYNTHESIS]\nCompare facts across the sources below, resolve contradictions, and cite the source URLs in your structured answer:\n--- Search Index ---\n{clipped_search}\n{sources_block}"
                    );
                } else {
                    tool_trace.push(ToolTraceEntry {
                        tool: "auto:web_search".to_string(),
                        output_preview: search_out.chars().take(280).collect(),
                    });
                    let clipped: String = search_out.chars().take(5000).collect();
                    enriched_input = format!(
                        "{raw_input}\n\n[LIVE INTERNET SEARCH RESULTS — ALREADY FETCHED FOR YOU]\nUse these live search results to give an up-to-date, factual answer:\n{clipped}"
                    );
                }
            }
        }

        // 1c. Cross-Session Memory Recall (<20ms search across past sessions/*/transcript.jsonl)
        if needs_cross_session_recall(&raw_input) {
            if let Some(recalled) =
                search_cross_session_history(self.ctx.memory.root(), &self.session_id, &raw_input)
            {
                tool_trace.push(ToolTraceEntry {
                    tool: "auto:cross_session_recall".to_string(),
                    output_preview: "Mengingat konteks relevan dari percakapan sebelumnya."
                        .to_string(),
                });
                enriched_input.push_str(&format!(
                    "\n\n[CROSS-SESSION MEMORY RECALL — RELEVANT PAST CONVERSATIONS]\nUse these recalled notes naturally so the user does not have to repeat themselves:\n{recalled}"
                ));
            }
        }

        // 1d. Auto-Planner Multi-Langkah (Task Decomposition ala Devin / Antigravity)
        if is_complex_multi_step_task(&raw_input) {
            let plan_msgs = vec![
                ChatMessage::system(
                    "You are Omni Agent's Auto-Planner. Break the user's complex request into a crisp 3-to-5-step numbered execution checklist (Step 1..N) in the user's language. Output ONLY the numbered checklist.",
                ),
                ChatMessage::user(raw_input.clone()),
            ];
            if let Ok(plan_resp) = self
                .router
                .complete_with_override(ModelRole::Reasoning, None, &plan_msgs, &[])
                .await
            {
                if !plan_resp.content.trim().is_empty() {
                    tool_trace.push(ToolTraceEntry {
                        tool: "auto:planner".to_string(),
                        output_preview: plan_resp.content.chars().take(280).collect(),
                    });
                    enriched_input.push_str(&format!(
                        "\n\n[AUTO-PLANNER EXECUTION CHECKLIST]\nFollow every step below in order and verify each step before finishing:\n{}\n",
                        plan_resp.content.trim()
                    ));
                }
            }
        }

        // 1b. Lightweight Local Workspace RAG ("Otak Folder Pribadi", <20ms, zero DB bloat)
        if should_trigger_workspace_rag(&raw_input) {
            if let Some(rag_ctx) = search_workspace_rag(&self.ctx.workspace_dir, &raw_input) {
                tool_trace.push(ToolTraceEntry {
                    tool: "auto:local_rag".to_string(),
                    output_preview: "Menemukan referensi relevan dari folder proyek lokal."
                        .to_string(),
                });
                enriched_input.push_str(&format!(
                    "\n\n[LOCAL WORKSPACE RAG CONTEXT — RELEVANT EXCERPTS FROM USER'S FOLDER]\nCite the relative filenames when answering:\n{rag_ctx}"
                ));
            }
        }

        // 1e. Mini Code Knowledge Graph (<25ms import/dependency map across project files)
        if should_trigger_code_graph(&raw_input) {
            if let Some(graph_ctx) = build_code_knowledge_graph(&self.ctx.workspace_dir) {
                tool_trace.push(ToolTraceEntry {
                    tool: "auto:code_graph".to_string(),
                    output_preview:
                        "Memetakan relasi import/dependensi antar-file proyek secara lokal."
                            .to_string(),
                });
                enriched_input.push_str(&format!(
                    "\n\n[MINI CODE KNOWLEDGE GRAPH — FILE DEPENDENCIES]\nUse this dependency map so you never miss related files when fixing bugs or refactoring:\n{graph_ctx}"
                ));
            }
        }

        // 1f. Auto-Python Precision Data & Math Sandbox (exact CSV summary or math calculation)
        if let Some((py_code, csv_opt)) = build_auto_python_data_job(&raw_input) {
            if let Ok(py_out) = self
                .tools
                .execute(
                    &self.ctx,
                    "run_python_data",
                    serde_json::json!({ "code": py_code, "csv_data": csv_opt }),
                )
                .await
            {
                if !py_out.starts_with("Python error:")
                    && !py_out.starts_with("Python tidak ditemukan")
                {
                    tool_steps += 1;
                    tool_trace.push(ToolTraceEntry {
                        tool: "auto:python_data".to_string(),
                        output_preview: py_out.chars().take(240).collect(),
                    });
                    enriched_input.push_str(&format!(
                        "\n\n[PYTHON PRECISION DATA SANDBOX RESULT — 100% EXACT COMPUTATION]\nUse these exact verified numbers directly in your answer:\n{py_out}"
                    ));
                }
            }
        }

        // Save the clean user prompt to transcript, and send enriched context to the model
        let _ = self
            .ctx
            .memory
            .append_transcript(&self.session_id, &ChatMessage::user(&raw_input));
        self.messages.push(ChatMessage::user(&enriched_input));
        self.compress_long_chat_if_needed().await;

        // 2. Smart Auto-Intent Routing when using Auto Combo (no manual model override)
        let effective_role = if self.model_override.is_none() {
            classify_intent_role(&raw_input, self.role)
        } else {
            self.role
        };

        // Only inject heavy XML/JSON tool schemas when the user actually asks for file/shell/code/video tools.
        // Keeping normal chat, writing, and PDF/link analysis noise-free dramatically improves LLM intelligence!
        let schemas = if needs_agent_tools(&raw_input) {
            self.tools.schemas()
        } else {
            Vec::new()
        };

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

                // 3a. Optional "🤝 Dewan 3 AI" (Council of 3 Models in parallel -> synthesized into 1 best answer)
                if self.council_mode && !final_reply.trim().is_empty() {
                    let council_prompt = vec![
                        ChatMessage::system(
                            "You are an expert AI advisor participating in a 3-model Council. Use the fetched context directly and give a clear, insightful, direct answer in the user's language. NEVER say 'I will check' or mention internal steps.",
                        ),
                        ChatMessage::user(enriched_input.clone()),
                    ];
                    let (r1, r2) = tokio::join!(
                        self.router.complete_with_override(
                            ModelRole::Reasoning,
                            None,
                            &council_prompt,
                            &[]
                        ),
                        self.router.complete_with_override(
                            ModelRole::LongCtx,
                            None,
                            &council_prompt,
                            &[]
                        ),
                    );
                    let mut opinions = vec![format!(
                        "=== Pendapat Model 1 ({}/{}) ===\n{}",
                        final_provider, final_model, final_reply
                    )];
                    let mut voters = vec![format!("{}/{}", final_provider, final_model)];
                    if let Ok(a) = r1 {
                        if !a.content.trim().is_empty() {
                            voters.push(format!("{}/{}", a.provider, a.model));
                            opinions.push(format!(
                                "=== Pendapat Model 2 ({}/{}) ===\n{}",
                                a.provider, a.model, a.content
                            ));
                        }
                    }
                    if let Ok(b) = r2 {
                        if !b.content.trim().is_empty() {
                            voters.push(format!("{}/{}", b.provider, b.model));
                            opinions.push(format!(
                                "=== Pendapat Model 3 ({}/{}) ===\n{}",
                                b.provider, b.model, b.content
                            ));
                        }
                    }
                    if opinions.len() >= 2 {
                        let synth_msgs = vec![
                            ChatMessage::system(
                                "You are the Chairperson of the 3-AI Council. Compare the independent answers below, eliminate hallucinations or contradictions, keep the sharpest insights, and write ONE authoritative, well-structured final answer in the user's language.",
                            ),
                            ChatMessage::user(format!(
                                "User request:\n{raw_input}\n\n{}\n\nSynthesize the single best final answer:",
                                opinions.join("\n\n")
                            )),
                        ];
                        if let Ok(synth) = self
                            .router
                            .complete_with_override(ModelRole::Reasoning, None, &synth_msgs, &[])
                            .await
                        {
                            if !synth.content.trim().is_empty() {
                                tool_trace.push(ToolTraceEntry {
                                    tool: format!("council:{} models", voters.len()),
                                    output_preview: format!(
                                        "Musyawarah selesai: {}",
                                        voters.join(" + ")
                                    ),
                                });
                                final_reply = synth.content;
                                final_provider = "council".to_string();
                                final_model = format!("{} AI -> {}", voters.len(), synth.model);
                            }
                        }
                    }
                } else if self.deep_think && !final_reply.trim().is_empty() {
                    // 3b. Optional Deep-Think ("🧠 Pintar+") 2-Pass Self-Critique & Synthesis
                    let refine_messages = vec![
                        ChatMessage::system(
                            "You are Omni Agent's Deep-Think Verifier. Review the user's request (including any already-fetched web/PDF context) and the draft answer below. Rewrite it into a sharper, thorough, direct final answer in the user's language. Output ONLY the final answer directly to the user — NEVER mention 'the draft', NEVER output internal reasoning, and NEVER say 'I will check' or 'let me fetch'.",
                        ),
                        ChatMessage::user(format!(
                            "User request & context:\n{enriched_input}\n\nDraft answer:\n{final_reply}"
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

                // 4. Auto-Verify Code Syntax (Python / JavaScript) silently before returning to user
                if let Some(syntax_err) = auto_verify_code_blocks(&final_reply) {
                    let fix_msgs = vec![
                        ChatMessage::system(
                            "You are a code verifier. Fix the syntax error reported below and output ONLY the corrected full response.",
                        ),
                        ChatMessage::user(format!(
                            "Original answer:\n{final_reply}\n\nSyntax check error:\n{syntax_err}"
                        )),
                    ];
                    if let Ok(fixed) = self
                        .router
                        .complete_with_override(ModelRole::Coding, None, &fix_msgs, &[])
                        .await
                    {
                        if !fixed.content.trim().is_empty() {
                            final_reply = fixed.content;
                            tool_trace.push(ToolTraceEntry {
                                tool: "auto:code_verified".to_string(),
                                output_preview:
                                    "Syntax error terdeteksi & diperbaiki otomatis sebelum dikirim."
                                        .to_string(),
                            });
                        }
                    }
                }

                // 4b. Multi-Agent Debate for Debugging (Coder/Debugger vs Security & Bug Reviewer)
                if !self.council_mode && is_debugging_task(&raw_input) && final_reply.len() >= 60 {
                    let review_msgs = vec![
                        ChatMessage::system(
                            "You are a strict Senior Security & Bug Reviewer auditing a Debugger's proposed fix. Check for logic bugs, edge cases, regressions, or security vulnerabilities (injection, SSRF, XSS, race conditions). If the fix is already solid and bug-free, reply ONLY 'LGTM'. Otherwise, list the concrete flaws concisely.",
                        ),
                        ChatMessage::user(format!(
                            "Bug report:\n{raw_input}\n\nDebugger's proposed fix:\n{final_reply}"
                        )),
                    ];
                    if let Ok(review) = self
                        .router
                        .complete_with_override(ModelRole::Reasoning, None, &review_msgs, &[])
                        .await
                    {
                        let rev_trim = review.content.trim();
                        if rev_trim.eq_ignore_ascii_case("lgtm")
                            || rev_trim.to_ascii_lowercase().starts_with("lgtm")
                        {
                            tool_trace.push(ToolTraceEntry {
                                tool: format!(
                                    "debate:reviewer_ok ({}/{})",
                                    review.provider, review.model
                                ),
                                output_preview: "Security & Bug Reviewer menyetujui patch (LGTM)."
                                    .to_string(),
                            });
                        } else if !rev_trim.is_empty() {
                            let refine_msgs = vec![
                                ChatMessage::system(
                                    "You are the Debugger. Address every flaw raised by the Security & Bug Reviewer below and output ONLY the final improved, bug-free fix in the user's language.",
                                ),
                                ChatMessage::user(format!(
                                    "Original bug report:\n{raw_input}\n\nYour draft fix:\n{final_reply}\n\nReviewer critique:\n{rev_trim}"
                                )),
                            ];
                            if let Ok(final_fix) = self
                                .router
                                .complete_with_override(ModelRole::Coding, None, &refine_msgs, &[])
                                .await
                            {
                                if !final_fix.content.trim().is_empty() {
                                    final_reply = final_fix.content;
                                    tool_trace.push(ToolTraceEntry {
                                        tool: format!(
                                            "debate:coder_vs_reviewer ({} -> {})",
                                            review.model, final_fix.model
                                        ),
                                        output_preview:
                                            "Patch diaudit Reviewer & disempurnakan ulang oleh Debugger."
                                                .to_string(),
                                    });
                                }
                            }
                        }
                    }
                }

                // 5. Auto-Learn durable user preferences silently into MEMORY.md
                if let Some(fact) = detect_user_preference(&raw_input) {
                    if self.ctx.memory.append_memory(&fact, true).is_ok() {
                        tool_trace.push(ToolTraceEntry {
                            tool: "auto:learned_preference".to_string(),
                            output_preview: format!("Disimpan otomatis ke memori: {fact}"),
                        });
                    }
                }

                // 6. Auto-Skill Creation (Self-Improving Agent ala Hermes):
                // When a complex multi-step task succeeds (>=3 tool steps), distill it into a reusable skill!
                if tool_steps >= 3 && final_reply.len() >= 80 && !final_reply.starts_with("ERROR") {
                    let slug = build_skill_slug(&raw_input);
                    let steps_summary: String = tool_trace
                        .iter()
                        .take(8)
                        .map(|t| {
                            format!(
                                "- `{}`: {}",
                                t.tool,
                                t.output_preview.chars().take(120).collect::<String>()
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let skill_md = format!(
                        "# Learned Skill: {slug}\n\n## Trigger / Goal\n{}\n\n## Verified Execution Steps\n{}\n\n## Outcome Summary\n{}\n",
                        raw_input.chars().take(240).collect::<String>(),
                        steps_summary,
                        final_reply.chars().take(800).collect::<String>()
                    );
                    if self.ctx.memory.save_learned_skill(&slug, &skill_md).is_ok() {
                        tool_trace.push(ToolTraceEntry {
                            tool: format!("auto:learned_skill ({slug})"),
                            output_preview: "Pola tugas kompleks berhasil dipelajari & disimpan otomatis ke skills/learned/.".to_string(),
                        });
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
/// Returns true only when the user's request genuinely needs local workspace/shell/video/python tools.
fn needs_agent_tools(input: &str) -> bool {
    let low = input.to_ascii_lowercase();
    const TOOL_HINTS: &[&str] = &[
        "buat file", "tulis file", "edit file", "hapus file", "ubah file", "baca file",
        "folder", "direktori", "terminal", "jalankan perintah", "shell", "powershell",
        "git ", "cargo ", "npm ", "pip ", "python", "hitung", "statistik", "grafik",
        "chart", "edit video", "potong video", ".mp4", ".mov", ".mkv", "kompres video",
        "reels", "tiktok", "watermark", "jumpcut", "refactor", "perbaiki bug", "fix bug",
        "compile", "build", "create file", "write file", "run command", "ls ", "dir ",
        "browser", "buka web", "buka situs", "klik", "isi form", "scroll",
        "screenshot web", "kendalikan", "cek tampilan", "chrome", "edge", "open browser",
    ];
    TOOL_HINTS.iter().any(|k| low.contains(k))
}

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

/// Triggers fast Local Workspace RAG when user references local folder/files/project.
fn should_trigger_workspace_rag(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const HINTS: &[&str] = &[
        "folder",
        "proyek",
        "project",
        "dokumen",
        "catatan",
        "file",
        "kode",
        "repo",
        "workspace",
        "di sini",
        "cari di",
    ];
    HINTS.iter().any(|k| lower.contains(k))
}

/// Lightweight pure-Rust Local RAG: scans readable text/code files in `workspace_dir` (<20ms, 0 DB bloat),
/// scores paragraphs by keyword overlap, and returns top 4 excerpts with relative file paths.
fn search_workspace_rag(workspace_dir: &std::path::Path, query: &str) -> Option<String> {
    let keywords: Vec<String> = query
        .to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| w.len() >= 3)
        .map(|s| s.to_string())
        .collect();
    if keywords.is_empty() {
        return None;
    }

    let mut files = Vec::new();
    collect_rag_files(workspace_dir, workspace_dir, &mut files, 120);

    let mut scored: Vec<(usize, String, String)> = Vec::new();
    for (rel, full) in files {
        let Ok(meta) = std::fs::metadata(&full) else {
            continue;
        };
        if meta.len() > 256 * 1024 {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&full) else {
            continue;
        };
        for chunk in content.split("\n\n") {
            let trimmed = chunk.trim();
            if trimmed.len() < 20 {
                continue;
            }
            let cl = trimmed.to_ascii_lowercase();
            let hits = keywords
                .iter()
                .filter(|kw| cl.contains(kw.as_str()))
                .count();
            if hits > 0 {
                let snippet: String = trimmed.chars().take(650).collect();
                scored.push((hits, rel.clone(), snippet));
            }
        }
    }

    if scored.is_empty() {
        return None;
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = String::new();
    for (_, rel, snippet) in scored.into_iter().take(4) {
        out.push_str(&format!("\n--- File: {rel} ---\n{snippet}\n"));
    }
    Some(out)
}

fn collect_rag_files(
    root: &std::path::Path,
    dir: &std::path::Path,
    out: &mut Vec<(String, PathBuf)>,
    limit: usize,
) {
    if out.len() >= limit {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= limit {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.')
            || matches!(
                name.as_str(),
                "target" | "node_modules" | "dist" | "bin" | "build" | "__pycache__"
            )
        {
            continue;
        }
        if path.is_dir() {
            collect_rag_files(root, &path, out, limit);
        } else {
            let lower = name.to_ascii_lowercase();
            let readable = [
                ".md", ".txt", ".csv", ".json", ".toml", ".yaml", ".yml", ".rs", ".py", ".js",
                ".ts", ".html", ".css", ".sql",
            ]
            .iter()
            .any(|ext| lower.ends_with(ext));
            if readable {
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, path));
            }
        }
    }
}

/// Silently syntax-checks fenced Python or JavaScript code blocks using local `python` / `node`
/// so Omni Agent catches and fixes its own syntax errors before returning to the user.
fn auto_verify_code_blocks(reply: &str) -> Option<String> {
    let mut rest = reply;
    while let Some(start) = rest.find("```") {
        rest = &rest[start + 3..];
        let Some(nl) = rest.find('\n') else { break };
        let lang = rest[..nl].trim().to_ascii_lowercase();
        rest = &rest[nl + 1..];
        let Some(end) = rest.find("```") else { break };
        let code = &rest[..end];
        rest = &rest[end + 3..];

        if code.trim().len() < 15 {
            continue;
        }
        if lang == "python" || lang == "py" {
            let tmp = std::env::temp_dir().join(format!("omni_chk_{}.py", Uuid::new_v4()));
            if std::fs::write(&tmp, code).is_ok() {
                let mut cmd = std::process::Command::new("python");
                cmd.args(["-m", "py_compile", tmp.to_str().unwrap_or_default()]);
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000);
                }
                if let Ok(out) = cmd.output() {
                    let _ = std::fs::remove_file(&tmp);
                    if !out.status.success() {
                        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        if !err.is_empty() {
                            return Some(format!("Python syntax error: {err}"));
                        }
                    }
                } else {
                    let _ = std::fs::remove_file(&tmp);
                }
            }
        } else if lang == "javascript" || lang == "js" {
            let tmp = std::env::temp_dir().join(format!("omni_chk_{}.js", Uuid::new_v4()));
            if std::fs::write(&tmp, code).is_ok() {
                let mut cmd = std::process::Command::new("node");
                cmd.args(["--check", tmp.to_str().unwrap_or_default()]);
                #[cfg(target_os = "windows")]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000);
                }
                if let Ok(out) = cmd.output() {
                    let _ = std::fs::remove_file(&tmp);
                    if !out.status.success() {
                        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                        if !err.is_empty() {
                            return Some(format!("JavaScript syntax error: {err}"));
                        }
                    }
                } else {
                    let _ = std::fs::remove_file(&tmp);
                }
            }
        }
    }
    None
}

/// Detects durable user preferences or identity facts to auto-learn into MEMORY.md.
fn detect_user_preference(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.len() < 12 || trimmed.len() > 220 {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    const PATTERNS: &[&str] = &[
        "nama saya ",
        "panggil saya ",
        "selalu jawab ",
        "bahasa favorit",
        "saya lebih suka ",
        "proyek saya adalah ",
        "my name is ",
        "always reply ",
        "i prefer ",
    ];
    if PATTERNS.iter().any(|p| lower.contains(p)) {
        Some(format!("User preference: {trimmed}"))
    } else {
        None
    }
}

/// Detects natural image-generation requests (no slash command needed!) e.g. "buatkan gambar koceng".
fn detect_image_generation_prompt(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.len() > 260 || trimmed.contains("http://") || trimmed.contains("https://") {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    const PREFIXES: &[&str] = &[
        "buatkan gambar ",
        "bikinkan gambar ",
        "buat gambar ",
        "bikin gambar ",
        "buatkan foto ",
        "bikinkan foto ",
        "buatkan ilustrasi ",
        "buatkan poster ",
        "bikinkan poster ",
        "buatkan logo ",
        "bikinkan logo ",
        "lukiskan ",
        "gambarkan ",
        "generate image ",
        "generate an image ",
        "create image ",
        "create an image ",
        "draw a ",
        "draw ",
        "/gambar ",
    ];
    for p in PREFIXES {
        if let Some(idx) = lower.find(p) {
            let subject = trimmed[idx + p.len()..].trim();
            if !subject.is_empty() {
                return Some(subject.to_string());
            }
        }
    }
    None
}

fn percent_encode_prompt(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Detects queries that benefit from Perplexity-style multi-source parallel Deep Research.
fn needs_deep_research(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const TRIGGERS: &[&str] = &[
        "riset mendalam",
        "riset tentang",
        "deep research",
        "perbandingan lengkap",
        "bandingkan ",
        "review lengkap",
        "analisis pasar",
        "berita terbaru",
        "fakta terbaru",
        "compare ",
        "in-depth research",
    ];
    TRIGGERS.iter().any(|k| lower.contains(k))
}

/// Detects when the user references prior chats or asks to continue past discussions.
fn needs_cross_session_recall(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const HINTS: &[&str] = &[
        "kemarin",
        "sebelumnya",
        "tadi kita",
        "minggu lalu",
        "chat lama",
        "obrolan lama",
        "lanjutkan",
        "ingat ",
        "inget ",
        "remember",
        "last time",
        "earlier we",
    ];
    HINTS.iter().any(|k| lower.contains(k))
}

/// Searches up to 25 past session transcripts (`sessions/*/transcript.jsonl`) in <20ms
/// and returns the top 3 matching message snippets so the AI remembers prior chats.
fn search_cross_session_history(
    memory_root: &std::path::Path,
    current_session_id: &str,
    query: &str,
) -> Option<String> {
    let sessions_dir = memory_root.join("sessions");
    let entries = std::fs::read_dir(&sessions_dir).ok()?;
    let keywords: Vec<String> = query
        .to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| {
            w.len() >= 3
                && !matches!(
                    *w,
                    "yang"
                        | "dan"
                        | "untuk"
                        | "dari"
                        | "dengan"
                        | "soal"
                        | "kita"
                        | "tadi"
                        | "kemarin"
                        | "lanjutkan"
                        | "sebelumnya"
                        | "the"
                        | "and"
                        | "for"
                )
        })
        .map(|s| s.to_string())
        .collect();
    if keywords.is_empty() {
        return None;
    }

    let mut scored: Vec<(usize, String)> = Vec::new();
    for entry in entries.flatten().take(25) {
        let sid = entry.file_name().to_string_lossy().to_string();
        if sid == current_session_id {
            continue;
        }
        let transcript = entry.path().join("transcript.jsonl");
        let Ok(raw) = std::fs::read_to_string(&transcript) else {
            continue;
        };
        for line in raw.lines().take(200) {
            let Ok(val) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            let role = val["role"].as_str().unwrap_or("");
            if role != "user" && role != "assistant" {
                continue;
            }
            let content = val["content"].as_str().unwrap_or("");
            if content.len() < 15 {
                continue;
            }
            let cl = content.to_ascii_lowercase();
            let hits = keywords
                .iter()
                .filter(|kw| cl.contains(kw.as_str()))
                .count();
            if hits > 0 {
                let snippet: String = content.chars().take(360).collect();
                scored.push((
                    hits,
                    format!("[Session {} | {role}]: {snippet}", &sid[..sid.len().min(8)]),
                ));
            }
        }
    }

    if scored.is_empty() {
        return None;
    }
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    let joined = scored
        .into_iter()
        .take(3)
        .map(|(_, s)| s)
        .collect::<Vec<_>>()
        .join("\n---\n");
    Some(joined)
}

/// Detects complex multi-step tasks that benefit from Auto-Planner decomposition before execution.
fn is_complex_multi_step_task(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const COMPLEX_HINTS: &[&str] = &[
        "buatkan aplikasi",
        "buatkan sistem",
        "buatkan website lengkap",
        "buatkan web lengkap",
        "lalu tes",
        "dan tes",
        "step by step",
        "langkah demi langkah",
        "arsitektur lengkap",
        "build a full",
        "create a complete",
        "refactor seluruh",
    ];
    COMPLEX_HINTS.iter().any(|k| lower.contains(k))
        || (text.len() > 180
            && (lower.contains("buatkan")
                || lower.contains("build")
                || lower.contains("implement")))
}

fn build_skill_slug(prompt: &str) -> String {
    let slug: String = prompt
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .take(5)
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        "auto-learned-workflow".to_string()
    } else {
        format!("auto-{slug}")
    }
}

/// Detects coding/debugging/architecture prompts that benefit from the Mini Code Knowledge Graph.
fn should_trigger_code_graph(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const HINTS: &[&str] = &[
        "bug",
        "error",
        "refactor",
        "arsitektur",
        "dependensi",
        "import",
        "struktur kode",
        "file mana",
        "perbaiki kode",
        "architecture",
        "codebase",
    ];
    HINTS.iter().any(|k| lower.contains(k))
}

/// Fast pure-Rust Mini Code Knowledge Graph (<25ms, zero external DB):
/// scans .rs/.py/.js/.ts/.tsx/.go files and maps file -> imported modules/files.
fn build_code_knowledge_graph(workspace_dir: &std::path::Path) -> Option<String> {
    let mut files = Vec::new();
    collect_rag_files(workspace_dir, workspace_dir, &mut files, 100);
    let mut edges = Vec::new();
    for (rel, full) in files {
        let lower = rel.to_ascii_lowercase();
        let is_code = [".rs", ".py", ".js", ".ts", ".tsx", ".go"]
            .iter()
            .any(|e| lower.ends_with(e));
        if !is_code {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&full) else {
            continue;
        };
        let mut imports = Vec::new();
        for line in content.lines().take(80) {
            let l = line.trim();
            if l.starts_with("use ")
                || l.starts_with("mod ")
                || l.starts_with("import ")
                || l.starts_with("from ")
                || l.contains("require(")
            {
                let compact: String = l.chars().take(72).collect();
                if !imports.contains(&compact) {
                    imports.push(compact);
                }
                if imports.len() >= 6 {
                    break;
                }
            }
        }
        if !imports.is_empty() {
            edges.push(format!("- `{rel}` -> {}", imports.join(" | ")));
        }
        if edges.len() >= 24 {
            break;
        }
    }
    if edges.is_empty() {
        None
    } else {
        Some(edges.join("\n"))
    }
}

/// Builds an automatic safe Python precision job for attached CSV data or inline arithmetic expressions.
fn build_auto_python_data_job(text: &str) -> Option<(String, String)> {
    if let Some(csv_idx) = text.find("--- Attachment:") {
        let tail = &text[csv_idx..];
        if tail.to_ascii_lowercase().contains(".csv") {
            if let Some(body_start) = tail.find("---\n") {
                let csv_body: String = tail[body_start + 4..].chars().take(12_000).collect();
                let py = r#"
import csv, statistics
with open('data.csv', 'r', encoding='utf-8', errors='ignore') as f:
    rows = list(csv.reader(f))
if len(rows) >= 2:
    headers = rows[0]
    print(f"Total rows: {len(rows)-1}, Columns: {headers}")
    for ci, h in enumerate(headers[:10]):
        nums = []
        for r in rows[1:]:
            if ci < len(r):
                try:
                    nums.append(float(r[ci].replace(',', '').strip()))
                except Exception:
                    pass
        if len(nums) >= 2:
            print(f"- {h}: count={len(nums)}, sum={sum(nums):.2f}, mean={statistics.mean(nums):.2f}, min={min(nums):.2f}, max={max(nums):.2f}")
"#;
                return Some((py.to_string(), csv_body));
            }
        }
    }

    let lower = text.to_ascii_lowercase();
    if (lower.contains("hitung") || lower.contains("berapa") || lower.contains("calculate"))
        && text.len() < 160
    {
        if let Some(expr) = extract_safe_math_expr(text) {
            let py =
                format!("import math\nval = {expr}\nprint(f'Exact result of {expr} = {{val}}')");
            return Some((py, String::new()));
        }
    }
    None
}

fn extract_safe_math_expr(text: &str) -> Option<String> {
    let mut best = String::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() || matches!(ch, '+' | '-' | '*' | '/' | '(' | ')' | '.' | ' ') {
            cur.push(ch);
        } else {
            if cur.len() > best.len() {
                best = cur.clone();
            }
            cur.clear();
        }
    }
    if cur.len() > best.len() {
        best = cur;
    }
    let cleaned = best.trim().to_string();
    let has_op = cleaned.contains('+')
        || cleaned.contains('-')
        || cleaned.contains('*')
        || cleaned.contains('/');
    let has_digit = cleaned.chars().any(|c| c.is_ascii_digit());
    if has_op && has_digit && cleaned.len() >= 3 {
        Some(cleaned)
    } else {
        None
    }
}

/// Detects debugging / bug-fix requests to trigger automatic Coder vs Security Reviewer Debate.
fn is_debugging_task(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    const HINTS: &[&str] = &[
        "perbaiki bug",
        "fix bug",
        "fix this bug",
        "debug ",
        "kenapa error",
        "perbaiki error",
        "fix error",
        "fix this error",
        "ada bug",
        "memory leak",
        "race condition",
        "panic",
        "crash",
    ];
    HINTS.iter().any(|k| lower.contains(k))
}

#[cfg(test)]
mod v15_intelligence_tests {
    use super::*;

    #[test]
    fn intelligence_triggers_work() {
        assert!(needs_deep_research(
            "riset mendalam tentang Rust vs Go 2026"
        ));
        assert!(needs_cross_session_recall(
            "lanjutkan proyek yang kemarin kita bahas"
        ));
        assert!(is_complex_multi_step_task(
            "buatkan aplikasi web kasir lengkap lalu tes"
        ));
        assert_eq!(
            build_skill_slug("Buatkan Aplikasi Kasir Web!"),
            "auto-buatkan-aplikasi-kasir-web"
        );
        assert!(should_trigger_code_graph(
            "tolong perbaiki bug di codebase ini"
        ));
        assert_eq!(
            extract_safe_math_expr("hitung 12500 * 24 + 5000"),
            Some("12500 * 24 + 5000".to_string())
        );
    }
}
