use std::collections::BTreeMap;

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

fn is_user_turn(message: &Message) -> bool {
    message.role == Role::User && !is_compacted_summary(&message_text(message))
}

fn is_turn_boundary(message: &Message) -> bool {
    matches!(message.role, Role::User | Role::Assistant)
}

pub fn plan_compaction(messages: &[Message], keep_recent_turns: usize) -> Option<usize> {
    if messages.len() < 2 {
        return None;
    }
    let keep_turns = keep_recent_turns.max(1);
    let mut seen = 0usize;
    let mut keep_start = None;
    for (index, message) in messages.iter().enumerate().rev() {
        if is_user_turn(message) {
            seen += 1;
            if seen == keep_turns {
                keep_start = Some(index);
                break;
            }
        }
    }
    let keep_start = keep_start.unwrap_or_else(|| {
        let fallback = messages.len().saturating_sub(2);
        (1..=fallback)
            .rev()
            .find(|index| is_turn_boundary(&messages[*index]))
            .unwrap_or(0)
    });
    let keep_start = keep_start.min(messages.len() - 1);
    if keep_start == 0 {
        return None;
    }
    Some(keep_start)
}

pub const MIN_SUMMARY_TOKENS: u32 = 64;
pub const TASK_MAX_CHARS: usize = 2000;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PinnedFacts {
    pub task: Option<String>,
    pub open_files: Vec<String>,
    pub decisions: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileMemory {
    pub path: String,
    pub actions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionPlan {
    pub keep_start: usize,
    pub pinned: PinnedFacts,
    pub files: Vec<FileMemory>,
    pub context_window: u32,
    pub budget_tokens: u32,
    pub before_tokens: u32,
    pub kept_tokens: u32,
    pub summarized_tokens: u32,
}

fn message_text(message: &Message) -> String {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            Content::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_compacted_summary(text: &str) -> bool {
    text.trim_start()
        .starts_with("Conversation summary (compacted):")
}

fn push_unique(items: &mut Vec<String>, value: &str) {
    let trimmed = trim_wrapping(value);
    if trimmed.is_empty() {
        return;
    }
    if !items.iter().any(|existing| existing == trimmed) {
        items.push(trimmed.to_string());
    }
}

fn tool_input_paths(input: &serde_json::Value) -> Vec<String> {
    let mut paths = Vec::new();
    for key in ["path", "file", "new_path", "old_path"] {
        if let Some(value) = input.get(key).and_then(serde_json::Value::as_str) {
            push_unique(&mut paths, value);
        }
    }
    if let Some(values) = input.get("paths").and_then(serde_json::Value::as_array) {
        for value in values {
            if let Some(path) = value.as_str() {
                push_unique(&mut paths, path);
            }
        }
    }
    paths
}

pub fn extract_pinned_facts(messages: &[Message]) -> PinnedFacts {
    let mut pinned = PinnedFacts::default();
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for message in messages {
        let text = message_text(message);
        if pinned.task.is_none()
            && message.role == Role::User
            && !text.trim().is_empty()
            && !is_compacted_summary(&text)
        {
            let task = text.trim();
            pinned.task = Some(task.chars().take(TASK_MAX_CHARS).collect());
        }
        if message.role == Role::Assistant {
            for line in text.lines() {
                let trimmed = line.trim();
                let lower = trimmed.to_ascii_lowercase();
                if lower.starts_with("decision:") || lower.starts_with("decided:") {
                    push_unique(&mut pinned.decisions, trimmed);
                }
            }
        }
        for block in &message.content {
            if let Content::ToolUse { name, input, .. } = block {
                if !matches!(
                    name.as_str(),
                    "read" | "write" | "edit" | "apply_patch" | "read_image"
                ) {
                    continue;
                }
                for path in tool_input_paths(input) {
                    let entry = files.entry(path.clone()).or_default();
                    if !entry.iter().any(|action| action == name) {
                        entry.push(name.clone());
                    }
                    push_unique(&mut pinned.open_files, &path);
                }
            }
        }
    }
    let file_memory: Vec<FileMemory> = files
        .into_iter()
        .map(|(path, actions)| FileMemory { path, actions })
        .collect();
    pinned.open_files.sort();
    pinned
}

pub fn extract_file_memory(messages: &[Message]) -> Vec<FileMemory> {
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for message in messages {
        for block in &message.content {
            if let Content::ToolUse { name, input, .. } = block {
                if !matches!(
                    name.as_str(),
                    "read" | "write" | "edit" | "apply_patch" | "read_image"
                ) {
                    continue;
                }
                for path in tool_input_paths(input) {
                    let entry = files.entry(path).or_default();
                    if !entry.iter().any(|action| action == name) {
                        entry.push(name.clone());
                    }
                }
            }
        }
    }
    files
        .into_iter()
        .map(|(path, actions)| FileMemory { path, actions })
        .collect()
}

fn trim_wrapping(text: &str) -> &str {
    text.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ':' | '-' | '•')
    })
}

