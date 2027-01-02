use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use futures_util::future::join_all;
use serde_json::{json, Value};
use tipple_config::{AgentDefinition, AgentLoader, ModelRoleConfig, Permission};
use tipple_provider::{Message, Provider, Role, StopReason, TokenUsage};
use tipple_sandbox::Sandbox;
use tipple_session::{Session, SessionStore};
use tipple_tools::{Tool, ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput, ToolRegistry};

use crate::agent::{AgentLoop, EventSink};
use crate::cancel::Cancellation;
use crate::config::LoopConfig;
use crate::event::AgentEvent;
use crate::routing::{resolve_role_routes, ModelRole};

static SUBAGENT_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentType {
    General,
    Explore,
    Plan,
    Testgen,
}

impl SubagentType {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "" | "general" => Some(Self::General),
            "explore" => Some(Self::Explore),
            "plan" => Some(Self::Plan),
            "testgen" => Some(Self::Testgen),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Explore => "explore",
            Self::Plan => "plan",
            Self::Testgen => "testgen",
        }
    }

    pub fn read_only(&self) -> bool {
        matches!(self, Self::Explore | Self::Plan)
    }

    pub fn system_prompt(&self) -> &'static str {
        match self {
            Self::General => {
                "You are a general-purpose subagent. Complete the assigned task using the available tools and return a concise final answer."
            }
            Self::Explore => {
                "You are an explore subagent. Search and read the codebase with the available read-only tools and return a concise report of what you found. Do not attempt to modify files."
            }
            Self::Plan => {
                "You are a planning subagent. Inspect the codebase with the available read-only tools and return a concrete step-by-step plan. Do not attempt to modify files."
            }
            Self::Testgen => {
                "You are in test-generation mode. Write tests for existing code: read the target files and their uncovered paths, add or update test files only, match the project's test framework and conventions, run the tests to verify they pass, and never modify production source files. Report which tests you added and what they cover."
            }
        }
    }
}

pub struct SubagentTool {
    provider: Arc<dyn Provider>,
    providers: BTreeMap<String, Arc<dyn Provider>>,
    tools: ToolRegistry,
    parent_sandbox: Arc<Sandbox>,
    pub(crate) config: LoopConfig,
    cwd: PathBuf,
    sink: EventSink,
    cancel: Cancellation,
    parent_session: Option<Arc<Session>>,
    session_store: Arc<SessionStore>,
    custom_agents: BTreeMap<String, AgentDefinition>,
    pub(crate) agent_types: Vec<String>,
    description: String,
}

impl SubagentTool {
    pub fn new(
        provider: Arc<dyn Provider>,
        parent_tools: ToolRegistry,
        config: LoopConfig,
        cwd: PathBuf,
        sink: EventSink,
        cancel: Cancellation,
        parent_session: Option<Arc<Session>>,
    ) -> Self {
        let parent_sandbox = parent_tools.sandbox().clone();
        let tools = parent_tools.subset(
            None,
            &["task", "parallel_tasks", "team_task", "team_parallel"],
            parent_sandbox.clone(),
        );
        let session_store = Arc::new(match &parent_session {
            Some(session) => session.store().clone(),
            None => SessionStore::default_store(),
        });
        let report = AgentLoader::from_env(&cwd).load();
        for warning in &report.warnings {
            let _ = sink.send(AgentEvent::Error {
                message: format!("agent file: {warning}"),
            });
        }
        let custom_agents: BTreeMap<String, AgentDefinition> = report
            .agents
            .into_iter()
            .map(|agent| (agent.name.clone(), agent))
            .collect();
        let mut agent_types = vec![
            "general".to_string(),
            "explore".to_string(),
            "plan".to_string(),
            "testgen".to_string(),
        ];
        for name in custom_agents.keys() {
            if !agent_types.contains(name) {
                agent_types.push(name.clone());
            }
        }
        let description = format!(
            "Run a subagent on a self-contained task and return its final answer plus token usage. Agent types: {}.",
            agent_types.join(", ")
        );
        Self {
            provider,
            providers: BTreeMap::new(),
            tools,
            parent_sandbox,
            config,
            cwd,
            sink,
            cancel,
            parent_session,
            session_store,
            custom_agents,
            agent_types,
            description,
        }
    }

    pub fn with_providers(mut self, providers: BTreeMap<String, Arc<dyn Provider>>) -> Self {
        self.providers = providers
            .into_iter()
            .map(|(name, provider)| (name.to_ascii_lowercase(), provider))
            .collect();
        self
    }

    fn effective_roles(&self) -> tipple_config::ModelRolesConfig {
        self.config
            .roles
            .clone()
            .or_else(|| tipple_config::load().ok().map(|config| config.roles))
            .unwrap_or_default()
    }

    fn effective_fallbacks(&self) -> Vec<String> {
        if self.config.fallback_models.is_empty() {
            tipple_config::load()
                .map(|config| config.general.fallback_models)
                .unwrap_or_default()
        } else {
            self.config.fallback_models.clone()
        }
    }

    fn subagent_routes(
        &self,
        tool_name: &str,
        specific: Option<(String, Option<String>)>,
    ) -> (Vec<crate::routing::Route>, tipple_config::ModelRolesConfig) {
        let mut roles = self.effective_roles();
        if let Some((model, provider)) = specific {
            let fallback = roles
                .tools
                .get(tool_name)
                .map(|config| config.fallback.clone())
                .unwrap_or_else(|| roles.subagent.fallback.clone());
            roles.tools.insert(
                tool_name.to_string(),
                ModelRoleConfig {
                    model: Some(model),
                    provider,
                    reasoning_effort: None,
                    tier: None,
                    fallback,
                },
            );
        }
        let mut names: BTreeSet<String> = self
            .providers
            .keys()
            .map(|name| name.to_ascii_lowercase())
            .collect();
        names.insert(self.provider.name().to_ascii_lowercase());
        let routes = resolve_role_routes(
            &roles,
            &self.effective_fallbacks(),
            self.provider.name(),
            &self.config.model,
            ModelRole::Subagent,
            Some(tool_name),
            &names,
        );
        (routes, roles)
    }

