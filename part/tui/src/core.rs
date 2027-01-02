use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::{json, Value};
use tipple_config::{
    AgentDefinition, AgentLoader, CommandLoader, CommandResolver, Config, HookEvent, Permission,
    SkillResolver,
};
use tipple_loop::{AgentEvent, AgentLoop, Cancellation, LoopConfig, LoopOutcome, SubagentType};
use tipple_provider::{Message, ProviderRegistry, Role as ProviderRole};
use tipple_session::{Session, SessionStore};
use tipple_tools::{
    all_builtin_tools, permission_for_config, ChangeReviewer, PendingChange, ReviewResponse,
    ReviewTool, Tool, ToolContext, ToolError, ToolKind, ToolOutput, ToolRegistry,
};
use tokio::sync::{mpsc, oneshot};

use crate::state::{
    AppEvent, ApprovalDecision, CheckpointEntry, ModelOption, PermissionEntry, RestoredMessage,
    Role, SessionEntry, SessionSearchEntry,
};

pub const MAX_TOOL_OUTPUT: usize = 4000;

#[derive(Debug, Clone)]
pub enum CoreCommand {
    Submit(String),
    SubmitTemplate(String),
    Cancel,
    Approve {
        request_id: u64,
        decision: ApprovalDecision,
    },
    ResolveReview {
        request_id: u64,
        response: tipple_tools::ReviewResponse,
    },
    ResolveSecondOpinion {
        request_id: u64,
        override_reason: Option<String>,
    },
    SwitchModel {
        provider: String,
        model: String,
    },
    RenameSession {
        id: String,
        title: String,
    },
    SetAgent(String),
    Compact,
    CompactPreview,
    CompactWithSummary(String),
    RefreshWorkspace,
    GitCommand(String),
    GitWorkflowCommand(String),
    UndoLast,
    ListCheckpoints,
    RevertToCheckpoint(u64),
    Rewind {
        keep_user_messages: usize,
        revert_checkpoint: Option<u64>,
    },
    RunSkill(String),
    SearchSessions(String),
    ExportSession(String),
    ImportSession(String),
    NewSession,
    ForkSession(Option<String>),
    ForkSessionAt {
        user_messages: usize,
        from_user: bool,
        label: Option<String>,
    },
    ResumeSession(String),
    ResumeSessionAt {
        id: String,
        message_index: usize,
    },
    CreatePr {
        title: Option<String>,
    },
    ReviewPr {
        number: u64,
        apply: bool,
    },
    WatchCi {
        number: u64,
        once: bool,
        fix: bool,
    },
    IssueCommand(String),
    CommitCommand(String),
    AuditCommand(String),
    RefreshSessions,
    DeleteSession(String),
    SetSessionPinned {
        id: String,
        pinned: bool,
    },
    SetSessionTags {
        id: String,
        tags: Vec<String>,
    },
    SetSessionFolder {
        id: String,
        folder: Option<String>,
    },
    AddBookmark {
        message_index: usize,
        label: String,
    },
    RemoveBookmark {
        message_index: usize,
    },
    SaveProvider {
        provider: String,
        api_key: String,
        model: String,
    },
    SaveTheme {
        theme: String,
    },
    SaveChannel {
        channel: String,
    },
    ChangeWorkspace(String),
    RefreshPermissions,
    TogglePermission(PermissionEntry),
    RemoveSessionGrant(PermissionEntry),
    ReloadConfig(Config),
    Quit,
}

pub struct ReviewState {
    next_id: AtomicU64,
    events: std::sync::mpsc::Sender<AppEvent>,
    pending: Mutex<HashMap<u64, oneshot::Sender<ReviewResponse>>>,
}

pub struct SecondOpinionState {
    next_id: AtomicU64,
    events: std::sync::mpsc::Sender<AppEvent>,
    pending: Mutex<HashMap<u64, oneshot::Sender<Option<String>>>>,
}

impl SecondOpinionState {
    fn new(events: std::sync::mpsc::Sender<AppEvent>) -> Self {
        Self {
            next_id: AtomicU64::new(1),
            events,
            pending: Mutex::new(HashMap::new()),
        }
    }

    fn request(
        &self,
        report: tipple_loop::SecondOpinionReport,
    ) -> oneshot::Receiver<Option<String>> {
        let request_id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(request_id, tx);
        let _ = self
            .events
            .send(AppEvent::SecondOpinionRequested { request_id, report });
        rx
    }

    pub fn resolve(&self, request_id: u64, override_reason: Option<String>) {
        if let Some(tx) = self.pending.lock().unwrap().remove(&request_id) {
            let _ = tx.send(override_reason);
        }
    }
}

impl ReviewState {
    fn new(events: std::sync::mpsc::Sender<AppEvent>) -> Self {
        Self {
            next_id: AtomicU64::new(1),
            events,
            pending: Mutex::new(HashMap::new()),
        }
    }

    fn request(&self, change: &PendingChange) -> oneshot::Receiver<ReviewResponse> {
        let request_id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(request_id, tx);
        let _ = self.events.send(AppEvent::ReviewRequested {
            request_id,
            change: change.clone(),
        });
        rx
    }

    pub fn resolve(&self, request_id: u64, response: ReviewResponse) {
        if let Some(tx) = self.pending.lock().unwrap().remove(&request_id) {
            let _ = tx.send(response);
        }
    }
}

#[async_trait::async_trait]
impl ChangeReviewer for ReviewState {
    async fn review(&self, change: &PendingChange) -> ReviewResponse {
        let rx = self.request(change);
        rx.await
            .unwrap_or_else(|_| ReviewResponse::reject_all(change.hunks.len()))
    }
}

struct ApprovalConfirmer {
    approvals: Arc<ApprovalState>,
}

#[async_trait::async_trait]
impl tipple_safeguard::Confirmer for ApprovalConfirmer {
    async fn confirm(
        &self,
        finding: &tipple_safeguard::Finding,
        surface: tipple_safeguard::Surface,
        tool: Option<&str>,
    ) -> bool {
        let tool_name = tool.unwrap_or("safeguard");
        let rx = self.approvals.request(
            tool_name,
            &json!({
                "safeguard": true,
                "rule": finding.rule,
                "category": finding.category.label(),
                "reason": finding.reason,
                "alternative": finding.alternative,
                "surface": surface.label(),
                "tool": tool
            }),
        );
        matches!(
            rx.await,
            Ok(ApprovalDecision::AllowOnce) | Ok(ApprovalDecision::AlwaysAllow)
        )
    }
}

struct PendingApproval {
    sender: oneshot::Sender<ApprovalDecision>,
    tool: String,
    pattern: String,
}

pub struct ApprovalState {
    next_id: AtomicU64,
    events: std::sync::mpsc::Sender<AppEvent>,
    pending: Mutex<HashMap<u64, PendingApproval>>,
}

impl ApprovalState {
    fn new(events: std::sync::mpsc::Sender<AppEvent>) -> Self {
        Self {
            next_id: AtomicU64::new(1),
            events,
            pending: Mutex::new(HashMap::new()),
        }
    }

    fn request(&self, tool: &str, input: &Value) -> oneshot::Receiver<ApprovalDecision> {
        let request_id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        let pattern = crate::permissions::suggest_pattern(tool, &input.to_string());
        self.pending.lock().unwrap().insert(
            request_id,
            PendingApproval {
                sender: tx,
                tool: tool.to_string(),
                pattern,
            },
        );
        let _ = self.events.send(AppEvent::PermissionRequested {
            request_id,
            tool: tool.to_string(),
            input: input.to_string(),
        });
        rx
    }

