use agent_core::AgentSession;
use agent_proto::TelegramChannelConfig;
use anyhow::Result;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tracing::{info, warn};

/// Normalized inbound message from any external messaging channel
/// (WhatsApp bridge, Telegram, Discord, Slack, or custom webhook).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundMessage {
    pub channel: String,
    pub sender_id: String,
    #[serde(default)]
    pub sender_name: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboundReply {
    pub channel: String,
    pub recipient_id: String,
    pub provider: String,
    pub model: String,
    pub text: String,
}

impl InboundMessage {
    pub fn format_for_agent(&self) -> String {
        let sender = self.sender_name.as_deref().unwrap_or(&self.sender_id);
        format!(
            "[Channel: {} | Sender: {} ({})]\n{}",
            self.channel, sender, self.sender_id, self.text
        )
    }
}

/// Checks if a Telegram chat_id is permitted by the configured allowlist (empty = allow all).
pub fn is_telegram_chat_allowed(cfg: &TelegramChannelConfig, chat_id: i64) -> bool {
    cfg.allowed_chat_ids.is_empty() || cfg.allowed_chat_ids.contains(&chat_id)
}

/// Spawns a background Telegram Bot API long-polling loop connected to the shared AgentSession.
pub fn spawn_telegram_poller(
    cfg: TelegramChannelConfig,
    session: Arc<Mutex<AgentSession>>,
) -> Option<tokio::task::JoinHandle<()>> {
    if !cfg.enabled || cfg.bot_token.trim().is_empty() {
        return None;
    }

    let handle = tokio::spawn(async move {
        let client = Client::new();
        let base = format!("https://api.telegram.org/bot{}", cfg.bot_token.trim());
        let mut offset: i64 = 0;

        info!("Telegram gateway poller started");
        loop {
            let url = format!("{base}/getUpdates?timeout=25&offset={offset}");
            match client
                .get(&url)
                .timeout(Duration::from_secs(35))
                .send()
                .await
            {
                Ok(resp) if resp.status().is_success() => {
                    if let Ok(parsed) = resp.json::<TgUpdatesResponse>().await {
                        for upd in parsed.result {
                            offset = upd.update_id + 1;
                            if let Some(msg) = upd.message {
                                let Some(text) = msg.text else { continue };
                                let chat_id = msg.chat.id;
                                if !is_telegram_chat_allowed(&cfg, chat_id) {
                                    warn!(chat_id, "blocked unauthorized Telegram chat");
                                    continue;
                                }

                                let inbound = InboundMessage {
                                    channel: "telegram".into(),
                                    sender_id: chat_id.to_string(),
                                    sender_name: msg.from.and_then(|u| u.username),
                                    text,
                                };

                                let reply_text = {
                                    let mut sess = session.lock().await;
                                    match sess.send_user_message(inbound.format_for_agent()).await {
                                        Ok(turn) => turn.reply,
                                        Err(e) => format!("Agent error: {e}"),
                                    }
                                };

                                let _ = send_telegram_message(&client, &base, chat_id, &reply_text)
                                    .await;
                            }
                        }
                    }
                }
                Ok(resp) => {
                    warn!(status = %resp.status(), "Telegram getUpdates HTTP error");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
                Err(err) => {
                    warn!(error = %err, "Telegram getUpdates network error");
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }
        }
    });

    Some(handle)
}

async fn send_telegram_message(
    client: &Client,
    base_url: &str,
    chat_id: i64,
    text: &str,
) -> Result<()> {
    let url = format!("{base_url}/sendMessage");
    let clipped: String = text.chars().take(4000).collect();
    let _ = client
        .post(&url)
        .json(&json!({
            "chat_id": chat_id,
            "text": clipped,
        }))
        .send()
        .await?;
    Ok(())
}

#[derive(Debug, Deserialize)]
struct TgUpdatesResponse {
    result: Vec<TgUpdate>,
}

#[derive(Debug, Deserialize)]
struct TgUpdate {
    update_id: i64,
    message: Option<TgMessage>,
}

#[derive(Debug, Deserialize)]
struct TgMessage {
    chat: TgChat,
    from: Option<TgUser>,
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TgChat {
    id: i64,
}

#[derive(Debug, Deserialize)]
struct TgUser {
    username: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_inbound_and_checks_allowlist() {
        let msg = InboundMessage {
            channel: "whatsapp".into(),
            sender_id: "62812345".into(),
            sender_name: Some("Alice".into()),
            text: "Halo agent".into(),
        };
        let formatted = msg.format_for_agent();
        assert!(formatted.contains("whatsapp"));
        assert!(formatted.contains("Alice"));
        assert!(formatted.contains("Halo agent"));

        let cfg = TelegramChannelConfig {
            enabled: true,
            bot_token: "test".into(),
            allowed_chat_ids: vec![1001],
        };
        assert!(is_telegram_chat_allowed(&cfg, 1001));
        assert!(!is_telegram_chat_allowed(&cfg, 9999));
    }
}