    fn child_config(&self, system: String, model: &str, max_turns: usize) -> LoopConfig {
        let mut child = LoopConfig::for_provider(self.provider.name(), model);
        child.system = Some(system);
        child.max_tokens = self.config.max_tokens;
        child.temperature = self.config.temperature;
        child.thinking_budget_tokens = self.config.thinking_budget_tokens;
        child.input_cost_per_million = self.config.input_cost_per_million;
        child.output_cost_per_million = self.config.output_cost_per_million;
        child.max_turns = max_turns;
        child.compaction_enabled = self.config.compaction_enabled;
        child.compaction_threshold = self.config.compaction_threshold;
        child.compaction_keep_recent_turns = self.config.compaction_keep_recent_turns;
        child.context_window = self.config.context_window;
        child.subagents_enabled = false;
        child.fallback_models = self.effective_fallbacks();
        child.roles = Some(self.effective_roles());
        let loaded_safeguard = tipple_config::load()
            .map(|config| config.safeguard)
            .unwrap_or_default();
        child.safeguard =
            crate::config::effective_safeguard_config(&self.config.safeguard, &loaded_safeguard);
        child.safeguard_confirmer = self.config.safeguard_confirmer.clone();
        child.safeguard_audit_path = self.config.safeguard_audit_path.clone();
        child
    }
}

#[async_trait::async_trait]
impl Tool for SubagentTool {
    fn name(&self) -> &str {
        "task"
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "prompt": {"type": "string", "description": "Task for the subagent"},
                "type": {
                    "type": "string",
                    "enum": self.agent_types,
                    "default": "general"
                }
            },
            "required": ["prompt"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let prompt = input
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing prompt".to_string()))?;
        let kind_text = input
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("general");
        let subagent_id = format!(
            "subagent-{}",
            SUBAGENT_COUNTER.fetch_add(1, Ordering::SeqCst)
        );
        let run = self
            .run_subagent(prompt, kind_text, subagent_id, "task")
            .await?;
        let cost = run
            .cost_usd
            .map(|value| format!(" · ${value:.4}"))
            .unwrap_or_default();
        let content = format!(
            "{}\n\n[subagent {} · {} turns · {} in / {} out tokens{cost}]",
            run.final_text, run.subagent_id, run.turns, run.input_tokens, run.output_tokens
        );
        let preview: String = run.final_text.chars().take(200).collect();
        let display = ToolDisplay::new(
            ToolKind::Other,
            format!("task:{} ({})", run.kind_label, run.subagent_id),
        )
        .with_preview(preview);
        Ok(ToolOutput {
            content,
            is_error: run.is_error,
            display,
            images: Vec::new(),
            usage: Some(TokenUsage {
                input_tokens: run.input_tokens,
                output_tokens: run.output_tokens,
                cache_creation_input_tokens: run.cache_creation_input_tokens,
                cache_read_input_tokens: run.cache_read_input_tokens,
            }),
            cost_usd: run.cost_usd,
        })
    }
}

pub(crate) struct SubagentRun {
    pub(crate) subagent_id: String,
    pub(crate) kind_label: String,
    pub(crate) final_text: String,
    pub(crate) turns: usize,
    pub(crate) input_tokens: u32,
    pub(crate) output_tokens: u32,
    pub(crate) cache_creation_input_tokens: u32,
    pub(crate) cache_read_input_tokens: u32,
    pub(crate) cost_usd: Option<f64>,
    pub(crate) status: &'static str,
    pub(crate) is_error: bool,
    pub(crate) history: Vec<Message>,
}

#[derive(Debug, Default)]
pub(crate) struct SubagentOverrides {
    pub model: Option<String>,
    pub max_turns: Option<usize>,
    pub role_note: Option<String>,
    pub history: Vec<Message>,
}

impl SubagentTool {
    async fn run_subagent(
        &self,
        prompt: &str,
        kind_text: &str,
        subagent_id: String,
        tool_name: &str,
    ) -> Result<SubagentRun, ToolError> {
        self.run_with(
            prompt,
            kind_text,
            subagent_id,
            tool_name,
            SubagentOverrides::default(),
        )
        .await
    }