    pub fn resolve(&self, request_id: u64, decision: ApprovalDecision) {
        if let Some(pending) = self.pending.lock().unwrap().remove(&request_id) {
            let label = match decision {
                ApprovalDecision::AllowOnce => "allow_once",
                ApprovalDecision::AlwaysAllow => "always_allow",
                ApprovalDecision::Deny => "deny",
            };
            let _ = tipple_tools::approval_telemetry::record_approval(
                &tipple_config::paths().state_dir,
                &pending.tool,
                &pending.pattern,
                label,
                "tui",
            );
            let _ = pending.sender.send(decision);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SessionGrant {
    tool: String,
    pattern: String,
    decision: Permission,
}

#[derive(Debug)]
struct PermissionRuntime {
    config: Config,
    grants: Vec<SessionGrant>,
    workspace: PathBuf,
    config_path: PathBuf,
}

fn decision_label(permission: Permission) -> &'static str {
    match permission {
        Permission::Allow => "allow",
        Permission::Ask => "ask",
        Permission::Deny => "deny",
    }
}

fn cycle_permission(permission: Permission) -> Permission {
    match permission {
        Permission::Allow => Permission::Ask,
        Permission::Ask => Permission::Deny,
        Permission::Deny => Permission::Allow,
    }
}

impl PermissionRuntime {
    fn new(config: &Config, workspace: PathBuf) -> Self {
        Self {
            config: config.clone(),
            grants: Vec::new(),
            workspace,
            config_path: tipple_config::paths().config_file,
        }
    }

    #[cfg(test)]
    fn with_config_path(config: &Config, workspace: PathBuf, config_path: PathBuf) -> Self {
        Self {
            config: config.clone(),
            grants: Vec::new(),
            workspace,
            config_path,
        }
    }

    fn persist(&self) {
        let _ = tipple_config::save_to(&self.config, &self.config_path);
    }

    fn set_workspace(&mut self, workspace: PathBuf) {
        self.workspace = workspace;
    }

    fn resolve(&self, tool: &str, input: &Value, fallback: Permission) -> Permission {
        self.resolve_with_overrides(tool, input, fallback, &BTreeMap::new())
    }

    fn resolve_with_overrides(
        &self,
        tool: &str,
        input: &Value,
        fallback: Permission,
        overrides: &BTreeMap<String, Permission>,
    ) -> Permission {
        let mut config = self.config.clone();
        for (tool, permission) in overrides {
            config.tools.permissions.insert(tool.clone(), *permission);
        }
        for grant in &self.grants {
            config
                .tools
                .rules
                .entry(grant.tool.clone())
                .or_default()
                .insert(grant.pattern.clone(), grant.decision);
        }
        let sandbox = tipple_sandbox::Sandbox::from_config(&config, &self.workspace);
        match sandbox.resolve_with_default(tool, input, fallback) {
            tipple_sandbox::Decision::Allow => Permission::Allow,
            tipple_sandbox::Decision::Ask => Permission::Ask,
            tipple_sandbox::Decision::Deny => Permission::Deny,
        }
    }

    fn entries(&self) -> Vec<PermissionEntry> {
        let mut entries = Vec::new();
        for (tool, permission) in &self.config.tools.permissions {
            entries.push(PermissionEntry {
                tool: tool.clone(),
                pattern: "*".to_string(),
                decision: decision_label(*permission).to_string(),
                source: "config".to_string(),
            });
        }
        for (tool, rules) in &self.config.tools.rules {
            for (pattern, permission) in rules {
                entries.push(PermissionEntry {
                    tool: tool.clone(),
                    pattern: pattern.clone(),
                    decision: decision_label(*permission).to_string(),
                    source: "config".to_string(),
                });
            }
        }
        for grant in &self.grants {
            entries.push(PermissionEntry {
                tool: grant.tool.clone(),
                pattern: grant.pattern.clone(),
                decision: decision_label(grant.decision).to_string(),
                source: "session".to_string(),
            });
        }
        entries
    }

    fn allow_pattern(&mut self, tool: &str, pattern: &str) {
        self.config
            .tools
            .rules
            .entry(tool.to_string())
            .or_default()
            .insert(pattern.to_string(), Permission::Allow);
        self.grants
            .retain(|grant| !(grant.tool == tool && grant.pattern == pattern));
        self.grants.push(SessionGrant {
            tool: tool.to_string(),
            pattern: pattern.to_string(),
            decision: Permission::Allow,
        });
        self.persist();
    }

    fn toggle(&mut self, entry: &PermissionEntry) -> bool {
        if entry.source == "session" {
            for grant in &mut self.grants {
                if grant.tool == entry.tool && grant.pattern == entry.pattern {
                    grant.decision = cycle_permission(grant.decision);
                    return true;
                }
            }
            return false;
        }
        if entry.pattern == "*" {
            if let Some(permission) = self.config.tools.permissions.get_mut(&entry.tool) {
                *permission = cycle_permission(*permission);
                self.persist();
                return true;
            }
        }
        if let Some(rules) = self.config.tools.rules.get_mut(&entry.tool) {
            if let Some(permission) = rules.get_mut(&entry.pattern) {
                *permission = cycle_permission(*permission);
                self.persist();
                return true;
            }
        }
        false
    }

    fn remove_grant(&mut self, entry: &PermissionEntry) -> bool {
        let before = self.grants.len();
        self.grants
            .retain(|grant| !(grant.tool == entry.tool && grant.pattern == entry.pattern));
        self.grants.len() != before
    }

    fn clear_session_grants(&mut self) {
        self.grants.clear();
    }

    fn reload(&mut self, config: &Config) {
        self.config = config.clone();
    }
}

struct GatedTool {
    inner: Arc<dyn Tool>,
    permission: Permission,
    permission_overrides: BTreeMap<String, Permission>,
    approvals: Arc<ApprovalState>,
    permissions: Arc<Mutex<PermissionRuntime>>,
}

#[async_trait::async_trait]
impl Tool for GatedTool {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn input_schema(&self) -> Value {
        self.inner.input_schema()
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let permission = self
            .permissions
            .lock()
            .map(|runtime| {
                runtime.resolve_with_overrides(
                    self.inner.name(),
                    &input,
                    self.permission,
                    &self.permission_overrides,
                )
            })
            .unwrap_or(self.permission);
        match permission {
            Permission::Allow => self.inner.execute(input, ctx).await,
            Permission::Deny => Ok(ToolOutput::error(
                ToolKind::Other,
                self.inner.name().to_string(),
                format!("permission denied for tool {}", self.inner.name()),
            )),
            Permission::Ask if ctx.hook_allow => self.inner.execute(input, ctx).await,
            Permission::Ask => {
                let rx = self.approvals.request(self.inner.name(), &input);
                match rx.await {
                    Ok(ApprovalDecision::AllowOnce) => self.inner.execute(input, ctx).await,
                    Ok(ApprovalDecision::AlwaysAllow) => {
                        let pattern = crate::permissions::suggest_pattern(
                            self.inner.name(),
                            &input.to_string(),
                        );
                        if let Ok(mut runtime) = self.permissions.lock() {
                            runtime.allow_pattern(self.inner.name(), &pattern);
                        }
                        self.inner.execute(input, ctx).await
                    }
                    _ => Ok(ToolOutput::error(
                        ToolKind::Other,
                        self.inner.name().to_string(),
                        format!("permission denied for tool {}", self.inner.name()),
                    )),
                }
            }
        }
    }
}

pub fn build_tool_registry(config: &Config, approvals: Arc<ApprovalState>) -> Arc<ToolRegistry> {
    let workspace = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let permissions = Arc::new(Mutex::new(PermissionRuntime::new(config, workspace)));
    let (events, _) = std::sync::mpsc::channel();
    let reviews = Arc::new(ReviewState::new(events));
    build_tool_registry_with_permissions(config, approvals, permissions, reviews, &BTreeMap::new())
}

fn build_tool_registry_with_permissions(
    config: &Config,
    approvals: Arc<ApprovalState>,
    permissions: Arc<Mutex<PermissionRuntime>>,
    reviews: Arc<ReviewState>,
    permission_overrides: &BTreeMap<String, Permission>,
) -> Arc<ToolRegistry> {
    let mut registry = ToolRegistry::new();
    let reviewer: Option<Arc<dyn ChangeReviewer>> =
        if config.review.enabled && !config.review.auto_approve {
            Some(reviews as Arc<dyn ChangeReviewer>)
        } else {
            None
        };
    for tool in all_builtin_tools() {
        let permission = permission_overrides
            .get(tool.name())
            .copied()
            .unwrap_or_else(|| permission_for_config(config, tool.name()));
        let inner = match &reviewer {
            Some(reviewer) => ReviewTool::wrap(tool, reviewer.clone()),
            None => tool,
        };
        registry.register(Arc::new(GatedTool {
            inner,
            permission,
            permission_overrides: permission_overrides.clone(),
            approvals: approvals.clone(),
            permissions: permissions.clone(),
        }));
    }
    registry.set_default_permission(Permission::Allow);
    Arc::new(registry)
}

pub fn agent_event_to_app_events(event: AgentEvent) -> Vec<AppEvent> {
    match event {
        AgentEvent::TurnStarted { .. } => Vec::new(),
        AgentEvent::TextDelta { text } => vec![AppEvent::Delta(text)],
        AgentEvent::ReasoningDelta { text } => vec![AppEvent::ReasoningDelta(text)],
        AgentEvent::StreamReset { text, thinking } => {
            vec![AppEvent::StreamReset { text, thinking }]
        }
        AgentEvent::ToolStart { name, input, .. } => vec![AppEvent::ToolCallStarted {
            name,
            summary: compact_value(&input, 80),
        }],
        AgentEvent::ToolOutput {
            content,
            is_error,
            display,
            ..
        } => {
            let clipped: String = content.chars().take(MAX_TOOL_OUTPUT).collect();
            let mut events = Vec::new();
            if let Some(id) = display.checkpoint_id {
                events.push(AppEvent::ToolCheckpoint(id));
            }
            events.push(AppEvent::ToolCallProgress(clipped));
            events.push(AppEvent::ToolCallCompleted { ok: !is_error });
            events
        }
        AgentEvent::ToolEnd { .. } => Vec::new(),
        AgentEvent::PermissionRequired { tool, .. } => vec![AppEvent::TurnError(format!(
            "tool {tool} requires permission; allow it in config"
        ))],
        AgentEvent::Usage {
            total_usage,
            cost_usd,
            ..
        } => vec![AppEvent::Usage {
            input_tokens: total_usage.input_tokens as u64,
            output_tokens: total_usage.output_tokens as u64,
            cost_micros: cost_usd
                .map(|cost| (cost * 1_000_000.0) as u64)
                .unwrap_or(0),
        }],
        AgentEvent::RequestUsage { .. } => Vec::new(),
        AgentEvent::Done { .. } => Vec::new(),
        AgentEvent::Compacted { saved_tokens } => vec![AppEvent::Compacted { saved_tokens }],
        AgentEvent::ContextUsage {
            used_tokens,
            window_tokens,
        } => vec![AppEvent::ContextUsage {
            used_tokens: used_tokens as u64,
            window_tokens: window_tokens as u64,
        }],
        AgentEvent::SubagentEvent { subagent_id, event } => {
            let text = subagent_text(&event);
            if text.is_empty() {
                Vec::new()
            } else {
                vec![AppEvent::SubagentEvent { subagent_id, text }]
            }
        }
        AgentEvent::TodoUpdated { items } => vec![AppEvent::TodoUpdated(
            items
                .into_iter()
                .map(|item| crate::state::TodoItem {
                    text: item.content,
                    done: item.status == tipple_tools::TodoStatus::Completed,
                })
                .collect(),
        )],
        AgentEvent::ModelFallback { from, to, reason } => {
            vec![AppEvent::ModelFallback { from, to, reason }]
        }
        AgentEvent::SecondOpinionStarted { provider, model } => {
            vec![AppEvent::SecondOpinionStarted { provider, model }]
        }
        AgentEvent::SecondOpinionReport { report } => {
            vec![AppEvent::SecondOpinionReport(report)]
        }
        AgentEvent::SecondOpinionWarning { message } => {
            vec![AppEvent::SecondOpinionWarning(message)]
        }
        AgentEvent::AutoContinue { .. } => Vec::new(),
        AgentEvent::FailureLadder { .. } => Vec::new(),
        AgentEvent::BudgetWarning {
            scope,
            spent_usd,
            cap_usd,
        } => vec![AppEvent::BudgetWarning {
            scope: scope.clone(),
            spent_micros: crate::usage::micros(spent_usd),
            cap_micros: crate::usage::micros(cap_usd),
        }],
        AgentEvent::BudgetExceeded {
            scope,
            spent_usd,
            cap_usd,
        } => vec![AppEvent::BudgetExceeded {
            scope: scope.clone(),
            spent_micros: crate::usage::micros(spent_usd),
            cap_micros: crate::usage::micros(cap_usd),
        }],
        AgentEvent::BudgetAsk {
            scope,
            spent_usd,
            cap_usd,
            threshold_usd,
        } => vec![AppEvent::BudgetAsk {
            scope: scope.clone(),
            spent_micros: crate::usage::micros(spent_usd),
            cap_micros: crate::usage::micros(cap_usd),
            threshold_micros: crate::usage::micros(threshold_usd),
        }],
        AgentEvent::LongSessionUpdate {
            status,
            tick,
            started_at_ms: _,
            min_end_at_ms,
            max_end_at_ms,
            total_cost_usd,
            report_path,
        } => {
            let now = tipple_loop::now_ms();
            vec![AppEvent::LongSessionUpdate {
                status,
                tick,
                remaining_secs: max_end_at_ms.saturating_sub(now) / 1000,
                min_remaining_secs: min_end_at_ms.saturating_sub(now) / 1000,
                cost_micros: total_cost_usd
                    .map(|cost| (cost * 1_000_000.0) as u64)
                    .unwrap_or(0),
                report_path,
            }]
        }
        AgentEvent::ProviderWait {
            provider,
            reason,
            delay_ms,
        } => {
            let suffix = if delay_ms > 0 {
                format!(" · {delay_ms} ms")
            } else {
                String::new()
            };
            vec![AppEvent::Info(format!(
                "waiting for {reason} ({provider}){suffix}"
            ))]
        }
        AgentEvent::Error { message } => {
            if message.contains("budget exceeded") {
                Vec::new()
            } else {
                vec![AppEvent::TurnError(message)]
            }
        }
        AgentEvent::SafeguardBlocked {
            rule,
            category,
            message,
            decision,
            tool,
        } => vec![AppEvent::SafeguardBlocked {
            rule,
            category,
            message,
            decision,
            tool,
        }],
    }
}

fn subagent_text(event: &AgentEvent) -> String {
    match event {
        AgentEvent::TextDelta { text } | AgentEvent::ReasoningDelta { text } => text.clone(),
        AgentEvent::ToolStart { name, input, .. } => {
            format!("\n→ {name} {}\n", compact_value(input, 80))
        }
        AgentEvent::ToolOutput {
            name,
            content,
            is_error,
            ..
        } => {
            let marker = if *is_error { "✗" } else { "✓" };
            let line: String = content
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(100)
                .collect();
            format!("{marker} {name}: {line}\n")
        }
        AgentEvent::ToolEnd { .. } => String::new(),
        AgentEvent::Done { .. } => "\n■ done\n".to_string(),
        AgentEvent::Compacted { saved_tokens } => {
            format!("\n(context compacted, saved {saved_tokens} tokens)\n")
        }
        AgentEvent::ProviderWait {
            provider, reason, ..
        } => format!("\n… waiting for {reason} ({provider})\n"),
        AgentEvent::FailureLadder {
            class,
            rung,
            max,
            resolved,
            escalated,
        } => {
            let status = if *escalated {
                "escalated"
            } else if *resolved {
                "resolved"
            } else {
                "retrying"
            };
            format!("\n[failure ladder] {class}: {status} at rung {rung}/{max}\n")
        }
        AgentEvent::Error { message } => format!("\n! {message}\n"),
        AgentEvent::SubagentEvent { subagent_id, event } => {
            format!("[{subagent_id}] {}", subagent_text(event))
        }
        AgentEvent::PermissionRequired { tool, .. } => format!("\npermission required: {tool}\n"),
        AgentEvent::Usage { .. }
        | AgentEvent::RequestUsage { .. }
        | AgentEvent::ContextUsage { .. }
        | AgentEvent::TurnStarted { .. } => String::new(),
        AgentEvent::SafeguardBlocked { rule, decision, .. } => {
            format!("\n⚠ safeguard {decision}: {rule}\n")
        }
        AgentEvent::SecondOpinionStarted { .. }
        | AgentEvent::SecondOpinionReport { .. }
        | AgentEvent::SecondOpinionWarning { .. } => String::new(),
        AgentEvent::TodoUpdated { .. }
        | AgentEvent::ModelFallback { .. }
        | AgentEvent::StreamReset { .. }
        | AgentEvent::AutoContinue { .. }
        | AgentEvent::BudgetWarning { .. }
        | AgentEvent::BudgetExceeded { .. }
        | AgentEvent::BudgetAsk { .. }
        | AgentEvent::LongSessionUpdate { .. } => String::new(),
    }
}

fn compact_value(value: &Value, limit: usize) -> String {
    let pretty = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string());
    let text = pretty
        .replace("\\n", " ")
        .replace('\n', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.chars().count() > limit {
        let head: String = text.chars().take(limit).collect();
        format!("{head}…")
    } else {
        text
    }
}

fn catalog_models() -> Vec<ModelOption> {
    tipple_provider::static_catalog()
        .into_iter()
        .flat_map(|catalog| {
            catalog.models.into_iter().map(|model| ModelOption {
                provider: model.provider,
                id: model.id,
            })
        })
        .collect()
}

fn repaired_history(mut messages: Vec<Message>) -> Vec<Message> {
    tipple_session::repair_interrupted(&mut messages);
    messages
}

fn fork_cutoff(messages: &[Message], user_messages: usize, from_user: bool) -> Option<usize> {
    if user_messages == 0 {
        return None;
    }
    let start = messages
        .iter()
        .enumerate()
        .filter(|(_, message)| message.role == ProviderRole::User)
        .nth(user_messages - 1)
        .map(|(index, _)| index)?;
    if from_user {
        return Some(start + 1);
    }
    let next = messages
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, message)| message.role == ProviderRole::User)
        .map(|(index, _)| index);
    Some(next.unwrap_or(messages.len()))
}

