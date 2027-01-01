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

fn goal(messages: &[Message]) -> Option<String> {
    messages
        .iter()
        .find(|message| message.role == Role::User)
        .map(|message| preview(&message.text(), PREVIEW_CHARS))
        .filter(|text| !text.is_empty())
}

fn last_step(messages: &[Message]) -> Option<String> {
    for message in messages.iter().rev() {
        if message.role == Role::System {
            continue;
        }
        let text = message.text();
        if text.trim().is_empty() {
            continue;
        }
        let label = match message.role {
            Role::Tool => "tool result",
            Role::Assistant => "assistant",
            _ => continue,
        };
        return Some(format!("{label}: {}", preview(&text, PREVIEW_CHARS)));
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

    fn todos() -> Vec<TodoItem> {
        vec![
            TodoItem {
                id: "1".to_string(),
                content: "wire the handoff note".to_string(),
                status: TodoStatus::Completed,
            },
            TodoItem {
                id: "2".to_string(),
                content: "add loop tests".to_string(),
                status: TodoStatus::InProgress,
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
