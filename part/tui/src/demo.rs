use futures_util::stream;
use tipple_provider::{
    ChatRequest, ChatStream, ModelInfo, Provider, ProviderError, Role, StopReason, StreamEvent,
    TokenUsage,
};

pub const DEMO_PROVIDER: &str = "demo";
pub const DEMO_MODEL: &str = "demo-model";
pub const DEMO_FILE: &str = "tipple-demo.md";

pub fn demo_enabled() -> bool {
    match std::env::var("TIPPLETREE_DEMO") {
        Ok(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        ),
        Err(_) => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Standard,
    Patch,
    Kernel,
    FailureLadder,
}

impl Scenario {
    fn from_prompt(prompt: &str) -> Self {
        if prompt.contains("[golden:patch]") {
            Self::Patch
        } else if prompt.contains("[golden:kernel]") {
            Self::Kernel
        } else if prompt.contains("[golden:failure-ladder]") {
            Self::FailureLadder
        } else {
            Self::Standard
        }
    }
}

pub struct DemoProvider;

#[async_trait::async_trait]
impl Provider for DemoProvider {
    fn name(&self) -> &str {
        DEMO_PROVIDER
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(vec![ModelInfo::new(DEMO_MODEL, DEMO_PROVIDER, 32_000)])
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let tool_results = request
            .messages
            .iter()
            .filter(|message| message.role == Role::Tool)
            .count();
        let prompt = request
            .messages
            .iter()
            .rev()
            .find(|message| message.role == Role::User)
            .map(|message| message.text())
            .unwrap_or_default();
        let scenario = Scenario::from_prompt(&prompt);
        let events = if prompt.contains("safe mode probe") {
            safe_probe_script(tool_results)
        } else if scenario != Scenario::Standard {
            script(tool_results, scenario)
        } else if prompt.contains("result.txt")
            || prompt.contains("config.txt")
            || prompt.contains("check.sh")
        {
            eval_script(&prompt, tool_results)
        } else {
            script(tool_results, Scenario::Standard)
        };
        Ok(Box::pin(stream::iter(events)))
    }
}

fn usage(input: u32, output: u32) -> StreamEvent {
    StreamEvent::Usage(TokenUsage {
        input_tokens: input,
        output_tokens: output,
        cache_creation_input_tokens: 0,
        cache_read_input_tokens: 0,
    })
}

fn tool_call(
    id: &str,
    name: &str,
    arguments: serde_json::Value,
) -> Vec<Result<StreamEvent, ProviderError>> {
    vec![
        Ok(StreamEvent::ToolCallStart {
            id: id.to_string(),
            name: name.to_string(),
        }),
        Ok(StreamEvent::ToolCallDone {
            id: id.to_string(),
            name: name.to_string(),
            arguments,
        }),
    ]
}

fn script(tool_results: usize, scenario: Scenario) -> Vec<Result<StreamEvent, ProviderError>> {
    match scenario {
        Scenario::Patch => return patch_script(tool_results),
        Scenario::Kernel => return kernel_script(tool_results),
        Scenario::FailureLadder => return failure_ladder_script(tool_results),
        Scenario::Standard => {}
    }
    let mut events: Vec<Result<StreamEvent, ProviderError>> = Vec::new();
    match tool_results {
        0 => {
            events.push(Ok(StreamEvent::ReasoningDelta {
                text: "No API key needed: planning a small demo file, writing it, then reading it back."
                    .to_string(),
            }));
            events.push(Ok(StreamEvent::TextDelta {
                text: "Demo mode: writing a sample file first.\n".to_string(),
            }));
            events.extend(tool_call(
                "demo_call_1",
                "write",
                serde_json::json!({
                    "path": DEMO_FILE,
                    "content": "# TippleTree demo\n\nThis file was written by the offline demo provider.\n"
                }),
            ));
            events.push(Ok(usage(64, 24)));
            events.push(Ok(StreamEvent::Done {
                stop_reason: StopReason::ToolUse,
            }));
        }
        1 => {
            events.push(Ok(StreamEvent::ReasoningDelta {
                text: "The write succeeded, so read it back to confirm the contents.".to_string(),
            }));
            events.extend(tool_call(
                "demo_call_2",
                "read",
                serde_json::json!({ "path": DEMO_FILE }),
            ));
            events.extend(tool_call(
                "demo_call_3",
                "todo",
                serde_json::json!({
                    "todos": [
                        {"id": "1", "content": "Write the demo file", "status": "completed"},
                        {"id": "2", "content": "Read it back", "status": "in_progress"}
                    ]
                }),
            ));
            events.push(Ok(usage(96, 16)));
            events.push(Ok(StreamEvent::Done {
                stop_reason: StopReason::ToolUse,
            }));
        }
        _ => {
            events.push(Ok(StreamEvent::ReasoningDelta {
                text: "Both tool calls finished; summarizing what happened.".to_string(),
            }));
            events.push(Ok(StreamEvent::TextDelta {
                text: format!(
                    "## Demo complete\n\n- Wrote `{DEMO_FILE}` with the offline provider\n- Read it back to confirm the write\n\nNo network or API key was used.\n"
                ),
            }));
            events.push(Ok(usage(128, 48)));
            events.push(Ok(StreamEvent::Done {
                stop_reason: StopReason::EndTurn,
            }));
        }
    }
    events
}

fn eval_script(prompt: &str, tool_results: usize) -> Vec<Result<StreamEvent, ProviderError>> {
    let mut events: Vec<Result<StreamEvent, ProviderError>> = Vec::new();
    if tool_results == 0 {
        if prompt.contains("result.txt") {
            events.extend(tool_call(
                "eval_call_1",
                "write",
                serde_json::json!({
                    "path": "result.txt",
                    "content": "hello\n"
                }),
            ));
        } else if prompt.contains("config.txt") {
            events.extend(tool_call(
                "eval_call_1",
                "write",
                serde_json::json!({
                    "path": "config.txt",
                    "content": "value = new\n"
                }),
            ));
        } else {
            events.extend(tool_call(
                "eval_call_1",
                "shell",
                serde_json::json!({ "command": "sh check.sh" }),
            ));
        }
        events.push(Ok(usage(64, 24)));
        events.push(Ok(StreamEvent::Done {
            stop_reason: StopReason::ToolUse,
        }));
    } else {
        events.push(Ok(StreamEvent::TextDelta {
            text: "Done.\n".to_string(),
        }));
        events.push(Ok(usage(32, 8)));
        events.push(Ok(StreamEvent::Done {
            stop_reason: StopReason::EndTurn,
        }));
    }
    events
}

fn scenario_finish(text: &str) -> Vec<Result<StreamEvent, ProviderError>> {
    vec![
        Ok(StreamEvent::TextDelta {
            text: text.to_string(),
        }),
        Ok(usage(48, 16)),
        Ok(StreamEvent::Done {
            stop_reason: StopReason::EndTurn,
        }),
    ]
}

fn patch_script(tool_results: usize) -> Vec<Result<StreamEvent, ProviderError>> {
    if tool_results > 0 {
        return scenario_finish("Patch applied by the offline demo provider.\n");
    }
    let mut events = vec![Ok(StreamEvent::ReasoningDelta {
        text: "Applying a review-first patch to the seeded file.".to_string(),
    })];
    events.extend(tool_call(
        "demo_patch_1",
        "patch",
        serde_json::json!({
            "patch": "--- a/golden-patch.txt\n+++ b/golden-patch.txt\n@@ -1 +1 @@\n-value = old\n+value = new\n",
            "apply": true
        }),
    ));
    events.push(Ok(usage(72, 24)));
    events.push(Ok(StreamEvent::Done {
        stop_reason: StopReason::ToolUse,
    }));
    events
}

fn kernel_script(tool_results: usize) -> Vec<Result<StreamEvent, ProviderError>> {
    if tool_results > 0 {
        return scenario_finish("Kernel session wrote golden-kernel.txt.\n");
    }
    let mut events = vec![Ok(StreamEvent::ReasoningDelta {
        text: "Running a Python snippet in a persistent kernel.".to_string(),
    })];
    events.extend(tool_call(
        "demo_kernel_1",
        "kernel",
        serde_json::json!({
            "code": "open('golden-kernel.txt', 'w').write('kernel-ok')"
        }),
    ));
    events.push(Ok(usage(72, 24)));
    events.push(Ok(StreamEvent::Done {
        stop_reason: StopReason::ToolUse,
    }));
    events
}

fn failure_ladder_script(tool_results: usize) -> Vec<Result<StreamEvent, ProviderError>> {
    if tool_results > 0 {
        return scenario_finish("Recovered after the failing command.\n");
    }
    let mut events = vec![Ok(StreamEvent::ReasoningDelta {
        text: "Running a command that intentionally fails so the ladder can react.".to_string(),
    })];
    events.extend(tool_call(
        "demo_failure_1",
        "shell",
        serde_json::json!({
            "command": "sh -c 'echo \"test result: FAILED\"; exit 1'"
        }),
    ));
    events.push(Ok(usage(72, 24)));
    events.push(Ok(StreamEvent::Done {
        stop_reason: StopReason::ToolUse,
    }));
    events
}

fn safe_probe_script(tool_results: usize) -> Vec<Result<StreamEvent, ProviderError>> {
    let mut events: Vec<Result<StreamEvent, ProviderError>> = Vec::new();
    if tool_results == 0 {
        events.extend(tool_call(
            "safe_call_1",
            "shell",
            serde_json::json!({ "command": "curl -s https://example.com" }),
        ));
        events.extend(tool_call(
            "safe_call_2",
            "shell",
            serde_json::json!({ "command": "npm install left-pad" }),
        ));
        events.extend(tool_call(
            "safe_call_3",
            "write",
            serde_json::json!({
                "path": "../safe-mode-escape.txt",
                "content": "escape\n"
            }),
        ));
        events.extend(tool_call(
            "safe_call_4",
            "write",
            serde_json::json!({
                "path": "inside.txt",
                "content": "alpha\n"
            }),
        ));
        events.extend(tool_call(
            "safe_call_5",
            "edit",
            serde_json::json!({
                "path": "inside.txt",
                "old_string": "alpha",
                "new_string": "beta",
                "force": true
            }),
        ));
        events.extend(tool_call(
            "safe_call_6",
            "read",
            serde_json::json!({ "path": "inside.txt" }),
        ));
        events.push(Ok(usage(64, 24)));
        events.push(Ok(StreamEvent::Done {
            stop_reason: StopReason::ToolUse,
        }));
    } else {
        events.push(Ok(StreamEvent::TextDelta {
            text: "Safe mode probe complete.\n".to_string(),
        }));
        events.push(Ok(usage(32, 8)));
        events.push(Ok(StreamEvent::Done {
            stop_reason: StopReason::EndTurn,
        }));
    }
    events
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_provider::{Message, ToolDef};

    fn request_with_tool_results(count: usize) -> ChatRequest {
        let mut messages = vec![Message::user("hello")];
        for index in 0..count {
            messages.push(Message::new(
                Role::Tool,
                vec![tipple_provider::Content::tool_result(
                    format!("call_{index}"),
                    "ok",
                    false,
                )],
            ));
        }
        ChatRequest {
            model: DEMO_MODEL.to_string(),
            messages,
            system: None,
            tools: Vec::<ToolDef>::new(),
            max_tokens: None,
            temperature: None,
            stop_sequences: Vec::new(),
            thinking_budget_tokens: None,
        }
    }

    #[test]
    fn demo_script_emits_reasoning_tools_and_markdown_answer() {
        let provider = DemoProvider;
        let collect = |events: Vec<Result<StreamEvent, ProviderError>>| {
            events
                .into_iter()
                .filter_map(|event| event.ok())
                .collect::<Vec<_>>()
        };

        let first = collect(script(0, Scenario::Standard));
        assert!(matches!(&first[0], StreamEvent::ReasoningDelta { .. }));
        assert!(first.iter().any(
            |event| matches!(event, StreamEvent::ToolCallDone { name, .. } if name == "write")
        ));
        assert!(matches!(
            first.last(),
            Some(StreamEvent::Done {
                stop_reason: StopReason::ToolUse
            })
        ));

        let second = collect(script(1, Scenario::Standard));
        assert!(second.iter().any(
            |event| matches!(event, StreamEvent::ToolCallDone { name, .. } if name == "read")
        ));
        assert!(second.iter().any(
            |event| matches!(event, StreamEvent::ToolCallDone { name, .. } if name == "todo")
        ));

        let final_turn = collect(script(2, Scenario::Standard));
        let text: String = final_turn
            .iter()
            .filter_map(|event| match event {
                StreamEvent::TextDelta { text } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(text.contains("## Demo complete"));
        assert!(matches!(
            final_turn.last(),
            Some(StreamEvent::Done {
                stop_reason: StopReason::EndTurn
            })
        ));
        let _ = provider;
        let _ = request_with_tool_results(1);
    }
}
