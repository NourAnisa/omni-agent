use agent_proto::{ToolCall, ToolSchema};
use serde_json::Value;
use uuid::Uuid;

/// Renders tool schemas into a compact prompt block for models that don't support native OpenAI `tools`.
pub fn render_fallback_tools_prompt(tools: &[ToolSchema]) -> String {
    if tools.is_empty() {
        return String::new();
    }

    let mut out = String::from(
        "\n\n## Available Tools (XML Call Format)\n\
         When you need to call a tool, emit one or more blocks using this exact XML format:\n\
         <tool_call>\n\
         {\"name\": \"tool_name\", \"arguments\": {\"key\": \"value\"}}\n\
         </tool_call>\n\n\
         Tools:\n",
    );

    for t in tools {
        out.push_str(&format!(
            "- **{}**: {}\n  Parameters: {}\n",
            t.name,
            t.description,
            serde_json::to_string(&t.parameters).unwrap_or_else(|_| "{}".to_string())
        ));
    }

    out
}

/// Extracts `<tool_call>{...}</tool_call>` blocks from model text output.
/// Returns `(cleaned_text, parsed_tool_calls)`.
pub fn extract_xml_tool_calls(text: &str) -> (String, Vec<ToolCall>) {
    let mut calls = Vec::new();
    let mut cleaned = String::new();
    let mut rest = text;

    while let Some(start) = rest.find("<tool_call>") {
        cleaned.push_str(&rest[..start]);
        let after_open = &rest[start + "<tool_call>".len()..];
        if let Some(end) = after_open.find("</tool_call>") {
            let payload = after_open[..end].trim();
            if let Ok(val) = serde_json::from_str::<Value>(payload) {
                if let Some(name) = val.get("name").and_then(|v| v.as_str()) {
                    let arguments = val
                        .get("arguments")
                        .cloned()
                        .unwrap_or_else(|| Value::Object(Default::default()));
                    calls.push(ToolCall {
                        id: format!("call_{}", &Uuid::new_v4().to_string()[..8]),
                        name: name.to_string(),
                        arguments,
                    });
                }
            }
            rest = &after_open[end + "</tool_call>".len()..];
        } else {
            cleaned.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }

    cleaned.push_str(rest);
    (cleaned.trim().to_string(), calls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xml_tool_call_blocks() {
        let raw = "Let me check the file.\n<tool_call>\n{\"name\":\"read_file\",\"arguments\":{\"path\":\"Cargo.toml\"}}\n</tool_call>\nDone.";
        let (clean, calls) = extract_xml_tool_calls(raw);
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "read_file");
        assert_eq!(calls[0].arguments["path"], "Cargo.toml");
        assert!(clean.contains("Let me check the file."));
    }
}