fn to_restored(message: &Message) -> Option<RestoredMessage> {
    let text = message.text();
    if text.trim().is_empty() {
        return None;
    }
    let role = match message.role {
        ProviderRole::User => Role::User,
        ProviderRole::Assistant => Role::Assistant,
        ProviderRole::Tool => Role::Tool,
        ProviderRole::System => Role::System,
    };
    Some(RestoredMessage { role, text })
}

struct ActiveTurn {
    events: mpsc::UnboundedReceiver<AgentEvent>,
    handle: tokio::task::JoinHandle<LoopOutcome>,
    history_len: usize,
}

struct Worker {
    config: Config,
    registry: ProviderRegistry,
    store: SessionStore,
    session: Option<Session>,
    provider: String,
    model: String,
    cwd: PathBuf,
    history: Vec<Message>,
    events: std::sync::mpsc::Sender<AppEvent>,
    approvals: Arc<ApprovalState>,
    reviews: Arc<ReviewState>,
    second_opinions: Arc<SecondOpinionState>,
    commands: CommandResolver,
    titles: HashMap<String, String>,
    agent: String,
    skills: SkillResolver,
    custom_agents: Vec<AgentDefinition>,
    agent_warnings: Vec<String>,
    demo: bool,
    permissions: Arc<Mutex<PermissionRuntime>>,
}

impl Worker {
    fn new(config: Config, events: std::sync::mpsc::Sender<AppEvent>) -> Self {
        let mcp_configured = config
            .mcp
            .servers
            .values()
            .filter(|server| server.enabled)
            .count();
        let _ = events.send(AppEvent::McpStatus(mcp_configured));
        let demo = crate::demo::demo_enabled();
        let registry = ProviderRegistry::from_config(&config);
        let available = registry.names();
        let mut provider = select_provider(&config, &available);
        let mut model = select_model(&config, &provider);
        if demo {
            provider = crate::demo::DEMO_PROVIDER.to_string();
            model = crate::demo::DEMO_MODEL.to_string();
        }
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let approvals = Arc::new(ApprovalState::new(events.clone()));
        let reviews = Arc::new(ReviewState::new(events.clone()));
        let second_opinions = Arc::new(SecondOpinionState::new(events.clone()));
        let permissions = Arc::new(Mutex::new(PermissionRuntime::new(&config, cwd.clone())));
        let commands = CommandLoader::from_env(&cwd).resolver();
        let agent_report = AgentLoader::from_env(&cwd).load();
        let skills = SkillResolver::from_env(&cwd);
        Self {
            config,
            registry,
            store: SessionStore::default_store(),
            session: None,
            provider,
            model,
            cwd,
            history: Vec::new(),
            events,
            approvals,
            reviews,
            second_opinions,
            commands,
            titles: HashMap::new(),
            agent: "general".to_string(),
            skills,
            custom_agents: agent_report.agents,
            agent_warnings: agent_report.warnings,
            demo,
            permissions,
        }
    }

    fn emit(&self, event: AppEvent) {
        let _ = self.events.send(event);
    }

    fn ensure_session(&mut self) {
        if self.session.is_some() {
            return;
        }
        match self
            .store
            .create(self.cwd.display().to_string(), self.model.clone())
        {
            Ok(session) => {
                let id = session.id().to_string();
                let _ = session.set_agent_mode(&self.agent);
                self.session = Some(session);
                self.emit(AppEvent::SessionChanged { id });
            }
            Err(err) => {
                self.emit(AppEvent::TurnError(format!("session create failed: {err}")));
            }
        }
    }

    fn append_message(&self, message: &Message) {
        if let Some(session) = &self.session {
            if let Err(err) = session.append_message(message) {
                self.emit(AppEvent::TurnError(format!("session write failed: {err}")));
            }
        }
    }

    fn template_commands(&self) -> Vec<(String, String)> {
        self.commands
            .names()
            .into_iter()
            .map(|name| {
                let description = self
                    .commands
                    .get(&name)
                    .map(|template| template.description.clone())
                    .unwrap_or_default();
                (format!("/{name}"), description)
            })
            .collect()
    }

    fn submit_template(&mut self, input: String) -> Option<(ActiveTurn, Cancellation)> {
        match self.commands.resolve(&input) {
            Ok(Some(invocation)) => {
                if let Some(agent) = invocation.agent.clone() {
                    self.set_agent(agent);
                }
                if let Some(model) = invocation.model.clone() {
                    self.model = model;
                }
                self.start_turn(invocation.prompt)
            }
            Ok(None) => self.start_turn(input),
            Err(err) => {
                self.emit(AppEvent::TurnError(err.to_string()));
                None
            }
        }
    }

    fn start_turn(&mut self, text: String) -> Option<(ActiveTurn, Cancellation)> {
        let mut text = crate::mentions::resolve_mentions(&text, &self.cwd);
        let image_paths = crate::mentions::image_attachment_paths(&text, &self.cwd);
        let mut images = Vec::new();
        for path in &image_paths {
            match tipple_provider::ImageContent::from_path(path, tipple_provider::MAX_IMAGE_BYTES) {
                Ok(image) => images.push(image),
                Err(err) => {
                    self.emit(AppEvent::Info(format!(
                        "image {} skipped: {err}",
                        path.display()
                    )));
                }
            }
        }
        if !images.is_empty() && !tipple_provider::supports_images(&self.provider, &self.model) {
            self.emit(AppEvent::Info(format!(
                "{} does not accept images; dropping {} attachment(s)",
                self.model,
                images.len()
            )));
            text.push_str(&format!(
                "\n[{} image attachment(s) omitted: model is text-only]",
                images.len()
            ));
            images.clear();
        }
        self.ensure_session();
        let provider = match self.resolve_provider() {
            Ok(provider) => provider,
            Err(err) => {
                self.emit(AppEvent::TurnError(format!(
                    "{err}. Configure a key with `tipple auth set <provider> <key>`"
                )));
                return None;
            }
        };
        let tools = self.agent_tools(&self.agent);
        let mut loop_config = self
            .agent_loop_config(&self.agent, tools.as_ref())
            .with_agent_mode(self.agent.clone());
        let cancellation = Cancellation::new();
        if self.config.long_session.enabled {
            let mut long_config = self.config.long_session.clone();
            long_config.enabled = true;
            loop_config = loop_config.with_max_turns(long_config.max_turns_per_tick.max(1));
            let agent = AgentLoop::new(provider, tools, loop_config, self.cwd.clone())
                .with_provider_registry(&self.registry)
                .with_mcp_config(self.config.clone());
            let (sink, events) = mpsc::unbounded_channel();
            let session_id = self
                .session
                .as_ref()
                .map(|session| session.id().to_string())
                .unwrap_or_else(|| format!("long-{}", tipple_loop::now_ms()));
            let options = tipple_loop::LongSessionOptions {
                session_id,
                goal: text.clone(),
                prompt: text,
                config: long_config,
                state_dir: None,
                session: None,
            };
            let history = self.history.clone();
            let cancel = cancellation.clone();
            let handle = tokio::spawn(async move {
                let outcome =
                    tipple_loop::run_long_session(agent, history, options, sink, cancel).await;
                outcome.last_outcome.unwrap_or_else(|| LoopOutcome {
                    messages: outcome.history,
                    usage: Default::default(),
                    cost_usd: Some(outcome.state.total_cost_usd),
                    turns: 0,
                    stop_reason: tipple_provider::StopReason::EndTurn,
                    permission_required: None,
                    second_opinion: None,
                    session_id: Some(outcome.state.session_id),
                    ledger: Default::default(),
                })
            });
            self.emit(AppEvent::MessageStarted(Role::Assistant));
            return Some((
                ActiveTurn {
                    events,
                    handle,
                    history_len: self.history.len(),
                },
                cancellation,
            ));
        }
        let user_message = Message::user_with_images(text, images);
        self.append_message(&user_message);
        self.history.push(user_message);
        let agent = AgentLoop::new(provider, tools, loop_config, self.cwd.clone())
            .with_provider_registry(&self.registry)
            .with_mcp_config(self.config.clone());
        let (events, handle) = agent.run_in_background(self.history.clone(), cancellation.clone());
        self.emit(AppEvent::MessageStarted(Role::Assistant));
        Some((
            ActiveTurn {
                events,
                handle,
                history_len: self.history.len(),
            },
            cancellation,
        ))
    }

    fn skill_options(&self) -> Vec<(String, String)> {
        self.skills
            .list()
            .into_iter()
            .map(|skill| (skill.name, skill.description))
            .collect()
    }

    fn run_skill(&mut self, name: String) -> Option<(ActiveTurn, Cancellation)> {
        match self.skills.expand(&name) {
            Ok(prompt) => self.start_turn(prompt),
            Err(err) => {
                let available = self.skills.names().join(", ");
                self.emit(AppEvent::TurnError(format!(
                    "{err} (available: {})",
                    if available.is_empty() {
                        "none".to_string()
                    } else {
                        available
                    }
                )));
                None
            }
        }
    }

    fn reload_config(&mut self, config: Config) {
        self.registry = ProviderRegistry::from_config(&config);
        if let Ok(mut permissions) = self.permissions.lock() {
            permissions.reload(&config);
        }
        self.config = config;
        self.emit(AppEvent::Info("config reloaded".to_string()));
    }

    fn resolve_provider(
        &self,
    ) -> Result<Arc<dyn tipple_provider::Provider>, tipple_provider::ProviderError> {
        if self.demo {
            return Ok(Arc::new(crate::demo::DemoProvider));
        }
        self.registry.resolve(&self.provider)
    }

    fn resolve_agent_spec(&self, name: &str) -> AgentSpec {
        if let Some(custom) = self.custom_agents.iter().find(|agent| agent.name == name) {
            let prompt = custom.prompt.trim();
            let instructions = if prompt.is_empty() {
                format!(
                    "You are the {} agent. Complete the assigned task using the available tools and return a concise final answer.",
                    custom.name
                )
            } else {
                prompt.to_string()
            };
            return AgentSpec {
                instructions: Some(instructions),
                allowlist: custom.tools.clone(),
                read_only: custom.is_read_only(),
                permissions: custom.permissions.clone(),
                provider: custom.provider.clone(),
                model: custom.model.clone(),
            };
        }
        match SubagentType::parse(name) {
            Some(SubagentType::Plan) => AgentSpec {
                instructions: Some(
                    "You are in plan mode. Inspect the workspace with the available read-only tools and return a concrete step-by-step plan. Do not modify files or run commands that change the workspace.".to_string(),
                ),
                allowlist: None,
                read_only: true,
                permissions: BTreeMap::new(),
                provider: None,
                model: None,
            },
            Some(SubagentType::Explore) => AgentSpec {
                instructions: Some(
                    "You are in explore mode. Search and read the workspace with the available read-only tools and report what you found. Do not modify files or run commands that change the workspace.".to_string(),
                ),
                allowlist: None,
                read_only: true,
                permissions: BTreeMap::new(),
                provider: None,
                model: None,
            },
            Some(SubagentType::Testgen) => AgentSpec {
                instructions: Some(
                    "You are in test-generation mode. Write tests for existing code: read the target files and their uncovered paths, add or update test files only, run the tests to verify they pass, and never modify production source files.".to_string(),
                ),
                allowlist: None,
                read_only: false,
                permissions: BTreeMap::new(),
                provider: None,
                model: None,
            },
            _ => AgentSpec {
                instructions: None,
                allowlist: None,
                read_only: false,
                permissions: BTreeMap::new(),
                provider: None,
                model: None,
            },
        }
    }