    pub(crate) async fn run_with(
        &self,
        prompt: &str,
        kind_text: &str,
        subagent_id: String,
        tool_name: &str,
        overrides: SubagentOverrides,
    ) -> Result<SubagentRun, ToolError> {
        let custom = self.custom_agents.get(kind_text).cloned();
        let builtin = if custom.is_none() {
            Some(SubagentType::parse(kind_text).ok_or_else(|| {
                ToolError::InvalidArgs(format!("unknown subagent type: {kind_text}"))
            })?)
        } else {
            None
        };
        let kind_label = match (&custom, builtin) {
            (Some(agent), _) => agent.name.clone(),
            (None, Some(kind)) => kind.as_str().to_string(),
            (None, None) => kind_text.to_string(),
        };
        let configured_model = overrides
            .model
            .clone()
            .or_else(|| self.config.subagent_models.get(&kind_label).cloned());
        let specific_model = match (&custom, builtin) {
            (Some(agent), _) => agent
                .model
                .clone()
                .map(|model| (model, agent.provider.clone()))
                .or_else(|| configured_model.map(|model| (model, None))),
            (None, _) => configured_model.map(|model| (model, None)),
        };
        let (routes, child_roles) = self.subagent_routes(tool_name, specific_model);
        let model = routes
            .first()
            .map(|route| route.model.clone())
            .unwrap_or_else(|| self.config.model.clone());
        let max_turns = overrides
            .max_turns
            .map(|turns| turns.max(1))
            .or_else(|| {
                self.config
                    .subagent_type_max_turns
                    .get(&kind_label)
                    .copied()
            })
            .unwrap_or(self.config.subagent_max_turns);
        let (system_prompt, read_only, tool_allowlist, permissions) = match (&custom, builtin) {
            (Some(agent), _) => {
                let prompt = if agent.prompt.trim().is_empty() {
                    format!("You are the {} subagent. Complete the assigned task using the available tools and return a concise final answer.", agent.name)
                } else {
                    format!(
                        "{}\n\nYou are the {} subagent working for a parent agent. Return a concise final answer and do not ask follow-up questions.",
                        agent.prompt.trim(),
                        agent.name
                    )
                };
                (
                    prompt,
                    false,
                    agent.tools.clone(),
                    agent.permissions.clone(),
                )
            }
            (None, Some(kind)) => (
                format!(
                    "{}\n\nYou are a {} subagent working for a parent agent. Return a concise final answer and do not ask follow-up questions.",
                    kind.system_prompt(),
                    kind.as_str()
                ),
                kind.read_only(),
                None,
                BTreeMap::new(),
            ),
            (None, None) => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown subagent type: {kind_text}"
                )));
            }
        };

        let system_prompt = match &overrides.role_note {
            Some(note) if !note.trim().is_empty() => {
                format!("{system_prompt}\n\n{}", note.trim())
            }
            _ => system_prompt,
        };

        let child_sandbox = Arc::new(self.parent_sandbox.subagent_view());
        let include_refs: Option<Vec<&str>> = match &tool_allowlist {
            Some(names) => Some(names.iter().map(String::as_str).collect()),
            None if read_only => Some(vec!["read", "glob", "grep"]),
            None => None,
        };
        let mut child_registry = self.tools.subset(
            include_refs.as_deref(),
            &["task", "parallel_tasks", "team_task", "team_parallel"],
            child_sandbox,
        );
        for (tool, permission) in permissions {
            child_registry.set_permission(tool, permission);
        }
        let child_tools = Arc::new(child_registry);
        let mut child_config = self.child_config(system_prompt, &model, max_turns);
        child_config.roles = Some(child_roles);
        child_config.role = Some("subagent".to_string());
        child_config.role_tool = Some(tool_name.to_string());
        let cwd_text = self.cwd.to_string_lossy().to_string();
        let child_session = match &self.parent_session {
            Some(parent) => self
                .session_store
                .create_child(&cwd_text, &model, parent.id())
                .ok()
                .map(Arc::new),
            None => self
                .session_store
                .create(&cwd_text, &model)
                .ok()
                .map(Arc::new),
        };
        let mut child_loop = AgentLoop::new(
            self.provider.clone(),
            child_tools,
            child_config,
            self.cwd.clone(),
        )
        .with_providers(self.providers.clone());
        if let Some(session) = child_session {
            child_loop = child_loop.with_session(session);
        }

        let (child_sink, mut child_receiver) = tokio::sync::mpsc::unbounded_channel();
        let parent_sink = self.sink.clone();
        let tag = subagent_id.clone();
        let forwarder = tokio::spawn(async move {
            while let Some(event) = child_receiver.recv().await {
                let _ = parent_sink.send(AgentEvent::SubagentEvent {
                    subagent_id: tag.clone(),
                    event: Box::new(event),
                });
            }
        });

        let child_cancel = Cancellation::new();
        if self.cancel.is_cancelled() {
            child_cancel.cancel();
        }
        let parent_cancel = self.cancel.clone();
        let child_cancel_signal = child_cancel.clone();
        let cancel_watcher = tokio::spawn(async move {
            parent_cancel.cancelled().await;
            child_cancel_signal.cancel();
        });
        let timeout_secs = self.config.subagent_timeout_secs.max(1);
        let mut messages = overrides.history;
        messages.push(Message::user(prompt));
        let mut timed_out = false;
        let outcome = {
            let run_future = child_loop.run(messages, &child_sink, &child_cancel);
            tokio::pin!(run_future);
            tokio::select! {
                result = &mut run_future => Some(result),
                _ = tokio::time::sleep(std::time::Duration::from_secs(timeout_secs)) => {
                    timed_out = true;
                    child_cancel.cancel();
                    tokio::time::timeout(std::time::Duration::from_millis(500), &mut run_future)
                        .await
                        .ok()
                }
            }
        };
        cancel_watcher.abort();
        drop(child_sink);
        let _ = forwarder.await;
        let Some(outcome) = outcome else {
            return Ok(SubagentRun {
                subagent_id,
                kind_label,
                final_text: format!("subagent timed out after {timeout_secs}s"),
                turns: 0,
                input_tokens: 0,
                output_tokens: 0,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
                cost_usd: None,
                status: "timeout",
                is_error: true,
                history: Vec::new(),
            });
        };

        let mut final_text = outcome
            .messages
            .iter()
            .rev()
            .find(|message| message.role == Role::Assistant)
            .map(Message::text)
            .unwrap_or_default();
        let cancelled = outcome.stop_reason == StopReason::Cancelled;
        if final_text.trim().is_empty() && cancelled {
            final_text = "subagent cancelled".to_string();
        }
        if timed_out {
            final_text = format!("subagent timed out after {timeout_secs}s");
        }
        let status = if timed_out {
            "timeout"
        } else {
            match outcome.stop_reason {
                StopReason::Cancelled => "cancelled",
                StopReason::Unknown | StopReason::PauseTurn => "error",
                _ => "ok",
            }
        };
        Ok(SubagentRun {
            subagent_id,
            kind_label,
            final_text,
            turns: outcome.turns,
            input_tokens: outcome.usage.input_tokens,
            output_tokens: outcome.usage.output_tokens,
            cache_creation_input_tokens: outcome.usage.cache_creation_input_tokens,
            cache_read_input_tokens: outcome.usage.cache_read_input_tokens,
            cost_usd: outcome.cost_usd,
            status,
            is_error: status != "ok",
            history: outcome.messages,
        })
    }
}

