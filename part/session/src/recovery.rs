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
    let mut repaired = false;
    let mut output: Vec<Message> = Vec::with_capacity(messages.len());
    let mut index = 0;
    while index < messages.len() {
        let message = messages[index].clone();
        output.push(message.clone());
        index += 1;
        if message.role != Role::Assistant {
            continue;
        }
        let call_ids: Vec<String> = message
            .content
            .iter()
            .filter_map(|block| match block {
                Content::ToolUse { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect();
        if call_ids.is_empty() {
            continue;
        }
        let start = index;
        while index < messages.len() && messages[index].role == Role::Tool {
            index += 1;
        }
        let answered: Vec<String> = messages[start..index]
            .iter()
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
            output.extend(messages[start..index].iter().cloned());
            continue;
        }
        repaired = true;
        if start < index {
            let mut first = messages[start].clone();
            first.content.extend(missing);
            output.push(first);
            output.extend(messages[start + 1..index].iter().cloned());
        } else {
            output.push(Message::new(Role::Tool, missing));
        }
    }
    if repaired {
        *messages = output;
    }
    repaired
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
    fn repairs_dangling_calls_from_an_earlier_crash() {
        let mut messages = vec![
            Message::user("list files"),
            tool_call_message(),
            Message::user("try again"),
            Message::new(
                Role::Assistant,
                vec![Content::ToolUse {
                    id: "call_2".to_string(),
                    name: "shell".to_string(),
                    input: serde_json::json!({"command": "ls"}),
                }],
            ),
        ];
        assert!(repair_interrupted(&mut messages));
        assert_eq!(messages.len(), 6);
        assert_eq!(messages[2].role, Role::Tool);
        assert_eq!(messages[3].role, Role::User);
        assert_eq!(messages[5].role, Role::Tool);
        assert_eq!(placeholder_ids(&messages[2]), vec!["call_1"]);
        assert_eq!(placeholder_ids(&messages[5]), vec!["call_2"]);
        assert!(!repair_interrupted(&mut messages));
    }

    #[test]
    fn repairs_partially_answered_tool_calls() {
        let mut messages = vec![
            Message::user("run both"),
            Message::new(
                Role::Assistant,
                vec![
                    Content::ToolUse {
                        id: "call_1".to_string(),
                        name: "shell".to_string(),
                        input: serde_json::json!({"command": "ls"}),
                    },
                    Content::ToolUse {
                        id: "call_2".to_string(),
                        name: "shell".to_string(),
                        input: serde_json::json!({"command": "pwd"}),
                    },
                ],
            ),
            Message::new(
                Role::Tool,
                vec![Content::ToolResult {
                    tool_use_id: "call_1".to_string(),
                    content: "files".to_string(),
                    is_error: false,
                }],
            ),
        ];
        assert!(repair_interrupted(&mut messages));
        assert_eq!(messages.len(), 3);
        let tool = &messages[2];
        assert_eq!(placeholder_ids(tool), vec!["call_1", "call_2"]);
        match &tool.content[0] {
            Content::ToolResult {
                content, is_error, ..
            } => {
                assert_eq!(content, "files");
                assert!(!is_error);
            }
            other => panic!("unexpected block: {other:?}"),
        }
        assert!(!repair_interrupted(&mut messages));
    }

    fn placeholder_ids(message: &Message) -> Vec<String> {
        message
            .content
            .iter()
            .filter_map(|block| match block {
                Content::ToolResult { tool_use_id, .. } => Some(tool_use_id.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn completed_turn_is_not_interrupted() {
        let messages = vec![Message::user("hi"), Message::assistant("done")];
        assert!(detect_interrupted(&messages).is_none());
        assert!(detect_interrupted(&[]).is_none());
    }
}