    fn agent_tools(&self, name: &str) -> Arc<ToolRegistry> {
        let spec = self.resolve_agent_spec(name);
        let base = build_tool_registry_with_permissions(
            &self.config,
            self.approvals.clone(),
            self.permissions.clone(),
            self.reviews.clone(),
            &spec.permissions,
        );
        let include: Option<Vec<&str>> = match &spec.allowlist {
            Some(list) => Some(list.iter().map(String::as_str).collect()),
            None if spec.read_only => Some(vec!["read", "glob", "grep"]),
            None => None,
        };
        match include {
            Some(include) => {
                let sandbox = base.sandbox().clone();
                Arc::new(base.subset(Some(&include), &[], sandbox))
            }
            None => base,
        }
    }

    fn agent_loop_config(&self, name: &str, tools: &ToolRegistry) -> LoopConfig {
        let mut loop_config = LoopConfig::for_provider(&self.provider, &self.model)
            .with_model_roles(&self.config.roles)
            .with_safeguard(
                &self.config.safeguard,
                tipple_safeguard::ConfirmerRef::new(Arc::new(ApprovalConfirmer {
                    approvals: self.approvals.clone(),
                })),
            )
            .with_second_opinion_config(&self.config.second_opinion)
            .with_audit(&self.config.audit)
            .with_teams(&self.config.teams)
            .with_fallback_models(self.config.general.fallback_models.clone());
        let spec = self.resolve_agent_spec(name);
        if let Some(extra) = spec.instructions {
            let base = tipple_loop::default_system_prompt(&tools.names());
            loop_config = loop_config.with_system(format!("{base}\n\n{extra}"));
        }
        loop_config
    }

    fn permission_mode(&self, name: &str) -> String {
        if self.resolve_agent_spec(name).read_only {
            return "plan".to_string();
        }
        let asks = all_builtin_tools()
            .iter()
            .any(|tool| permission_for_config(&self.config, tool.name()) == Permission::Ask);
        if asks {
            "ask".to_string()
        } else {
            "auto".to_string()
        }
    }

    fn agent_options(&self) -> Vec<(String, String)> {
        let mut agents: Vec<(String, String)> = vec![
            ("general".to_string(), "Full read/write agent".to_string()),
            ("plan".to_string(), "Read-only planning agent".to_string()),
            (
                "explore".to_string(),
                "Read-only exploration agent".to_string(),
            ),
            (
                "testgen".to_string(),
                "Coverage-guided test-generation agent".to_string(),
            ),
        ];
        for custom in &self.custom_agents {
            if agents.iter().any(|(name, _)| name == &custom.name) {
                continue;
            }
            agents.push((custom.name.clone(), custom.description.clone()));
        }
        agents
    }

    fn set_agent(&mut self, name: String) {
        let name = name.trim().to_ascii_lowercase();
        let known = !self.agent_options().iter().any(|(agent, _)| agent == &name);
        if known {
            let available: Vec<String> = self
                .agent_options()
                .into_iter()
                .map(|(agent, _)| agent)
                .collect();
            self.emit(AppEvent::TurnError(format!(
                "unknown agent: {name} (available: {})",
                available.join(", ")
            )));
            return;
        }
        self.agent = name.clone();
        let spec = self.resolve_agent_spec(&name);
        if let Some(provider) = spec.provider {
            if self.registry.resolve(&provider).is_ok() {
                self.provider = provider;
            } else {
                self.emit(AppEvent::TurnError(format!(
                    "agent {name} uses unknown provider {provider}"
                )));
            }
        }
        if let Some(model) = spec.model {
            self.model = model;
        }
        if let Some(session) = &self.session {
            if let Err(err) = session.set_agent_mode(&name) {
                self.emit(AppEvent::TurnError(format!("session write failed: {err}")));
            }
        }
        let mode = self.permission_mode(&name);
        self.emit(AppEvent::AgentChanged(name));
        self.emit(AppEvent::PermissionMode(mode));
    }

    async fn compact_preview(&mut self) {
        let provider = match self.resolve_provider() {
            Ok(provider) => provider,
            Err(err) => {
                self.emit(AppEvent::TurnError(format!(
                    "{err}. Configure a key with `tipple auth set <provider> <key>`"
                )));
                return;
            }
        };
        let tools = self.agent_tools(&self.agent);
        let loop_config = self.agent_loop_config(&self.agent, tools.as_ref());
        let agent = AgentLoop::new(provider, tools, loop_config, self.cwd.clone())
            .with_provider_registry(&self.registry)
            .with_mcp_config(self.config.clone());
        match agent.compaction_preview(&self.history) {
            Some(preview) => self.emit(AppEvent::Info(tipple_loop::format_preview(
                &preview,
                &self.history,
            ))),
            None => self.emit(AppEvent::Info("nothing to compact".to_string())),
        }
    }

    async fn compact_history(&mut self) {
        self.compact_history_with_summary(None).await
    }

    async fn compact_history_with_summary(&mut self, summary: Option<String>) {
        let provider = match self.resolve_provider() {
            Ok(provider) => provider,
            Err(err) => {
                self.emit(AppEvent::TurnError(format!(
                    "{err}. Configure a key with `tipple auth set <provider> <key>`"
                )));
                return;
            }
        };
        let tools = self.agent_tools(&self.agent);
        let loop_config = self.agent_loop_config(&self.agent, tools.as_ref());
        let agent = AgentLoop::new(provider, tools, loop_config, self.cwd.clone())
            .with_provider_registry(&self.registry)
            .with_mcp_config(self.config.clone());
        let (sink, _rx) = mpsc::unbounded_channel();
        let outcome = match summary {
            Some(text) => {
                agent
                    .compact_now_with_summary(&mut self.history, &sink, &text)
                    .await
            }
            None => agent.compact_now(&mut self.history, &sink).await,
        };
        match outcome {
            Ok(outcome) if outcome.compacted => self.emit(AppEvent::Compacted {
                saved_tokens: outcome.saved_tokens,
            }),
            Ok(_) => self.emit(AppEvent::Info("nothing to compact".to_string())),
            Err(err) => self.emit(AppEvent::TurnError(format!("compact failed: {err}"))),
        }
    }

    fn handle_agent_event(&mut self, event: AgentEvent) {
        if let AgentEvent::TodoUpdated { items } = &event {
            if let Some(session) = &self.session {
                let records: Vec<tipple_session::SessionTodo> = items
                    .iter()
                    .map(|item| tipple_session::SessionTodo {
                        id: item.id.clone(),
                        content: item.content.clone(),
                        status: item.status.as_str().to_string(),
                        depends_on: item.depends_on.clone(),
                    })
                    .collect();
                if let Err(err) = session.set_todos(&records) {
                    self.emit(AppEvent::TurnError(format!("session write failed: {err}")));
                }
            }
        }
        let hook_denied = hook_denied_notice(self.has_pre_tool_hooks(), &event);
        if let Some((tool, reason)) = hook_denied {
            self.emit(AppEvent::HookDenied { tool, reason });
        }
        let mutated_workspace = matches!(
            &event,
            AgentEvent::ToolOutput {
                name,
                is_error: false,
                ..
            } if matches!(name.as_str(), "write" | "edit" | "apply_patch" | "patch")
        );
        for app_event in agent_event_to_app_events(event) {
            self.emit(app_event);
        }
        if mutated_workspace {
            self.refresh_workspace();
        }
    }

    fn checkpoint_entries(&self) -> Vec<CheckpointEntry> {
        let Some(session) = &self.session else {
            return Vec::new();
        };
        let records = tipple_tools::CheckpointStore::default_state()
            .list_checkpoints(session.id())
            .unwrap_or_default();
        records
            .into_iter()
            .rev()
            .map(|record| CheckpointEntry {
                id: record.id,
                tool: record.tool,
                path: record.path,
                timestamp: record.timestamp,
            })
            .collect()
    }

    fn list_checkpoints(&mut self) {
        let entries = self.checkpoint_entries();
        let count = entries.len();
        self.emit(AppEvent::CheckpointsList(entries));
        self.emit(AppEvent::CheckpointsUpdated(count));
    }

    fn rewind(&mut self, keep_user_messages: usize, revert_checkpoint: Option<u64>) {
        let cutoff = self
            .history
            .iter()
            .enumerate()
            .filter(|(_, message)| message.role == ProviderRole::User)
            .nth(keep_user_messages)
            .map(|(index, _)| index);
        match cutoff {
            Some(index) => self.history.truncate(index),
            None if keep_user_messages == 0 => self.history.clear(),
            None => {}
        }
        if let Some(session) = &self.session {
            if let Err(err) = session.truncate_user_messages(keep_user_messages) {
                self.emit(AppEvent::TurnError(format!("rewind failed: {err}")));
                return;
            }
        }
        if let Some(id) = revert_checkpoint {
            self.undo_checkpoints(Some(id));
        }
        self.emit(AppEvent::Info(format!(
            "rewound conversation to {keep_user_messages} earlier user message(s)"
        )));
    }

    fn undo_checkpoints(&mut self, target: Option<u64>) {
        let Some(session) = &self.session else {
            self.emit(AppEvent::Info(
                "nothing to undo: no active session".to_string(),
            ));
            return;
        };
        let session_id = session.id().to_string();
        let store = tipple_tools::CheckpointStore::default_state();
        let records = match store.list_checkpoints(&session_id) {
            Ok(records) => records,
            Err(err) => {
                self.emit(AppEvent::TurnError(format!("undo failed: {err}")));
                return;
            }
        };
        if records.is_empty() {
            self.emit(AppEvent::Info("no checkpoints to undo".to_string()));
            self.emit(AppEvent::CheckpointsUpdated(0));
            return;
        }
        let count = match target {
            Some(target) => match records.iter().position(|record| record.id == target) {
                Some(position) => records.len() - position,
                None => {
                    self.emit(AppEvent::TurnError(format!(
                        "checkpoint {target} not found in this session"
                    )));
                    return;
                }
            },
            None => 1,
        };
        match store.undo_last(&session_id, count) {
            Ok(reverted) => {
                let paths: Vec<String> =
                    reverted.iter().map(|record| record.path.clone()).collect();
                let remaining = records.len().saturating_sub(reverted.len());
                self.emit(AppEvent::CheckpointsReverted {
                    count: reverted.len(),
                    paths,
                });
                self.emit(AppEvent::CheckpointsUpdated(remaining));
                self.refresh_workspace();
            }
            Err(err) => self.emit(AppEvent::TurnError(format!("undo failed: {err}"))),
        }
    }

    fn has_pre_tool_hooks(&self) -> bool {
        !self
            .config
            .hooks
            .entries_for(HookEvent::PreToolUse)
            .is_empty()
    }

    fn rename_session(&mut self, id: String, title: String) {
        let title = title.trim().to_string();
        if title.is_empty() {
            return;
        }
        let path = self.store.session_path(&id);
        if let Err(err) = append_session_title(&path, &title) {
            self.emit(AppEvent::TurnError(format!(
                "session rename failed for {id}: {err}"
            )));
            return;
        }
        self.titles.insert(id.clone(), title.clone());
        self.emit(AppEvent::SessionTitleChanged { id, title });
    }

    async fn finish_turn(&mut self, turn: ActiveTurn) {
        let outcome = match turn.handle.await {
            Ok(outcome) => outcome,
            Err(err) => {
                self.emit(AppEvent::TurnError(format!("agent task failed: {err}")));
                self.emit(AppEvent::MessageCompleted);
                return;
            }
        };
        for message in outcome.messages.iter().skip(turn.history_len) {
            self.append_message(message);
        }
        if let Some(session) = &self.session {
            let _ = session.append_usage(&outcome.usage, outcome.cost_usd);
        }
        self.history = outcome.messages;
        self.refresh_workspace();
        if let Some(report) = outcome.second_opinion {
            if report.blocking {
                let log_report = report.clone();
                let rx = self.second_opinions.request(report);
                let events = self.events.clone();
                tokio::spawn(async move {
                    if let Ok(decision) = rx.await {
                        let message = match decision {
                            Some(reason) => match tipple_loop::log_override(&log_report, &reason) {
                                Ok(path) => format!(
                                    "second opinion override logged to {}: {reason}",
                                    path.display()
                                ),
                                Err(error) => {
                                    format!("cannot log second opinion override: {error}")
                                }
                            },
                            None => "second opinion findings acknowledged as resolved".to_string(),
                        };
                        let _ = events.send(AppEvent::Info(message));
                    }
                });
            }
        }
        self.emit(AppEvent::MessageCompleted);
    }

