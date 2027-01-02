use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use tipple_config::{AgentLoader, Config, Permission};
use tipple_loop::{AgentEvent, AgentLoop, Cancellation, LoopConfig, SubagentType};
use tipple_provider::{curated_models_for, Message, Provider, StopReason};
use tipple_tools::ToolRegistry;

pub struct RunPlan {
    pub provider: String,
    pub model: String,
    pub cwd: PathBuf,
    pub max_turns: usize,
}

pub fn select_provider(config: &Config, available: &[String], explicit: Option<&str>) -> String {
    if let Some(provider) = explicit {
        return provider.to_ascii_lowercase();
    }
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

pub fn select_model(config: &Config, provider: &str, explicit: Option<&str>) -> String {
    if let Some(model) = explicit {
        return model.to_string();
    }
    if let Some(model) = &config.general.default_model {
        return model.clone();
    }
    curated_models_for(provider)
        .first()
        .map(|model| model.id.clone())
        .unwrap_or_else(|| "default".to_string())
}

pub fn tool_registry(config: &Config) -> Arc<ToolRegistry> {
    let mut registry = ToolRegistry::from_config(config);
    if config.tools.default == Permission::Ask {
        registry.set_default_permission(Permission::Allow);
    }
    Arc::new(registry)
}

pub fn tool_registry_in(config: &Config, cwd: &std::path::Path) -> Arc<ToolRegistry> {
    let mut registry = ToolRegistry::from_config_in(config, cwd);
    if config.tools.default == Permission::Ask {
        registry.set_default_permission(Permission::Allow);
    }
    Arc::new(registry)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSelection {
    pub name: String,
    pub instructions: Option<String>,
    pub allowlist: Option<Vec<String>>,
    pub read_only: bool,
    pub permissions: BTreeMap<String, Permission>,
    pub model: Option<String>,
    pub provider: Option<String>,
}

pub const BUILTIN_AGENTS: [&str; 4] = ["general", "plan", "explore", "testgen"];

pub fn builtin_agent_instructions(kind: SubagentType) -> Option<&'static str> {
    match kind {
        SubagentType::General => None,
        SubagentType::Plan => Some(
            "You are in plan mode. Inspect the workspace with the available read-only tools and return a concrete step-by-step plan. Do not modify files or run commands that change the workspace.",
        ),
        SubagentType::Explore => Some(
            "You are in explore mode. Search and read the workspace with the available read-only tools and report what you found. Do not modify files or run commands that change the workspace.",
        ),
        SubagentType::Testgen => Some(
            "You are in test-generation mode. Write tests for existing code: read the target files and their uncovered paths, add or update test files only, match the project's test framework and conventions, run the tests to verify they pass, and never modify production source files. Report which tests you added and what they cover.",
        ),
    }
}

pub fn resolve_agent(
    cwd: &std::path::Path,
    requested: Option<&str>,
) -> Result<AgentSelection, String> {
    let requested = requested.map(str::trim).unwrap_or("");
    let name = if requested.is_empty() {
        "general"
    } else {
        requested
    };
    if let Some(kind) = SubagentType::parse(name) {
        return Ok(AgentSelection {
            name: kind.as_str().to_string(),
            instructions: builtin_agent_instructions(kind).map(str::to_string),
            allowlist: None,
            read_only: kind.read_only(),
            permissions: BTreeMap::new(),
            model: None,
            provider: None,
        });
    }
    let report = AgentLoader::from_env(cwd).load();
    if let Some(agent) = report.get(name) {
        let instructions = {
            let prompt = agent.prompt.trim();
            if prompt.is_empty() {
                Some(format!(
                    "You are the {} agent. Complete the assigned task using the available tools and return a concise final answer.",
                    agent.name
                ))
            } else {
                Some(prompt.to_string())
            }
        };
        return Ok(AgentSelection {
            name: agent.name.clone(),
            instructions,
            allowlist: agent.tools.clone(),
            read_only: agent.is_read_only(),
            permissions: agent.permissions.clone(),
            model: agent.model.clone(),
            provider: agent.provider.clone(),
        });
    }
    let available: Vec<String> = report.names();
    Err(format!(
        "unknown agent: {name} (available: {})",
        available.join(", ")
    ))
}

pub fn with_read_only(mut selection: AgentSelection, read_only: bool) -> AgentSelection {
    if read_only {
        selection.read_only = true;
    }
    selection
}

pub fn apply_agent_tools(
    tools: Arc<ToolRegistry>,
    selection: &AgentSelection,
) -> Arc<ToolRegistry> {
    let tools = if selection.permissions.is_empty() {
        tools
    } else {
        Arc::new(tools.with_permission_overrides(&selection.permissions))
    };
    let include: Option<Vec<&str>> = match &selection.allowlist {
        Some(list) => Some(list.iter().map(String::as_str).collect()),
        None if selection.read_only => Some(vec!["read", "glob", "grep"]),
        None => None,
    };
    match include {
        Some(include) => {
            let sandbox = tools.sandbox().clone();
            Arc::new(tools.subset(Some(&include), &[], sandbox))
        }
        None => tools,
    }
}

pub fn apply_agent_instructions(
    mut config: LoopConfig,
    tools: &ToolRegistry,
    selection: &AgentSelection,
) -> LoopConfig {
    if !selection.name.trim().is_empty() {
        config = config.with_agent_mode(selection.name.clone());
    }
    let Some(extra) = &selection.instructions else {
        return config;
    };
    let base = tipple_loop::default_system_prompt(&tools.names());
    config.system = Some(format!("{base}\n\n{extra}"));
    config
}

pub fn loop_config(provider: &str, model: &str, max_turns: usize) -> LoopConfig {
    LoopConfig::for_provider(provider, model)
        .with_max_turns(max_turns.max(1))
        .with_safeguard(
            &tipple_config::SafeguardConfig::default(),
            tipple_safeguard::ConfirmerRef::new(Arc::new(crate::safeguard_commands::CliConfirmer)),
        )
}

fn compact_input(input: &serde_json::Value) -> String {
    let text = serde_json::to_string(input).unwrap_or_else(|_| "{}".to_string());
    if text.chars().count() > 100 {
        let head: String = text.chars().take(100).collect();
        format!("{head}…")
    } else {
        text
    }
}

fn first_line(text: &str, limit: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() > limit {
        let head: String = line.chars().take(limit).collect();
        format!("{head}…")
    } else {
        line.to_string()
    }
}

pub fn format_subagent_status(subagent_id: &str, event: &AgentEvent) -> Option<String> {
    match event {
        AgentEvent::TurnStarted { .. } => Some(format!("[{subagent_id}] started")),
        AgentEvent::ToolStart { name, input, .. } => {
            Some(format!("[{subagent_id}] → {name} {}", compact_input(input)))
        }
        AgentEvent::ToolOutput {
            name,
            content,
            is_error,
            ..
        } => {
            let marker = if *is_error { "✗" } else { "✓" };
            Some(format!(
                "[{subagent_id}] {marker} {name}: {}",
                first_line(content, 120)
            ))
        }
        AgentEvent::Done {
            turns,
            usage,
            cost_usd,
            ..
        } => {
            let cost = cost_usd
                .map(|value| format!(" · ${value:.4}"))
                .unwrap_or_default();
            Some(format!(
                "[{subagent_id}] done · {turns} turns · {} in / {} out tokens{cost}",
                usage.input_tokens, usage.output_tokens
            ))
        }
        AgentEvent::Error { message } => Some(format!(
            "[{subagent_id}] error: {}",
            first_line(message, 160)
        )),
        AgentEvent::SafeguardBlocked { rule, decision, .. } => {
            Some(format!("[{subagent_id}] safeguard {decision}: {rule}"))
        }
        AgentEvent::ModelFallback { from, to, .. } => {
            Some(format!("[{subagent_id}] fallback: {from} → {to}"))
        }
        _ => None,
    }
}

pub async fn stream_agent(
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    config: LoopConfig,
    cwd: PathBuf,
    prompt: String,
    json: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    stream_agent_with_history(
        provider,
        tools,
        config,
        cwd,
        Vec::new(),
        prompt,
        json,
        false,
        None,
        out,
        err,
    )
    .await
}

pub async fn stream_agent_with_history(
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    config: LoopConfig,
    cwd: PathBuf,
    history: Vec<Message>,
    prompt: String,
    json: bool,
    verbose: bool,
    session: Option<Arc<tipple_session::Session>>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    stream_agent_with_history_images(
        provider,
        tools,
        config,
        cwd,
        history,
        prompt,
        Vec::new(),
        json,
        verbose,
        session,
        None,
        out,
        err,
    )
    .await
}

pub async fn stream_agent_with_history_images(
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    config: LoopConfig,
    cwd: PathBuf,
    history: Vec<Message>,
    prompt: String,
    images: Vec<tipple_provider::ImageContent>,
    json: bool,
    verbose: bool,
    session: Option<Arc<tipple_session::Session>>,
    second_opinion_override: Option<String>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    stream_agent_with_history_cancel(
        provider,
        tools,
        config,
        cwd,
        history,
        prompt,
        images,
        json,
        verbose,
        session,
        None,
        second_opinion_override,
        Cancellation::new(),
        out,
        err,
    )
    .await
}

pub async fn stream_agent_with_history_cancel(
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    config: LoopConfig,
    cwd: PathBuf,
    history: Vec<Message>,
    prompt: String,
    images: Vec<tipple_provider::ImageContent>,
    json: bool,
    verbose: bool,
    session: Option<Arc<tipple_session::Session>>,
    mcp_config: Option<Config>,
    second_opinion_override: Option<String>,
    cancel: Cancellation,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    stream_history_cancel(
        provider,
        tools,
        config,
        cwd,
        history,
        Some((prompt, images)),
        json,
        verbose,
        session,
        mcp_config,
        second_opinion_override,
        cancel,
        out,
        err,
    )
    .await
}

pub async fn stream_agent_resume_cancel(
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    config: LoopConfig,
    cwd: PathBuf,
    history: Vec<Message>,
    json: bool,
    verbose: bool,
    session: Option<Arc<tipple_session::Session>>,
    mcp_config: Option<Config>,
    second_opinion_override: Option<String>,
    cancel: Cancellation,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    stream_history_cancel(
        provider,
        tools,
        config,
        cwd,
        history,
        None,
        json,
        verbose,
        session,
        mcp_config,
        second_opinion_override,
        cancel,
        out,
        err,
    )
    .await
}

async fn stream_history_cancel(
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    config: LoopConfig,
    cwd: PathBuf,
    mut history: Vec<Message>,
    prompt: Option<(String, Vec<tipple_provider::ImageContent>)>,
    json: bool,
    verbose: bool,
    session: Option<Arc<tipple_session::Session>>,
    mcp_config: Option<Config>,
    second_opinion_override: Option<String>,
    cancel: Cancellation,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let provider_name = provider.name().to_string();
    let mut agent = AgentLoop::new(provider, tools, config, cwd);
    if let Some(session) = session {
        agent = agent.with_session(session);
    }
    if let Some(mcp_config) = mcp_config {
        agent = agent.with_mcp_config(mcp_config);
    }
    if let Some((prompt, images)) = prompt {
        history.push(Message::user_with_images(prompt, images));
    }
    let (mut rx, handle) = agent.run_in_background(history, cancel);
    let mut exit_code = 0;
    let mut need_newline = false;
    let mut reasoning = String::new();
    let mut saw_error = false;
    let mut ladder_notes: Vec<String> = Vec::new();

    while let Some(event) = rx.recv().await {
        if json {
            if let Ok(line) = serde_json::to_string(&event) {
                let _ = writeln!(out, "{line}");
            }
        } else {
            match &event {
                AgentEvent::TurnStarted { .. } => {}
                AgentEvent::TextDelta { text } => {
                    let _ = write!(out, "{text}");
                    let _ = out.flush();
                    need_newline = !text.ends_with('\n');
                }
                AgentEvent::ReasoningDelta { text } => {
                    reasoning.push_str(text);
                }
                AgentEvent::StreamReset { .. } => {
                    if need_newline {
                        let _ = writeln!(out);
                        need_newline = false;
                    }
                    reasoning.clear();
                }
                AgentEvent::ToolStart { name, input, .. } => {
                    if need_newline {
                        let _ = writeln!(out);
                        need_newline = false;
                    }
                    let _ = writeln!(out, "→ {name} {}", compact_input(input));
                }
                AgentEvent::ToolOutput {
                    name,
                    content,
                    is_error,
                    ..
                } => {
                    let marker = if *is_error { "✗" } else { "✓" };
                    let _ = writeln!(out, "{marker} {name}: {}", first_line(content, 120));
                }
                AgentEvent::ToolEnd { .. } => {}
                AgentEvent::PermissionRequired { tool, .. } => {
                    let _ = writeln!(
                        err,
                        "error: tool {tool} requires permission; run with a config that allows it"
                    );
                    saw_error = true;
                    exit_code = 1;
                }
                AgentEvent::Usage { .. } => {}
                AgentEvent::RequestUsage { .. } => {}
                AgentEvent::Compacted { .. } | AgentEvent::ContextUsage { .. } => {}
                AgentEvent::SubagentEvent { subagent_id, event } => {
                    if let Some(line) = format_subagent_status(subagent_id, event) {
                        if need_newline {
                            let _ = writeln!(out);
                            need_newline = false;
                        }
                        let _ = writeln!(err, "{line}");
                    }
                }
                AgentEvent::TodoUpdated { .. } => {}
                AgentEvent::ModelFallback { .. } => {}
                AgentEvent::AutoContinue { .. } => {}
                AgentEvent::FailureLadder {
                    class,
                    rung,
                    max,
                    resolved,
                    escalated,
                } => {
                    let status = if *escalated {
                        "escalated to user"
                    } else if *resolved {
                        "resolved"
                    } else {
                        "retrying"
                    };
                    if need_newline {
                        let _ = writeln!(out);
                        need_newline = false;
                    }
                    let _ = writeln!(
                        err,
                        "[failure ladder] {class}: {status} at rung {rung}/{max}"
                    );
                    if *resolved {
                        ladder_notes.push(format!("{class}@{rung}"));
                    } else if *escalated {
                        ladder_notes.push(format!("{class} (escalated)"));
                    }
                }
                AgentEvent::BudgetWarning { .. }
                | AgentEvent::BudgetExceeded { .. }
                | AgentEvent::BudgetAsk { .. } => {}
                AgentEvent::ProviderWait { .. } => {}
                AgentEvent::Done {
                    stop_reason,
                    turns,
                    usage,
                    cost_usd,
                } => {
                    if need_newline {
                        let _ = writeln!(out);
                        need_newline = false;
                    }
                    if !reasoning.trim().is_empty() {
                        let _ = writeln!(err, "thinking: {}", first_line(&reasoning, 200));
                    }
                    let cost = cost_usd
                        .map(|value| format!(" · ${value:.4}"))
                        .unwrap_or_default();
                    let ladder = if ladder_notes.is_empty() {
                        String::new()
                    } else {
                        format!(" · failures: {}", ladder_notes.join(", "))
                    };
                    let _ = writeln!(
                        out,
                        "[{turns} turns · {} in / {} out tokens{cost}{ladder}]",
                        usage.input_tokens, usage.output_tokens
                    );
                    if !matches!(stop_reason, StopReason::EndTurn | StopReason::StopSequence) {
                        let _ = writeln!(err, "stopped: {stop_reason:?}");
                        if matches!(
                            stop_reason,
                            StopReason::Unknown | StopReason::Cancelled | StopReason::PauseTurn
                        ) {
                            exit_code = 1;
                        }
                    }
                }
                AgentEvent::SecondOpinionStarted { provider, model } => {
                    if need_newline {
                        let _ = writeln!(out);
                        need_newline = false;
                    }
                    let _ = writeln!(out, "second opinion: reviewing with {provider}/{model}");
                }
                AgentEvent::SecondOpinionReport { report } => {
                    if need_newline {
                        let _ = writeln!(out);
                        need_newline = false;
                    }
                    let _ = write!(out, "{}", crate::format_second_opinion_output(report));
                }
                AgentEvent::SecondOpinionWarning { message } => {
                    let _ = writeln!(err, "warning: {message}");
                }
                AgentEvent::Error { .. } => {
                    saw_error = true;
                }
                AgentEvent::SafeguardBlocked {
                    rule,
                    decision,
                    message,
                    ..
                } => {
                    if decision == "block" {
                        exit_code = 1;
                    }
                    if !json {
                        let _ = writeln!(
                            err,
                            "safeguard {decision} ({rule}): {}",
                            first_line(message, 240)
                        );
                    }
                }
                AgentEvent::LongSessionUpdate { .. } => {}
            }
        }
        if let AgentEvent::Error { message } = &event {
            let friendly = tipple_tui::errors::classify_error(message, Some(&provider_name));
            exit_code = stream_error_exit_code(message, &provider_name);
            if !json {
                let _ = writeln!(err, "error: {}", friendly.one_line());
                if verbose && !friendly.raw.trim().is_empty() {
                    let _ = writeln!(err, "detail: {}", friendly.raw.trim());
                }
            }
        }
        if matches!(event, AgentEvent::Done { .. }) {
            break;
        }
    }

    match handle.await {
        Ok(outcome) => {
            if outcome.permission_required.is_some() {
                exit_code = 1;
            }
            if let Some(report) = &outcome.second_opinion {
                if report.blocking {
                    match second_opinion_override
                        .as_deref()
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                    {
                        Some(reason) => match tipple_loop::log_override(report, reason) {
                            Ok(path) => {
                                let _ = writeln!(
                                    err,
                                    "second opinion override logged to {}: {reason}",
                                    path.display()
                                );
                            }
                            Err(error) => {
                                let _ =
                                    writeln!(err, "cannot log second opinion override: {error}");
                                exit_code = 1;
                            }
                        },
                        None => {
                            let _ = writeln!(
                                err,
                                "error: blocking second-opinion findings; resolve them or pass --override-second-opinion <reason>"
                            );
                            exit_code = 1;
                        }
                    }
                }
            }
            if matches!(
                outcome.stop_reason,
                StopReason::Unknown | StopReason::Cancelled
            ) && exit_code == 0
            {
                exit_code = 1;
            }
        }
        Err(err_join) => {
            let _ = writeln!(err, "error: agent task failed: {err_join}");
            exit_code = 1;
        }
    }
    if saw_error && exit_code == 0 {
        exit_code = 1;
    }
    exit_code
}

pub async fn stream_long_session(
    provider: Arc<dyn Provider>,
    tools: Arc<ToolRegistry>,
    config: LoopConfig,
    cwd: PathBuf,
    history: Vec<Message>,
    options: tipple_loop::LongSessionOptions,
    json: bool,
    mcp_config: Option<Config>,
    cancel: Cancellation,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let provider_name = provider.name().to_string();
    let mut agent = AgentLoop::new(provider, tools, config, cwd);
    if let Some(session) = options.session.clone() {
        agent = agent.with_session(session);
    }
    if let Some(mcp_config) = mcp_config {
        agent = agent.with_mcp_config(mcp_config);
    }
    let (sink, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let runner = tokio::spawn(async move {
        tipple_loop::run_long_session(agent, history, options, sink, cancel).await
    });
    let mut exit_code = 0;
    let mut need_newline = false;
    let mut last_tick = 0usize;
    while let Some(event) = rx.recv().await {
        if json {
            if let Ok(line) = serde_json::to_string(&event) {
                let _ = writeln!(out, "{line}");
            }
        } else {
            match &event {
                AgentEvent::TextDelta { text } => {
                    let _ = write!(out, "{text}");
                    let _ = out.flush();
                    need_newline = !text.ends_with('\n');
                }
                AgentEvent::ToolStart { name, input, .. } => {
                    if need_newline {
                        let _ = writeln!(out);
                        need_newline = false;
                    }
                    let _ = writeln!(out, "→ {name} {}", compact_input(input));
                }
                AgentEvent::ToolOutput {
                    name,
                    content,
                    is_error,
                    ..
                } => {
                    let marker = if *is_error { "✗" } else { "✓" };
                    let _ = writeln!(out, "{marker} {name}: {}", first_line(content, 120));
                }
                AgentEvent::StreamReset { .. } => {
                    if need_newline {
                        let _ = writeln!(out);
                        need_newline = false;
                    }
                }
                AgentEvent::LongSessionUpdate {
                    status,
                    tick,
                    started_at_ms,
                    min_end_at_ms,
                    max_end_at_ms,
                    total_cost_usd,
                    report_path,
                } => {
                    if need_newline {
                        let _ = writeln!(out);
                        need_newline = false;
                    }
                    let now = tipple_loop::now_ms();
                    let elapsed = now.saturating_sub(*started_at_ms) / 1000;
                    let remaining = max_end_at_ms.saturating_sub(now) / 1000;
                    let min_remaining = min_end_at_ms.saturating_sub(now) / 1000;
                    let cost = total_cost_usd
                        .map(|value| format!(" · ${value:.4}"))
                        .unwrap_or_default();
                    let _ = writeln!(
                        err,
                        "[long] {} · tick {} · elapsed {}s · {remaining}s left · min {}s{cost}",
                        status, tick, elapsed, min_remaining
                    );
                    if let Some(path) = report_path {
                        let _ = writeln!(err, "[long] report: {path}");
                    }
                    if *tick != last_tick {
                        last_tick = *tick;
                    }
                }
                AgentEvent::Error { message } => {
                    let friendly =
                        tipple_tui::errors::classify_error(message, Some(&provider_name));
                    let _ = writeln!(err, "error: {}", friendly.one_line());
                }
                AgentEvent::Done { .. } => {}
                _ => {}
            }
        }
    }
    match runner.await {
        Ok(outcome) => {
            let reason = outcome.state.stop_reason.as_deref().unwrap_or("unknown");
            if !json {
                let _ = writeln!(
                    err,
                    "[long] finished ({}): {} tick(s), ${:.4}, report {}",
                    reason,
                    outcome.state.ticks,
                    outcome.state.total_cost_usd,
                    outcome.report_path.display()
                );
            }
            if matches!(reason, "error_loop" | "cancelled" | "permission_required") {
                exit_code = 1;
            }
        }
        Err(join_err) => {
            let _ = writeln!(err, "error: long session task failed: {join_err}");
            exit_code = 1;
        }
    }
    exit_code
}

fn stream_error_exit_code(message: &str, provider_name: &str) -> i32 {
    if message.contains("Tipple Safeguard") {
        return 1;
    }
    tipple_tui::errors::classify_error(message, Some(provider_name))
        .class
        .exit_code()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunArgs;
    use futures_util::stream;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use tipple_loop::DEFAULT_MAX_TURNS;
    use tipple_provider::TokenUsage;
    use tipple_provider::{ChatRequest, ChatStream, ModelInfo, ProviderError, StreamEvent};

    struct MockProvider {
        events: Mutex<VecDeque<Result<StreamEvent, ProviderError>>>,
    }

    impl MockProvider {
        fn new(events: Vec<Result<StreamEvent, ProviderError>>) -> Self {
            Self {
                events: Mutex::new(events.into()),
            }
        }
    }

    #[async_trait::async_trait]
    impl Provider for MockProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(vec![ModelInfo::new("mock-1", "mock", 8192)])
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            let events: Vec<Result<StreamEvent, ProviderError>> =
                self.events.lock().unwrap().drain(..).collect();
            Ok(Box::pin(stream::iter(events)))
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

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn streams_text_and_usage_to_stdout() {
        let provider = Arc::new(MockProvider::new(text_events("hello from mock")));
        let tools = Arc::new(ToolRegistry::new());
        let config = LoopConfig::for_provider("mock", "mock-1");
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = block_on(stream_agent(
            provider,
            tools,
            config,
            PathBuf::from("."),
            "hi".to_string(),
            false,
            &mut out,
            &mut err,
        ));
        let text = String::from_utf8(out).unwrap();
        assert_eq!(code, 0);
        assert!(text.contains("hello from mock"));
        assert!(text.contains("1 turns"));
        assert!(text.contains("10 in / 5 out tokens"));
        assert!(String::from_utf8(err).unwrap().is_empty());
    }

    #[test]
    fn json_mode_emits_one_event_per_line() {
        let provider = Arc::new(MockProvider::new(text_events("json body")));
        let tools = Arc::new(ToolRegistry::new());
        let config = LoopConfig::for_provider("mock", "mock-1");
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = block_on(stream_agent(
            provider,
            tools,
            config,
            PathBuf::from("."),
            "hi".to_string(),
            true,
            &mut out,
            &mut err,
        ));
        let text = String::from_utf8(out).unwrap();
        assert_eq!(code, 0);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.len() >= 3);
        for line in lines {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            assert!(
                value.get("TextDelta").is_some()
                    || value.get("Done").is_some()
                    || value.get("Usage").is_some()
                    || value.get("RequestUsage").is_some()
                    || value.get("ContextUsage").is_some()
                    || value.get("TurnStarted").is_some()
            );
        }
    }

    #[test]
    fn provider_stream_error_sets_nonzero_exit() {
        let provider = Arc::new(MockProvider::new(vec![Ok(StreamEvent::Error {
            message: "boom".to_string(),
            retryable: false,
        })]));
        let tools = Arc::new(ToolRegistry::new());
        let config = LoopConfig::for_provider("mock", "mock-1");
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let code = block_on(stream_agent(
            provider,
            tools,
            config,
            PathBuf::from("."),
            "hi".to_string(),
            false,
            &mut out,
            &mut err,
        ));
        assert_ne!(code, 0);
        assert!(String::from_utf8(err).unwrap().contains("boom"));
    }

    #[test]
    fn select_provider_prefers_explicit_then_config_then_available() {
        let mut config = Config::default();
        let available = vec!["openai".to_string(), "groq".to_string()];
        assert_eq!(select_provider(&config, &available, Some("Groq")), "groq");
        assert_eq!(select_provider(&config, &available, None), "openai");
        config.general.default_provider = Some("groq".to_string());
        assert_eq!(select_provider(&config, &available, None), "groq");
        assert_eq!(select_provider(&config, &[], None), "groq");
    }

    #[test]
    fn select_model_uses_order_of_preference() {
        let mut config = Config::default();
        assert_eq!(select_model(&config, "anthropic", Some("x")), "x");
        let first = curated_models_for("anthropic")[0].id.clone();
        assert_eq!(select_model(&config, "anthropic", None), first);
        config.general.default_model = Some("configured".to_string());
        assert_eq!(select_model(&config, "anthropic", None), "configured");
        config.general.default_model = None;
        assert_eq!(select_model(&config, "unknown", None), "default");
    }

    #[test]
    fn tool_registry_allows_ask_defaults_non_interactively() {
        let config = Config::default();
        let registry = tool_registry(&config);
        assert!(matches!(
            registry.permission_for("shell"),
            Permission::Allow
        ));
    }

    #[test]
    fn loop_config_sets_max_turns() {
        let config = loop_config("anthropic", "claude-sonnet", 0);
        assert_eq!(config.max_turns, 1);
        let config = loop_config("anthropic", "claude-sonnet", 7);
        assert_eq!(config.max_turns, 7);
        assert_eq!(DEFAULT_MAX_TURNS, 25);
    }

    #[test]
    fn run_args_parse_repeated_fallback_models() {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from([
            "tipple",
            "run",
            "hello",
            "--model",
            "primary",
            "--fallback-model",
            "openai/gpt-5-mini",
            "--fallback-model",
            "anthropic/claude-haiku",
        ])
        .unwrap();
        let Some(crate::Command::Run(RunArgs {
            fallback_models, ..
        })) = cli.command
        else {
            panic!("expected run command");
        };
        assert_eq!(
            fallback_models,
            vec![
                "openai/gpt-5-mini".to_string(),
                "anthropic/claude-haiku".to_string()
            ]
        );
    }

    #[test]
    fn run_args_parse_flags() {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from([
            "tipple",
            "run",
            "fix",
            "it",
            "--model",
            "m",
            "--provider",
            "p",
            "--cwd",
            "/tmp",
            "--max-turns",
            "3",
            "--json",
        ])
        .unwrap();
        let Some(crate::Command::Run(RunArgs {
            prompt,
            model,
            provider,
            cwd,
            max_turns,
            subagent,
            json,
            verbose,
            resume,
            rewind,
            ..
        })) = cli.command
        else {
            panic!("expected run command");
        };
        assert_eq!(prompt.join(" "), "fix it");
        assert_eq!(model.as_deref(), Some("m"));
        assert_eq!(provider.as_deref(), Some("p"));
        assert_eq!(cwd.unwrap().to_str(), Some("/tmp"));
        assert_eq!(max_turns, Some(3));
        assert_eq!(subagent, None);
        assert!(json);
        assert!(!verbose);
        assert_eq!(resume, None);
        assert_eq!(rewind, None);
    }

    #[test]
    fn update_check_flag_accepts_check_and_legacy_alias() {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from(["tipple", "update", "--check"]).unwrap();
        let Some(crate::Command::Update(crate::UpdateArgs { check, .. })) = cli.command else {
            panic!("expected update command");
        };
        assert!(check);
        let cli = crate::Cli::try_parse_from(["tipple", "update", "--check-only"]).unwrap();
        let Some(crate::Command::Update(crate::UpdateArgs { check, .. })) = cli.command else {
            panic!("expected update command");
        };
        assert!(check);
        let cli = crate::Cli::try_parse_from(["tipple", "update", "--channel", "nightly"]).unwrap();
        let Some(crate::Command::Update(crate::UpdateArgs { channel, .. })) = cli.command else {
            panic!("expected update command");
        };
        assert_eq!(channel.as_deref(), Some("nightly"));
    }

    #[test]
    fn chat_flags_parse_via_subcommand_and_short_flag() {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from([
            "tipple",
            "chat",
            "--resume",
            "abc123",
            "--model",
            "m",
            "--provider",
            "p",
            "--max-turns",
            "4",
        ])
        .unwrap();
        let Some(crate::Command::Chat(crate::ChatArgs {
            resume,
            model,
            provider,
            max_turns,
            read_only,
        })) = cli.command
        else {
            panic!("expected chat command");
        };
        assert_eq!(resume.as_deref(), Some("abc123"));
        assert_eq!(model.as_deref(), Some("m"));
        assert_eq!(provider.as_deref(), Some("p"));
        assert_eq!(max_turns, Some(4));
        assert!(!read_only);
        let cli = crate::Cli::try_parse_from(["tipple", "-i"]).unwrap();
        assert!(cli.interactive);
        assert!(cli.command.is_none());
    }

    #[test]
    fn run_subagent_flag_parses_and_formats_child_events() {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from([
            "tipple",
            "run",
            "--subagent",
            "explore",
            "inspect",
            "the",
            "repo",
        ])
        .unwrap();
        let Some(crate::Command::Run(RunArgs {
            subagent, prompt, ..
        })) = cli.command
        else {
            panic!("expected run command");
        };
        assert_eq!(subagent.as_deref(), Some("explore"));
        assert_eq!(prompt.join(" "), "inspect the repo");
        let line = format_subagent_status(
            "subagent-1",
            &AgentEvent::ToolStart {
                id: "1".to_string(),
                name: "read".to_string(),
                input: serde_json::json!({"path": "README.md"}),
            },
        )
        .unwrap();
        assert!(line.contains("[subagent-1]"));
        assert!(line.contains("read"));
        let done = format_subagent_status(
            "subagent-1",
            &AgentEvent::Done {
                stop_reason: StopReason::EndTurn,
                turns: 1,
                usage: tipple_provider::TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                },
                cost_usd: Some(0.001),
            },
        )
        .unwrap();
        assert!(done.contains("done"));
        assert!(done.contains("10 in / 5 out tokens"));
    }

    #[test]
    fn agent_resolution_handles_builtins_and_unknown_names() {
        let cwd = std::path::Path::new(".");
        let general = resolve_agent(cwd, None).unwrap();
        assert_eq!(general.name, "general");
        assert!(!general.read_only);
        assert!(general.instructions.is_none());

        let plan = resolve_agent(cwd, Some("plan")).unwrap();
        assert_eq!(plan.name, "plan");
        assert!(plan.read_only);
        assert!(plan.instructions.unwrap().contains("plan mode"));

        let explore = resolve_agent(cwd, Some("explore")).unwrap();
        assert!(explore.read_only);
        assert!(explore.instructions.unwrap().contains("explore mode"));

        let testgen = resolve_agent(cwd, Some("testgen")).unwrap();
        assert!(!testgen.read_only);
        assert!(testgen
            .instructions
            .unwrap()
            .contains("test-generation mode"));

        let err = resolve_agent(cwd, Some("nonexistent-agent")).unwrap_err();
        assert!(err.contains("unknown agent"));
        assert!(err.contains("general"));
    }

    #[test]
    fn custom_agent_permissions_are_enforced_on_primary_tools() {
        let dir =
            std::env::temp_dir().join(format!("tipple-agent-permissions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let agents = dir.join(".tippletree").join("agents");
        std::fs::create_dir_all(&agents).unwrap();
        std::fs::write(
            agents.join("locked.md"),
            "---\nname: locked\ndescription: Locked agent\nmode: primary\npermissions:\n  shell: deny\n---\nPrompt\n",
        )
        .unwrap();
        let selection = resolve_agent(&dir, Some("locked")).unwrap();
        assert_eq!(selection.permissions.get("shell"), Some(&Permission::Deny));
        let config = Config::default();
        let tools = apply_agent_tools(tool_registry(&config), &selection);
        assert_eq!(
            tools.permission_decision("shell", &serde_json::json!({"command": "echo hi"})),
            tipple_sandbox::Decision::Deny
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn safeguard_stream_errors_exit_with_one() {
        assert_eq!(
            stream_error_exit_code(
                "Tipple Safeguard blocked tool `shell`: it matches rule `malware.create`",
                "anthropic"
            ),
            1
        );
        assert_eq!(
            stream_error_exit_code("Safeguard block: request matches rule", "anthropic"),
            tipple_tui::errors::classify_error(
                "Safeguard block: request matches rule",
                Some("anthropic")
            )
            .class
            .exit_code()
        );
    }

    #[test]
    fn read_only_session_hides_write_tools() {
        let config = tipple_config::Config::default();
        let general = resolve_agent(std::path::Path::new("."), None).unwrap();
        let selection = with_read_only(general, true);
        let tools = apply_agent_tools(tool_registry(&config), &selection);
        let mut names = tools.names();
        names.sort();
        assert_eq!(names, vec!["glob", "grep", "read"]);

        let unchanged = with_read_only(
            resolve_agent(std::path::Path::new("."), None).unwrap(),
            false,
        );
        let full = apply_agent_tools(tool_registry(&config), &unchanged);
        assert!(full.names().contains(&"write".to_string()));
    }

    #[test]
    fn read_only_agents_restrict_tools_to_the_read_set() {
        let config = tipple_config::Config::default();
        let selection = resolve_agent(std::path::Path::new("."), Some("plan")).unwrap();
        let tools = apply_agent_tools(tool_registry(&config), &selection);
        let names = tools.names();
        assert!(names.contains(&"read".to_string()));
        assert!(names.contains(&"glob".to_string()));
        assert!(names.contains(&"grep".to_string()));
        assert!(!names.contains(&"write".to_string()));
        assert!(!names.contains(&"bash".to_string()));

        let general = resolve_agent(std::path::Path::new("."), None).unwrap();
        let full = apply_agent_tools(tool_registry(&config), &general);
        assert!(full.names().contains(&"write".to_string()));

        let loop_config =
            apply_agent_instructions(loop_config("anthropic", "model", 3), &tools, &selection);
        let system = loop_config.system.unwrap();
        assert!(system.contains("plan mode"));
        assert!(system.contains("Available tools:"));
    }
}
