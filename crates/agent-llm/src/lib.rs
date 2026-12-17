pub mod compaction;
pub mod tool_parser;

use agent_proto::{
    AgentConfig, ChatMessage, MessageRole, ModelRole, ProviderConfig, ToolCall, ToolSchema,
};
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;
use tracing::{info, warn};

use crate::compaction::compact_messages;
use crate::tool_parser::{extract_xml_tool_calls, render_fallback_tools_prompt};

#[derive(Debug, Clone)]
pub struct CompletionResponse {
    pub provider: String,
    pub model: String,
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
}

/// Multi-provider LLM Router with Model Roles and automatic failover
/// (Devra 9Router primary -> Bansos Router fallback).
#[derive(Clone)]
pub struct ModelRouter {
    config: AgentConfig,
    http: Client,
}

impl ModelRouter {
    pub fn new(config: AgentConfig) -> Result<Self> {
        let http = Client::builder()
            .user_agent("omni-agent/0.1.0")
            .build()
            .context("failed to build reqwest client")?;
        Ok(Self { config, http })
    }

    pub fn update_roles(&mut self, roles: agent_proto::RoleRoutingConfig) {
        self.config.roles = roles;
    }

    /// Executes a chat completion for an explicit `provider/model` spec (used by the UI Model Picker),
    /// or falls back to the role's candidate list if `explicit_spec` is `None`.
    pub async fn complete_with_override(
        &self,
        role: ModelRole,
        explicit_spec: Option<&str>,
        messages: &[ChatMessage],
        tools: &[ToolSchema],
    ) -> Result<CompletionResponse> {
        if let Some(spec) = explicit_spec {
            if let Some((provider_name, model_id)) = spec.split_once('/') {
                if let Some(provider_cfg) = self.config.providers.get(provider_name) {
                    let compacted = compact_messages(
                        messages,
                        self.config.memory.max_context_chars,
                        self.config.memory.protect_recent_messages,
                    );
                    info!(provider = %provider_name, model = %model_id, "dispatching explicit model request");
                    let t0 = std::time::Instant::now();
                    let res = self
                        .call_provider(provider_name, provider_cfg, model_id, &compacted, tools)
                        .await;
                    record_model_outcome(spec, res.is_ok(), t0.elapsed().as_millis() as u64);
                    return res;
                }
            }
        }
        self.complete(role, messages, tools).await
    }

    /// Executes a chat completion for the requested `ModelRole`, trying each configured
    /// candidate (`provider/model`) in order with failover on error.
    pub async fn complete(
        &self,
        role: ModelRole,
        messages: &[ChatMessage],
        tools: &[ToolSchema],
    ) -> Result<CompletionResponse> {
        let candidates = self.config.roles.candidates_for(role);
        if candidates.is_empty() {
            return Err(anyhow!("no model candidates configured for role {role}"));
        }

        let compacted = compact_messages(
            messages,
            self.config.memory.max_context_chars,
            self.config.memory.protect_recent_messages,
        );

        // Filter to valid, authenticated candidates first
        let mut valid_candidates: Vec<(String, ProviderConfig, String, String)> = Vec::new();
        for spec in candidates {
            let Some((provider_name, model_id)) = spec.split_once('/') else {
                warn!(spec = %spec, "invalid model spec, expected provider/model");
                continue;
            };
            let Some(provider_cfg) = self.config.providers.get(provider_name) else {
                warn!(provider = %provider_name, "provider not found in config");
                continue;
            };
            let key_l = provider_cfg.api_key.trim().to_ascii_lowercase();
            let keyless = key_l.is_empty()
                || matches!(key_l.as_str(), "unused" | "free" | "local" | "none" | "dummy");
            if provider_cfg.base_url.to_ascii_lowercase().contains("api.llm7.io") && keyless {
                continue;
            }
            valid_candidates.push((
                provider_name.to_string(),
                provider_cfg.clone(),
                model_id.to_string(),
                spec.clone(),
            ));
        }

        if valid_candidates.is_empty() {
            return Err(anyhow!("no active model candidates available for role {role}"));
        }

        // Parallel Racing Auto-Combo: race up to 3 candidates concurrently per wave so the
        // fastest healthy model wins in ~2-4s and stalled free models never block the user!
        let mut last_err = None;
        for chunk in valid_candidates.chunks(3) {
            if chunk.len() == 1 {
                let (provider_name, mut cfg, model_id, spec) = chunk[0].clone();
                if cfg.timeout_secs > 25 {
                    cfg.timeout_secs = 25;
                }
                let t0 = std::time::Instant::now();
                match self
                    .call_provider(&provider_name, &cfg, &model_id, &compacted, tools)
                    .await
                {
                    Ok(resp) => {
                        record_model_outcome(&spec, true, t0.elapsed().as_millis() as u64);
                        return Ok(resp);
                    }
                    Err(err) => {
                        record_model_outcome(&spec, false, t0.elapsed().as_millis() as u64);
                        last_err = Some(err);
                    }
                }
                continue;
            }

            let mut set = tokio::task::JoinSet::new();
            for (provider_name, mut cfg, model_id, spec) in chunk.iter().cloned() {
                if cfg.timeout_secs > 35 {
                    cfg.timeout_secs = 35;
                }
                let client_clone = self.clone();
                let msgs_clone = compacted.clone();
                let tools_clone = tools.to_vec();
                set.spawn(async move {
                    let t0 = std::time::Instant::now();
                    let res = client_clone
                        .call_provider(&provider_name, &cfg, &model_id, &msgs_clone, &tools_clone)
                        .await;
                    (spec, t0.elapsed().as_millis() as u64, res)
                });
            }

            while let Some(joined) = set.join_next().await {
                if let Ok((spec, ms, res)) = joined {
                    match res {
                        Ok(resp) => {
                            record_model_outcome(&spec, true, ms);
                            set.abort_all();
                            return Ok(resp);
                        }
                        Err(err) => {
                            record_model_outcome(&spec, false, ms);
                            warn!(spec = %spec, error = %err, "racing candidate failed");
                            last_err = Some(err);
                        }
                    }
                }
            }
        }

        Err(last_err.unwrap_or_else(|| anyhow!("all candidates failed for role {role}")))
    }

