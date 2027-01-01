use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::json;
use tipple_loop::subagent::SubagentTool;
use tipple_loop::{Cancellation, LoopConfig, PoolBudget, WorkerPool, WorkerSpec, WorkerStatus};
use tipple_provider::{
    ChatRequest, ChatStream, ModelInfo, Provider, ProviderError, StopReason, StreamEvent,
    TokenUsage,
};
use tipple_tools::ToolRegistry;

struct ScriptedProvider {
    calls: AtomicUsize,
    delay_ms: u64,
    usage: (u32, u32),
    block_marker: Option<String>,
}

impl ScriptedProvider {
    fn new(usage: (u32, u32)) -> Self {
        Self {
            calls: AtomicUsize::new(0),
            delay_ms: 0,
            usage,
            block_marker: None,
        }
    }

    fn delay(mut self, ms: u64) -> Self {
        self.delay_ms = ms;
        self
    }

    fn block_marker(mut self, marker: &str) -> Self {
        self.block_marker = Some(marker.to_string());
        self
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

fn request_text(request: &ChatRequest) -> String {
    request
        .messages
        .iter()
        .map(|message| message.text())
        .collect::<Vec<_>>()
        .join("\n")
}

#[async_trait::async_trait]
impl Provider for ScriptedProvider {
    fn name(&self) -> &str {
        "scripted"
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(Vec::new())
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        if let Some(marker) = &self.block_marker {
            if request_text(&request).contains(marker.as_str()) {
                std::future::pending::<()>().await;
            }
        }
        let index = self.calls.fetch_add(1, Ordering::SeqCst);
        if self.delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
        }
        let events = vec![
            Ok(StreamEvent::TextDelta {
                text: format!("worker reply {index}"),
            }),
            Ok(StreamEvent::Usage(TokenUsage {
                input_tokens: self.usage.0,
                output_tokens: self.usage.1,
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

fn temp_dir(label: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "tipple-pool-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

fn harness(
    provider: Arc<dyn Provider>,
    workspace: &PathBuf,
) -> (
    SubagentTool,
    tokio::sync::mpsc::UnboundedReceiver<tipple_loop::AgentEvent>,
) {
    let (sink, rx) = tokio::sync::mpsc::unbounded_channel();
    let tool = SubagentTool::new(
        provider,
        ToolRegistry::new().snapshot(),
        LoopConfig::new("model"),
        workspace.clone(),
        sink,
        Cancellation::new(),
        None,
    );
    (tool, rx)
}

#[tokio::test]
async fn pool_collects_results_in_spec_order() {
    let workspace = temp_dir("order");
    let provider = Arc::new(ScriptedProvider::new((10, 5)));
    let (tool, _rx) = harness(provider.clone(), &workspace);
    let specs = vec![
        WorkerSpec::new("alpha", "job alpha"),
        WorkerSpec::new("beta", "job beta"),
        WorkerSpec::new("gamma", "job gamma"),
    ];
    let (pool, handle) = WorkerPool::new(specs, PoolBudget::new(2));
    assert_eq!(
        handle.worker_ids(),
        vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()]
    );
    let report = pool.run(&tool).await;
    let ids: Vec<String> = report
        .results
        .iter()
        .map(|result| result.id.clone())
        .collect();
    assert_eq!(ids, vec!["alpha", "beta", "gamma"]);
    assert!(report
        .results
        .iter()
        .all(|result| result.status == WorkerStatus::Completed));
    assert!(report
        .results
        .iter()
        .all(|result| result.final_text.starts_with("worker reply")));
    assert!(report
        .results
        .iter()
        .all(|result| result.subagent_id.is_some()));
    assert_eq!(report.total_input_tokens, 30);
    assert_eq!(report.total_output_tokens, 15);
    assert_eq!(report.completed(), 3);
    assert!(!report.budget_exhausted);
    assert_eq!(report.cancelled, 0);
    assert_eq!(provider.calls(), 3);

    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["results"][0]["status"], json!("completed"));
    assert_eq!(json["total_input_tokens"], json!(30));
}

#[tokio::test]
async fn pool_enforces_per_worker_budget() {
    let workspace = temp_dir("per-worker-budget");
    let provider = Arc::new(ScriptedProvider::new((10, 5)));
    let (tool, _rx) = harness(provider.clone(), &workspace);
    let specs = vec![
        WorkerSpec::new("tight", "job tight"),
        WorkerSpec::new("roomy", "job roomy"),
    ];
    let (pool, _handle) = WorkerPool::new(specs, PoolBudget::new(2).per_worker_tokens(12));
    let report = pool.run(&tool).await;
    let tight = report.result("tight").unwrap();
    let roomy = report.result("roomy").unwrap();
    assert_eq!(tight.status, WorkerStatus::BudgetExhausted);
    assert!(
        tight
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("budget"),
        "error: {:?}",
        tight.error
    );
    assert!(tight.final_text.starts_with("worker reply"));
    assert_eq!(
        report.result("roomy").unwrap().status,
        WorkerStatus::BudgetExhausted
    );
    assert!(report.budget_exhausted);
    assert_eq!(roomy.input_tokens + roomy.output_tokens, 15);
    assert_eq!(provider.calls(), 2);
}

#[tokio::test]
async fn pool_enforces_total_budget_and_skips_remaining_workers() {
    let workspace = temp_dir("total-budget");
    let provider = Arc::new(ScriptedProvider::new((10, 5)));
    let (tool, _rx) = harness(provider.clone(), &workspace);
    let specs = vec![
        WorkerSpec::new("one", "job one"),
        WorkerSpec::new("two", "job two"),
        WorkerSpec::new("three", "job three"),
        WorkerSpec::new("four", "job four"),
    ];
    let (pool, _handle) = WorkerPool::new(specs, PoolBudget::new(1).total_tokens(20));
    let report = pool.run(&tool).await;
    assert_eq!(
        report.result("one").unwrap().status,
        WorkerStatus::Completed
    );
    assert_eq!(
        report.result("two").unwrap().status,
        WorkerStatus::Completed
    );
    for skipped in ["three", "four"] {
        let result = report.result(skipped).unwrap();
        assert_eq!(result.status, WorkerStatus::BudgetExhausted);
        assert!(result
            .error
            .as_deref()
            .unwrap_or_default()
            .contains("budget already spent"));
        assert_eq!(result.turns, 0);
    }
    assert!(report.budget_exhausted);
    assert_eq!(provider.calls(), 2);
    assert_eq!(report.total_input_tokens, 20);
}

#[tokio::test]
async fn pool_cancel_all_stops_every_worker() {
    let workspace = temp_dir("cancel-all");
    let provider = Arc::new(ScriptedProvider::new((10, 5)).block_marker("job"));
    let (tool, _rx) = harness(provider.clone(), &workspace);
    let specs = vec![
        WorkerSpec::new("one", "job one"),
        WorkerSpec::new("two", "job two"),
        WorkerSpec::new("three", "job three"),
    ];
    let (pool, handle) = WorkerPool::new(specs, PoolBudget::new(3));
    let task = tokio::spawn(async move {
        let report = pool.run(&tool).await;
        report
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    handle.cancel_all();
    let report = tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .expect("pool did not stop after cancel_all")
        .unwrap();
    assert_eq!(report.cancelled, 3);
    assert!(report
        .results
        .iter()
        .all(|result| result.status == WorkerStatus::Cancelled));
    assert_eq!(report.completed(), 0);
    assert_eq!(provider.calls(), 0);
}

#[tokio::test]
async fn pool_cancel_worker_leaves_other_workers_running() {
    let workspace = temp_dir("cancel-one");
    let provider = Arc::new(ScriptedProvider::new((10, 5)).block_marker("slow job"));
    let (tool, _rx) = harness(provider.clone(), &workspace);
    let specs = vec![
        WorkerSpec::new("slow", "slow job"),
        WorkerSpec::new("fast", "fast job"),
    ];
    let (pool, handle) = WorkerPool::new(specs, PoolBudget::new(2));
    let task = tokio::spawn(async move { pool.run(&tool).await });
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(handle.cancel_worker("slow"));
    assert!(!handle.cancel_worker("missing"));
    assert!(handle.is_cancelled("slow"));
    assert!(!handle.is_cancelled("fast"));
    let report = tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .expect("pool did not stop")
        .unwrap();
    assert_eq!(
        report.result("slow").unwrap().status,
        WorkerStatus::Cancelled
    );
    assert_eq!(
        report.result("fast").unwrap().status,
        WorkerStatus::Completed
    );
    assert_eq!(report.cancelled, 1);
    assert_eq!(report.completed(), 1);
}

#[tokio::test]
async fn pool_parent_cancellation_cancels_workers() {
    let workspace = temp_dir("parent-cancel");
    let provider = Arc::new(ScriptedProvider::new((10, 5)).block_marker("job"));
    let (tool, _rx) = harness(provider.clone(), &workspace);
    let parent = Cancellation::new();
    let specs = vec![WorkerSpec::new("one", "job one")];
    let (pool, _handle) = WorkerPool::new(specs, PoolBudget::new(1));
    let pool = pool.with_cancel(parent.clone());
    let task = tokio::spawn(async move { pool.run(&tool).await });
    tokio::time::sleep(Duration::from_millis(80)).await;
    parent.cancel();
    let report = tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .expect("pool did not stop on parent cancel")
        .unwrap();
    assert_eq!(report.cancelled, 1);
    assert_eq!(
        report.result("one").unwrap().status,
        WorkerStatus::Cancelled
    );
}

#[tokio::test]
async fn pool_steers_worker_into_follow_up_round() {
    let workspace = temp_dir("steer");
    let provider = Arc::new(ScriptedProvider::new((10, 5)).delay(60));
    let (tool, _rx) = harness(provider.clone(), &workspace);
    let specs = vec![WorkerSpec::new("alpha", "initial job")];
    let (pool, handle) = WorkerPool::new(specs, PoolBudget::new(1));
    let task = tokio::spawn(async move { pool.run(&tool).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(handle.steer("alpha", "second thought"));
    assert!(!handle.steer("missing", "nope"));
    assert!(!handle.steer("alpha", "   "));
    let report = tokio::time::timeout(Duration::from_secs(20), task)
        .await
        .expect("steered pool did not finish")
        .unwrap();
    let result = report.result("alpha").unwrap();
    assert_eq!(result.status, WorkerStatus::Completed);
    assert_eq!(result.steered, 1);
    assert_eq!(result.turns, 2);
    assert_eq!(provider.calls(), 2);
    assert_eq!(report.total_input_tokens, 20);
    assert!(result.final_text.starts_with("worker reply 1"));
}