pub struct ParallelTasksTool {
    inner: SubagentTool,
    description: String,
}

impl ParallelTasksTool {
    pub fn new(
        provider: Arc<dyn Provider>,
        parent_tools: ToolRegistry,
        config: LoopConfig,
        cwd: PathBuf,
        sink: EventSink,
        cancel: Cancellation,
        parent_session: Option<Arc<Session>>,
    ) -> Self {
        let inner = SubagentTool::new(
            provider,
            parent_tools,
            config,
            cwd,
            sink,
            cancel,
            parent_session,
        );
        let description = format!(
            "Run up to {} subagents concurrently and return an ordered combined result. Agent types: {}.",
            inner.config.subagent_max_parallel.max(1),
            inner.agent_types.join(", ")
        );
        Self { inner, description }
    }
}

fn child_error_entry(index: usize, subagent_id: String, message: String) -> Value {
    json!({
        "index": index,
        "status": "error",
        "subagent_id": subagent_id,
        "final_answer": "",
        "error": message,
        "turns": 0,
        "input_tokens": 0,
        "output_tokens": 0,
        "cost_usd": null
    })
}

impl ParallelTasksTool {
    pub fn with_providers(mut self, providers: BTreeMap<String, Arc<dyn Provider>>) -> Self {
        self.inner = self.inner.with_providers(providers);
        self
    }
}