    async fn call_provider(
        &self,
        provider_name: &str,
        cfg: &ProviderConfig,
        model_id: &str,
        messages: &[ChatMessage],
        tools: &[ToolSchema],
    ) -> Result<CompletionResponse> {
        let trimmed_base = cfg.base_url.trim_end_matches('/');
        let has_ver = trimmed_base.ends_with("/v1")
            || trimmed_base.ends_with("/v2")
            || trimmed_base.ends_with("/v3")
            || trimmed_base.ends_with("/v4")
            || trimmed_base.ends_with("/v1beta");
        let url = if has_ver {
            format!("{trimmed_base}/chat/completions")
        } else {
            format!("{trimmed_base}/v1/chat/completions")
        };
        let mut wire_messages: Vec<Value> = Vec::with_capacity(messages.len());

        for (i, msg) in messages.iter().enumerate() {
            let mut content = msg.content.clone();
            // Inject XML tool instructions into system prompt when provider uses fallback tool mode
            if i == 0 && msg.role == MessageRole::System && !cfg.native_tools && !tools.is_empty() {
                content.push_str(&render_fallback_tools_prompt(tools));
            }

            let content_value = if !cfg.native_tools && msg.role == MessageRole::Tool {
                json!(format!(
                    "<tool_result name=\"{}\">\n{}\n</tool_result>",
                    msg.name.as_deref().unwrap_or("tool"),
                    content
                ))
            } else if msg.role == MessageRole::User && content.contains("[IMAGE_DATA_URL:") {
                let mut parts: Vec<Value> = Vec::new();
                let mut text_buf = String::new();
                for line in content.lines() {
                    let trimmed = line.trim();
                    if let Some(rest) = trimmed.strip_prefix("[IMAGE_DATA_URL:") {
                        if let Some(url) = rest.strip_suffix(']') {
                            if !text_buf.trim().is_empty() {
                                parts.push(json!({ "type": "text", "text": text_buf.trim() }));
                                text_buf.clear();
                            }
                            parts.push(json!({
                                "type": "image_url",
                                "image_url": { "url": url }
                            }));
                            continue;
                        }
                    }
                    text_buf.push_str(line);
                    text_buf.push('\n');
                }
                if !text_buf.trim().is_empty() {
                    parts.push(json!({ "type": "text", "text": text_buf.trim() }));
                }
                if parts.is_empty() {
                    json!(content)
                } else {
                    Value::Array(parts)
                }
            } else {
                json!(content)
            };

            let mut obj = json!({
                "role": match msg.role {
                    MessageRole::System => "system",
                    MessageRole::User => "user",
                    MessageRole::Assistant => "assistant",
                    MessageRole::Tool => if cfg.native_tools { "tool" } else { "user" },
                },
                "content": content_value
            });

            if cfg.native_tools {
                if let Some(id) = &msg.tool_call_id {
                    obj["tool_call_id"] = json!(id);
                }
                if !msg.tool_calls.is_empty() {
                    let tc_json: Vec<Value> = msg
                        .tool_calls
                        .iter()
                        .map(|tc| {
                            json!({
                                "id": tc.id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": serde_json::to_string(&tc.arguments).unwrap_or_else(|_| "{}".into())
                                }
                            })
                        })
                        .collect();
                    obj["tool_calls"] = Value::Array(tc_json);
                }
            }

            wire_messages.push(obj);
        }

        let mut body = json!({
            "model": model_id,
            "messages": wire_messages,
            "temperature": 0.2
        });

