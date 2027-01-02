pub mod agent;
pub mod audit;
pub mod cancel;
pub mod checkpoints;
pub mod compaction;
pub mod config;
pub mod event;
pub mod git_context;
pub mod handoff;
pub mod hooks;
pub mod ladder;
pub mod ledger;
pub mod long_session;
pub mod pool;
pub mod replay;
pub mod review_bots;
pub mod routing;
pub mod second_opinion;
pub mod skills;
pub mod subagent;
pub mod team;

pub use agent::{AgentLoop, CompactionOutcome, EventSink, LoopOutcome};
pub use cancel::Cancellation;
pub use compaction::{
    context_window_for, estimate_messages_tokens, estimate_text_tokens, format_preview,
    plan_compaction, preview_compaction, should_compact, CompactionPreview, DEFAULT_CONTEXT_WINDOW,
};
pub use config::{default_system_prompt, LoopConfig, DEFAULT_MAX_TURNS};
pub use event::{AgentEvent, PermissionRequest};
pub use handoff::{build_handoff_note, handoff_text, HandoffReason};
pub use hooks::{
    matcher_matches, HookEngine, HookOutcome, HookReport, HookStatus, MAX_HOOK_OUTPUT_BYTES,
};
pub use ladder::{
    classify_provider_failure, classify_tool_failure, FailureClass, FailureLadder, LadderRecord,
    LadderStep,
};
pub use ledger::{RequestUsage, TurnLedger, TurnLedgerSummary, TurnUsage};
pub use long_session::{
    load_state as load_long_session_state, now_ms, run_long_session, state_path as long_state_path,
    LongSessionOptions, LongSessionOutcome, LongSessionState, GOAL_MARKER,
};
pub use pool::{
    PoolBudget, PoolReport, WorkerPool, WorkerPoolHandle, WorkerResult, WorkerSpec, WorkerStatus,
    MAX_STEER_ROUNDS,
};
pub use review_bots::{
    format_report as format_review_bots_report, merge_findings, report_value as review_bots_value,
    run_review_bots, MergedFinding, ReviewBotRun, ReviewBotsReport,
};
pub use routing::{
    explain_role_routes, explain_task_type_routes, reasoning_budget, resolve_role_routes,
    resolve_role_routes_with_policy, resolve_task_type_routes,
    ModelRole, Route, RouteDecision,
};
pub use second_opinion::{
    append_override, collect_workspace_diff, log_override, override_log_path, reviewer_routes,
    run_second_opinion, run_second_opinion_with_checklist, should_run, SecondOpinionFinding,
    SecondOpinionOutcome, SecondOpinionOverrideRecord, SecondOpinionReport,
};
pub use skills::{register_skill_tool, SkillTool};
pub use subagent::{ParallelTasksTool, SubagentTool, SubagentType};
