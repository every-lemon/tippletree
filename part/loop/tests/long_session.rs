use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use tipple_config::{Config, LongSessionConfig, Permission};
use tipple_loop::{
    run_long_session, AgentLoop, Cancellation, LongSessionOptions, LoopConfig,
};
use tipple_provider::{
    ChatRequest, ChatStream, ModelInfo, Provider, ProviderError, StopReason, StreamEvent,
    TokenUsage,
};
use tipple_tools::ToolRegistry;

struct MockProvider {
    responses: Mutex<VecDeque<Vec<Result<StreamEvent, ProviderError>>>>,
}

impl MockProvider {
    fn new(responses: Vec<Vec<Result<StreamEvent, ProviderError>>>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
        }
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

    async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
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

fn temp_dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "tipple-long-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn long_config(max_duration_secs: u64) -> LongSessionConfig {
    LongSessionConfig {
        enabled: true,
        start_at: "now".to_string(),
        min_duration_secs: 0,
        max_duration_secs,
        tick_secs: 0,
        check_in_every_secs: 300,
        max_idle_ticks: 2,
        max_error_ticks: 3,
        max_turns_per_tick: 4,
        turn_budget_usd: None,
        total_budget_usd: None,
    }
}

fn tools_for(dir: &PathBuf) -> Arc<ToolRegistry> {
    let mut config = Config::default();
    config.tools.default = Permission::Allow;
    Arc::new(ToolRegistry::from_config_in(&config, dir))
}

fn agent_for(provider: Arc<MockProvider>, dir: &PathBuf) -> AgentLoop {
    AgentLoop::new(
        provider,
        tools_for(dir),
        LoopConfig::new("model").with_pricing(1.0, 1.0),
        dir.clone(),
    )
}

#[tokio::test]
async fn goal_marker_stops_and_writes_report() {
    let dir = temp_dir("goal");
    let state_dir = dir.join("state");
    let provider = Arc::new(MockProvider::new(vec![text_events("finished GOAL_MET")]));
    let agent = agent_for(provider, &dir);
    let options = LongSessionOptions {
        session_id: "goal-session".to_string(),
        goal: "ship it".to_string(),
        prompt: "ship it".to_string(),
        config: long_config(60),
        state_dir: Some(state_dir.clone()),
        session: None,
    };
    let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = run_long_session(
        agent,
        Vec::new(),
        options,
        sink,
        Cancellation::new(),
    )
    .await;
    assert_eq!(outcome.state.stop_reason.as_deref(), Some("goal_met"));
    assert_eq!(outcome.state.ticks, 1);
    assert!(outcome.report_path.is_file());
    let report = std::fs::read_to_string(&outcome.report_path).unwrap();
    assert!(report.contains("# Long Session Report"));
    assert!(report.contains("goal_met"));
    let log = std::fs::read_to_string(state_dir.join("long/goal-session.log.jsonl")).unwrap();
    assert!(log.contains("\"event\":\"tick\""));
    assert!(log.contains("\"event\":\"finished\""));
    let state = tipple_loop::load_long_session_state("goal-session", Some(&state_dir)).unwrap();
    assert_eq!(state.status, "finished");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn repeated_output_stops_on_no_progress_and_budget_caps() {
    let dir = temp_dir("idle");
    let state_dir = dir.join("state");
    let provider = Arc::new(MockProvider::new(vec![
        text_events("same output"),
        text_events("same output"),
        text_events("same output"),
    ]));
    let agent = agent_for(provider, &dir);
    let options = LongSessionOptions {
        session_id: "idle-session".to_string(),
        goal: "goal".to_string(),
        prompt: "goal".to_string(),
        config: long_config(60),
        state_dir: Some(state_dir.clone()),
        session: None,
    };
    let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = run_long_session(agent, Vec::new(), options, sink, Cancellation::new()).await;
    assert_eq!(outcome.state.stop_reason.as_deref(), Some("no_progress"));
    assert!(outcome.state.ticks >= 3);
    let _ = std::fs::remove_dir_all(&dir);

    let dir = temp_dir("budget");
    let state_dir = dir.join("state");
    let provider = Arc::new(MockProvider::new(vec![text_events("work")]));
    let agent = agent_for(provider, &dir);
    let mut config = long_config(60);
    config.total_budget_usd = Some(0.000001);
    let options = LongSessionOptions {
        session_id: "budget-session".to_string(),
        goal: "goal".to_string(),
        prompt: "goal".to_string(),
        config,
        state_dir: Some(state_dir),
        session: None,
    };
    let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
    let outcome = run_long_session(agent, Vec::new(), options, sink, Cancellation::new()).await;
    assert_eq!(outcome.state.stop_reason.as_deref(), Some("budget"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn resumed_session_continues_from_saved_state() {
    let dir = temp_dir("resume");
    let state_dir = dir.join("state");
    let provider = Arc::new(MockProvider::new(vec![
        text_events("same"),
        text_events("same"),
        text_events("same"),
    ]));
    let agent = agent_for(provider, &dir);
    let options = LongSessionOptions {
        session_id: "resume-session".to_string(),
        goal: "goal".to_string(),
        prompt: "goal".to_string(),
        config: long_config(60),
        state_dir: Some(state_dir.clone()),
        session: None,
    };
    let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
    let first = run_long_session(agent, Vec::new(), options, sink, Cancellation::new()).await;
    assert_eq!(first.state.stop_reason.as_deref(), Some("no_progress"));

    let provider = Arc::new(MockProvider::new(vec![text_events("complete GOAL_MET")]));
    let agent = agent_for(provider, &dir);
    let options = LongSessionOptions {
        session_id: "resume-session".to_string(),
        goal: "goal".to_string(),
        prompt: "goal".to_string(),
        config: long_config(60),
        state_dir: Some(state_dir),
        session: None,
    };
    let (sink, _rx) = tokio::sync::mpsc::unbounded_channel();
    let second = run_long_session(
        agent,
        first.history,
        options,
        sink,
        Cancellation::new(),
    )
    .await;
    assert_eq!(second.state.stop_reason.as_deref(), Some("goal_met"));
    assert!(second.state.ticks >= first.state.ticks + 1);
    let _ = std::fs::remove_dir_all(&dir);
}
