use serde::{Deserialize, Serialize};
use serde_json::Value;
use tipple_provider::{StopReason, TokenUsage};
use tipple_tools::ToolDisplay;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionRequest {
    pub id: String,
    pub tool: String,
    pub input: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum AgentEvent {
    TurnStarted {
        turn: usize,
        session_id: Option<String>,
    },
    TextDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    StreamReset {
        text: String,
        thinking: String,
    },
    ToolStart {
        id: String,
        name: String,
        input: Value,
    },
    ToolOutput {
        id: String,
        name: String,
        content: String,
        is_error: bool,
        display: ToolDisplay,
    },
    ToolEnd {
        id: String,
        name: String,
    },
    PermissionRequired {
        id: String,
        tool: String,
        input: Value,
    },
    Usage {
        turn: usize,
        turn_usage: TokenUsage,
        total_usage: TokenUsage,
        cost_usd: Option<f64>,
    },
    RequestUsage {
        turn: usize,
        request: usize,
        provider: String,
        model: String,
        usage: TokenUsage,
        cost_usd: Option<f64>,
        total_cost_usd: Option<f64>,
    },
    Done {
        stop_reason: StopReason,
        turns: usize,
        usage: TokenUsage,
        cost_usd: Option<f64>,
    },
    Compacted {
        saved_tokens: u32,
    },
    ContextUsage {
        used_tokens: u32,
        window_tokens: u32,
    },
    SubagentEvent {
        subagent_id: String,
        event: Box<AgentEvent>,
    },
    TodoUpdated {
        items: Vec<tipple_tools::TodoItem>,
    },
    ModelFallback {
        from: String,
        to: String,
        reason: String,
    },
    AutoContinue {
        attempt: usize,
        max: usize,
    },
    FailureLadder {
        class: String,
        rung: usize,
        max: usize,
        resolved: bool,
        escalated: bool,
    },
    SecondOpinionStarted {
        provider: String,
        model: String,
    },
    SecondOpinionReport {
        report: crate::second_opinion::SecondOpinionReport,
    },
    SecondOpinionWarning {
        message: String,
    },
    BudgetWarning {
        scope: String,
        spent_usd: f64,
        cap_usd: f64,
    },
    BudgetExceeded {
        scope: String,
        spent_usd: f64,
        cap_usd: f64,
    },
    BudgetAsk {
        scope: String,
        spent_usd: f64,
        cap_usd: f64,
        threshold_usd: f64,
    },
    ProviderWait {
        provider: String,
        reason: String,
        delay_ms: u64,
    },
    LongSessionUpdate {
        status: String,
        tick: usize,
        started_at_ms: u64,
        min_end_at_ms: u64,
        max_end_at_ms: u64,
        total_cost_usd: Option<f64>,
        report_path: Option<String>,
    },
    Error {
        message: String,
    },
    SafeguardBlocked {
        rule: String,
        category: String,
        message: String,
        decision: String,
        tool: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simple_events() -> Vec<AgentEvent> {
        vec![
            AgentEvent::TurnStarted {
                turn: 2,
                session_id: Some("sess-1".to_string()),
            },
            AgentEvent::TextDelta {
                text: "hello\nworld".to_string(),
            },
            AgentEvent::ReasoningDelta {
                text: "thinking".to_string(),
            },
            AgentEvent::StreamReset {
                text: "partial".to_string(),
                thinking: "thought".to_string(),
            },
            AgentEvent::ToolStart {
                id: "call-1".to_string(),
                name: "shell".to_string(),
                input: serde_json::json!({"command": "ls"}),
            },
            AgentEvent::ToolEnd {
                id: "call-1".to_string(),
                name: "shell".to_string(),
            },
            AgentEvent::PermissionRequired {
                id: "call-2".to_string(),
                tool: "write".to_string(),
                input: serde_json::json!({"path": "a.txt"}),
            },
            AgentEvent::Compacted { saved_tokens: 1200 },
            AgentEvent::ContextUsage {
                used_tokens: 42,
                window_tokens: 200_000,
            },
            AgentEvent::TodoUpdated { items: Vec::new() },
            AgentEvent::ModelFallback {
                from: "primary".to_string(),
                to: "backup".to_string(),
                reason: "rate limited".to_string(),
            },
            AgentEvent::AutoContinue { attempt: 1, max: 3 },
            AgentEvent::FailureLadder {
                class: "network".to_string(),
                rung: 2,
                max: 4,
                resolved: false,
                escalated: true,
            },
            AgentEvent::SecondOpinionStarted {
                provider: "anthropic".to_string(),
                model: "model".to_string(),
            },
            AgentEvent::SecondOpinionWarning {
                message: "reviewer unavailable".to_string(),
            },
            AgentEvent::BudgetWarning {
                scope: "session".to_string(),
                spent_usd: 1.5,
                cap_usd: 2.0,
            },
            AgentEvent::BudgetExceeded {
                scope: "session".to_string(),
                spent_usd: 2.5,
                cap_usd: 2.0,
            },
            AgentEvent::BudgetAsk {
                scope: "session".to_string(),
                spent_usd: 1.7,
                cap_usd: 2.0,
                threshold_usd: 1.6,
            },
            AgentEvent::ProviderWait {
                provider: "anthropic".to_string(),
                reason: "overloaded".to_string(),
                delay_ms: 250,
            },
            AgentEvent::LongSessionUpdate {
                status: "running".to_string(),
                tick: 3,
                started_at_ms: 10,
                min_end_at_ms: 20,
                max_end_at_ms: 30,
                total_cost_usd: None,
                report_path: Some("report.md".to_string()),
            },
            AgentEvent::Error {
                message: "boom".to_string(),
            },
            AgentEvent::SafeguardBlocked {
                rule: "malware.create".to_string(),
                category: "Malware".to_string(),
                message: "blocked".to_string(),
                decision: "block".to_string(),
                tool: Some("shell".to_string()),
            },
        ]
    }

    #[test]
    fn agent_events_round_trip_through_json() {
        for event in simple_events() {
            let encoded = serde_json::to_string(&event).expect("event serializes");
            let decoded: AgentEvent = serde_json::from_str(&encoded).expect("event deserializes");
            assert_eq!(decoded, event, "round trip changed {encoded}");
        }
    }

    #[test]
    fn nested_subagent_events_round_trip() {
        let event = AgentEvent::SubagentEvent {
            subagent_id: "2.1".to_string(),
            event: Box::new(AgentEvent::TextDelta {
                text: "child".to_string(),
            }),
        };
        let encoded = serde_json::to_string(&event).expect("event serializes");
        let decoded: AgentEvent = serde_json::from_str(&encoded).expect("event deserializes");
        assert_eq!(decoded, event);
    }

    #[test]
    fn events_use_externally_tagged_variant_names() {
        let encoded = serde_json::to_value(AgentEvent::TextDelta {
            text: "hi".to_string(),
        })
        .expect("event serializes to a value");
        assert_eq!(encoded, serde_json::json!({"TextDelta": {"text": "hi"}}));
        let reset = serde_json::to_value(AgentEvent::StreamReset {
            text: "hi".to_string(),
            thinking: "thought".to_string(),
        })
        .expect("stream reset serializes to a value");
        assert_eq!(
            reset,
            serde_json::json!({"StreamReset": {"text": "hi", "thinking": "thought"}})
        );
    }

    #[test]
    fn permission_requests_round_trip() {
        let request = PermissionRequest {
            id: "req-1".to_string(),
            tool: "shell".to_string(),
            input: serde_json::json!({"command": "rm -rf build"}),
        };
        let encoded = serde_json::to_string(&request).expect("request serializes");
        let decoded: PermissionRequest =
            serde_json::from_str(&encoded).expect("request deserializes");
        assert_eq!(decoded, request);
    }
}