    fn change_workspace(&mut self, raw: String) {
        let candidate = PathBuf::from(raw.trim());
        let joined = if candidate.is_absolute() {
            candidate
        } else {
            self.cwd.join(candidate)
        };
        let resolved = joined.canonicalize().unwrap_or(joined);
        if !resolved.is_dir() {
            self.emit(AppEvent::TurnError(format!(
                "workspace not found: {}",
                resolved.display()
            )));
            return;
        }
        self.cwd = resolved;
        if let Ok(mut runtime) = self.permissions.lock() {
            runtime.set_workspace(self.cwd.clone());
        }
        self.session = None;
        self.history.clear();
        self.commands = CommandLoader::from_env(&self.cwd).resolver();
        let agent_report = AgentLoader::from_env(&self.cwd).load();
        self.skills = SkillResolver::from_env(&self.cwd);
        self.custom_agents = agent_report.agents;
        self.agent_warnings = agent_report.warnings;
        self.emit(AppEvent::AgentsLoaded(self.agent_options()));
        self.emit(AppEvent::SkillsLoaded(self.skill_options()));
        self.emit(AppEvent::TemplatesLoaded(self.template_commands()));
        self.refresh_workspace();
        self.new_session();
        self.emit(AppEvent::Info(format!(
            "workspace · {}",
            self.cwd.display()
        )));
    }

    fn permission_entries(&self) -> Vec<PermissionEntry> {
        self.permissions
            .lock()
            .map(|runtime| runtime.entries())
            .unwrap_or_default()
    }

    fn emit_permissions(&self) {
        self.emit(AppEvent::PermissionsLoaded(self.permission_entries()));
    }

    fn toggle_permission(&mut self, entry: &PermissionEntry) {
        if let Ok(mut runtime) = self.permissions.lock() {
            runtime.toggle(entry);
        }
    }

    fn remove_session_grant(&mut self, entry: &PermissionEntry) {
        if let Ok(mut runtime) = self.permissions.lock() {
            runtime.remove_grant(entry);
        }
    }

    fn refresh_workspace(&self) {
        let (files, diff) = crate::workspace::scan(&self.cwd);
        self.emit(AppEvent::FilesUpdated(files));
        self.emit(AppEvent::DiffUpdated(diff));
        self.emit(AppEvent::WorkspaceFiles(crate::workspace::find_files(
            &self.cwd,
            crate::workspace::MAX_WORKSPACE_FILES,
        )));
        let context = crate::workspace::git_context(&self.cwd);
        self.emit(AppEvent::GitContext {
            cwd: self.cwd.display().to_string(),
            branch: context.branch.clone(),
            dirty: context.dirty,
        });
        let entries = tipple_tools::git_ops::status(&self.cwd)
            .map(|report| report.entries)
            .unwrap_or_default();
        self.emit(AppEvent::GitDetails {
            entries,
            staged_diff: crate::workspace::scan_staged_diff(&self.cwd),
        });
        let report = tipple_tools::git_ops::conflict_report(&self.cwd);
        self.emit(AppEvent::GitPanel {
            branches: tipple_tools::git_ops::branches(&self.cwd).unwrap_or_default(),
            stashes: tipple_tools::git_ops::stash_list(&self.cwd).unwrap_or_default(),
            conflicts: report.conflicts,
            operation: report.operation,
        });
    }

    fn create_pr(&mut self, title: Option<String>) {
        let auto = self.config.auto_pr.clone();
        let options = tipple_tools::AutoPrOptions {
            branch_prefix: auto.branch_prefix,
            base: auto.base,
            draft: auto.draft,
            labels: auto.labels,
            title,
            ..tipple_tools::AutoPrOptions::default()
        };
        match tipple_tools::create_auto_pr(&self.cwd, &options) {
            Ok(report) => {
                let url = report.url.clone();
                let summary = tipple_tools::format_report(&report).trim_end().to_string();
                self.emit(AppEvent::PrCreated {
                    url,
                    branch: report.branch,
                    summary,
                });
            }
            Err(err) => self.emit(AppEvent::Info(format!("pr error: {err}"))),
        }
        self.refresh_workspace();
    }

    fn review_pr(&mut self, number: u64, apply: bool) {
        let review = self.config.pr_review.clone();
        let options = tipple_tools::PrReviewOptions {
            repo: None,
            max_comments: review.max_comments,
            auto_apply: apply || review.auto_apply,
            ignore_users: review.ignore_users,
            ignore_resolved: review.ignore_resolved,
            request_review: review.request_review,
        };
        match tipple_tools::review_pr(&self.cwd, number, &options) {
            Ok(report) => {
                let summary = tipple_tools::format_review_report(&report)
                    .trim_end()
                    .to_string();
                self.emit(AppEvent::PrReviewed { number, summary });
            }
            Err(err) => self.emit(AppEvent::Info(format!("pr review error: {err}"))),
        }
        self.refresh_workspace();
    }

    fn watch_ci(&mut self, number: u64, once: bool, fix: bool) {
        let mut options = tipple_tools::CiWatchOptions::from_config(&self.config.ci_watch);
        options.once = once;
        options.fix = fix;
        let events = self.events.clone();
        let _ = events.send(AppEvent::CiWatchStatus(Some(format!(
            "PR #{number} checking"
        ))));
        let result = tipple_tools::watch_loop(&self.cwd, number, &options, &mut |name, value| {
            if name == "ci/status" {
                let state = value
                    .get("state")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("unknown");
                let _ = events.send(AppEvent::CiWatchStatus(Some(format!(
                    "PR #{number} {state}"
                ))));
            } else if name == "ci/fix" {
                let message = value
                    .get("message")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("fix attempted");
                let _ = events.send(AppEvent::CiWatchStatus(Some(format!(
                    "PR #{number} fixing"
                ))));
                let _ = events.send(AppEvent::Info(format!("ci: {message}")));
            }
        });
        match result {
            Ok(report) => {
                let summary = tipple_tools::format_ci_report(&report)
                    .trim_end()
                    .to_string();
                let _ = events.send(AppEvent::CiWatchFinished(summary));
            }
            Err(error) => {
                let _ = events.send(AppEvent::CiWatchFinished(format!(
                    "ci watch error: {error}"
                )));
            }
        }
        self.refresh_workspace();
    }

    fn commit_command(&mut self, raw: String) {
        let mut options = tipple_tools::CommitOptions::from_config(&self.config.commit);
        let mut words: Vec<&str> = Vec::new();
        for token in raw.split_whitespace() {
            match token {
                "--all" | "-a" => options.stage_all = true,
                "--allow-secrets" => options.allow_secrets = true,
                other => words.push(other),
            }
        }
        let message = if words.is_empty() {
            None
        } else {
            Some(words.join(" "))
        };
        let cwd = self.cwd.clone();
        let result = tokio::task::block_in_place(|| {
            tipple_tools::commit_changes(&cwd, message.as_deref(), &options)
        });
        match result {
            Ok(outcome) => self.emit(AppEvent::CommitFinished(
                tipple_tools::format_commit_outcome(&outcome)
                    .trim_end()
                    .to_string(),
            )),
            Err(error) => self.emit(AppEvent::Info(format!("commit error: {error}"))),
        }
        self.refresh_workspace();
    }

    fn audit_command(&mut self, raw: String) {
        let tokens: Vec<&str> = raw.split_whitespace().collect();
        let timeout = self.config.tools.audit.timeout;
        let cwd = self.cwd.clone();
        let fix = tokens.contains(&"--fix");
        let command = if fix || tokens.is_empty() {
            if self.config.tools.audit.command.trim().is_empty() {
                None
            } else {
                Some(self.config.tools.audit.command.clone())
            }
        } else {
            Some(tokens.join(" "))
        };
        let result = tokio::task::block_in_place(|| {
            let handle = tokio::runtime::Handle::current();
            handle.block_on(async {
                if fix {
                    tipple_tools::audit::run_audit_fix(&cwd, timeout)
                        .await
                        .map(|value| tipple_tools::audit::format_audit_fix(&value))
                } else {
                    tipple_tools::audit::run_audit(&cwd, command.as_deref(), timeout)
                        .await
                        .map(|value| tipple_tools::audit::format_audit_report(&value))
                }
            })
        });
        match result {
            Ok(text) => self.emit(AppEvent::Info(text.trim_end().to_string())),
            Err(error) => self.emit(AppEvent::Info(format!("audit error: {error}"))),
        }
    }

    fn issue_command(&mut self, raw: String) {
        let options = tipple_tools::IssueTrackerOptions::from_config(&self.config.issues);
        let trimmed = raw.trim().to_string();
        let cwd = self.cwd.clone();
        let result = tokio::task::block_in_place(|| {
            let handle = tokio::runtime::Handle::current();
            handle.block_on(async {
                if let Some(rest) = trimmed.strip_prefix("list") {
                    let query = rest.trim();
                    let query = if query.is_empty() { None } else { Some(query) };
                    tipple_tools::list_issues(&cwd, query, &options)
                        .await
                        .map(|issues| tipple_tools::format_issue_list(&issues))
                } else {
                    let id = trimmed.trim_start_matches('#');
                    tipple_tools::get_issue(&cwd, id, &options)
                        .await
                        .map(|detail| tipple_tools::format_issue_detail(&detail))
                }
            })
        });
        match result {
            Ok(text) => {
                self.history
                    .push(Message::user(format!("Issue context:\n{text}")));
                self.emit(AppEvent::IssueLoaded { text });
            }
            Err(error) => self.emit(AppEvent::Info(format!("issue error: {error}"))),
        }
    }

    fn run_git_command(&mut self, command: &str) {
        match crate::git_panel::run_git_command(&self.cwd, command) {
            Ok(text) => self.emit(AppEvent::Info(text.trim_end().to_string())),
            Err(error) => self.emit(AppEvent::Info(format!("git error: {error}"))),
        }
        self.refresh_workspace();
    }

    fn run_git_workflow_command(&mut self, command: &str) {
        match tipple_tools::git_workflow::run_slash_command(&self.cwd, command) {
            Ok(text) => self.emit(AppEvent::Info(text.trim_end().to_string())),
            Err(error) => self.emit(AppEvent::Info(format!("git workflow error: {error}"))),
        }
        self.refresh_workspace();
    }

    fn switch_model(&mut self, provider: String, model: String) {
        if let Err(err) = self.registry.resolve(&provider) {
            self.emit(AppEvent::TurnError(format!("cannot switch model: {err}")));
            return;
        }
        self.provider = provider.clone();
        self.model = model.clone();
        self.config.general.default_provider = Some(provider.clone());
        self.config.general.default_model = Some(model.clone());
        if let Err(err) = tipple_config::save(&self.config) {
            self.emit(AppEvent::Info(format!(
                "model set to {provider}/{model}; config save failed: {err}"
            )));
        }
    }

    fn new_session(&mut self) {
        self.session = None;
        self.history.clear();
        if let Ok(mut runtime) = self.permissions.lock() {
            runtime.clear_session_grants();
        }
        self.emit_permissions();
        self.emit(AppEvent::TodoUpdated(Vec::new()));
        match self
            .store
            .create(self.cwd.display().to_string(), self.model.clone())
        {
            Ok(session) => {
                let id = session.id().to_string();
                let _ = session.set_agent_mode(&self.agent);
                self.session = Some(session);
                self.emit(AppEvent::SessionRestored {
                    id,
                    messages: Vec::new(),
                    tokens: 0,
                    cost_micros: 0,
                });
                self.emit(AppEvent::SessionBookmarks(Vec::new()));
            }
            Err(err) => self.emit(AppEvent::TurnError(format!("session create failed: {err}"))),
        }
    }

    fn fork_session(&mut self, label: Option<&str>) {
        let Some(session) = &self.session else {
            self.emit(AppEvent::Info(
                "nothing to fork: no active session".to_string(),
            ));
            return;
        };
        match self.store.fork_session(session.id(), None, label) {
            Ok(fork) => {
                let label = fork.label.clone();
                let id = fork.session.id().to_string();
                self.resume_session(&id);
                self.emit(AppEvent::Info(format!("forked session as {label}")));
            }
            Err(err) => self.emit(AppEvent::TurnError(format!("fork failed: {err}"))),
        }
    }

    fn fork_session_at(&mut self, user_messages: usize, from_user: bool, label: Option<&str>) {
        let Some(session) = &self.session else {
            self.emit(AppEvent::Info(
                "nothing to fork: no active session".to_string(),
            ));
            return;
        };
        let state = match self.store.load(session.id()) {
            Ok(state) => state,
            Err(err) => {
                self.emit(AppEvent::TurnError(format!("fork failed: {err}")));
                return;
            }
        };
        let Some(cutoff) = fork_cutoff(&state.messages, user_messages, from_user) else {
            self.emit(AppEvent::TurnError(
                "fork failed: the highlighted message is not in the session transcript".to_string(),
            ));
            return;
        };
        match self
            .store
            .fork_session_at_message(session.id(), cutoff, label)
        {
            Ok(fork) => {
                let label = fork.label.clone();
                let id = fork.session.id().to_string();
                self.resume_session(&id);
                self.emit(AppEvent::Info(format!("forked session as {label}")));
            }
            Err(err) => self.emit(AppEvent::TurnError(format!("fork failed: {err}"))),
        }
    }

