use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::future::join_all;
use serde_json::{json, Value};
use tipple_config::{Permission, TeamConfig, TeamMemberConfig};
use tipple_provider::{Message, Provider, TokenUsage};
use tipple_session::Session;
use tipple_tools::{Tool, ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput, ToolRegistry};

use crate::cancel::Cancellation;
use crate::config::LoopConfig;
use crate::subagent::{SubagentOverrides, SubagentRun, SubagentTool};
use crate::EventSink;

static TEAM_COUNTER: AtomicU64 = AtomicU64::new(1);

fn roster_summary(teams: &BTreeMap<String, TeamConfig>) -> String {
    if teams.is_empty() {
        return "No teams are configured.".to_string();
    }
    let parts = teams
        .iter()
        .map(|(name, team)| {
            let members = team
                .members
                .iter()
                .map(|member| {
                    if member.description.trim().is_empty() {
                        member.name.clone()
                    } else {
                        format!("{} ({})", member.name, member.description.trim())
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("{name}: {members}")
        })
        .collect::<Vec<_>>();
    format!("Teams — {}.", parts.join("; "))
}

fn unknown_team(teams: &BTreeMap<String, TeamConfig>, team: &str) -> ToolError {
    let available = if teams.is_empty() {
        "none".to_string()
    } else {
        teams.keys().cloned().collect::<Vec<_>>().join(", ")
    };
    ToolError::InvalidArgs(format!("unknown team: {team} (available: {available})"))
}

fn unknown_member(team: &str, member: &str, config: &TeamConfig) -> ToolError {
    let available = if config.members.is_empty() {
        "none".to_string()
    } else {
        config.member_names().join(", ")
    };
    ToolError::InvalidArgs(format!(
        "unknown team member: {member} (team {team} has: {available})"
    ))
}

fn resolve_member<'a>(
    teams: &'a BTreeMap<String, TeamConfig>,
    team: &str,
    member: &str,
) -> Result<(&'a str, &'a TeamConfig, &'a TeamMemberConfig), ToolError> {
    let (team_name, config) = teams
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(team.trim()))
        .ok_or_else(|| unknown_team(teams, team))?;
    let found = config
        .member(member.trim())
        .ok_or_else(|| unknown_member(team_name, member, config))?;
    Ok((team_name.as_str(), config, found))
}

fn role_note(team: &str, member: &TeamMemberConfig) -> String {
    let role = if member.description.trim().is_empty() {
        "team member".to_string()
    } else {
        member.description.trim().to_string()
    };
    format!(
        "You are {} — {role} on the {team} team. Answer the orchestrator directly with a concise result; do not ask follow-up questions.",
        member.name
    )
}

fn cost_suffix(cost: Option<f64>) -> String {
    cost.map(|value| format!(" · ${value:.4}"))
        .unwrap_or_default()
}

pub struct TeamTaskTool {
    inner: SubagentTool,
    threads: Arc<Mutex<HashMap<String, Vec<Message>>>>,
    description: String,
}

impl TeamTaskTool {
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
            "Send a task to a named teammate on a configured agent team and return its answer plus token usage. {} Teammates keep their conversation between calls; pass reset=true to start a fresh one.",
            roster_summary(&inner.config.teams)
        );
        Self {
            inner,
            threads: Arc::new(Mutex::new(HashMap::new())),
            description,
        }
    }

    pub fn with_providers(mut self, providers: BTreeMap<String, Arc<dyn Provider>>) -> Self {
        self.inner = self.inner.with_providers(providers);
        self
    }

    async fn run_member(
        &self,
        team: &str,
        member: &str,
        prompt: &str,
        reset: bool,
    ) -> Result<SubagentRun, ToolError> {
        let (team_name, _, spec) = resolve_member(&self.inner.config.teams, team, member)?;
        let key = format!("{team_name}/{}", spec.name);
        let history = if reset {
            Vec::new()
        } else {
            self.threads
                .lock()
                .unwrap()
                .get(&key)
                .cloned()
                .unwrap_or_default()
        };
        let subagent_id = format!(
            "team-{}-{}",
            spec.name,
            TEAM_COUNTER.fetch_add(1, Ordering::SeqCst)
        );
        let kind = if spec.agent.trim().is_empty() {
            "general".to_string()
        } else {
            spec.agent.trim().to_string()
        };
        let overrides = SubagentOverrides {
            model: spec.model.clone(),
            max_turns: spec.max_turns,
            role_note: Some(role_note(team_name, spec)),
            history,
        };
        let run = self
            .inner
            .run_with(prompt, &kind, subagent_id, "team_task", overrides)
            .await?;
        if run.status != "cancelled" {
            self.threads
                .lock()
                .unwrap()
                .insert(key, run.history.clone());
        }
        Ok(run)
    }
}