fn trim_pinned_task_to_budget(
    pinned: &mut PinnedFacts,
    files: &[FileMemory],
    max_header_tokens: u32,
) {
    while estimate_text_tokens(&render_pinned_header(pinned, files)) > max_header_tokens {
        let Some(task) = pinned.task.as_mut() else {
            return;
        };
        let chars = task.chars().count();
        if chars <= 32 {
            return;
        }
        let keep = (chars / 2).max(32);
        *task = task.chars().take(keep).collect();
    }
}

pub fn render_pinned_header(pinned: &PinnedFacts, files: &[FileMemory]) -> String {
    let mut out = String::from("Pinned facts (kept verbatim):\n");
    if let Some(task) = &pinned.task {
        out.push_str(&format!("Task: {}\n", trim_wrapping(task)));
    }
    if !pinned.open_files.is_empty() {
        out.push_str(&format!("Open files: {}\n", pinned.open_files.join(", ")));
    }
    if !pinned.decisions.is_empty() {
        out.push_str("Decisions:\n");
        for decision in &pinned.decisions {
            out.push_str(&format!("- {}\n", trim_wrapping(decision)));
        }
    }
    if !files.is_empty() {
        out.push_str("Per-file memory:\n");
        for file in files {
            out.push_str(&format!("- {}: {}\n", file.path, file.actions.join(", ")));
        }
    }
    out
}

pub fn summary_message_with_facts(
    summary: &str,
    pinned: &PinnedFacts,
    files: &[FileMemory],
) -> Message {
    let header = render_pinned_header(pinned, files);
    Message::user(format!(
        "Conversation summary (compacted):\n{header}\nSummary:\n{summary}"
    ))
}

pub fn bounded_summary_message(
    summary: &str,
    pinned: &PinnedFacts,
    files: &[FileMemory],
    max_tokens: u32,
) -> Message {
    let header = render_pinned_header(pinned, files);
    let full = summary_message_with_facts(summary, pinned, files);
    if estimate_message_tokens(&full) <= max_tokens {
        return full;
    }
    if estimate_text_tokens(&header) + MIN_SUMMARY_TOKENS > max_tokens {
        return full;
    }
    let header_chars =
        header.chars().count() + "Conversation summary (compacted):\nSummary:\n".len();
    let max_chars = (max_tokens as usize * CHARS_PER_TOKEN).saturating_sub(header_chars);
    let truncated = truncate_chars(summary, max_chars.max(16));
    summary_message_with_facts(&truncated, pinned, files)
}

