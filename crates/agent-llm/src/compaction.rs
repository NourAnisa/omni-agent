use agent_proto::{ChatMessage, MessageRole};

/// In-process context compaction inspired by Headroom:
/// preserves system prompt, recent N messages, and critical error/stack-trace lines
/// inside older verbose tool outputs.
pub fn compact_messages(
    messages: &[ChatMessage],
    max_total_chars: usize,
    protect_recent: usize,
) -> Vec<ChatMessage> {
    let total_chars: usize = messages.iter().map(|m| m.content.len()).sum();
    if total_chars <= max_total_chars || messages.len() <= protect_recent + 1 {
        return messages.to_vec();
    }

    let cutoff = messages.len().saturating_sub(protect_recent);
    let mut compacted = Vec::with_capacity(messages.len());

    for (idx, msg) in messages.iter().enumerate() {
        if idx == 0 && msg.role == MessageRole::System {
            compacted.push(msg.clone());
            continue;
        }
        if idx >= cutoff {
            compacted.push(msg.clone());
            continue;
        }

        if msg.role == MessageRole::Tool && msg.content.len() > 1500 {
            let mut copy = msg.clone();
            copy.content = compress_tool_output(&msg.content, 1200);
            compacted.push(copy);
        } else if msg.content.len() > 3000 {
            let mut copy = msg.clone();
            copy.content = compress_tool_output(&msg.content, 2000);
            compacted.push(copy);
        } else {
            compacted.push(msg.clone());
        }
    }

    compacted
}

/// Keeps head, tail, and any lines containing high-signal error markers.
pub fn compress_tool_output(text: &str, target_chars: usize) -> String {
    if text.len() <= target_chars {
        return text.to_string();
    }

    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= 20 {
        let head = &text[..target_chars.min(text.len())];
        return format!(
            "{head}\n...[truncated {} chars]...",
            text.len() - head.len()
        );
    }

    let mut kept: Vec<String> = Vec::new();
    for line in lines.iter().take(8) {
        kept.push((*line).to_string());
    }

    let mut signal_lines = Vec::new();
    for (i, line) in lines.iter().enumerate().skip(8) {
        if i >= lines.len().saturating_sub(8) {
            break;
        }
        let lower = line.to_ascii_lowercase();
        if lower.contains("error")
            || lower.contains("fatal")
            || lower.contains("panic")
            || lower.contains("traceback")
            || lower.contains("failed")
            || lower.contains("exception")
        {
            signal_lines.push(format!("[L{}] {}", i + 1, line));
            if signal_lines.len() >= 15 {
                break;
            }
        }
    }

    kept.push(format!(
        "... [compacted {} middle lines, preserved {} error/signal lines] ...",
        lines.len().saturating_sub(16),
        signal_lines.len()
    ));
    kept.extend(signal_lines);

    for line in lines.iter().skip(lines.len().saturating_sub(8)) {
        kept.push((*line).to_string());
    }

    kept.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_error_lines_during_compaction() {
        let mut lines = Vec::new();
        for i in 0..100 {
            if i == 50 {
                lines.push("ERROR: failed to compile crate agent-core".to_string());
            } else {
                lines.push(format!(
                    "info: normal log line number {i} with padding text"
                ));
            }
        }
        let big = lines.join("\n");
        let compressed = compress_tool_output(&big, 800);
        assert!(compressed.contains("ERROR: failed to compile crate agent-core"));
        assert!(compressed.len() < big.len());
    }
}
