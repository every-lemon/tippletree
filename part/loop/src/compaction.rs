use tipple_provider::{enrich_model, Content, Message, Role, ToolDef};

pub const CHARS_PER_TOKEN: usize = 4;
pub const DEFAULT_CONTEXT_WINDOW: u32 = 128_000;
pub const SUMMARY_SYSTEM_PROMPT: &str = "You summarize earlier conversation turns so an assistant can continue the work. Preserve user goals, decisions, file paths, code changes, tool results, open tasks, and errors. Be concise, factual, and structured with short headings and bullet points.";

pub fn estimate_text_tokens(text: &str) -> u32 {
    if text.is_empty() {
        return 0;
    }
    (text.chars().count() / CHARS_PER_TOKEN + 1) as u32
}

fn content_tokens(content: &Content) -> u32 {
    match content {
        Content::Text { text } => estimate_text_tokens(text),
        Content::Thinking { thinking, .. } => estimate_text_tokens(thinking),
        Content::ToolUse { name, input, .. } => {
            estimate_text_tokens(name) + estimate_text_tokens(&input.to_string())
        }
        Content::ToolResult { content, .. } => estimate_text_tokens(content),
        Content::Image(_) => 512,
    }
}

pub fn estimate_message_tokens(message: &Message) -> u32 {
    let body: u32 = message.content.iter().map(content_tokens).sum();
    4 + body
}

pub fn estimate_messages_tokens(
    messages: &[Message],
    system: Option<&str>,
    tools: &[ToolDef],
) -> u32 {
    let mut total: u32 = system.map(estimate_text_tokens).unwrap_or(0);
    for tool in tools {
        total += estimate_text_tokens(&tool.name)
            + estimate_text_tokens(&tool.description)
            + estimate_text_tokens(&tool.input_schema.to_string());
    }
    for message in messages {
        total += estimate_message_tokens(message);
    }
    total
}

pub fn context_window_for(provider: &str, model: &str) -> u32 {
    enrich_model(provider, model)
        .map(|info| info.context_window)
        .filter(|window| *window > 0)
        .unwrap_or(DEFAULT_CONTEXT_WINDOW)
}

pub fn should_compact(estimated_tokens: u32, context_window: u32, threshold: f64) -> bool {
    if context_window == 0 {
        return false;
    }
    estimated_tokens as f64 >= threshold * context_window as f64
}

pub fn plan_compaction(messages: &[Message], keep_recent_turns: usize) -> Option<usize> {
    if messages.len() < 2 {
        return None;
    }
    let keep_turns = keep_recent_turns.max(1);
    let mut seen = 0usize;
    let mut keep_start = None;
    for (index, message) in messages.iter().enumerate().rev() {
        if message.role == Role::User {
            seen += 1;
            if seen == keep_turns {
                keep_start = Some(index);
                break;
            }
        }
    }
    let keep_start = keep_start.unwrap_or_else(|| messages.len().saturating_sub(2));
    let keep_start = keep_start.min(messages.len() - 1);
    if keep_start == 0 {
        return None;
    }
    Some(keep_start)
}

pub fn transcript(messages: &[Message], max_chars: usize) -> String {
    let mut text = String::new();
    for message in messages {
        let role = match message.role {
            Role::System => "System",
            Role::User => "User",
            Role::Assistant => "Assistant",
            Role::Tool => "Tool",
        };
        text.push_str(role);
        text.push_str(":\n");
        for block in &message.content {
            match block {
                Content::Text { text: content } => {
                    text.push_str(content);
                    text.push('\n');
                }
                Content::Thinking { .. } => {}
                Content::ToolUse { id, name, input } => {
                    text.push_str(&format!("[tool call {id} {name}] {input}\n"));
                }
                Content::ToolResult {
                    tool_use_id,
                    content,
                    is_error,
                } => {
                    let marker = if *is_error { "error" } else { "result" };
                    text.push_str(&format!("[tool {marker} {tool_use_id}] {content}\n"));
                }
                Content::Image(image) => {
                    text.push_str(&format!("[image {}]\n", image.media_type));
                }
            }
        }
        text.push('\n');
    }
    truncate_chars(&text, max_chars)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(max_chars).collect();
    truncated.push_str("\n[transcript truncated]");
    truncated
}

pub fn summary_message(summary: &str) -> Message {
    Message::new(
        Role::User,
        vec![Content::text(format!(
            "Conversation summary (compacted):\n{summary}"
        ))],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn estimates_text_and_messages() {
        assert_eq!(estimate_text_tokens(""), 0);
        assert_eq!(estimate_text_tokens("abcd"), 2);
        let message = Message::user("a".repeat(400));
        let tokens = estimate_message_tokens(&message);
        assert!(tokens >= 100 && tokens <= 106);
        let system = "system prompt";
        assert!(
            estimate_messages_tokens(&[message], Some(system), &[]) > estimate_text_tokens(system)
        );
        let tool = ToolDef {
            name: "shell".to_string(),
            description: "run".to_string(),
            input_schema: json!({"type": "object"}),
        };
        assert!(estimate_messages_tokens(&[], None, &[tool]) > 0);
    }

    #[test]
    fn threshold_detection_matches_ratio() {
        assert!(should_compact(800, 1000, 0.8));
        assert!(!should_compact(799, 1000, 0.8));
        assert!(!should_compact(800, 0, 0.8));
    }

    #[test]
    fn keeps_recent_turns_and_excludes_old_history() {
        let messages = vec![
            Message::user("first"),
            Message::assistant("one"),
            Message::user("second"),
            Message::assistant("two"),
            Message::user("third"),
        ];
        assert_eq!(plan_compaction(&messages, 1), Some(4));
        assert_eq!(plan_compaction(&messages, 2), Some(2));
        assert_eq!(plan_compaction(&messages, 3), Some(0).filter(|_| false));
        assert_eq!(plan_compaction(&messages[..1], 1), None);
    }

    #[test]
    fn transcript_includes_tool_calls_and_results() {
        let messages = vec![
            Message::user("check files"),
            Message::new(
                Role::Assistant,
                vec![Content::tool_use(
                    "call_1",
                    "shell",
                    json!({"command": "ls"}),
                )],
            ),
            Message::new(
                Role::Tool,
                vec![Content::tool_result("call_1", "a.txt", false)],
            ),
        ];
        let text = transcript(&messages, 10_000);
        assert!(text.contains("User:"));
        assert!(text.contains("[tool call call_1 shell]"));
        assert!(text.contains("[tool result call_1] a.txt"));
    }

    #[test]
    fn transcript_truncates_long_history() {
        let messages = vec![Message::user("x".repeat(500))];
        let text = transcript(&messages, 50);
        assert!(text.chars().count() <= 80);
        assert!(text.contains("[transcript truncated]"));
    }

    #[test]
    fn context_window_comes_from_catalog() {
        assert_eq!(
            context_window_for("anthropic", "claude-sonnet-4-5"),
            200_000
        );
        assert_eq!(
            context_window_for("anthropic", "claude-sonnet-4-5-20250929"),
            200_000
        );
        assert_eq!(
            context_window_for("anthropic", "anthropic/claude-haiku-4-5"),
            200_000
        );
        assert_eq!(
            context_window_for("unknown", "unknown-model"),
            DEFAULT_CONTEXT_WINDOW
        );
    }
}
