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

    /// Runs a full ReAct turn: user prompt -> LLM -> (optional tool calls loop) -> final reply.
    pub async fn send_user_message(&mut self, input: impl Into<String>) -> Result<TurnResult> {
        let user_msg = ChatMessage::user(input);
        let _ = self
            .ctx
            .memory
            .append_transcript(&self.session_id, &user_msg);
        self.messages.push(user_msg);
        self.prune_in_memory_history();

        let schemas = self.tools.schemas();
        let mut tool_steps = 0;
        let mut tool_trace = Vec::new();

        for step in 0..self.max_steps {
            let resp = self
                .router
                .complete_with_override(
                    self.role,
                    self.model_override.as_deref(),
                    &self.messages,
                    &schemas,
                )
                .await?;

            let assistant_msg =
                ChatMessage::assistant(resp.content.clone(), resp.tool_calls.clone());
            let _ = self
                .ctx
                .memory
                .append_transcript(&self.session_id, &assistant_msg);
            self.messages.push(assistant_msg);

            if resp.tool_calls.is_empty() {
                return Ok(TurnResult {
                    provider: resp.provider,
                    model: resp.model,
                    reply: resp.content,
                    tool_steps,
                    tool_trace,
                });
            }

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
                            format!("ERROR: {err}")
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
