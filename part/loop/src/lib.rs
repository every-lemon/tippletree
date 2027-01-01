pub mod agent;
pub mod cancel;
pub mod checkpoints;
pub mod compaction;
pub mod config;
pub mod event;
pub mod git_context;
pub mod hooks;
pub mod skills;
pub mod subagent;

pub use agent::{AgentLoop, CompactionOutcome, EventSink, LoopOutcome};
pub use cancel::Cancellation;
pub use compaction::{
    context_window_for, estimate_messages_tokens, estimate_text_tokens, plan_compaction,
    should_compact, DEFAULT_CONTEXT_WINDOW,
};
pub use config::{default_system_prompt, LoopConfig, DEFAULT_MAX_TURNS};
pub use event::{AgentEvent, PermissionRequest};
pub use hooks::{
    matcher_matches, HookEngine, HookOutcome, HookReport, HookStatus, MAX_HOOK_OUTPUT_BYTES,
};
pub use skills::{register_skill_tool, SkillTool};
pub use subagent::{ParallelTasksTool, SubagentTool, SubagentType};
