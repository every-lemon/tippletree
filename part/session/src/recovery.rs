use tipple_provider::{Content, Message, Role};

pub const INTERRUPTED_TOOL_MESSAGE: &str =
    "[interrupted] the previous run stopped before this tool returned; retry the call if it is still needed.";

#[derive(Debug, Clone, PartialEq)]
pub enum InterruptedTurn {
    UserPrompt {
        message: Message,
    },
    PendingToolCalls {
        call_ids: Vec<String>,
        call_names: Vec<String>,
    },
    PendingContinuation {
        tool_results: usize,
    },
}

impl InterruptedTurn {
    pub fn description(&self) -> String {
        match self {
            Self::UserPrompt { .. } => "the last user prompt was never answered".to_string(),
            Self::PendingToolCalls { call_names, .. } => format!(
                "{} tool call(s) never returned ({})",
                call_names.len(),
                call_names.join(", ")
            ),
            Self::PendingContinuation { tool_results } => {
                format!("the model never answered {tool_results} tool result(s)")
            }
        }
    }
}

pub fn detect_interrupted(messages: &[Message]) -> Option<InterruptedTurn> {
    let last = messages.last()?;
    match last.role {
        Role::User => Some(InterruptedTurn::UserPrompt {
            message: last.clone(),
        }),
        Role::Assistant => {
            let mut call_ids = Vec::new();
            let mut call_names = Vec::new();
            for block in &last.content {
                if let Content::ToolUse { id, name, .. } = block {
                    call_ids.push(id.clone());
                    call_names.push(name.clone());
                }
            }
            if call_ids.is_empty() {
                None
            } else {
                Some(InterruptedTurn::PendingToolCalls {
                    call_ids,
                    call_names,
                })
            }
        }
        Role::Tool => {
            let count = last
                .content
                .iter()
                .filter(|block| matches!(block, Content::ToolResult { .. }))
                .count();
            Some(InterruptedTurn::PendingContinuation {
                tool_results: count,
            })
        }
        Role::System => None,
    }
}

pub fn repair_interrupted(messages: &mut Vec<Message>) -> bool {
    let Some(assistant_index) = messages
        .iter()
        .rposition(|message| message.role == Role::Assistant)
    else {
        return false;
    };
    let call_ids: Vec<String> = messages[assistant_index]
        .content
        .iter()
        .filter_map(|block| match block {
            Content::ToolUse { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect();
    if call_ids.is_empty() {
        return false;
    }
    let answered: Vec<String> = messages[assistant_index + 1..]
        .iter()
        .filter(|message| message.role == Role::Tool)
        .flat_map(|message| message.content.iter())
        .filter_map(|block| match block {
            Content::ToolResult { tool_use_id, .. } => Some(tool_use_id.clone()),
            _ => None,
        })
        .collect();
    let missing: Vec<Content> = call_ids
        .iter()
        .filter(|id| !answered.contains(id))
        .map(|id| Content::ToolResult {
            tool_use_id: id.clone(),
            content: INTERRUPTED_TOOL_MESSAGE.to_string(),
            is_error: true,
        })
        .collect();
    if missing.is_empty() {
        return false;
    }
    let insert_at = assistant_index + 1;
    if let Some(next) = messages.get_mut(insert_at) {
        if next.role == Role::Tool {
            next.content.extend(missing);
            return true;
        }
    }
    messages.insert(insert_at, Message::new(Role::Tool, missing));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool_call_message() -> Message {
        Message::new(
            Role::Assistant,
            vec![
                Content::text("running"),
                Content::ToolUse {
                    id: "call_1".to_string(),
                    name: "shell".to_string(),
                    input: serde_json::json!({"command": "ls"}),
                },
            ],
        )
    }

    #[test]
    fn detects_trailing_user_prompt() {
        let messages = vec![Message::assistant("hi"), Message::user("continue please")];
        match detect_interrupted(&messages) {
            Some(InterruptedTurn::UserPrompt { message }) => {
                assert_eq!(message.text(), "continue please");
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn detects_dangling_tool_calls_and_repairs_them() {
        let mut messages = vec![Message::user("list files"), tool_call_message()];
        match detect_interrupted(&messages) {
            Some(InterruptedTurn::PendingToolCalls {
                call_ids,
                call_names,
            }) => {
                assert_eq!(call_ids, vec!["call_1"]);
                assert_eq!(call_names, vec!["shell"]);
            }
            other => panic!("unexpected: {other:?}"),
        }
        assert!(repair_interrupted(&mut messages));
        assert_eq!(messages.len(), 3);
        let repaired = messages.last().unwrap();
        assert_eq!(repaired.role, Role::Tool);
        match &repaired.content[0] {
            Content::ToolResult {
                tool_use_id,
                is_error,
                content,
                ..
            } => {
                assert_eq!(tool_use_id, "call_1");
                assert!(*is_error);
                assert!(content.contains("interrupted"));
            }
            other => panic!("unexpected block: {other:?}"),
        }
        assert!(!repair_interrupted(&mut messages));
    }

    #[test]
    fn repairs_dangling_calls_before_new_prompt() {
        let mut messages = vec![
            Message::user("list files"),
            tool_call_message(),
            Message::user("never mind, do something else"),
        ];
        assert!(repair_interrupted(&mut messages));
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[2].role, Role::Tool);
        assert_eq!(messages[3].role, Role::User);
    }

    #[test]
    fn detects_unanswered_tool_results() {
        let messages = vec![
            Message::user("list files"),
            tool_call_message(),
            Message::new(
                Role::Tool,
                vec![Content::ToolResult {
                    tool_use_id: "call_1".to_string(),
                    content: "files".to_string(),
                    is_error: false,
                }],
            ),
        ];
        match detect_interrupted(&messages) {
            Some(InterruptedTurn::PendingContinuation { tool_results }) => {
                assert_eq!(tool_results, 1);
            }
            other => panic!("unexpected: {other:?}"),
        }
    }

    #[test]
    fn completed_turn_is_not_interrupted() {
        let messages = vec![Message::user("hi"), Message::assistant("done")];
        assert!(detect_interrupted(&messages).is_none());
        assert!(detect_interrupted(&[]).is_none());
    }
}
