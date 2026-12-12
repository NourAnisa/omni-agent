use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Semantic model roles inspired by omp.sh
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    #[default]
    Coding,
    Reasoning,
    Fast,
    Vision,
    LongCtx,
}

impl std::fmt::Display for ModelRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ModelRole::Coding => write!(f, "coding"),
            ModelRole::Reasoning => write!(f, "reasoning"),
            ModelRole::Fast => write!(f, "fast"),
            ModelRole::Vision => write!(f, "vision"),
            ModelRole::LongCtx => write!(f, "long_ctx"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MessageRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: MessageRole,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default = "Utc::now")]
    pub timestamp: DateTime<Utc>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::System,
            content: content.into(),
            tool_call_id: None,
            name: None,
            tool_calls: Vec::new(),
            timestamp: Utc::now(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: MessageRole::User,
            content: content.into(),
            tool_call_id: None,
            name: None,
            tool_calls: Vec::new(),
            timestamp: Utc::now(),
        }
    }

    pub fn assistant(content: impl Into<String>, tool_calls: Vec<ToolCall>) -> Self {
        Self {
            role: MessageRole::Assistant,
            content: content.into(),
            tool_call_id: None,
            name: None,
            tool_calls,
            timestamp: Utc::now(),
        }
    }

    pub fn tool_result(
        tool_call_id: impl Into<String>,
        name: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        Self {
            role: MessageRole::Tool,
            content: content.into(),
            tool_call_id: Some(tool_call_id.into()),
            name: Some(name.into()),
            tool_calls: Vec::new(),
            timestamp: Utc::now(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSchema {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub id: Uuid,
    pub name: String,
    pub kind: ArtifactKind,
    pub content: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    Plan,
    Checklist,
    Diff,
    Report,
}

/// Top-level configuration loaded from config.toml
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    #[serde(default)]
    pub daemon: DaemonConfig,
    pub providers: HashMap<String, ProviderConfig>,
    pub roles: RoleRoutingConfig,
    #[serde(default)]
    pub mcp_servers: HashMap<String, McpServerConfig>,
    #[serde(default)]
    pub channels: ChannelsConfig,
    #[serde(default)]
    pub scheduler: SchedulerConfig,
    #[serde(default)]
    pub security: SecurityConfig,
    #[serde(default)]
    pub memory: MemoryConfig,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelsConfig {
    #[serde(default)]
    pub telegram: TelegramChannelConfig,
    #[serde(default)]
    pub webhook_secret: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TelegramChannelConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub bot_token: String,
    #[serde(default)]
    pub allowed_chat_ids: Vec<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerConfig {
    #[serde(default = "default_heartbeat_secs")]
    pub heartbeat_secs: u64,
    #[serde(default)]
    pub dreaming_enabled: bool,
    #[serde(default)]
    pub jobs: Vec<ScheduledJobConfig>,
}

fn default_heartbeat_secs() -> u64 {
    300
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            heartbeat_secs: default_heartbeat_secs(),
            dreaming_enabled: true,
            jobs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledJobConfig {
    pub name: String,
    pub interval_secs: u64,
    pub prompt: String,
    #[serde(default)]
    pub role: ModelRole,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default = "default_host")]
    pub host: String,
    #[serde(default = "default_port")]
    pub port: u16,
    #[serde(default = "default_sandbox")]
    pub default_sandbox: String,
}

fn default_host() -> String {
    "127.0.0.1".to_string()
}
fn default_port() -> u16 {
    18790
}
fn default_sandbox() -> String {
    "local".to_string()
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            host: default_host(),
            port: default_port(),
            default_sandbox: default_sandbox(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub base_url: String,
    pub api_key: String,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "default_true")]
    pub native_tools: bool,
}

fn default_timeout() -> u64 {
    90
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleRoutingConfig {
    pub coding: Vec<String>,
    pub reasoning: Vec<String>,
    pub fast: Vec<String>,
    pub vision: Vec<String>,
    pub long_ctx: Vec<String>,
}

impl RoleRoutingConfig {
    pub fn candidates_for(&self, role: ModelRole) -> &[String] {
        match role {
            ModelRole::Coding => &self.coding,
            ModelRole::Reasoning => &self.reasoning,
            ModelRole::Fast => &self.fast,
            ModelRole::Vision => &self.vision,
            ModelRole::LongCtx => &self.long_ctx,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityConfig {
    #[serde(default = "default_approvals")]
    pub require_approval_for: Vec<String>,
    #[serde(default = "default_true")]
    pub auto_git_checkpoint: bool,
    #[serde(default = "default_true")]
    pub mask_secrets_in_logs: bool,
}

fn default_approvals() -> Vec<String> {
    vec!["shell_destructive".into(), "git_push".into()]
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            require_approval_for: default_approvals(),
            auto_git_checkpoint: true,
            mask_secrets_in_logs: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryConfig {
    #[serde(default = "default_max_chars")]
    pub max_context_chars: usize,
    #[serde(default = "default_protect_recent")]
    pub protect_recent_messages: usize,
}

fn default_max_chars() -> usize {
    160_000
}
fn default_protect_recent() -> usize {
    6
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            max_context_chars: default_max_chars(),
            protect_recent_messages: default_protect_recent(),
        }
    }
}

impl Default for AgentConfig {
    fn default() -> Self {
        let mut providers = HashMap::new();
        providers.insert(
            "local_9router".to_string(),
            ProviderConfig {
                base_url: "http://127.0.0.1:20128/v1".to_string(),
                api_key: "local".to_string(),
                timeout_secs: 90,
                native_tools: true,
            },
        );
        providers.insert(
            "local_bansos".to_string(),
            ProviderConfig {
                base_url: "http://127.0.0.1:17070/v1".to_string(),
                api_key: "bansos".to_string(),
                timeout_secs: 90,
                native_tools: false,
            },
        );
        providers.insert(
            "free_llm7".to_string(),
            ProviderConfig {
                base_url: "https://api.llm7.io/v1".to_string(),
                api_key: "unused".to_string(),
                timeout_secs: 90,
                native_tools: false,
            },
        );

        Self {
            daemon: DaemonConfig::default(),
            providers,
            roles: RoleRoutingConfig {
                coding: vec![
                    "local_9router/Super_Fast_Coding".into(),
                    "local_bansos/deepseek-v4.1-flash-free".into(),
                    "free_llm7/gemma4:31b".into(),
                    "free_llm7/mistral-Nemo-Instruct-2407".into(),
                ],
                reasoning: vec![
                    "local_9router/Claude_ProReasoning".into(),
                    "local_bansos/deepseek-v4.1-flash-free".into(),
                    "free_llm7/minimax-m2.7".into(),
                    "free_llm7/gemma4:31b".into(),
                ],
                fast: vec![
                    "local_9router/gh/gpt-4o-mini".into(),
                    "local_bansos/hy4-flash-free".into(),
                    "free_llm7/gpt-oss:20b".into(),
                    "free_llm7/mistral-Nemo-Instruct-2407".into(),
                ],
                vision: vec![
                    "local_9router/Super_Fast_Coding".into(),
                    "local_bansos/nemotron-3.5-super-vl-free".into(),
                    "free_llm7/gemma4:31b".into(),
                ],
                long_ctx: vec![
                    "local_9router/ag/gemini-3.8-flash-high".into(),
                    "local_bansos/deepseek-v4.1-flash-free".into(),
                    "free_llm7/mistral-Nemo-Instruct-2407".into(),
                ],
            },
            mcp_servers: HashMap::new(),
            channels: ChannelsConfig::default(),
            scheduler: SchedulerConfig::default(),
            security: SecurityConfig::default(),
            memory: MemoryConfig::default(),
        }
    }
}

impl AgentConfig {
    pub fn default_config_path() -> Result<PathBuf> {
        let home = dirs::home_dir().ok_or_else(|| anyhow!("unable to locate home directory"))?;
        Ok(home.join(".omni-agent").join("config.toml"))
    }

    /// Loads config from `path` (or `~/.omni-agent/config.toml`), auto-creating defaults on first run.
    pub fn load_or_init(path: Option<PathBuf>) -> Result<(Self, PathBuf)> {
        let resolved = match path {
            Some(p) => p,
            None => Self::default_config_path()?,
        };

        if resolved.exists() {
            let raw = fs::read_to_string(&resolved)
                .with_context(|| format!("failed to read config {}", resolved.display()))?;
            let cfg: Self = toml::from_str(&raw)
                .with_context(|| format!("failed to parse TOML in {}", resolved.display()))?;
            Ok((cfg, resolved))
        } else {
            let cfg = Self::default();
            cfg.save(&resolved)?;
            Ok((cfg, resolved))
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let content = toml::to_string_pretty(self).context("failed to serialize config to TOML")?;
        fs::write(path, content)
            .with_context(|| format!("failed to write config to {}", path.display()))?;
        Ok(())
    }

    pub fn upsert_provider(&mut self, name: impl Into<String>, provider: ProviderConfig) {
        self.providers.insert(name.into(), provider);
    }

    pub fn remove_provider(&mut self, name: &str) -> bool {
        self.providers.remove(name).is_some()
    }

    pub fn set_role_candidates(&mut self, role: ModelRole, candidates: Vec<String>) {
        match role {
            ModelRole::Coding => self.roles.coding = candidates,
            ModelRole::Reasoning => self.roles.reasoning = candidates,
            ModelRole::Fast => self.roles.fast = candidates,
            ModelRole::Vision => self.roles.vision = candidates,
            ModelRole::LongCtx => self.roles.long_ctx = candidates,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_provider_mutation() {
        let tmp = std::env::temp_dir().join(format!("omni_cfg_test_{}.toml", Uuid::new_v4()));
        let (mut cfg, path) = AgentConfig::load_or_init(Some(tmp.clone())).unwrap();
        assert!(cfg.providers.contains_key("local_9router"));
        assert!(cfg.providers.contains_key("local_bansos"));

        cfg.upsert_provider(
            "ollama",
            ProviderConfig {
                base_url: "http://127.0.0.1:11434/v1".into(),
                api_key: "ollama".into(),
                timeout_secs: 60,
                native_tools: true,
            },
        );
        cfg.save(&path).unwrap();

        let (reloaded, _) = AgentConfig::load_or_init(Some(tmp.clone())).unwrap();
        assert_eq!(
            reloaded.providers["ollama"].base_url,
            "http://127.0.0.1:11434/v1"
        );
        let _ = fs::remove_file(tmp);
    }
}