#[async_trait::async_trait]
impl Tool for TeamTaskTool {
    fn name(&self) -> &str {
        "team_task"
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> Value {
        let teams: Vec<&String> = self.inner.config.teams.keys().collect();
        json!({
            "type": "object",
            "properties": {
                "team": {
                    "type": "string",
                    "enum": teams,
                    "description": roster_summary(&self.inner.config.teams)
                },
                "member": {
                    "type": "string",
                    "description": "Name of the teammate to run. Must belong to the chosen team."
                },
                "prompt": {"type": "string", "description": "Task for the teammate"},
                "reset": {
                    "type": "boolean",
                    "description": "Start a fresh conversation with the teammate instead of continuing the previous one",
                    "default": false
                }
            },
            "required": ["team", "member", "prompt"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let team = input
            .get("team")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing team".to_string()))?;
        let member = input
            .get("member")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing member".to_string()))?;
        let prompt = input
            .get("prompt")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing prompt".to_string()))?;
        let reset = input.get("reset").and_then(Value::as_bool).unwrap_or(false);
        let run = self.run_member(team, member, prompt, reset).await?;
        let content = format!(
            "{}\n\n[team {team} · {} · {} turns · {} in / {} out tokens{}]",
            run.final_text,
            run.subagent_id,
            run.turns,
            run.input_tokens,
            run.output_tokens,
            cost_suffix(run.cost_usd)
        );
        let preview: String = run.final_text.chars().take(200).collect();
        let display = ToolDisplay::new(
            ToolKind::Other,
            format!("team:{} ({})", member, run.subagent_id),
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

pub struct TeamParallelTool {
    inner: Arc<TeamTaskTool>,
    description: String,
}

impl TeamParallelTool {
    pub fn new(task_tool: Arc<TeamTaskTool>) -> Self {
        let description = format!(
            "Run up to {} teammates concurrently and return an ordered combined result. {}",
            task_tool.inner.config.subagent_max_parallel.max(1),
            roster_summary(&task_tool.inner.config.teams)
        );
        Self {
            inner: task_tool,
            description,
        }
    }
}

#[async_trait::async_trait]
impl Tool for TeamParallelTool {
    fn name(&self) -> &str {
        "team_parallel"
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> Value {
        let teams: Vec<&String> = self.inner.inner.config.teams.keys().collect();
        json!({
            "type": "object",
            "properties": {
                "team": {
                    "type": "string",
                    "enum": teams,
                    "description": "Team whose members run the tasks"
                },
                "tasks": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "member": {"type": "string", "description": "Teammate name"},
                            "prompt": {"type": "string", "description": "Task for the teammate"},
                            "reset": {"type": "boolean", "default": false}
                        },
                        "required": ["member", "prompt"]
                    }
                }
            },
            "required": ["team", "tasks"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let team = input
            .get("team")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing team".to_string()))?;
        if !self
            .inner
            .inner
            .config
            .teams
            .keys()
            .any(|name| name.eq_ignore_ascii_case(team.trim()))
        {
            return Err(unknown_team(&self.inner.inner.config.teams, team));
        }
        let tasks = input
            .get("tasks")
            .and_then(Value::as_array)
            .ok_or_else(|| ToolError::InvalidArgs("missing tasks".to_string()))?;
        if tasks.is_empty() {
            return Err(ToolError::InvalidArgs(
                "tasks must not be empty".to_string(),
            ));
        }
        let cap = self.inner.inner.config.subagent_max_parallel.max(1);
        if tasks.len() > cap {
            return Err(ToolError::InvalidArgs(format!(
                "too many tasks: {} (max_parallel is {})",
                tasks.len(),
                cap
            )));
        }
        let jobs: Vec<(usize, Option<String>, Option<String>, bool)> = tasks
            .iter()
            .enumerate()
            .map(|(index, entry)| {
                let member = entry
                    .get("member")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let prompt = entry
                    .get("prompt")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let reset = entry.get("reset").and_then(Value::as_bool).unwrap_or(false);
                (index, member, prompt, reset)
            })
            .collect();
        let inner = &self.inner;
        let futures = jobs
            .into_iter()
            .map(|(index, member, prompt, reset)| async move {
                let result = match (member, prompt) {
                    (Some(member), Some(prompt)) => inner
                        .run_member(team, &member, &prompt, reset)
                        .await
                        .map(|run| (member, run)),
                    (None, _) => Err(ToolError::InvalidArgs(format!(
                        "task {index}: missing member"
                    ))),
                    (_, None) => Err(ToolError::InvalidArgs(format!(
                        "task {index}: missing prompt"
                    ))),
                };
                (index, result)
            });
        let results = join_all(futures).await;
        let mut entries = Vec::new();
        let mut total_usage = TokenUsage::default();
        let mut total_cost = 0.0;
        let mut has_cost = false;
        for (index, result) in results {
            match result {
                Ok((member, run)) => {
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
                        "member": member,
                        "status": run.status,
                        "subagent_id": run.subagent_id,
                        "final_answer": run.final_text,
                        "turns": run.turns,
                        "input_tokens": run.input_tokens,
                        "output_tokens": run.output_tokens,
                        "cost_usd": run.cost_usd
                    }));
                }
                Err(err) => entries.push(json!({
                    "index": index,
                    "status": "error",
                    "error": err.to_string()
                })),
            }
        }
        let is_error = entries
            .iter()
            .any(|entry| entry.get("status").and_then(Value::as_str) != Some("ok"));
        let content = serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string());
        let preview = content.lines().take(10).collect::<Vec<_>>().join("\n");
        let display = ToolDisplay::new(ToolKind::Other, "team_parallel").with_preview(preview);
        let mut output = ToolOutput::new(content, display);
        output.is_error = is_error;
        output.usage = Some(total_usage);
        output.cost_usd = if has_cost { Some(total_cost) } else { None };
        Ok(output)
    }
}

pub fn team_system_prompt(config: &LoopConfig) -> String {
    if config.teams.is_empty() {
        return String::new();
    }
    let mut lines = vec![
        "Agent teams are configured. Dispatch work to named teammates with `team_task` (team, member, prompt) — a teammate keeps its conversation between calls unless you pass reset=true — and use `team_parallel` to run several teammates at once.".to_string(),
        roster_summary(&config.teams),
    ];
    if let Some(active) = &config.active_team {
        match config
            .teams
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(active.trim()))
        {
            Some((name, team)) => {
                let detail = if team.description.trim().is_empty() {
                    String::new()
                } else {
                    format!(" ({})", team.description.trim())
                };
                lines.push(format!(
                    "You are the orchestrator of team {name}{detail}. Plan the work, delegate the parts to your teammates by name, and assemble their results into the final answer."
                ));
            }
            None => lines.push(format!(
                "The requested team {active} is not configured; no teammates can be dispatched from it."
            )),
        }
    }
    lines.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    use futures_util::StreamExt;
    use tipple_config::Permission;
    use tipple_provider::{
        ChatRequest, ChatStream, ModelInfo, ProviderError, StopReason, StreamEvent,
    };
    use tipple_tools::ToolRegistry;

    use crate::agent::AgentLoop;

    struct EchoProvider {
        requests: Mutex<Vec<ChatRequest>>,
    }

    impl EchoProvider {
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
    impl Provider for EchoProvider {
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
                .find(|message| message.role == tipple_provider::Role::User)
                .map(Message::text)
                .unwrap_or_default();
            self.requests.lock().unwrap().push(request);
            let events = vec![
                Ok(StreamEvent::TextDelta {
                    text: format!("answer:{prompt}"),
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
            ];
            Ok(futures_util::stream::iter(events).boxed())
        }
    }

    struct ScriptProvider {
        responses: Mutex<VecDeque<Vec<Result<StreamEvent, ProviderError>>>>,
        requests: Mutex<Vec<ChatRequest>>,
    }

    impl ScriptProvider {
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
    impl Provider for ScriptProvider {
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

    fn text_events(text: &str) -> Vec<Result<StreamEvent, ProviderError>> {
        vec![
            Ok(StreamEvent::TextDelta {
                text: text.to_string(),
            }),
            Ok(StreamEvent::Usage(TokenUsage {
                input_tokens: 10,
                output_tokens: 5,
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

    fn registry_with(names: &[&'static str]) -> ToolRegistry {
        let mut registry = ToolRegistry::new();
        for name in names {
            registry.register(Arc::new(NamedTool { name }));
            registry.set_permission(*name, Permission::Allow);
        }
        registry
    }

    fn review_team() -> BTreeMap<String, TeamConfig> {
        let mut teams = BTreeMap::new();
        teams.insert(
            "review".to_string(),
            TeamConfig {
                description: "review crew".to_string(),
                members: vec![
                    TeamMemberConfig {
                        name: "scout".to_string(),
                        agent: "explore".to_string(),
                        description: "maps the codebase".to_string(),
                        model: None,
                        max_turns: None,
                    },
                    TeamMemberConfig {
                        name: "critic".to_string(),
                        agent: "general".to_string(),
                        description: "finds bugs".to_string(),
                        model: Some("critic-model".to_string()),
                        max_turns: Some(2),
                    },
                ],
            },
        );
        teams
    }

    fn task_tool(provider: Arc<dyn Provider>, config: LoopConfig) -> TeamTaskTool {
        let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
        TeamTaskTool::new(
            provider,
            registry_with(&["read", "glob", "grep", "echo", "write"]),
            config,
            PathBuf::from("."),
            sink,
            Cancellation::new(),
            None,
        )
    }

    #[tokio::test]
    async fn team_task_runs_named_member_with_role_and_thread() {
        let provider = Arc::new(EchoProvider::new());
        let config = LoopConfig::new("parent-model").with_teams(&review_team());
        let tool = task_tool(provider.clone(), config);
        let context = ToolContext::new(".");

        let output = tool
            .execute(
                json!({"team": "review", "member": "scout", "prompt": "map the repo"}),
                &context,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("answer:map the repo"));
        assert!(output.content.contains("team review"));

        let requests = provider.requests();
        let system = requests[0].system.as_deref().unwrap_or("");
        assert!(system.contains("You are scout — maps the codebase on the review team"));
        let tools: Vec<String> = requests[0].tools.iter().map(|t| t.name.clone()).collect();
        assert!(tools.contains(&"read".to_string()));
        assert!(!tools.contains(&"echo".to_string()));

        let _ = tool
            .execute(
                json!({"team": "review", "member": "scout", "prompt": "follow up"}),
                &context,
            )
            .await
            .unwrap();
        let requests = provider.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].messages.len(), 3);
        assert!(requests[1].messages.iter().any(|message| {
            message.role == tipple_provider::Role::Assistant
                && message.text().contains("answer:map the repo")
        }));

        let _ = tool
            .execute(
                json!({"team": "review", "member": "scout", "prompt": "fresh start", "reset": true}),
                &context,
            )
            .await
            .unwrap();
        let requests = provider.requests();
        assert_eq!(requests[2].messages.len(), 1);
    }

    #[tokio::test]
    async fn team_task_uses_member_model_and_rejects_unknown_names() {
        let provider = Arc::new(EchoProvider::new());
        let config = LoopConfig::new("parent-model").with_teams(&review_team());
        let tool = task_tool(provider.clone(), config);
        let context = ToolContext::new(".");
        let output = tool
            .execute(
                json!({"team": "REVIEW", "member": "critic", "prompt": "find bugs"}),
                &context,
            )
            .await
            .unwrap();
        assert!(output.content.contains("answer:find bugs"));
        let requests = provider.requests();
        assert_eq!(requests[0].model, "critic-model");
        assert!(requests[0]
            .system
            .as_deref()
            .unwrap_or("")
            .contains("You are critic — finds bugs on the review team"));

        let err = tool
            .execute(
                json!({"team": "nope", "member": "scout", "prompt": "x"}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("unknown team: nope"), "{err}");
        assert!(err.to_string().contains("review"), "{err}");

        let err = tool
            .execute(
                json!({"team": "review", "member": "ghost", "prompt": "x"}),
                &context,
            )
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("unknown team member: ghost"),
            "{err}"
        );
        assert!(err.to_string().contains("scout, critic"), "{err}");
    }

    #[tokio::test]
    async fn team_parallel_runs_members_and_enforces_cap() {
        let provider = Arc::new(EchoProvider::new());
        let config = LoopConfig::new("parent-model").with_teams(&review_team());
        let tasks = Arc::new(task_tool(provider.clone(), config.clone()));
        let parallel = TeamParallelTool::new(tasks.clone());
        let context = ToolContext::new(".");
        let output = parallel
            .execute(
                json!({
                    "team": "review",
                    "tasks": [
                        {"member": "scout", "prompt": "one"},
                        {"member": "critic", "prompt": "two"}
                    ]
                }),
                &context,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        let entries: Value = serde_json::from_str(&output.content).unwrap();
        let entries = entries.as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["member"], "scout");
        assert!(entries[0]["final_answer"]
            .as_str()
            .unwrap_or("")
            .contains("answer:one"));
        assert_eq!(entries[1]["member"], "critic");
        let usage = output.usage.unwrap();
        assert_eq!(usage.input_tokens, 200);
        assert_eq!(usage.output_tokens, 100);

        let mut capped = config.clone();
        capped.subagent_max_parallel = 1;
        let capped_parallel = TeamParallelTool::new(Arc::new(task_tool(provider, capped)));
        let err = capped_parallel
            .execute(
                json!({
                    "team": "review",
                    "tasks": [
                        {"member": "scout", "prompt": "one"},
                        {"member": "critic", "prompt": "two"}
                    ]
                }),
                &context,
            )
            .await
            .unwrap_err();
        assert!(err.to_string().contains("too many tasks"), "{err}");
    }

    #[tokio::test]
    async fn loop_registers_team_tools_and_prompts_roster() {
        let provider = Arc::new(ScriptProvider::new(vec![
            tool_events(
                "call_1",
                "team_task",
                json!({"team": "review", "member": "scout", "prompt": "map"}),
            ),
            text_events("scout report"),
            text_events("parent final"),
        ]));
        let registry = Arc::new(ToolRegistry::new());
        let config = LoopConfig::new("parent-model")
            .with_teams(&review_team())
            .with_active_team("review");
        let agent = AgentLoop::new(
            provider.clone(),
            registry.clone(),
            config,
            PathBuf::from("."),
        );
        let cancel = Cancellation::new();
        let (mut rx, handle) = agent.run_in_background(vec![Message::user("go")], cancel);
        let outcome = handle.await.unwrap();
        assert_eq!(outcome.stop_reason, StopReason::EndTurn);
        assert!(registry.get("team_task").is_some());
        assert!(registry.get("team_parallel").is_some());
        let requests = provider.requests();
        let system = requests[0].system.as_deref().unwrap_or("");
        assert!(system.contains("Agent teams are configured"), "{system}");
        assert!(system.contains("review: scout (maps the codebase), critic (finds bugs)"));
        assert!(system.contains("You are the orchestrator of team review (review crew)"));
        let parent_tools: Vec<String> = requests[0]
            .tools
            .iter()
            .map(|tool| tool.name.clone())
            .collect();
        assert!(parent_tools.contains(&"team_task".to_string()));
        assert!(parent_tools.contains(&"team_parallel".to_string()));
        while rx.try_recv().is_ok() {}
    }

    #[test]
    fn team_prompt_is_empty_without_teams() {
        let config = LoopConfig::new("parent-model");
        assert!(team_system_prompt(&config).is_empty());
        let mut config = LoopConfig::new("parent-model").with_teams(&review_team());
        config.active_team = Some("missing".to_string());
        let prompt = team_system_prompt(&config);
        assert!(prompt.contains("The requested team missing is not configured"));
    }
}