    fn resume_session(&mut self, id: &str) {
        self.resume_session_at(id, None);
    }

    fn resume_session_at(&mut self, id: &str, message_index: Option<usize>) {
        match self.store.resume(id) {
            Ok(state) => {
                self.history = repaired_history(state.messages.clone());
                let messages: Vec<RestoredMessage> =
                    state.messages.iter().filter_map(to_restored).collect();
                let tokens = state.usage.input_tokens as u64 + state.usage.output_tokens as u64;
                let cost_micros = state
                    .cost_usd
                    .map(|cost| (cost * 1_000_000.0) as u64)
                    .unwrap_or(0);
                if !state.model.is_empty() {
                    self.model = state.model.clone();
                }
                if let Some(mode) = state.agent_mode.clone() {
                    self.agent = mode.clone();
                    let permission = self.permission_mode(&mode);
                    self.emit(AppEvent::AgentChanged(mode));
                    self.emit(AppEvent::PermissionMode(permission));
                }
                let todos: Vec<crate::state::TodoItem> = state
                    .todos
                    .iter()
                    .map(|todo| crate::state::TodoItem {
                        text: todo.content.clone(),
                        done: todo.status == "completed",
                    })
                    .collect();
                self.emit(AppEvent::TodoUpdated(todos));
                let target = message_index.map(|index| {
                    let mut restored = 0usize;
                    for message in state.messages.iter().take(index.saturating_add(1)) {
                        if to_restored(message).is_some() {
                            restored += 1;
                        }
                    }
                    restored.saturating_sub(1)
                });
                let bookmarks: Vec<usize> = state
                    .bookmarks
                    .iter()
                    .filter_map(|bookmark| {
                        let mut restored = 0usize;
                        for message in state
                            .messages
                            .iter()
                            .take(bookmark.message_index.saturating_add(1))
                        {
                            if to_restored(message).is_some() {
                                restored += 1;
                            }
                        }
                        restored.checked_sub(1)
                    })
                    .collect();
                self.session = None;
                self.emit(AppEvent::SessionRestored {
                    id: state.id,
                    messages,
                    tokens,
                    cost_micros,
                });
                self.emit(AppEvent::SessionBookmarks(bookmarks));
                if let Some(target) = target {
                    self.emit(AppEvent::JumpToTurn(target));
                }
            }
            Err(err) => self.emit(AppEvent::TurnError(format!("session resume failed: {err}"))),
        }
    }

    fn save_provider(&mut self, provider: String, api_key: String, model: String) {
        let provider = provider.to_ascii_lowercase();
        let trimmed = api_key.trim().to_string();
        let stored = tipple_config::store_api_key(&provider, &trimmed);
        match stored {
            Ok(_) => {
                if let Some(entry) = self.config.providers.get_mut(&provider) {
                    entry.api_key = None;
                }
            }
            Err(_) => {
                let entry = self.config.providers.entry(provider.clone()).or_default();
                entry.api_key = Some(trimmed);
            }
        }
        self.config.general.default_provider = Some(provider.clone());
        self.config.general.default_model = Some(model.clone());
        if let Err(err) = tipple_config::save(&self.config) {
            self.emit(AppEvent::TurnError(format!("config save failed: {err}")));
            return;
        }
        self.registry = ProviderRegistry::from_config(&self.config);
        self.provider = provider.clone();
        self.model = model.clone();
        self.emit(AppEvent::Info(format!(
            "saved provider and key for {}; model set to {}",
            provider, model
        )));
        self.emit(AppEvent::RuntimeReady {
            provider,
            model,
            models: catalog_models(),
        });
    }

    fn save_theme(&mut self, theme: String) {
        self.config.general.theme = theme;
        let _ = tipple_config::save(&self.config);
    }

    fn save_channel(&mut self, channel: String) {
        self.config.general.update_channel = channel;
        let _ = tipple_config::save(&self.config);
    }

    fn delete_session(&mut self, id: &str) {
        match self.store.delete(id) {
            Ok(()) => {
                if self.session.as_ref().map(|session| session.id()) == Some(id) {
                    self.session = None;
                    self.history.clear();
                    self.ensure_session();
                }
                self.emit(AppEvent::Info(format!("deleted session {id}")));
            }
            Err(err) => self.emit(AppEvent::TurnError(format!("session delete failed: {err}"))),
        }
        self.refresh_sessions();
    }

    fn search_sessions(&self, query: String) {
        if query.trim().is_empty() {
            self.emit(AppEvent::SessionSearchResults(Vec::new()));
            return;
        }
        match self.store.search(&query) {
            Ok(results) => {
                let entries = results
                    .into_iter()
                    .map(|result| SessionSearchEntry {
                        session_id: result.session_id,
                        title: result.title,
                        snippet: result.snippet,
                        last_used: result.last_used,
                        message_index: result.message_index,
                    })
                    .collect();
                self.emit(AppEvent::SessionSearchResults(entries));
            }
            Err(err) => self.emit(AppEvent::TurnError(format!("session search failed: {err}"))),
        }
    }

    fn export_session(&self, id: String) {
        let path = self.cwd.join(format!("session-{id}.md"));
        match self.store.export_markdown_to(&id, &path) {
            Ok(()) => self.emit(AppEvent::Info(format!(
                "exported session {id} to {}",
                path.display()
            ))),
            Err(err) => self.emit(AppEvent::TurnError(format!("session export failed: {err}"))),
        }
    }

    fn import_session(&mut self, path: String) {
        let result = self.store.import_json_from(std::path::Path::new(&path));
        match result {
            Ok(session) => {
                self.emit(AppEvent::Info(format!("imported session {}", session.id())));
                self.refresh_sessions();
            }
            Err(err) => self.emit(AppEvent::TurnError(format!("session import failed: {err}"))),
        }
    }

    fn set_session_pinned(&mut self, id: &str, pinned: bool) {
        let result = self
            .store
            .open(id)
            .and_then(|session| session.set_pinned(pinned));
        match result {
            Ok(()) => self.emit(AppEvent::Info(format!(
                "{} session {id}",
                if pinned { "pinned" } else { "unpinned" }
            ))),
            Err(err) => self.emit(AppEvent::TurnError(format!("session pin failed: {err}"))),
        }
        self.refresh_sessions();
    }

    fn set_session_tags(&mut self, id: &str, tags: Vec<String>) {
        let result = self
            .store
            .open(id)
            .and_then(|session| session.set_tags(&tags));
        match result {
            Ok(()) => self.emit(AppEvent::Info(format!("updated tags for session {id}"))),
            Err(err) => self.emit(AppEvent::TurnError(format!("session tag failed: {err}"))),
        }
        self.refresh_sessions();
    }

    fn set_session_folder(&mut self, id: &str, folder: Option<String>) {
        let result = self
            .store
            .open(id)
            .and_then(|session| session.set_folder(folder.as_deref()));
        match result {
            Ok(()) => self.emit(AppEvent::Info(match &folder {
                Some(folder) => format!("moved session {id} to folder {folder}"),
                None => format!("cleared folder for session {id}"),
            })),
            Err(err) => self.emit(AppEvent::TurnError(format!("session folder failed: {err}"))),
        }
        self.refresh_sessions();
    }

    fn add_bookmark(&mut self, message_index: usize, label: String) {
        if let Some(session) = self.session.as_ref() {
            if let Err(err) = session.add_bookmark(message_index, &label) {
                self.emit(AppEvent::TurnError(format!("bookmark failed: {err}")));
            }
        }
    }

    fn remove_bookmark(&mut self, message_index: usize) {
        if let Some(session) = self.session.as_ref() {
            if let Err(err) = session.remove_bookmark(message_index) {
                self.emit(AppEvent::TurnError(format!("bookmark failed: {err}")));
            }
        }
    }

    fn refresh_sessions(&self) {
        let entries = match self.store.list() {
            Ok(list) => list
                .into_iter()
                .map(|summary| {
                    let title = summary
                        .title
                        .clone()
                        .or_else(|| self.titles.get(&summary.id).cloned());
                    SessionEntry {
                        id: summary.id,
                        title,
                        model: summary.model,
                        messages: summary.message_count,
                        updated_at: summary.updated_at,
                        tags: summary.tags,
                        pinned: summary.pinned,
                        folder: summary.folder,
                    }
                })
                .collect(),
            Err(err) => {
                self.emit(AppEvent::TurnError(format!("session list failed: {err}")));
                Vec::new()
            }
        };
        self.emit(AppEvent::SessionsLoaded(entries));
    }
}

fn append_session_title(path: &std::path::Path, title: &str) -> Result<(), String> {
    let line = serde_json::to_string(&tipple_session::SessionEvent::custom(
        "title",
        serde_json::json!({ "title": title }),
    ))
    .map_err(|err| err.to_string())?;
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(|err| err.to_string())?;
    file.write_all(format!("{line}\n").as_bytes())
        .map_err(|err| err.to_string())
}

fn hook_denied_notice(has_pre_tool_hooks: bool, event: &AgentEvent) -> Option<(String, String)> {
    if !has_pre_tool_hooks {
        return None;
    }
    let AgentEvent::ToolOutput {
        name,
        content,
        is_error: true,
        ..
    } = event
    else {
        return None;
    };
    let rest = content.strip_prefix("permission denied for tool ")?;
    let (tool, reason) = rest.split_once(": ")?;
    if tool != name {
        return None;
    }
    Some((tool.to_string(), reason.to_string()))
}

#[derive(Debug, Clone, Default)]
struct AgentSpec {
    instructions: Option<String>,
    allowlist: Option<Vec<String>>,
    read_only: bool,
    permissions: BTreeMap<String, Permission>,
    provider: Option<String>,
    model: Option<String>,
}

fn select_provider(config: &Config, available: &[String]) -> String {
    if let Some(provider) = &config.general.default_provider {
        return provider.to_ascii_lowercase();
    }
    for preferred in ["anthropic", "openai", "openrouter"] {
        if available.iter().any(|name| name == preferred) {
            return preferred.to_string();
        }
    }
    available
        .first()
        .cloned()
        .unwrap_or_else(|| "anthropic".to_string())
}

fn select_model(config: &Config, provider: &str) -> String {
    if let Some(model) = &config.general.default_model {
        return model.clone();
    }
    tipple_provider::curated_models_for(provider)
        .first()
        .map(|model| model.id.clone())
        .unwrap_or_else(|| "default".to_string())
}

