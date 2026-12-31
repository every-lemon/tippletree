use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use tipple_config::{Config, Permission};
use tipple_loop::{AgentEvent, AgentLoop, Cancellation, LoopConfig};
use tipple_provider::{curated_models_for, Message, Provider, StopReason};
use tipple_tools::ToolRegistry;

pub struct RunPlan {
    pub provider: String,
    pub model: String,
    pub cwd: PathBuf,
    pub max_turns: usize,
}

pub fn select_provider(
    config: &Config,
    available: &[String],
    explicit: Option<&str>,
) -> String {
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

pub fn loop_config(provider: &str, model: &str, max_turns: usize) -> LoopConfig {
    LoopConfig::for_provider(provider, model).with_max_turns(max_turns.max(1))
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
    mut history: Vec<Message>,
    prompt: String,
    json: bool,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let agent = AgentLoop::new(provider, tools, config, cwd);
    let cancel = Cancellation::new();
    history.push(Message::user(prompt));
    let (mut rx, handle) = agent.run_in_background(history, cancel);
    let mut exit_code = 0;
    let mut need_newline = false;
    let mut reasoning = String::new();
    let mut saw_error = false;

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
                AgentEvent::Compacted { .. } => {}
                AgentEvent::SubagentEvent { .. } => {}
                AgentEvent::TodoUpdated { .. } => {}
                AgentEvent::ModelFallback { .. } => {}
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
                    let _ = writeln!(
                        out,
                        "[{turns} turns · {} in / {} out tokens{cost}]",
                        usage.input_tokens, usage.output_tokens
                    );
                    if !matches!(stop_reason, StopReason::EndTurn | StopReason::StopSequence) {
                        let _ = writeln!(err, "stopped: {stop_reason:?}");
                        if matches!(
                            stop_reason,
                            StopReason::Unknown
                                | StopReason::Cancelled
                                | StopReason::PauseTurn
                        ) {
                            exit_code = 1;
                        }
                    }
                }
                AgentEvent::Error { message } => {
                    let _ = writeln!(err, "error: {message}");
                    saw_error = true;
                    exit_code = 1;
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
            if matches!(outcome.stop_reason, StopReason::Unknown | StopReason::Cancelled)
                && exit_code == 0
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunArgs;
    use futures_util::stream;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use tipple_loop::DEFAULT_MAX_TURNS;
    use tipple_provider::{ChatRequest, ChatStream, ModelInfo, ProviderError, StreamEvent};
    use tipple_provider::TokenUsage;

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
            assert!(value.get("TextDelta").is_some()
                || value.get("Done").is_some()
                || value.get("Usage").is_some()
                || value.get("TurnStarted").is_some());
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
            json,
            resume,
        })) = cli.command
        else {
            panic!("expected run command");
        };
        assert_eq!(prompt.join(" "), "fix it");
        assert_eq!(model.as_deref(), Some("m"));
        assert_eq!(provider.as_deref(), Some("p"));
        assert_eq!(cwd.unwrap().to_str(), Some("/tmp"));
        assert_eq!(max_turns, Some(3));
        assert!(json);
        assert_eq!(resume, None);
    }
}