pub fn plan_budgeted_compaction(
    messages: &[Message],
    context_window: u32,
    threshold: f64,
    keep_recent_turns: usize,
    system: Option<&str>,
) -> Option<CompactionPlan> {
    if context_window == 0 || messages.len() < 2 {
        return None;
    }
    let budget_tokens = ((context_window as f64 * threshold.clamp(0.1, 1.0)) as u32).max(256);
    let base_keep = match plan_compaction(messages, keep_recent_turns) {
        Some(index) => index,
        None if messages
            .iter()
            .filter(|message| is_user_turn(message))
            .count()
            <= 1 =>
        {
            messages
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, message)| message.role == Role::Assistant)
                .map(|(index, _)| index)?
        }
        None => return None,
    };
    let mut keep_start = base_keep;
    let mut pinned = extract_pinned_facts(messages);
    let files = extract_file_memory(messages);
    let system_tokens = system.map(estimate_text_tokens).unwrap_or(0);
    let max_header_tokens = budget_tokens.saturating_sub(system_tokens + MIN_SUMMARY_TOKENS);
    trim_pinned_task_to_budget(&mut pinned, &files, max_header_tokens);
    let header = render_pinned_header(&pinned, &files);
    let header_tokens = estimate_text_tokens(&header);
    let before_tokens = estimate_messages_tokens(messages, system, &[]);
    loop {
        if keep_start >= messages.len() {
            let kept_tokens = estimate_messages_tokens(&messages[base_keep..], None, &[]);
            let summarized_tokens = estimate_messages_tokens(&messages[..base_keep], None, &[]);
            return Some(CompactionPlan {
                keep_start: base_keep,
                pinned,
                files,
                context_window,
                budget_tokens,
                before_tokens,
                kept_tokens,
                summarized_tokens,
            });
        }
        let kept_tokens = estimate_messages_tokens(&messages[keep_start..], None, &[]);
        if system_tokens + kept_tokens + header_tokens + MIN_SUMMARY_TOKENS <= budget_tokens {
            let summarized_tokens = estimate_messages_tokens(&messages[..keep_start], None, &[]);
            return Some(CompactionPlan {
                keep_start,
                pinned,
                files,
                context_window,
                budget_tokens,
                before_tokens,
                kept_tokens,
                summarized_tokens,
            });
        }
        keep_start += 1;
        while keep_start < messages.len() && !is_turn_boundary(&messages[keep_start]) {
            keep_start += 1;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionPreview {
    pub plan: CompactionPlan,
    pub kept_messages: usize,
    pub summarized_messages: usize,
}

pub fn preview_compaction(
    messages: &[Message],
    context_window: u32,
    threshold: f64,
    keep_recent_turns: usize,
    system: Option<&str>,
) -> Option<CompactionPreview> {
    let plan = plan_budgeted_compaction(
        messages,
        context_window,
        threshold,
        keep_recent_turns,
        system,
    )?;
    Some(CompactionPreview {
        kept_messages: messages.len().saturating_sub(plan.keep_start),
        summarized_messages: plan.keep_start,
        plan,
    })
}

fn snippet_message(message: &Message, max_chars: usize) -> String {
    let role = match message.role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::Tool => "tool",
    };
    let text = message_text(message);
    let mut line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_string();
    if line.chars().count() > max_chars {
        line = line.chars().take(max_chars).collect::<String>() + "…";
    }
    format!("{role}: {line}")
}

pub fn format_preview(preview: &CompactionPreview, messages: &[Message]) -> String {
    let plan = &preview.plan;
    let mut out = String::from("compaction preview (nothing changed yet)\n");
    out.push_str(&format!(
        "budget: {} tokens · before: {} tokens\n",
        plan.budget_tokens, plan.before_tokens
    ));
    out.push_str(&format!(
        "kept: {} message(s), {} tokens\n",
        preview.kept_messages, plan.kept_tokens
    ));
    for (offset, message) in messages[plan.keep_start..].iter().enumerate() {
        out.push_str(&format!(
            "  [{}] {}\n",
            plan.keep_start + offset,
            snippet_message(message, 80)
        ));
    }
    out.push_str(&format!(
        "summarized + dropped: {} message(s), {} tokens\n",
        preview.summarized_messages, plan.summarized_tokens
    ));
    let header = render_pinned_header(&plan.pinned, &plan.files);
    for line in header.lines() {
        out.push_str(&format!("  {line}\n"));
    }
    out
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
        assert!((100..=106).contains(&tokens));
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
    fn budgeted_compaction_never_starts_kept_history_on_a_tool_result() {
        let messages = vec![
            Message::user("first request"),
            Message::assistant("first answer"),
            Message::user("second request"),
            Message::new(
                Role::Assistant,
                vec![Content::tool_use(
                    "call_1",
                    "shell",
                    json!({"command": "x".repeat(4000)}),
                )],
            ),
            Message::new(
                Role::Tool,
                vec![Content::tool_result("call_1", "ok", false)],
            ),
        ];
        let plan = plan_budgeted_compaction(&messages, 1000, 0.5, 1, None).unwrap();
        assert_eq!(plan.keep_start, 2);
        assert_eq!(messages[plan.keep_start].role, Role::User);
    }

    #[test]
    fn budgeted_compaction_handles_single_user_turn_tool_loops() {
        let messages = vec![
            Message::user("fix the failing tests"),
            Message::new(
                Role::Assistant,
                vec![Content::tool_use(
                    "call_1",
                    "shell",
                    json!({"command": "x".repeat(400)}),
                )],
            ),
            Message::new(
                Role::Tool,
                vec![Content::tool_result("call_1", "y".repeat(2000), false)],
            ),
            Message::new(
                Role::Assistant,
                vec![Content::tool_use(
                    "call_2",
                    "shell",
                    json!({"command": "z".repeat(400)}),
                )],
            ),
            Message::new(
                Role::Tool,
                vec![Content::tool_result("call_2", "ok", false)],
            ),
        ];
        let plan = plan_budgeted_compaction(&messages, 1000, 0.5, 1, None).expect("plan");
        assert_eq!(plan.keep_start, 3);
        assert_ne!(messages[plan.keep_start].role, Role::Tool);
        assert_eq!(plan.pinned.task.as_deref(), Some("fix the failing tests"));
        assert!(plan.kept_tokens < plan.before_tokens);
    }

    #[test]
    fn fallback_compaction_never_starts_on_a_tool_result() {
        let messages = vec![
            Message::user("run the tool"),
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
                vec![Content::tool_result("call_1", "ok", false)],
            ),
            Message::assistant("done"),
        ];
        assert_eq!(plan_compaction(&messages, 4), Some(1));
        let plan = plan_budgeted_compaction(&messages, 1000, 0.5, 4, None).expect("plan");
        assert_eq!(plan.keep_start, 1);
        assert_ne!(messages[plan.keep_start].role, Role::Tool);
    }

    #[test]
    fn repeated_compaction_lines_are_not_user_turns() {
        let messages = vec![
            summary_message("earlier work"),
            Message::user("next question"),
            Message::assistant("answer"),
        ];
        assert_eq!(plan_compaction(&messages, 2), Some(1));
        assert!(plan_budgeted_compaction(&messages, 400, 0.5, 2, None).is_some());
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
    fn pinned_facts_and_budget_survive_compaction() {
        let messages = vec![
            Message::user("Implement feature X with care"),
            Message::assistant("Decision: use sqlite for storage"),
            Message::new(
                Role::Assistant,
                vec![Content::tool_use(
                    "call_1",
                    "read",
                    json!({"path": "src/lib.rs"}),
                )],
            ),
            Message::new(
                Role::Tool,
                vec![Content::tool_result("call_1", "source", false)],
            ),
            Message::user("next question"),
            Message::assistant("answer"),
        ];
        let plan = plan_budgeted_compaction(&messages, 1000, 0.5, 1, None).unwrap();
        assert_eq!(
            plan.pinned.task.as_deref(),
            Some("Implement feature X with care")
        );
        assert!(plan
            .pinned
            .open_files
            .iter()
            .any(|path| path == "src/lib.rs"));
        assert!(plan
            .pinned
            .decisions
            .iter()
            .any(|decision| decision.contains("use sqlite")));
        assert!(plan.files.iter().any(|file| {
            file.path == "src/lib.rs" && file.actions.iter().any(|action| action == "read")
        }));
        let available = plan
            .budget_tokens
            .saturating_sub(plan.kept_tokens)
            .max(MIN_SUMMARY_TOKENS);
        let message = bounded_summary_message("a summary", &plan.pinned, &plan.files, available);
        let text = message.text();
        assert!(text.contains("Implement feature X with care"));
        assert!(text.contains("use sqlite"));
        assert!(text.contains("src/lib.rs"));
        assert!(estimate_message_tokens(&message) <= available);
    }

    #[test]
    fn pinned_facts_survive_every_budget() {
        let messages = vec![
            Message::user("Implement feature X with care"),
            Message::assistant("Decision: use sqlite for storage"),
            Message::new(
                Role::Assistant,
                vec![Content::tool_use(
                    "call_1",
                    "write",
                    json!({"path": "src/lib.rs"}),
                )],
            ),
            Message::new(
                Role::Tool,
                vec![Content::tool_result("call_1", "written", false)],
            ),
            Message::assistant("Decision: keep the public API stable"),
            Message::user("next question"),
            Message::assistant("answer"),
        ];
        for window in [64u32, 100, 200, 256, 500, 1_000, 10_000] {
            for threshold in [0.1f64, 0.25, 0.5, 0.9, 1.0] {
                let Some(plan) = plan_budgeted_compaction(&messages, window, threshold, 1, None)
                else {
                    continue;
                };
                let max_tokens = plan.budget_tokens.max(MIN_SUMMARY_TOKENS);
                let summary =
                    bounded_summary_message("summary", &plan.pinned, &plan.files, max_tokens);
                let text = summary.text();
                assert!(
                    text.contains("Implement feature X with care"),
                    "task dropped for window {window} threshold {threshold}"
                );
                assert!(
                    text.contains("Decision: use sqlite for storage"),
                    "decision dropped for window {window} threshold {threshold}"
                );
                assert!(
                    text.contains("Decision: keep the public API stable"),
                    "decision dropped for window {window} threshold {threshold}"
                );
                assert!(
                    text.contains("src/lib.rs"),
                    "file memory dropped for window {window} threshold {threshold}"
                );
            }
        }
    }

    #[test]
    fn preview_lists_kept_summarized_and_pinned() {
        let messages = vec![
            Message::user("Implement feature X"),
            Message::assistant("Decision: keep sqlite"),
            Message::user("question"),
            Message::assistant("answer"),
        ];
        let preview = preview_compaction(&messages, 1000, 0.5, 1, None).unwrap();
        let text = format_preview(&preview, &messages);
        assert!(text.contains("compaction preview"));
        assert!(text.contains("kept:"));
        assert!(text.contains("summarized + dropped:"));
        assert!(text.contains("task") || text.contains("Task:"));
        assert!(text.contains("Implement feature X"));
        assert!(text.contains("keep sqlite"));
    }

    #[test]
    fn budgeted_plan_shrinks_history_to_fit_window() {
        let mut messages = vec![Message::user("start task")];
        for index in 0..8 {
            messages.push(Message::user(format!(
                "old request {index} with lots of detail {}",
                "x".repeat(200)
            )));
            messages.push(Message::assistant(format!(
                "old answer {index} with detail {}",
                "y".repeat(200)
            )));
        }
        messages.push(Message::user("keep this recent request"));
        messages.push(Message::assistant("keep this recent answer"));
        let generous = plan_budgeted_compaction(&messages, 4000, 0.8, 1, None).unwrap();
        let tight = plan_budgeted_compaction(&messages, 600, 0.5, 1, None).unwrap();
        assert!(tight.budget_tokens < generous.budget_tokens);
        assert!(tight.keep_start >= generous.keep_start);
        assert!(tight.kept_tokens <= tight.budget_tokens);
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
