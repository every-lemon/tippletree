use tipple_provider::{Content, Message, Role};
use tipple_tools::{TodoItem, TodoStatus};

const PREVIEW_CHARS: usize = 100;
const MAX_OPEN_TODOS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffReason {
    TurnLimit { turns: usize, max_turns: usize },
    ModelSwitch { from: String, to: String },
}

impl HandoffReason {
    pub fn label(&self) -> &'static str {
        match self {
            Self::TurnLimit { .. } => "turn limit",
            Self::ModelSwitch { .. } => "model switch",
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Self::TurnLimit { turns, max_turns } => {
                format!("stopped at {turns} of {max_turns} turns")
            }
            Self::ModelSwitch { from, to } => format!("switched from {from} to {to}"),
        }
    }
}

fn preview(text: &str, limit: usize) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<&str>>().join(" ");
    if collapsed.chars().count() <= limit {
        return collapsed;
    }
    let cut: String = collapsed.chars().take(limit).collect();
    format!("{cut}…")
}

fn is_compacted_summary(text: &str) -> bool {
    text.trim_start()
        .starts_with("Conversation summary (compacted):")
}

fn pinned_task(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|line| line.trim().strip_prefix("Task: ").map(str::trim))
        .filter(|task| !task.is_empty())
}

fn goal(messages: &[Message]) -> Option<String> {
    let mut summary_goal = None;
    for message in messages.iter().filter(|message| message.role == Role::User) {
        let text = message.text();
        if is_compacted_summary(&text) {
            if let Some(task) = pinned_task(&text) {
                let goal = preview(task, PREVIEW_CHARS);
                if !goal.is_empty() {
                    return Some(goal);
                }
            }
            if summary_goal.is_none() {
                summary_goal = Some(preview(&text, PREVIEW_CHARS)).filter(|goal| !goal.is_empty());
            }
            continue;
        }
        let goal = preview(&text, PREVIEW_CHARS);
        if !goal.is_empty() {
            return Some(goal);
        }
    }
    summary_goal
}

fn tool_result_text(message: &Message) -> String {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            tipple_provider::Content::ToolResult { content, .. } => Some(content.as_str()),
            _ => None,
        })
        .collect::<Vec<&str>>()
        .join("\n")
}

fn called_tools(message: &Message) -> Vec<String> {
    message
        .content
        .iter()
        .filter_map(|block| match block {
            tipple_provider::Content::ToolUse { name, .. } => Some(name.clone()),
            _ => None,
        })
        .collect()
}

fn last_step(messages: &[Message]) -> Option<String> {
    for message in messages.iter().rev() {
        match message.role {
            Role::Tool => {
                let text = tool_result_text(message);
                if text.trim().is_empty() {
                    continue;
                }
                return Some(format!("tool result: {}", preview(&text, PREVIEW_CHARS)));
            }
            Role::Assistant => {
                let text = message.text();
                if !text.trim().is_empty() {
                    return Some(format!("assistant: {}", preview(&text, PREVIEW_CHARS)));
                }
                let calls = called_tools(message);
                if !calls.is_empty() {
                    return Some(format!("assistant called: {}", calls.join(", ")));
                }
            }
            _ => continue,
        }
    }
    None
}

fn open_todos(todos: &[TodoItem]) -> Vec<String> {
    todos
        .iter()
        .filter(|item| item.status != TodoStatus::Completed)
        .take(MAX_OPEN_TODOS)
        .map(|item| preview(&item.content, PREVIEW_CHARS))
        .collect()
}

pub fn handoff_text(reason: &HandoffReason, messages: &[Message], todos: &[TodoItem]) -> String {
    let mut lines = vec![format!(
        "Handoff note ({}): {}. Continue the task from the last step without redoing finished work; re-read files before editing if unsure.",
        reason.label(),
        reason.summary()
    )];
    if let Some(goal) = goal(messages) {
        lines.push(format!("Goal: {goal}"));
    }
    if let Some(step) = last_step(messages) {
        lines.push(format!("Last step: {step}"));
    }
    let open = open_todos(todos);
    if !open.is_empty() {
        lines.push(format!("Open todos: {}", open.join("; ")));
    }
    lines.join("\n")
}