async fn run_worker(
    config: Config,
    mut commands: mpsc::UnboundedReceiver<CoreCommand>,
    events: std::sync::mpsc::Sender<AppEvent>,
) {
    let mut worker = Worker::new(config, events.clone());
    let models = if worker.demo {
        vec![ModelOption {
            provider: crate::demo::DEMO_PROVIDER.to_string(),
            id: crate::demo::DEMO_MODEL.to_string(),
        }]
    } else {
        catalog_models()
    };
    worker.emit(AppEvent::RuntimeReady {
        provider: worker.provider.clone(),
        model: worker.model.clone(),
        models,
    });
    if !worker.demo && worker.registry.names().is_empty() {
        worker.emit(AppEvent::OnboardingRequired {
            providers: tipple_provider::known_providers()
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
        });
    }
    worker.emit(AppEvent::TemplatesLoaded(worker.template_commands()));
    let plugin_hook_count = tipple_config::plugin_hooks(&tipple_config::paths().config_dir).len();
    worker.emit(AppEvent::HooksLoaded(
        worker.config.hooks.entries.len() + plugin_hook_count,
    ));
    for warning in std::mem::take(&mut worker.agent_warnings) {
        worker.emit(AppEvent::TurnError(format!("agent file: {warning}")));
    }
    worker.emit(AppEvent::AgentsLoaded(worker.agent_options()));
    worker.emit(AppEvent::SkillsLoaded(worker.skill_options()));
    worker.emit(AppEvent::AgentChanged(worker.agent.clone()));
    let mode = worker.permission_mode(&worker.agent.clone());
    worker.emit(AppEvent::PermissionMode(mode));
    worker.ensure_session();
    worker.refresh_workspace();
    let mut active: Option<ActiveTurn> = None;
    let mut cancel: Option<Cancellation> = None;

    loop {
        if let Some(turn) = active.as_mut() {
            tokio::select! {
                next = turn.events.recv() => {
                    match next {
                        Some(event) => worker.handle_agent_event(event),
                        None => {
                            if let Some(turn) = active.take() {
                                cancel = None;
                                worker.finish_turn(turn).await;
                            }
                        }
                    }
                }
                command = commands.recv() => {
                    match command {
                        Some(CoreCommand::Cancel) => {
                            if let Some(token) = &cancel {
                                token.cancel();
                            }
                        }
                        Some(CoreCommand::Approve { request_id, decision }) => {
                            worker.approvals.resolve(request_id, decision);
                        }
                        Some(CoreCommand::ResolveReview {
                            request_id,
                            response,
                        }) => {
                            worker.reviews.resolve(request_id, response);
                        }
                        Some(CoreCommand::ResolveSecondOpinion {
                            request_id,
                            override_reason,
                        }) => {
                            worker
                                .second_opinions
                                .resolve(request_id, override_reason);
                        }
                        Some(CoreCommand::SwitchModel { provider, model }) => {
                            worker.switch_model(provider, model);
                        }
                        Some(CoreCommand::RenameSession { id, title }) => {
                            worker.rename_session(id, title);
                        }
                        Some(CoreCommand::SetSessionPinned { id, pinned }) => {
                            worker.set_session_pinned(&id, pinned);
                        }
                        Some(CoreCommand::SetSessionTags { id, tags }) => {
                            worker.set_session_tags(&id, tags);
                        }
                        Some(CoreCommand::SetSessionFolder { id, folder }) => {
                            worker.set_session_folder(&id, folder);
                        }
                        Some(CoreCommand::AddBookmark {
                            message_index,
                            label,
                        }) => worker.add_bookmark(message_index, label),
                        Some(CoreCommand::RemoveBookmark { message_index }) => {
                            worker.remove_bookmark(message_index);
                        }
                        Some(CoreCommand::RefreshPermissions) => worker.emit_permissions(),
                        Some(CoreCommand::ReloadConfig(config)) => worker.reload_config(config),
                        Some(CoreCommand::TogglePermission(entry)) => {
                            worker.toggle_permission(&entry);
                            worker.emit_permissions();
                        }
                        Some(CoreCommand::RemoveSessionGrant(entry)) => {
                            worker.remove_session_grant(&entry);
                            worker.emit_permissions();
                        }
                        Some(CoreCommand::SetAgent(name)) => {
                            worker.set_agent(name);
                        }
                        Some(CoreCommand::Compact)
                        | Some(CoreCommand::CompactPreview)
                        | Some(CoreCommand::CompactWithSummary(_)) => {}
                        Some(CoreCommand::RefreshWorkspace) => worker.refresh_workspace(),
                        Some(CoreCommand::GitCommand(command)) => {
                            worker.run_git_command(&command)
                        }
                        Some(CoreCommand::GitWorkflowCommand(command)) => {
                            worker.run_git_workflow_command(&command)
                        }
                        Some(CoreCommand::UndoLast) => {}
                        Some(CoreCommand::ListCheckpoints) => worker.list_checkpoints(),
                        Some(CoreCommand::RevertToCheckpoint(_)) => {}
                        Some(CoreCommand::Rewind { .. }) => {}
                        Some(CoreCommand::RunSkill(_)) => {}
                        Some(CoreCommand::SearchSessions(query)) => worker.search_sessions(query),
                        Some(CoreCommand::ExportSession(_)) => {}
                        Some(CoreCommand::ImportSession(_)) => {}
                        Some(CoreCommand::Quit) | None => {
                            if let Some(token) = &cancel {
                                token.cancel();
                            }
                            return;
                        }
                        Some(CoreCommand::Submit(_))
                        | Some(CoreCommand::SubmitTemplate(_))
                        | Some(CoreCommand::NewSession)
                        | Some(CoreCommand::ForkSession(_))
                        | Some(CoreCommand::ForkSessionAt { .. })
                        | Some(CoreCommand::ResumeSession(_))
                        | Some(CoreCommand::ResumeSessionAt { .. })
                        | Some(CoreCommand::CreatePr { .. })
                        | Some(CoreCommand::ReviewPr { .. })
                        | Some(CoreCommand::WatchCi { .. })
                        | Some(CoreCommand::IssueCommand(_))
                        | Some(CoreCommand::CommitCommand(_))
                        | Some(CoreCommand::AuditCommand(_))
                        | Some(CoreCommand::RefreshSessions)
                        | Some(CoreCommand::DeleteSession(_))
                        | Some(CoreCommand::SaveProvider { .. })
                        | Some(CoreCommand::SaveTheme { .. })
                        | Some(CoreCommand::SaveChannel { .. })
                        | Some(CoreCommand::ChangeWorkspace(_)) => {}
                    }
                }
            }
        } else {
            match commands.recv().await {
                Some(CoreCommand::Submit(text)) => {
                    if let Some((turn, token)) = worker.start_turn(text) {
                        active = Some(turn);
                        cancel = Some(token);
                    }
                }
                Some(CoreCommand::SubmitTemplate(input)) => {
                    if let Some((turn, token)) = worker.submit_template(input) {
                        active = Some(turn);
                        cancel = Some(token);
                    }
                }
                Some(CoreCommand::Cancel) => {}
                Some(CoreCommand::Approve {
                    request_id,
                    decision,
                }) => {
                    worker.approvals.resolve(request_id, decision);
                }
                Some(CoreCommand::ResolveReview {
                    request_id,
                    response,
                }) => {
                    worker.reviews.resolve(request_id, response);
                }
                Some(CoreCommand::ResolveSecondOpinion {
                    request_id,
                    override_reason,
                }) => {
                    worker.second_opinions.resolve(request_id, override_reason);
                }
                Some(CoreCommand::SwitchModel { provider, model }) => {
                    worker.switch_model(provider, model);
                }
                Some(CoreCommand::RenameSession { id, title }) => {
                    worker.rename_session(id, title);
                }
                Some(CoreCommand::SetSessionPinned { id, pinned }) => {
                    worker.set_session_pinned(&id, pinned);
                }
                Some(CoreCommand::SetSessionTags { id, tags }) => {
                    worker.set_session_tags(&id, tags);
                }
                Some(CoreCommand::SetSessionFolder { id, folder }) => {
                    worker.set_session_folder(&id, folder);
                }
                Some(CoreCommand::AddBookmark {
                    message_index,
                    label,
                }) => worker.add_bookmark(message_index, label),
                Some(CoreCommand::RemoveBookmark { message_index }) => {
                    worker.remove_bookmark(message_index);
                }
                Some(CoreCommand::SetAgent(name)) => worker.set_agent(name),
                Some(CoreCommand::Compact) => worker.compact_history().await,
                Some(CoreCommand::CompactPreview) => worker.compact_preview().await,
                Some(CoreCommand::CompactWithSummary(summary)) => {
                    worker.compact_history_with_summary(Some(summary)).await
                }
                Some(CoreCommand::RefreshWorkspace) => worker.refresh_workspace(),
                Some(CoreCommand::GitCommand(command)) => worker.run_git_command(&command),
                Some(CoreCommand::GitWorkflowCommand(command)) => {
                    worker.run_git_workflow_command(&command)
                }
                Some(CoreCommand::UndoLast) => worker.undo_checkpoints(None),
                Some(CoreCommand::ListCheckpoints) => worker.list_checkpoints(),
                Some(CoreCommand::RevertToCheckpoint(id)) => worker.undo_checkpoints(Some(id)),
                Some(CoreCommand::Rewind {
                    keep_user_messages,
                    revert_checkpoint,
                }) => worker.rewind(keep_user_messages, revert_checkpoint),
                Some(CoreCommand::SearchSessions(query)) => worker.search_sessions(query),
                Some(CoreCommand::ExportSession(id)) => worker.export_session(id),
                Some(CoreCommand::ImportSession(path)) => worker.import_session(path),
                Some(CoreCommand::RunSkill(name)) => {
                    if let Some((turn, token)) = worker.run_skill(name) {
                        active = Some(turn);
                        cancel = Some(token);
                    }
                }
                Some(CoreCommand::NewSession) => worker.new_session(),
                Some(CoreCommand::ForkSession(label)) => worker.fork_session(label.as_deref()),
                Some(CoreCommand::ForkSessionAt {
                    user_messages,
                    from_user,
                    label,
                }) => worker.fork_session_at(user_messages, from_user, label.as_deref()),
                Some(CoreCommand::ResumeSession(id)) => worker.resume_session(&id),
                Some(CoreCommand::ResumeSessionAt { id, message_index }) => {
                    worker.resume_session_at(&id, Some(message_index))
                }
                Some(CoreCommand::CreatePr { title }) => worker.create_pr(title),
                Some(CoreCommand::ReviewPr { number, apply }) => worker.review_pr(number, apply),
                Some(CoreCommand::WatchCi { number, once, fix }) => {
                    worker.watch_ci(number, once, fix)
                }
                Some(CoreCommand::IssueCommand(raw)) => worker.issue_command(raw),
                Some(CoreCommand::CommitCommand(raw)) => worker.commit_command(raw),
                Some(CoreCommand::AuditCommand(raw)) => worker.audit_command(raw),
                Some(CoreCommand::RefreshSessions) => worker.refresh_sessions(),
                Some(CoreCommand::DeleteSession(id)) => worker.delete_session(&id),
                Some(CoreCommand::SaveProvider {
                    provider,
                    api_key,
                    model,
                }) => worker.save_provider(provider, api_key, model),
                Some(CoreCommand::SaveTheme { theme }) => worker.save_theme(theme),
                Some(CoreCommand::SaveChannel { channel }) => worker.save_channel(channel),
                Some(CoreCommand::ChangeWorkspace(path)) => worker.change_workspace(path),
                Some(CoreCommand::ReloadConfig(config)) => worker.reload_config(config),
                Some(CoreCommand::RefreshPermissions) => worker.emit_permissions(),
                Some(CoreCommand::TogglePermission(entry)) => {
                    worker.toggle_permission(&entry);
                    worker.emit_permissions();
                }
                Some(CoreCommand::RemoveSessionGrant(entry)) => {
                    worker.remove_session_grant(&entry);
                    worker.emit_permissions();
                }
                Some(CoreCommand::Quit) | None => return,
            }
        }
    }
}

pub struct CoreRuntime {
    commands: mpsc::UnboundedSender<CoreCommand>,
    events: std::sync::mpsc::Receiver<AppEvent>,
    worker: Option<JoinHandle<()>>,
}