#[async_trait::async_trait]
impl Tool for ParallelTasksTool {
    fn name(&self) -> &str {
        "parallel_tasks"
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "tasks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "prompt": {"type": "string", "description": "Task for the subagent"},
                            "type": {
                                "type": "string",
                                "enum": self.inner.agent_types,
                                "default": "general"
                            }
                        },
                        "required": ["prompt"]
                    }
                }
            },
            "required": ["tasks"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let tasks = input
            .get("tasks")
            .and_then(Value::as_array)
            .ok_or_else(|| ToolError::InvalidArgs("missing tasks".to_string()))?;
        if tasks.is_empty() {
            return Err(ToolError::InvalidArgs(
                "tasks must not be empty".to_string(),
            ));
        }
        let cap = self.inner.config.subagent_max_parallel.max(1);
        if tasks.len() > cap {
            return Err(ToolError::InvalidArgs(format!(
                "too many tasks: {} (max_parallel is {})",
                tasks.len(),
                cap
            )));
        }
        let mut jobs = Vec::new();
        for (index, entry) in tasks.iter().enumerate() {
            let subagent_id = format!(
                "subagent-{}",
                SUBAGENT_COUNTER.fetch_add(1, Ordering::SeqCst)
            );
            let prompt = entry
                .get("prompt")
                .and_then(Value::as_str)
                .map(str::to_string);
            let kind = entry
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("general")
                .to_string();
            jobs.push((index, subagent_id, prompt, kind));
        }
        let inner = &self.inner;
        let futures = jobs
            .into_iter()
            .map(|(index, subagent_id, prompt, kind)| async move {
                let result = match prompt {
                    Some(prompt) => {
                        inner
                            .run_subagent(&prompt, &kind, subagent_id.clone(), "parallel_tasks")
                            .await
                    }
                    None => Err(ToolError::InvalidArgs("missing prompt".to_string())),
                };
                (index, subagent_id, result)
            });
        let results = join_all(futures).await;
        let mut entries = Vec::new();
        let mut total_usage = TokenUsage::default();
        let mut total_cost = 0.0;
        let mut has_cost = false;
        for (index, subagent_id, result) in results {
            match result {
                Ok(run) => {
                    total_usage.input_tokens += run.input_tokens;
                    total_usage.output_tokens += run.output_tokens;
                    total_usage.cache_creation_input_tokens += run.cache_creation_input_tokens;
                    total_usage.cache_read_input_tokens += run.cache_read_input_tokens;
                    if let Some(cost) = run.cost_usd {
                        total_cost += cost;
                        has_cost = true;
                    }
                    entries.push(json!({
                        "index": index,
                        "status": run.status,
                        "subagent_id": run.subagent_id,
                        "final_answer": run.final_text,
                        "turns": run.turns,
                        "input_tokens": run.input_tokens,
                        "output_tokens": run.output_tokens,
                        "cost_usd": run.cost_usd
                    }));
                }
                Err(err) => entries.push(child_error_entry(index, subagent_id, err.to_string())),
            }
        }
        let is_error = entries
            .iter()
            .any(|entry| entry.get("status").and_then(Value::as_str) != Some("ok"));
        let content = serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string());
        let preview = content.lines().take(10).collect::<Vec<_>>().join("\n");
        let display = ToolDisplay::new(ToolKind::Other, "parallel_tasks").with_preview(preview);
        let mut output = ToolOutput::new(content, display);
        output.is_error = is_error;
        output.usage = Some(total_usage);
        output.cost_usd = if has_cost { Some(total_cost) } else { None };
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
    use std::sync::Mutex;
    use std::time::Duration;

    use futures_util::StreamExt;
    use serde_json::json;
    use tipple_config::Permission;
    use tipple_provider::{
        ChatRequest, ChatStream, ModelInfo, ProviderError, StreamEvent, TokenUsage,
    };
    use tipple_tools::{Execution, ToolRegistry};

    use crate::agent::AgentLoop;
    use crate::config::LoopConfig;

    struct MockProvider {
        responses: Mutex<VecDeque<Vec<Result<StreamEvent, ProviderError>>>>,
        requests: Mutex<Vec<ChatRequest>>,
    }

    impl MockProvider {
        fn new(responses: Vec<Vec<Result<StreamEvent, ProviderError>>>) -> Self {
            Self {
                responses: Mutex::new(responses.into()),
                requests: Mutex::new(Vec::new()),
            }
        }

        fn requests(&self) -> Vec<ChatRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl Provider for MockProvider {
        fn name(&self) -> &str {
            "anthropic"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
            self.requests.lock().unwrap().push(request);
            let response = self
                .responses
                .lock()
                .unwrap()
                .pop_front()
                .unwrap_or_default();
            Ok(futures_util::stream::iter(response).boxed())
        }
    }

    struct NamedTool {
        name: &'static str,
    }

    #[async_trait::async_trait]
    impl Tool for NamedTool {
        fn name(&self) -> &str {
            self.name
        }

        fn description(&self) -> &str {
            "named mock"
        }

        fn input_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(
            &self,
            _input: Value,
            _ctx: &ToolContext,
        ) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput::new(
                format!("{} ran", self.name),
                ToolDisplay::new(ToolKind::Other, self.name),
            ))
        }
    }

    struct BarrierTool {
        barrier: Arc<tokio::sync::Barrier>,
        active: Arc<AtomicUsize>,
        max_active: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for BarrierTool {
        fn name(&self) -> &str {
            "barrier"
        }

        fn description(&self) -> &str {
            "wait for parallel children"
        }

        fn input_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(
            &self,
            _input: Value,
            _ctx: &ToolContext,
        ) -> Result<ToolOutput, ToolError> {
            let current = self.active.fetch_add(1, AtomicOrdering::SeqCst) + 1;
            self.max_active.fetch_max(current, AtomicOrdering::SeqCst);
            self.barrier.wait().await;
            self.active.fetch_sub(1, AtomicOrdering::SeqCst);
            Ok(ToolOutput::new(
                "barrier passed",
                ToolDisplay::new(ToolKind::Other, "barrier"),
            ))
        }
    }

    struct SlowTool;

    #[async_trait::async_trait]
    impl Tool for SlowTool {
        fn name(&self) -> &str {
            "slow"
        }

        fn description(&self) -> &str {
            "wait forever"
        }

        fn input_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(
            &self,
            _input: Value,
            _ctx: &ToolContext,
        ) -> Result<ToolOutput, ToolError> {
            tokio::time::sleep(Duration::from_secs(10)).await;
            Ok(ToolOutput::new(
                "slow done",
                ToolDisplay::new(ToolKind::Other, "slow"),
            ))
        }
    }

    struct PromptProvider {
        requests: Mutex<Vec<ChatRequest>>,
    }

    impl PromptProvider {
        fn new() -> Self {
            Self {
                requests: Mutex::new(Vec::new()),
            }
        }

        fn requests(&self) -> Vec<ChatRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl Provider for PromptProvider {
        fn name(&self) -> &str {
            "anthropic"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
            let prompt = request
                .messages
                .iter()
                .rev()
                .find(|message| message.role == Role::User)
                .map(Message::text)
                .unwrap_or_default();
            self.requests.lock().unwrap().push(request);
            let events = if prompt.starts_with("fail") {
                vec![Err(ProviderError::Protocol {
                    status: Some(500),
                    message: "boom".to_string(),
                })]
            } else {
                text_events(&format!("answer:{prompt}"))
            };
            Ok(futures_util::stream::iter(events).boxed())
        }
    }

    struct HangingProvider;

    #[async_trait::async_trait]
    impl Provider for HangingProvider {
        fn name(&self) -> &str {
            "anthropic"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            Ok(futures_util::stream::pending::<Result<StreamEvent, ProviderError>>().boxed())
        }
    }

    fn text_events(text: &str) -> Vec<Result<StreamEvent, ProviderError>> {
        vec![
            Ok(StreamEvent::TextDelta {
                text: text.to_string(),
            }),
            Ok(StreamEvent::Usage(TokenUsage {
                input_tokens: 100,
                output_tokens: 50,
                cache_creation_input_tokens: 0,
                cache_read_input_tokens: 0,
            })),
            Ok(StreamEvent::Done {
                stop_reason: StopReason::EndTurn,
            }),
        ]
    }

    fn tool_events(id: &str, name: &str, input: Value) -> Vec<Result<StreamEvent, ProviderError>> {
        vec![
            Ok(StreamEvent::ToolCallDone {
                id: id.to_string(),
                name: name.to_string(),
                arguments: input,
            }),
            Ok(StreamEvent::Done {
                stop_reason: StopReason::ToolUse,
            }),
        ]
    }

    fn registry_with(names: &[&'static str]) -> ToolRegistry {
        let mut registry = ToolRegistry::new();
        for name in names {
            registry.register(Arc::new(NamedTool { name }));
            registry.set_permission(*name, Permission::Allow);
        }
        registry
    }

    fn drain(receiver: &mut tokio::sync::mpsc::UnboundedReceiver<AgentEvent>) -> Vec<AgentEvent> {
        let mut events = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            events.push(event);
        }
        events
    }

    fn temp_dir(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tipple-subagent-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[tokio::test]
    async fn subagent_uses_subagent_role_and_task_override() {
        let mut roles = tipple_config::ModelRolesConfig::default();
        roles.subagent.model = Some("subagent-role-model".to_string());
        let provider = Arc::new(PromptProvider::new());
        let config = LoopConfig::new("parent-model").with_model_roles(&roles);
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = SubagentTool::new(
            provider.clone(),
            registry_with(&["echo", "write"]),
            config,
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let output = tool
            .execute(
                json!({"prompt": "do the thing", "type": "general"}),
                &context,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(provider.requests()[0].model, "subagent-role-model");

        let mut roles = tipple_config::ModelRolesConfig::default();
        roles.subagent.model = Some("subagent-role-model".to_string());
        roles.tools.insert(
            "task".to_string(),
            ModelRoleConfig {
                model: Some("task-override-model".to_string()),
                ..ModelRoleConfig::default()
            },
        );
        let provider = Arc::new(PromptProvider::new());
        let config = LoopConfig::new("parent-model").with_model_roles(&roles);
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = SubagentTool::new(
            provider.clone(),
            registry_with(&["echo", "write"]),
            config,
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let output = tool
            .execute(
                json!({"prompt": "do the thing", "type": "general"}),
                &context,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(provider.requests()[0].model, "task-override-model");
    }

    #[tokio::test]
    async fn subagent_runs_restricted_and_reports_usage() {
        let dir = temp_dir("usage");
        let store = SessionStore::new(&dir);
        let parent = Arc::new(store.create(".", "parent-model").unwrap());
        let provider = Arc::new(MockProvider::new(vec![text_events("child answer")]));
        let mut config = LoopConfig::new("parent-model");
        config
            .subagent_models
            .insert("general".to_string(), "child-model".to_string());
        let (sink, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = SubagentTool::new(
            provider.clone(),
            registry_with(&["echo", "write"]),
            config,
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            Some(parent.clone()),
        );
        let context = ToolContext::new(".");
        let output = tool
            .execute(
                json!({"prompt": "do the thing", "type": "general"}),
                &context,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("child answer"));
        assert!(output.content.contains("100 in / 50 out tokens"));
        let requests = provider.requests();
        assert_eq!(requests[0].model, "child-model");
        assert!(requests[0]
            .system
            .as_deref()
            .unwrap()
            .contains("general subagent"));
        let tool_names: Vec<String> = requests[0]
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        assert!(tool_names.contains(&"echo".to_string()));
        assert!(!tool_names.contains(&"task".to_string()));

        let events = drain(&mut rx);
        assert!(events.iter().any(|event| matches!(
            event,
            AgentEvent::SubagentEvent { subagent_id, event }
                if subagent_id.starts_with("subagent-")
                    && matches!(event.as_ref(), AgentEvent::TextDelta { text } if text == "child answer")
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            AgentEvent::SubagentEvent { event, .. }
                if matches!(event.as_ref(), AgentEvent::Done { .. })
        )));

        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 2);
        let child = listed
            .iter()
            .find(|summary| summary.id != parent.id())
            .unwrap();
        assert_eq!(child.parent_id.as_deref(), Some(parent.id()));
        assert_eq!(child.model, "child-model");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn explore_agent_gets_read_only_tools() {
        let provider = Arc::new(MockProvider::new(vec![text_events("report")]));
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = SubagentTool::new(
            provider.clone(),
            registry_with(&["read", "write", "echo"]),
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let output = tool
            .execute(json!({"prompt": "explore", "type": "explore"}), &context)
            .await
            .unwrap();
        assert!(!output.is_error);
        let names: Vec<String> = provider.requests()[0]
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        assert_eq!(names, vec!["read".to_string()]);
    }

    #[tokio::test]
    async fn cancellation_of_parent_cancels_subagent() {
        let provider = Arc::new(MockProvider::new(vec![text_events("never")]));
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = Cancellation::new();
        cancel.cancel();
        let tool = SubagentTool::new(
            provider.clone(),
            registry_with(&["echo"]),
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
            sink,
            cancel,
            None,
        );
        let context = ToolContext::new(".");
        let output = tool
            .execute(json!({"prompt": "cancel me"}), &context)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("cancelled"));
        assert!(provider.requests().is_empty());
    }

    #[tokio::test]
    async fn ask_rules_degrade_to_deny_inside_subagent() {
        let provider = Arc::new(MockProvider::new(vec![text_events("final")]));
        let mut registry = ToolRegistry::new();
        let sandbox = registry.sandbox().clone();
        let child_sandbox = Arc::new(sandbox.subagent_view());
        let subset = registry.subset(None, &["task"], child_sandbox);
        registry.register(Arc::new(NamedTool { name: "echo" }));
        let _ = subset;
        let sandbox_decision = registry.sandbox().resolve("echo", &json!({}));
        assert_eq!(sandbox_decision, tipple_sandbox::Decision::Ask);
        let child_view = sandbox.subagent_view();
        assert_eq!(
            child_view.resolve("echo", &json!({})),
            tipple_sandbox::Decision::Deny
        );
        let _ = provider;
    }

    #[tokio::test]
    async fn loop_registers_task_tool_and_runs_subagent() {
        let provider = Arc::new(MockProvider::new(vec![
            tool_events(
                "call_1",
                "task",
                json!({"prompt": "sub", "type": "general"}),
            ),
            text_events("child done"),
            text_events("parent final"),
        ]));
        let registry = Arc::new(ToolRegistry::new());
        let agent = AgentLoop::new(
            provider.clone(),
            registry.clone(),
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
        );
        let cancel = Cancellation::new();
        let (mut rx, handle) = agent.run_in_background(vec![Message::user("go")], cancel);
        let outcome = handle.await.unwrap();
        let events = drain(&mut rx);
        assert_eq!(outcome.stop_reason, StopReason::EndTurn);
        assert_eq!(
            outcome
                .messages
                .last()
                .map(Message::text)
                .unwrap_or_default(),
            "parent final"
        );
        let tool_result = outcome
            .messages
            .iter()
            .find(|message| message.role == Role::Tool)
            .and_then(|message| message.content.first())
            .and_then(|content| match content {
                tipple_provider::Content::ToolResult { content, .. } => Some(content.clone()),
                _ => None,
            })
            .unwrap_or_default();
        assert!(tool_result.contains("child done"));
        assert!(tool_result.contains("in /"));
        assert!(events
            .iter()
            .any(|event| matches!(event, AgentEvent::SubagentEvent { .. })));
        assert!(registry.get("task").is_some());
        assert!(registry.get("parallel_tasks").is_some());
        let requests = provider.requests();
        assert_eq!(requests.len(), 3);
        let parent_tools: Vec<String> = requests[0]
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        assert!(parent_tools.contains(&"task".to_string()));
        assert!(parent_tools.contains(&"parallel_tasks".to_string()));
        assert!(requests[0]
            .system
            .as_deref()
            .unwrap()
            .contains("parallel_tasks"));
        let child_tools: Vec<String> = requests[1]
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        assert!(!child_tools.contains(&"task".to_string()));
        assert!(!child_tools.contains(&"parallel_tasks".to_string()));
    }

    #[tokio::test]
    async fn custom_project_agent_is_used_and_validated() {
        let dir = temp_dir("custom-agent");
        let agents_dir = dir.join(".tippletree").join("agents");
        std::fs::create_dir_all(&agents_dir).unwrap();
        std::fs::write(
            agents_dir.join("reviewer.md"),
            "---\nname: reviewer\ndescription: review code\nmodel: custom-model\ntools: [read, grep]\npermissions:\n  grep: deny\nmode: subagent\n---\nCustom reviewer persona.\n",
        )
        .unwrap();
        std::fs::write(agents_dir.join("broken.md"), "missing frontmatter").unwrap();
        let provider = Arc::new(MockProvider::new(vec![text_events("review done")]));
        let (sink, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = SubagentTool::new(
            provider.clone(),
            registry_with(&["read", "grep", "echo"]),
            LoopConfig::new("parent-model"),
            dir.clone(),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(&dir);
        let output = tool
            .execute(json!({"prompt": "review it", "type": "reviewer"}), &context)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("review done"));
        let events = drain(&mut rx);
        assert!(events.iter().any(|event| matches!(
            event,
            AgentEvent::Error { message } if message.contains("broken.md")
        )));
        let requests = provider.requests();
        assert_eq!(requests[0].model, "custom-model");
        assert!(requests[0]
            .system
            .as_deref()
            .unwrap()
            .contains("Custom reviewer persona."));
        let names: Vec<String> = requests[0]
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        assert_eq!(names, vec!["grep".to_string(), "read".to_string()]);
        assert!(tool.description().contains("reviewer"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn parallel_tasks_run_concurrently_and_stream_tagged_events() {
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let active = Arc::new(AtomicUsize::new(0));
        let max_active = Arc::new(AtomicUsize::new(0));
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(BarrierTool {
            barrier,
            active,
            max_active: max_active.clone(),
        }));
        registry.set_permission("barrier", Permission::Allow);
        let provider = Arc::new(MockProvider::new(vec![
            tool_events("call_1", "barrier", json!({})),
            tool_events("call_2", "barrier", json!({})),
            text_events("first final"),
            text_events("second final"),
        ]));
        let (sink, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = ParallelTasksTool::new(
            provider,
            registry,
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            tool.execute(
                json!({"tasks": [{"prompt": "a"}, {"prompt": "b"}]}),
                &context,
            ),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(!output.is_error);
        assert_eq!(max_active.load(AtomicOrdering::SeqCst), 2);
        let entries: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(entries.as_array().unwrap().len(), 2);
        assert!(entries
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| entry["status"] == "ok"));
        let events = drain(&mut rx);
        let mut ids = std::collections::BTreeSet::new();
        for event in &events {
            if let AgentEvent::SubagentEvent { subagent_id, .. } = event {
                ids.insert(subagent_id.clone());
            }
        }
        assert_eq!(ids.len(), 2);
    }

    #[tokio::test]
    async fn parallel_tasks_preserve_order_and_return_partial_failures() {
        let provider = Arc::new(PromptProvider::new());
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = ParallelTasksTool::new(
            provider.clone(),
            registry_with(&[]),
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let output = tool
            .execute(
                json!({"tasks": [
                    {"prompt": "first"},
                    {"prompt": "fail-second"},
                    {"prompt": "third"}
                ]}),
                &context,
            )
            .await
            .unwrap();
        assert!(output.is_error);
        let entries: Value = serde_json::from_str(&output.content).unwrap();
        let entries = entries.as_array().unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0]["index"], 0);
        assert_eq!(entries[0]["status"], "ok");
        assert_eq!(entries[0]["final_answer"], "answer:first");
        assert_eq!(entries[1]["index"], 1);
        assert_eq!(entries[1]["status"], "error");
        assert_eq!(entries[2]["index"], 2);
        assert_eq!(entries[2]["status"], "ok");
        assert_eq!(entries[2]["final_answer"], "answer:third");
        // the failing child retries its retryable 500 twice through the ladder
        // before it escalates, so it accounts for three of the five requests
        assert_eq!(provider.requests().len(), 5);
    }

    #[tokio::test]
    async fn parallel_tasks_returns_error_entry_for_invalid_child() {
        let provider = Arc::new(PromptProvider::new());
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = ParallelTasksTool::new(
            provider,
            registry_with(&[]),
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let output = tool
            .execute(
                json!({"tasks": [{"prompt": "ok"}, {"prompt": "bad", "type": "missing"}]}),
                &context,
            )
            .await
            .unwrap();
        assert!(output.is_error);
        let entries: Value = serde_json::from_str(&output.content).unwrap();
        let entries = entries.as_array().unwrap();
        assert_eq!(entries[0]["status"], "ok");
        assert_eq!(entries[1]["status"], "error");
        assert!(entries[1]["error"]
            .as_str()
            .unwrap()
            .contains("unknown subagent type"));
    }

    #[tokio::test]
    async fn parallel_tasks_reports_a_missing_prompt_without_running_it() {
        let provider = Arc::new(PromptProvider::new());
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = ParallelTasksTool::new(
            provider.clone(),
            registry_with(&[]),
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let output = tool
            .execute(
                json!({"tasks": [{"prompt": "first"}, {"type": "general"}]}),
                &context,
            )
            .await
            .unwrap();
        assert!(output.is_error);
        let entries: Value = serde_json::from_str(&output.content).unwrap();
        let entries = entries.as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["index"], 0);
        assert_eq!(entries[0]["status"], "ok");
        assert_eq!(entries[1]["index"], 1);
        assert_eq!(entries[1]["status"], "error");
        assert_eq!(entries[1]["final_answer"], "");
        assert_eq!(entries[1]["input_tokens"], 0);
        assert_eq!(entries[1]["output_tokens"], 0);
        assert!(entries[1]["error"]
            .as_str()
            .unwrap()
            .contains("missing prompt"));
        assert_eq!(provider.requests().len(), 1);
    }

    #[tokio::test]
    async fn task_tool_rejects_a_missing_prompt() {
        let provider = Arc::new(PromptProvider::new());
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = SubagentTool::new(
            provider,
            registry_with(&[]),
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let error = match tool
            .execute(json!({"type": "general"}), &context)
            .await
            .err()
        {
            Some(error) => error.to_string(),
            None => panic!("missing prompt should be rejected"),
        };
        assert!(error.contains("missing prompt"), "error: {error}");
    }

    #[tokio::test]
    async fn parallel_tasks_enforces_configurable_cap() {
        let provider = Arc::new(PromptProvider::new());
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut config = LoopConfig::new("parent-model");
        config.subagent_max_parallel = 2;
        let tool = ParallelTasksTool::new(
            provider,
            registry_with(&[]),
            config,
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let err = tool
            .execute(
                json!({"tasks": [
                    {"prompt": "one"},
                    {"prompt": "two"},
                    {"prompt": "three"}
                ]}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("max_parallel"));
    }

    #[tokio::test]
    async fn cancelling_parent_cancels_all_parallel_children() {
        let provider = Arc::new(MockProvider::new(vec![
            tool_events("call_1", "slow", json!({})),
            tool_events("call_2", "slow", json!({})),
        ]));
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(SlowTool));
        registry.set_permission("slow", Permission::Allow);
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let cancel = Cancellation::new();
        let tool = ParallelTasksTool::new(
            provider.clone(),
            registry,
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
            sink,
            cancel.clone(),
            None,
        );
        let handle = tokio::spawn(async move {
            let context = ToolContext::new(".");
            tool.execute(
                json!({"tasks": [{"prompt": "a"}, {"prompt": "b"}]}),
                &context,
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if provider.requests().len() >= 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        cancel.cancel();
        let output = tokio::time::timeout(Duration::from_secs(2), handle)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(output.is_error);
        let entries: Value = serde_json::from_str(&output.content).unwrap();
        let entries = entries.as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().all(|entry| entry["status"] != "ok"));
        assert!(output.content.contains("cancelled"));
    }

    #[tokio::test]
    async fn subagent_timeout_cancels_hung_child() {
        let provider = Arc::new(HangingProvider);
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let mut config = LoopConfig::new("parent-model");
        config.subagent_timeout_secs = 1;
        let tool = SubagentTool::new(
            provider,
            registry_with(&["echo"]),
            config,
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let output = tokio::time::timeout(
            Duration::from_secs(3),
            tool.execute(json!({"prompt": "hang"}), &context),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("timed out"),
            "content: {}",
            output.content
        );
    }

    #[tokio::test]
    async fn child_usage_and_cost_are_accounted_into_parent() {
        let provider = Arc::new(MockProvider::new(vec![
            tool_events(
                "call_1",
                "task",
                json!({"prompt": "sub", "type": "general"}),
            ),
            text_events("child done"),
            text_events("parent final"),
        ]));
        let registry = Arc::new(ToolRegistry::new());
        let config = LoopConfig::new("parent-model").with_pricing(1.0, 1.0);
        let agent = AgentLoop::new(provider.clone(), registry, config, PathBuf::from("."));
        let cancel = Cancellation::new();
        let (mut rx, handle) = agent.run_in_background(vec![Message::user("go")], cancel);
        let outcome = handle.await.unwrap();
        let _ = drain(&mut rx);
        assert_eq!(outcome.usage.input_tokens, 200);
        assert_eq!(outcome.usage.output_tokens, 100);
        let cost = outcome.cost_usd.unwrap();
        assert!((cost - 0.0003).abs() < 1e-9, "cost: {cost}");
        let _ = provider.requests().len();
    }

    #[tokio::test]
    async fn child_cannot_use_task_or_parallel_tasks_for_nested_depth() {
        let provider = Arc::new(PromptProvider::new());
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = SubagentTool::new(
            provider.clone(),
            registry_with(&["task", "parallel_tasks", "echo"]),
            LoopConfig::new("parent-model"),
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        );
        let context = ToolContext::new(".");
        let output = tool
            .execute(json!({"prompt": "nested"}), &context)
            .await
            .unwrap();
        assert!(!output.is_error);
        let names: Vec<String> = provider.requests()[0]
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        assert!(!names.contains(&"task".to_string()), "tools: {names:?}");
        assert!(
            !names.contains(&"parallel_tasks".to_string()),
            "tools: {names:?}"
        );
        assert_eq!(names, vec!["echo".to_string()]);
    }

    #[tokio::test]
    async fn task_tool_defaults_to_allow() {
        let provider = Arc::new(MockProvider::new(vec![text_events("ok")]));
        let mut registry = ToolRegistry::new();
        let snapshot = registry.snapshot();
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        let tool = Arc::new(SubagentTool::new(
            provider,
            snapshot,
            LoopConfig::new("model"),
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        ));
        assert_eq!(tool.default_permission(), Some(Permission::Allow));
        registry.register(tool);
        let context = ToolContext::new(".");
        let execution = registry
            .execute("task", json!({"prompt": "hi"}), &context)
            .await;
        match execution {
            Execution::Completed(output) => assert!(!output.is_error),
            other => panic!("unexpected execution: {other:?}"),
        }
    }
}