pub fn build_handoff_note(
    reason: &HandoffReason,
    messages: &[Message],
    todos: &[TodoItem],
) -> Message {
    Message::new(
        Role::System,
        vec![Content::text(handoff_text(reason, messages, todos))],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn last_step_reads_tool_results_and_tool_calls() {
        let messages = vec![
            Message::user("fix it"),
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
                vec![Content::tool_result(
                    "call_1",
                    "compile error in src/lib.rs",
                    true,
                )],
            ),
        ];
        let text = handoff_text(
            &HandoffReason::TurnLimit {
                turns: 2,
                max_turns: 2,
            },
            &messages,
            &[],
        );
        assert!(text.contains("Last step: tool result: compile error in src/lib.rs"));
        let called = vec![
            Message::user("fix it"),
            Message::new(
                Role::Assistant,
                vec![Content::tool_use(
                    "call_1",
                    "shell",
                    json!({"command": "ls"}),
                )],
            ),
        ];
        let text = handoff_text(
            &HandoffReason::TurnLimit {
                turns: 2,
                max_turns: 2,
            },
            &called,
            &[],
        );
        assert!(text.contains("Last step: assistant called: shell"));
    }

    fn todos() -> Vec<TodoItem> {
        vec![
            TodoItem {
                id: "1".to_string(),
                content: "wire the handoff note".to_string(),
                status: TodoStatus::Completed,
                depends_on: Vec::new(),
            },
            TodoItem {
                id: "2".to_string(),
                content: "add loop tests".to_string(),
                status: TodoStatus::InProgress,
                depends_on: Vec::new(),
            },
        ]
    }

    #[test]
    fn note_carries_goal_last_step_and_open_todos() {
        let messages = vec![
            Message::user("port the handoff note"),
            Message::new(
                Role::Assistant,
                vec![Content::text("edited part/loop/src/handoff.rs")],
            ),
        ];
        let text = handoff_text(
            &HandoffReason::TurnLimit {
                turns: 25,
                max_turns: 25,
            },
            &messages,
            &todos(),
        );
        assert!(text.contains("Handoff note (turn limit)"));
        assert!(text.contains("25 of 25 turns"));
        assert!(text.contains("Goal: port the handoff note"));
        assert!(text.contains("Last step: assistant: edited part/loop/src/handoff.rs"));
        assert!(text.contains("Open todos: add loop tests"));
        assert!(!text.contains("wire the handoff note"));
    }

    #[test]
    fn compacted_summary_uses_pinned_task_as_goal() {
        let summary = Message::user(
            "Conversation summary (compacted):\nPinned facts (kept verbatim):\nTask: port the handoff note\nOpen files: src/lib.rs\n\nSummary:\nlong history",
        );
        let text = handoff_text(
            &HandoffReason::TurnLimit {
                turns: 25,
                max_turns: 25,
            },
            &[summary],
            &[],
        );
        assert!(text.contains("Goal: port the handoff note"));
        assert!(!text.contains("Conversation summary"));
    }

    #[test]
    fn compacted_summary_without_task_skips_to_the_next_user_message() {
        let summary = Message::user("Conversation summary (compacted):\nSummary:\nearlier work");
        let messages = vec![summary, Message::user("finish the parser")];
        let text = handoff_text(
            &HandoffReason::TurnLimit {
                turns: 2,
                max_turns: 2,
            },
            &messages,
            &[],
        );
        assert!(text.contains("Goal: finish the parser"));
    }

    #[test]
    fn model_switch_note_names_both_models() {
        let messages = vec![Message::user("fix the parser bug in src/parse.rs with a long description that should be shortened because it is much longer than the preview limit allows")];
        let note = build_handoff_note(
            &HandoffReason::ModelSwitch {
                from: "anthropic/claude".to_string(),
                to: "openai/gpt".to_string(),
            },
            &messages,
            &[],
        );
        assert_eq!(note.role, Role::System);
        let text = note.text();
        assert!(text.contains("model switch"));
        assert!(text.contains("switched from anthropic/claude to openai/gpt"));
        assert!(text.contains("Goal: fix the parser bug"));
        assert!(text.contains('…'));
        assert!(!text.contains("Open todos"));
    }

    #[test]
    fn earlier_handoff_note_is_not_the_goal_or_last_step() {
        let messages = vec![
            Message::user("first goal"),
            Message::new(
                Role::System,
                vec![Content::text(handoff_text(
                    &HandoffReason::TurnLimit {
                        turns: 1,
                        max_turns: 1,
                    },
                    &[Message::user("first goal")],
                    &[],
                ))],
            ),
        ];
        let text = handoff_text(
            &HandoffReason::TurnLimit {
                turns: 2,
                max_turns: 2,
            },
            &messages,
            &[],
        );
        assert!(text.contains("Goal: first goal"));
        assert!(!text.contains("Last step"));
    }
}