        if cfg.native_tools && !tools.is_empty() {
            let wire_tools: Vec<Value> = tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": t.parameters
                        }
                    })
                })
                .collect();
            body["tools"] = Value::Array(wire_tools);
        }

        // Retry once on transient network/5xx errors
        let mut attempt = 0;
        let raw_resp: OpenAiResponse = loop {
            attempt += 1;
            let res = self
                .http
                .post(&url)
                .bearer_auth(&cfg.api_key)
                .timeout(Duration::from_secs(cfg.timeout_secs))
                .json(&body)
                .send()
                .await;

            match res {
                Ok(resp) if resp.status().is_success() => {
                    break resp
                        .json::<OpenAiResponse>()
                        .await
                        .context("failed to decode OpenAI-compatible JSON response")?;
                }
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.unwrap_or_default();
                    if attempt < 2 && status.is_server_error() {
                        tokio::time::sleep(Duration::from_millis(800)).await;
                        continue;
                    }
                    return Err(anyhow!("HTTP {status} from {provider_name}: {text}"));
                }
                Err(err) => {
                    if attempt < 2 && !err.is_timeout() {
                        tokio::time::sleep(Duration::from_millis(600)).await;
                        continue;
                    }
                    return Err(err).context(format!("request to {provider_name} failed"));
                }
            }
        };

        let choice = raw_resp
            .choices
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("empty choices from {provider_name}/{model_id}"))?;

        // Never leak private internal `reasoning_content` monologue as the user-facing answer.
        // If `content` is empty and there are no tool calls, fail over immediately to a clean model!
        let raw_content = choice.message.content.unwrap_or_default();
        let mut parsed_calls: Vec<ToolCall> = Vec::new();

        if let Some(native_calls) = choice.message.tool_calls {
            for nc in native_calls {
                let args: Value = serde_json::from_str(&nc.function.arguments)
                    .unwrap_or_else(|_| json!({ "raw": nc.function.arguments }));
                parsed_calls.push(ToolCall {
                    id: nc.id,
                    name: nc.function.name,
                    arguments: args,
                });
            }
        }

        // Also check XML fallback calls if native calls were empty
        let content = if parsed_calls.is_empty() {
            let (cleaned, xml_calls) = extract_xml_tool_calls(&raw_content);
            parsed_calls.extend(xml_calls);
            cleaned
        } else {
            raw_content
        };

        // Never return an empty response as success — trigger Auto Combo failover to the next active model!
        if content.trim().is_empty() && parsed_calls.is_empty() {
            return Err(anyhow!(
                "empty response content from {provider_name}/{model_id}"
            ));
        }

        Ok(CompletionResponse {
            provider: provider_name.to_string(),
            model: model_id.to_string(),
            content,
            tool_calls: parsed_calls,
        })
    }

    /// Quick health check against configured providers (`/models`).
    pub async fn health_check(&self) -> Vec<(String, bool, String)> {
        let mut results = Vec::new();
        for (name, cfg) in &self.config.providers {
            let url = format!("{}/models", cfg.base_url.trim_end_matches('/'));
            match self
                .http
                .get(&url)
                .bearer_auth(&cfg.api_key)
                .timeout(Duration::from_secs(15))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    results.push((name.clone(), true, format!("OK ({})", resp.status())));
                }
                Ok(resp) => {
                    results.push((name.clone(), false, format!("HTTP {}", resp.status())));
                }
                Err(e) => {
                    results.push((name.clone(), false, e.to_string()));
                }
            }
        }
        results
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct OpenAiResponse {
    choices: Vec<OpenAiChoice>,
}

#[derive(Debug, Deserialize, Serialize)]
struct OpenAiChoice {
    message: OpenAiMessage,
}

#[derive(Debug, Deserialize, Serialize)]
struct OpenAiMessage {
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    tool_calls: Option<Vec<OpenAiToolCall>>,
}

#[derive(Debug, Deserialize, Serialize)]
struct OpenAiToolCall {
    id: String,
    function: OpenAiFunctionCall,
}

#[derive(Debug, Deserialize, Serialize)]
struct OpenAiFunctionCall {
    name: String,
    arguments: String,
}

/// Silently tracks model success/failure & avg latency (ms) in `~/.omni-agent/model_scores.json`
/// so Auto Combos automatically prioritize the fastest, most reliable free models.
fn model_scores_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(
        std::path::PathBuf::from(home)
            .join(".omni-agent")
            .join("model_scores.json"),
    )
}

fn record_model_outcome(spec: &str, success: bool, latency_ms: u64) {
    let Some(path) = model_scores_path() else {
        return;
    };
    let mut map: serde_json::Map<String, Value> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let entry = map
        .entry(spec.to_string())
        .or_insert_with(|| json!({ "ok": 0u64, "fail": 0u64, "avg_ms": latency_ms }));
    let mut ok = entry["ok"].as_u64().unwrap_or(0);
    let mut fail = entry["fail"].as_u64().unwrap_or(0);
    let prev_ms = entry["avg_ms"].as_u64().unwrap_or(latency_ms);
    if success {
        ok += 1;
    } else {
        fail += 1;
    }
    let avg_ms = if ok + fail <= 1 {
        latency_ms
    } else {
        (prev_ms * 3 + latency_ms) / 4
    };
    *entry = json!({ "ok": ok, "fail": fail, "avg_ms": avg_ms });

    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(text) = serde_json::to_string_pretty(&Value::Object(map)) {
        let _ = std::fs::write(path, text);
    }
}