impl CoreRuntime {
    pub fn start(config: Config) -> Result<Self, String> {
        let (command_tx, command_rx) = mpsc::unbounded_channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("tipple-core".to_string())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(_) => return,
                };
                runtime.block_on(run_worker(config, command_rx, event_tx));
            })
            .map_err(|err| err.to_string())?;
        Ok(Self {
            commands: command_tx,
            events: event_rx,
            worker: Some(worker),
        })
    }

    pub fn send(&self, command: CoreCommand) {
        let _ = self.commands.send(command);
    }

    pub fn try_recv(&self) -> Option<AppEvent> {
        self.events.try_recv().ok()
    }

    pub fn shutdown(&mut self) {
        let _ = self.commands.send(CoreCommand::Quit);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for CoreRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Effect, Event as TuiEvent, Status, TuiState};
    use futures_util::stream;
    use std::collections::VecDeque;
    use tipple_provider::{ChatRequest, ChatStream, ModelInfo, Provider, StreamEvent, TokenUsage};
    use tipple_tools::ToolError;

    struct ScriptedProvider {
        events: Mutex<VecDeque<Vec<Result<StreamEvent, ProviderError>>>>,
    }

    type ProviderError = tipple_provider::ProviderError;

    impl ScriptedProvider {
        fn new(responses: Vec<Vec<Result<StreamEvent, ProviderError>>>) -> Self {
            Self {
                events: Mutex::new(responses.into()),
            }
        }
    }

    #[async_trait::async_trait]
    impl Provider for ScriptedProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(vec![ModelInfo::new("mock-1", "mock", 4096)])
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            let events: Vec<Result<StreamEvent, ProviderError>> =
                self.events.lock().unwrap().pop_front().unwrap_or_default();
            Ok(Box::pin(stream::iter(events)))
        }
    }

    fn text_turn(text: &str) -> Vec<Result<StreamEvent, ProviderError>> {
        vec![
            Ok(StreamEvent::TextDelta {
                text: text.to_string(),
            }),
            Ok(StreamEvent::Usage(TokenUsage {
                input_tokens: 12,
                output_tokens: 6,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
            })),
            Ok(StreamEvent::Done {
                stop_reason: tipple_provider::StopReason::EndTurn,
            }),
        ]
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn permission_overrides_apply_to_agent_tools() {
        let config = Config::default();
        let runtime = PermissionRuntime::with_config_path(
            &config,
            PathBuf::from("."),
            std::env::temp_dir().join("tipple-agent-permission-test.toml"),
        );
        let overrides = BTreeMap::from([("shell".to_string(), Permission::Deny)]);
        assert_eq!(
            runtime.resolve_with_overrides(
                "shell",
                &json!({"command": "echo hi"}),
                Permission::Allow,
                &overrides,
            ),
            Permission::Deny
        );
    }

    #[test]
    fn mock_provider_streams_through_the_reducer() {
        let provider = Arc::new(ScriptedProvider::new(vec![text_turn("hello from core")]));
        let tools = Arc::new(ToolRegistry::new());
        let agent = AgentLoop::new(
            provider,
            tools,
            LoopConfig::for_provider("mock", "mock-1"),
            PathBuf::from("."),
        );
        let mut state = TuiState::new();
        state.apply(TuiEvent::App(AppEvent::MessageStarted(Role::Assistant)));
        block_on(async {
            let (mut rx, handle) =
                agent.run_in_background(vec![Message::user("hi")], Cancellation::new());
            while let Some(event) = rx.recv().await {
                for app_event in agent_event_to_app_events(event) {
                    state.apply(TuiEvent::App(app_event));
                }
            }
            let _ = handle.await;
        });
        state.apply(TuiEvent::App(AppEvent::MessageCompleted));
        let text = state.messages[0].text();
        assert!(text.contains("hello from core"));
        assert_eq!(state.status, Status::Idle);
        assert_eq!(state.tokens(), 18);
    }

    #[test]
    fn gated_tool_waits_for_approval_and_reports_through_reducer() {
        let (tx, rx) = std::sync::mpsc::channel();
        let approvals = Arc::new(ApprovalState::new(tx));
        let mut config = Config::default();
        config
            .tools
            .permissions
            .insert("read".to_string(), Permission::Ask);
        let registry = build_tool_registry(&config, approvals.clone());
        let input = serde_json::json!({"path": "Cargo.toml"});
        let mut state = TuiState::new();
        let result = std::thread::scope(|scope| {
            let exec = scope.spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                runtime.block_on(async {
                    registry
                        .execute("read", input.clone(), &ToolContext::new("."))
                        .await
                })
            });
            let request = rx.recv().expect("approval request");
            let (request_id, tool) = match request {
                AppEvent::PermissionRequested {
                    request_id, tool, ..
                } => (request_id, tool),
                other => panic!("unexpected event: {other:?}"),
            };
            assert_eq!(tool, "read");
            state.apply(TuiEvent::App(AppEvent::PermissionRequested {
                request_id,
                tool: tool.clone(),
                input: "{}".to_string(),
            }));
            assert!(state.approval.is_some());
            let effects = state.apply(TuiEvent::Key(crossterm::event::KeyEvent::new(
                crossterm::event::KeyCode::Char('y'),
                crossterm::event::KeyModifiers::NONE,
            )));
            assert_eq!(effects.len(), 1);
            if let Effect::Approve {
                request_id,
                decision,
            } = effects[0]
            {
                approvals.resolve(request_id, decision);
            } else {
                panic!("expected approve effect");
            }
            exec.join().unwrap()
        });
        assert!(!state.quit);
        if let tipple_tools::Execution::Completed(output) = result {
            assert!(!output.is_error, "tool output: {}", output.content);
        } else {
            panic!("expected completed execution");
        }
    }

    #[test]
    fn denied_tool_returns_error_output() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (tx, _rx) = std::sync::mpsc::channel();
            let approvals = Arc::new(ApprovalState::new(tx));
            let mut config = Config::default();
            config.tools.default = Permission::Deny;
            let registry = build_tool_registry(&config, approvals);
            let result = registry
                .execute(
                    "read",
                    serde_json::json!({"path": "Cargo.toml"}),
                    &ToolContext::new("."),
                )
                .await;
            match result {
                tipple_tools::Execution::Completed(output) => assert!(output.is_error),
                other => panic!("unexpected execution: {other:?}"),
            }
        });
    }

    #[test]
    fn restored_messages_convert_roles_and_skip_empty() {
        let msg = Message::user("hello");
        let restored = to_restored(&msg).unwrap();
        assert_eq!(restored.role, Role::User);
        assert_eq!(restored.text, "hello");
        let tool_only = Message::new(
            ProviderRole::Assistant,
            vec![tipple_provider::Content::tool_use(
                "1",
                "read",
                serde_json::json!({}),
            )],
        );
        assert!(to_restored(&tool_only).is_none());
    }

    #[test]
    fn resumed_history_repairs_dangling_tool_calls() {
        let dangling = vec![
            Message::user("list files"),
            Message::new(
                ProviderRole::Assistant,
                vec![tipple_provider::Content::tool_use(
                    "call_1",
                    "shell",
                    serde_json::json!({"command": "ls"}),
                )],
            ),
        ];
        let repaired = repaired_history(dangling.clone());
        assert_eq!(repaired.len(), 3);
        let last = repaired.last().unwrap();
        assert_eq!(last.role, ProviderRole::Tool);
        match &last.content[0] {
            tipple_provider::Content::ToolResult {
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
        let answered = repaired_history(repaired);
        assert_eq!(answered.len(), 3);
    }

    #[test]
    fn catalog_models_covers_known_providers() {
        let models = catalog_models();
        assert!(models.iter().any(|model| model.provider == "anthropic"));
        assert!(models.iter().any(|model| model.id == "gpt-5"));
    }

    #[allow(dead_code)]
    fn unused_tool_error(_: ToolError) {}

    #[test]
    fn model_fallback_event_maps_to_app_event() {
        let events = agent_event_to_app_events(AgentEvent::ModelFallback {
            from: "claude-sonnet".to_string(),
            to: "claude-haiku".to_string(),
            reason: "overloaded".to_string(),
        });
        assert_eq!(
            events,
            vec![AppEvent::ModelFallback {
                from: "claude-sonnet".to_string(),
                to: "claude-haiku".to_string(),
                reason: "overloaded".to_string(),
            }]
        );
    }

    #[test]
    fn permission_runtime_persists_patterns_and_resets_session_grants() {
        let dir = std::env::temp_dir().join(format!("tipple-permissions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let workspace = dir.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        let config_path = dir.join("config.toml");
        let config = Config::default();
        let mut runtime =
            PermissionRuntime::with_config_path(&config, workspace.clone(), config_path.clone());
        runtime.allow_pattern("shell", "cargo *");
        let raw = std::fs::read_to_string(&config_path).expect("saved config");
        assert!(raw.contains("cargo *"));
        let entries = runtime.entries();
        assert!(entries.iter().any(|entry| entry.tool == "shell"
            && entry.pattern == "cargo *"
            && entry.decision == "allow"
            && entry.source == "config"));
        assert!(entries
            .iter()
            .any(|entry| entry.source == "session" && entry.pattern == "cargo *"));
        let allowed = runtime.resolve(
            "shell",
            &serde_json::json!({"command": "cargo test"}),
            Permission::Ask,
        );
        assert_eq!(allowed, Permission::Allow);
        let other = runtime.resolve(
            "shell",
            &serde_json::json!({"command": "rm -rf src"}),
            Permission::Ask,
        );
        assert_eq!(other, Permission::Ask);

        runtime.clear_session_grants();
        let entries = runtime.entries();
        assert!(!entries.iter().any(|entry| entry.source == "session"));
        assert!(entries
            .iter()
            .any(|entry| entry.source == "config" && entry.pattern == "cargo *"));
        let still_allowed = runtime.resolve(
            "shell",
            &serde_json::json!({"command": "cargo test"}),
            Permission::Ask,
        );
        assert_eq!(still_allowed, Permission::Allow);

        let config_entry = entries
            .iter()
            .find(|entry| entry.source == "config" && entry.pattern == "cargo *")
            .cloned()
            .unwrap();
        assert!(runtime.toggle(&config_entry));
        let decision = runtime
            .entries()
            .into_iter()
            .find(|entry| entry.source == "config" && entry.pattern == "cargo *")
            .map(|entry| entry.decision)
            .unwrap();
        assert_eq!(decision, "ask");
        let now_asks = runtime.resolve(
            "shell",
            &serde_json::json!({"command": "cargo test"}),
            Permission::Ask,
        );
        assert_eq!(now_asks, Permission::Ask);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn budget_events_map_to_micros_and_suppress_duplicate_error() {
        let warning = agent_event_to_app_events(AgentEvent::BudgetWarning {
            scope: "session".to_string(),
            spent_usd: 0.82,
            cap_usd: 1.0,
        });
        assert_eq!(
            warning,
            vec![AppEvent::BudgetWarning {
                scope: "session".to_string(),
                spent_micros: 820_000,
                cap_micros: 1_000_000,
            }]
        );
        let exceeded = agent_event_to_app_events(AgentEvent::BudgetExceeded {
            scope: "daily".to_string(),
            spent_usd: 2.0,
            cap_usd: 2.0,
        });
        assert_eq!(
            exceeded,
            vec![AppEvent::BudgetExceeded {
                scope: "daily".to_string(),
                spent_micros: 2_000_000,
                cap_micros: 2_000_000,
            }]
        );
        let error = agent_event_to_app_events(AgentEvent::Error {
            message: "daily budget exceeded: $2.0000 of $2.0000".to_string(),
        });
        assert!(error.is_empty());
        let other = agent_event_to_app_events(AgentEvent::Error {
            message: "network down".to_string(),
        });
        assert_eq!(other, vec![AppEvent::TurnError("network down".to_string())]);
    }

    #[test]
    fn hook_denied_notice_matches_tool_and_matcher() {
        let event = AgentEvent::ToolOutput {
            id: "c1".to_string(),
            name: "write".to_string(),
            content: "permission denied for tool write: blocked by policy".to_string(),
            is_error: true,
            display: tipple_tools::ToolDisplay::new(
                tipple_tools::ToolKind::Other,
                "write".to_string(),
            ),
        };
        assert_eq!(
            hook_denied_notice(true, &event),
            Some(("write".to_string(), "blocked by policy".to_string()))
        );
        assert!(hook_denied_notice(false, &event).is_none());
        let other = AgentEvent::ToolOutput {
            id: "c2".to_string(),
            name: "shell".to_string(),
            content: "permission denied for tool write: blocked by policy".to_string(),
            is_error: true,
            display: tipple_tools::ToolDisplay::new(
                tipple_tools::ToolKind::Other,
                "shell".to_string(),
            ),
        };
        assert!(hook_denied_notice(true, &other).is_none());
    }

    #[test]
    fn safeguard_confirmation_uses_the_actual_tool_name() {
        use tipple_safeguard::Confirmer as _;
        let (tx, rx) = std::sync::mpsc::channel();
        let approvals = Arc::new(ApprovalState::new(tx));
        let confirmer = ApprovalConfirmer {
            approvals: approvals.clone(),
        };
        let finding = tipple_safeguard::Finding {
            rule: "crack.tool".to_string(),
            category: tipple_safeguard::Category::Cracking,
            matched: "hashcat".to_string(),
            reason: "test".to_string(),
            alternative: "test".to_string(),
        };
        let handle = std::thread::spawn(move || {
            block_on(confirmer.confirm(&finding, tipple_safeguard::Surface::Tool, Some("shell")))
        });
        let event = rx.recv().unwrap();
        let AppEvent::PermissionRequested {
            request_id, tool, ..
        } = event
        else {
            panic!("expected permission request");
        };
        assert_eq!(tool, "shell");
        approvals.resolve(request_id, ApprovalDecision::Deny);
        assert!(!handle.join().unwrap());
    }

    #[test]
    fn append_session_title_round_trips_through_the_store() {
        let dir = std::env::temp_dir().join(format!("tipple-core-title-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let store = SessionStore::new(&dir);
        let session = store
            .create(dir.display().to_string(), "m".to_string())
            .unwrap();
        let id = session.id().to_string();
        append_session_title(&store.session_path(&id), "Build green").unwrap();
        let listed = store.list().unwrap();
        assert_eq!(listed[0].title.as_deref(), Some("Build green"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fork_cutoff_keeps_the_whole_highlighted_turn() {
        let messages = vec![
            Message::user("first prompt"),
            Message::assistant("calling tool"),
            Message::new(ProviderRole::Tool, Vec::new()),
            Message::assistant("final answer"),
            Message::user("second prompt"),
            Message::assistant("second answer"),
        ];
        assert_eq!(fork_cutoff(&messages, 1, true), Some(1));
        assert_eq!(fork_cutoff(&messages, 1, false), Some(4));
        assert_eq!(fork_cutoff(&messages, 2, true), Some(5));
        assert_eq!(fork_cutoff(&messages, 2, false), Some(6));
        assert_eq!(fork_cutoff(&messages, 0, false), None);
        assert_eq!(fork_cutoff(&messages, 3, true), None);
    }
}
