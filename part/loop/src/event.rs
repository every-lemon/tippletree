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
