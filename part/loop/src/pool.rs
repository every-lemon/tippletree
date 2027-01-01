use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use futures_util::future::join_all;
use serde::Serialize;
use tipple_provider::Message;
use tokio::sync::Semaphore;

use crate::cancel::Cancellation;
use crate::subagent::{SubagentOverrides, SubagentTool};

pub const MAX_STEER_ROUNDS: usize = 2;

fn default_kind() -> String {
    "general".to_string()
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerSpec {
    pub id: String,
    pub prompt: String,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_turns: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget_tokens: Option<u32>,
}

impl WorkerSpec {
    pub fn new(id: impl Into<String>, prompt: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            prompt: prompt.into(),
            kind: default_kind(),
            max_turns: None,
            budget_tokens: None,
        }
    }

    pub fn kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = kind.into();
        self
    }

    pub fn max_turns(mut self, max_turns: usize) -> Self {
        self.max_turns = Some(max_turns);
        self
    }

    pub fn budget_tokens(mut self, tokens: u32) -> Self {
        self.budget_tokens = Some(tokens);
        self
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PoolBudget {
    pub max_parallel: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub per_worker_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u32>,
}

impl Default for PoolBudget {
    fn default() -> Self {
        Self {
            max_parallel: 4,
            per_worker_tokens: None,
            total_tokens: None,
        }
    }
}

impl PoolBudget {
    pub fn new(max_parallel: usize) -> Self {
        Self {
            max_parallel: max_parallel.max(1),
            ..Self::default()
        }
    }

    pub fn per_worker_tokens(mut self, tokens: u32) -> Self {
        self.per_worker_tokens = Some(tokens);
        self
    }

    pub fn total_tokens(mut self, tokens: u32) -> Self {
        self.total_tokens = Some(tokens);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerStatus {
    Completed,
    Failed,
    Cancelled,
    BudgetExhausted,
}

#[derive(Debug, Clone, Serialize)]
pub struct WorkerResult {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_id: Option<String>,
    pub status: WorkerStatus,
    pub final_text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub turns: usize,
    pub input_tokens: u32,
    pub output_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    pub steered: usize,
}

impl WorkerResult {
    fn blank(spec: &WorkerSpec, status: WorkerStatus) -> Self {
        Self {
            id: spec.id.clone(),
            subagent_id: None,
            status,
            final_text: String::new(),
            error: None,
            turns: 0,
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: None,
            steered: 0,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct PoolReport {
    pub results: Vec<WorkerResult>,
    pub total_input_tokens: u32,
    pub total_output_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total_cost_usd: Option<f64>,
    pub budget_exhausted: bool,
    pub cancelled: usize,
}

impl PoolReport {
    pub fn result(&self, id: &str) -> Option<&WorkerResult> {
        self.results.iter().find(|result| result.id == id)
    }

    pub fn completed(&self) -> usize {
        self.results
            .iter()
            .filter(|result| result.status == WorkerStatus::Completed)
            .count()
    }
}

struct PoolShared {
    cancelled: Mutex<HashSet<String>>,
    signals: Mutex<HashMap<String, Cancellation>>,
    steer: Mutex<HashMap<String, Vec<String>>>,
    known: HashSet<String>,
}

#[derive(Clone)]
pub struct WorkerPoolHandle {
    shared: Arc<PoolShared>,
}

impl WorkerPoolHandle {
    fn new(specs: &[WorkerSpec]) -> Self {
        let mut signals = HashMap::new();
        for spec in specs {
            signals.insert(spec.id.clone(), Cancellation::new());
        }
        let shared = PoolShared {
            cancelled: Mutex::new(HashSet::new()),
            signals: Mutex::new(signals),
            steer: Mutex::new(HashMap::new()),
            known: specs.iter().map(|spec| spec.id.clone()).collect(),
        };
        Self {
            shared: Arc::new(shared),
        }
    }

    pub fn worker_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.shared.known.iter().cloned().collect();
        ids.sort();
        ids
    }

    pub fn cancel_worker(&self, id: &str) -> bool {
        if !self.shared.known.contains(id) {
            return false;
        }
        self.shared.cancelled.lock().unwrap().insert(id.to_string());
        if let Some(signal) = self.shared.signals.lock().unwrap().get(id) {
            signal.cancel();
        }
        true
    }

    pub fn cancel_all(&self) {
        let ids: Vec<String> = self.shared.known.iter().cloned().collect();
        for id in ids {
            self.cancel_worker(&id);
        }
    }

    pub fn steer(&self, id: &str, message: impl Into<String>) -> bool {
        if !self.shared.known.contains(id) {
            return false;
        }
        let message = message.into();
        if message.trim().is_empty() {
            return false;
        }
        self.shared
            .steer
            .lock()
            .unwrap()
            .entry(id.to_string())
            .or_default()
            .push(message);
        true
    }

    pub fn is_cancelled(&self, id: &str) -> bool {
        self.shared.cancelled.lock().unwrap().contains(id)
    }

    fn signal(&self, id: &str) -> Cancellation {
        self.shared
            .signals
            .lock()
            .unwrap()
            .get(id)
            .cloned()
            .unwrap_or_default()
    }

    fn take_steer(&self, id: &str) -> Vec<String> {
        self.shared
            .steer
            .lock()
            .unwrap()
            .get_mut(id)
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

pub struct WorkerPool {
    specs: Vec<WorkerSpec>,
    budget: PoolBudget,
    handle: WorkerPoolHandle,
    cancel: Cancellation,
}

impl WorkerPool {
    pub fn new(specs: Vec<WorkerSpec>, budget: PoolBudget) -> (Self, WorkerPoolHandle) {
        let handle = WorkerPoolHandle::new(&specs);
        let pool = Self {
            specs,
            budget,
            handle: handle.clone(),
            cancel: Cancellation::new(),
        };
        (pool, handle)
    }

    pub fn with_cancel(mut self, cancel: Cancellation) -> Self {
        self.cancel = cancel;
        self
    }

    pub fn budget(&self) -> &PoolBudget {
        &self.budget
    }

    pub async fn run(&self, tool: &SubagentTool) -> PoolReport {
        let parallel = self.budget.max_parallel.max(1);
        let permits = Arc::new(Semaphore::new(parallel));
        let spent = Arc::new(AtomicU32::new(0));
        let runs = self.specs.iter().map(|spec| {
            let permits = permits.clone();
            let spent = spent.clone();
            let handle = &self.handle;
            let budget = &self.budget;
            let cancel = &self.cancel;
            async move {
                let permit = permits.acquire().await;
                run_worker(tool, spec, budget, handle, cancel, &spent).await
            }
        });
        let results = join_all(runs).await;
        let mut report = PoolReport {
            total_cost_usd: None,
            ..PoolReport::default()
        };
        let mut cost = 0.0f64;
        let mut has_cost = false;
        for result in results {
            report.total_input_tokens = report
                .total_input_tokens
                .saturating_add(result.input_tokens);
            report.total_output_tokens = report
                .total_output_tokens
                .saturating_add(result.output_tokens);
            if let Some(worker_cost) = result.cost_usd {
                cost += worker_cost;
                has_cost = true;
            }
            match result.status {
                WorkerStatus::Cancelled => report.cancelled += 1,
                WorkerStatus::BudgetExhausted => report.budget_exhausted = true,
                _ => {}
            }
            report.results.push(result);
        }
        if has_cost {
            report.total_cost_usd = Some(cost);
        }
        report
    }
}

async fn run_worker(
    tool: &SubagentTool,
    spec: &WorkerSpec,
    budget: &PoolBudget,
    handle: &WorkerPoolHandle,
    cancel: &Cancellation,
    spent: &AtomicU32,
) -> WorkerResult {
    let cap = match (spec.budget_tokens, budget.per_worker_tokens) {
        (Some(worker), Some(pool)) => Some(worker.min(pool)),
        (Some(worker), None) => Some(worker),
        (None, Some(pool)) => Some(pool),
        (None, None) => None,
    };
    if cancel.is_cancelled() || handle.is_cancelled(&spec.id) {
        return WorkerResult::blank(spec, WorkerStatus::Cancelled);
    }
    if let Some(total) = budget.total_tokens {
        if spent.load(Ordering::SeqCst) >= total {
            let mut result = WorkerResult::blank(spec, WorkerStatus::BudgetExhausted);
            result.error = Some("pool token budget already spent".to_string());
            return result;
        }
    }
    let signal = handle.signal(&spec.id);
    let mut history: Vec<Message> = Vec::new();
    let mut prompt = spec.prompt.clone();
    let mut result = WorkerResult::blank(spec, WorkerStatus::Completed);
    for round in 0..=MAX_STEER_ROUNDS {
        let overrides = SubagentOverrides {
            max_turns: spec.max_turns,
            history: std::mem::take(&mut history),
            ..SubagentOverrides::default()
        };
        let outcome = tokio::select! {
            biased;
            _ = signal.cancelled() => None,
            _ = cancel.cancelled() => None,
            outcome = tool.run_with(
                &prompt,
                &spec.kind,
                format!("{}_w{}", spec.id, round),
                "worker_pool",
                overrides,
            ) => Some(outcome),
        };
        let Some(outcome) = outcome else {
            result.status = WorkerStatus::Cancelled;
            result.error = Some("cancelled by parent".to_string());
            break;
        };
        match outcome {
            Ok(run) => {
                let spent_tokens = run.input_tokens.saturating_add(run.output_tokens);
                spent.fetch_add(spent_tokens, Ordering::SeqCst);
                result.subagent_id = Some(run.subagent_id.clone());
                result.turns += run.turns;
                result.input_tokens = result.input_tokens.saturating_add(run.input_tokens);
                result.output_tokens = result.output_tokens.saturating_add(run.output_tokens);
                if let Some(worker_cost) = run.cost_usd {
                    result.cost_usd = Some(result.cost_usd.unwrap_or(0.0) + worker_cost);
                }
                result.final_text = run.final_text;
                history = run.history;
                let worker_total = result.input_tokens.saturating_add(result.output_tokens);
                if let Some(cap_tokens) = cap {
                    if worker_total > cap_tokens {
                        result.status = WorkerStatus::BudgetExhausted;
                        result.error = Some(format!(
                            "worker spent {worker_total} tokens over its {cap_tokens} token budget"
                        ));
                        break;
                    }
                }
                if run.is_error || run.status == "error" || run.status == "timeout" {
                    result.status = WorkerStatus::Failed;
                    result.error = Some(run.status.to_string());
                    break;
                }
                if run.status == "cancelled" {
                    result.status = WorkerStatus::Cancelled;
                    result.error = Some("cancelled".to_string());
                    break;
                }
                if let Some(total) = budget.total_tokens {
                    if spent.load(Ordering::SeqCst) >= total {
                        let pending = handle.take_steer(&spec.id);
                        if !pending.is_empty() {
                            result.status = WorkerStatus::BudgetExhausted;
                            result.error =
                                Some("pool token budget spent before steer round".to_string());
                        }
                        break;
                    }
                }
                if round == MAX_STEER_ROUNDS {
                    break;
                }
                let steers = handle.take_steer(&spec.id);
                if steers.is_empty() {
                    break;
                }
                prompt = steers.join("\n\n");
                result.steered += 1;
            }
            Err(err) => {
                result.status = WorkerStatus::Failed;
                result.error = Some(err.to_string());
                break;
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn specs() -> Vec<WorkerSpec> {
        vec![
            WorkerSpec::new("w2", "second")
                .kind("explore")
                .max_turns(3)
                .budget_tokens(1000),
            WorkerSpec::new("w1", "first"),
        ]
    }

    #[test]
    fn worker_spec_builders_and_serialization() {
        let spec = WorkerSpec::new("w1", "do the thing");
        assert_eq!(spec.id, "w1");
        assert_eq!(spec.prompt, "do the thing");
        assert_eq!(spec.kind, "general");
        assert_eq!(spec.max_turns, None);
        assert_eq!(spec.budget_tokens, None);
        let encoded = serde_json::to_value(&spec).unwrap();
        assert!(encoded.get("max_turns").is_none());
        assert!(encoded.get("budget_tokens").is_none());
        let full = spec.kind("review").max_turns(5).budget_tokens(2500);
        assert_eq!(full.kind, "review");
        assert_eq!(full.max_turns, Some(5));
        assert_eq!(full.budget_tokens, Some(2500));
        let encoded = serde_json::to_value(&full).unwrap();
        assert_eq!(encoded["max_turns"], 5);
        assert_eq!(encoded["budget_tokens"], 2500);
        assert_eq!(
            serde_json::to_string(&WorkerStatus::BudgetExhausted).unwrap(),
            "\"budget_exhausted\""
        );
    }

    #[test]
    fn pool_budget_defaults_and_builders() {
        let budget = PoolBudget::default();
        assert_eq!(budget.max_parallel, 4);
        assert_eq!(budget.per_worker_tokens, None);
        assert_eq!(budget.total_tokens, None);
        let budget = PoolBudget::new(0).per_worker_tokens(100).total_tokens(500);
        assert_eq!(budget.max_parallel, 1);
        assert_eq!(budget.per_worker_tokens, Some(100));
        assert_eq!(budget.total_tokens, Some(500));
    }

    #[test]
    fn handle_lists_workers_and_tracks_cancellation() {
        let (pool, handle) = WorkerPool::new(specs(), PoolBudget::new(2));
        assert_eq!(pool.budget().max_parallel, 2);
        assert_eq!(
            handle.worker_ids(),
            vec!["w1".to_string(), "w2".to_string()]
        );
        assert!(!handle.cancel_worker("missing"));
        assert!(!handle.is_cancelled("w1"));
        assert!(handle.cancel_worker("w1"));
        assert!(handle.is_cancelled("w1"));
        assert!(!handle.is_cancelled("w2"));
        handle.cancel_all();
        assert!(handle.is_cancelled("w2"));
        assert!(!handle.is_cancelled("missing"));
    }

    #[test]
    fn handle_steers_known_workers_only_and_queues_in_order() {
        let (_pool, handle) = WorkerPool::new(specs(), PoolBudget::new(1));
        assert!(!handle.steer("missing", "hello"));
        assert!(!handle.steer("w1", "   "));
        assert!(handle.steer("w1", "step one"));
        assert!(handle.steer("w1", "step two"));
        assert!(handle.steer("w2", "other"));
        assert_eq!(
            handle.take_steer("w1"),
            vec!["step one".to_string(), "step two".to_string()]
        );
        assert!(handle.take_steer("w1").is_empty());
        assert_eq!(handle.take_steer("w2"), vec!["other".to_string()]);
        assert!(handle.take_steer("missing").is_empty());
    }

    #[test]
    fn cancellation_signals_are_scoped_per_worker() {
        let (_pool, handle) = WorkerPool::new(specs(), PoolBudget::new(1));
        let signal = handle.signal("w1");
        assert!(!signal.is_cancelled());
        handle.cancel_worker("w1");
        assert!(signal.is_cancelled());
        let other = handle.signal("w2");
        assert!(!other.is_cancelled());
        let missing = handle.signal("missing");
        assert!(!missing.is_cancelled());
    }

    #[test]
    fn pool_report_counts_completed_workers_and_finds_results() {
        let mut report = PoolReport::default();
        report.results.push(WorkerResult::blank(
            &WorkerSpec::new("a", "p"),
            WorkerStatus::Completed,
        ));
        report.results.push(WorkerResult::blank(
            &WorkerSpec::new("b", "p"),
            WorkerStatus::Failed,
        ));
        report.results.push(WorkerResult::blank(
            &WorkerSpec::new("c", "p"),
            WorkerStatus::Cancelled,
        ));
        assert_eq!(report.completed(), 1);
        let failed = report.result("b").unwrap();
        assert_eq!(failed.status, WorkerStatus::Failed);
        assert_eq!(failed.error, None);
        assert_eq!(failed.turns, 0);
        assert_eq!(report.result("a").unwrap().final_text, "");
        assert!(report.result("zzz").is_none());
        let encoded = serde_json::to_value(&report).unwrap();
        assert!(encoded.get("total_cost_usd").is_none());
        assert_eq!(encoded["results"][0]["status"], "completed");
        assert!(encoded["results"][0].get("cost_usd").is_none());
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_spec_builders_set_fields_and_serialize_optional_limits() {
        let spec = WorkerSpec::new("worker-1", "do work")
            .kind("explore")
            .max_turns(3)
            .budget_tokens(500);
        assert_eq!(spec.id, "worker-1");
        assert_eq!(spec.prompt, "do work");
        assert_eq!(spec.kind, "explore");
        assert_eq!(spec.max_turns, Some(3));
        assert_eq!(spec.budget_tokens, Some(500));
        let value = serde_json::to_value(&spec).unwrap();
        assert_eq!(value["budget_tokens"], 500);
        assert_eq!(value["max_turns"], 3);

        let default = WorkerSpec::new("w2", "p");
        assert_eq!(default.kind, "general");
        let value = serde_json::to_value(&default).unwrap();
        assert!(value.get("max_turns").is_none());
        assert!(value.get("budget_tokens").is_none());
    }

    #[test]
    fn pool_budget_builders_and_defaults() {
        let default = PoolBudget::default();
        assert_eq!(default.max_parallel, 4);
        assert_eq!(default.per_worker_tokens, None);
        assert_eq!(default.total_tokens, None);
        let budget = PoolBudget::new(0).per_worker_tokens(100).total_tokens(400);
        assert_eq!(budget.max_parallel, 1);
        assert_eq!(budget.per_worker_tokens, Some(100));
        assert_eq!(budget.total_tokens, Some(400));
    }

    #[test]
    fn report_counts_completed_results_and_totals() {
        let completed = WorkerResult {
            id: "ok".to_string(),
            subagent_id: Some("s1".to_string()),
            status: WorkerStatus::Completed,
            final_text: "done".to_string(),
            error: None,
            turns: 2,
            input_tokens: 10,
            output_tokens: 5,
            cost_usd: Some(0.01),
            steered: 1,
        };
        let failed = WorkerResult {
            id: "bad".to_string(),
            status: WorkerStatus::Failed,
            ..WorkerResult::blank(&WorkerSpec::new("bad", "x"), WorkerStatus::Failed)
        };
        let report = PoolReport {
            results: vec![completed, failed],
            total_input_tokens: 10,
            total_output_tokens: 5,
            total_cost_usd: Some(0.01),
            budget_exhausted: false,
            cancelled: 0,
        };
        assert_eq!(report.completed(), 1);
        assert!(report.result("ok").is_some());
        assert!(report.result("missing").is_none());
        assert_eq!(report.result("ok").unwrap().turns, 2);
    }

    #[test]
    fn handle_cancels_and_steers_only_known_workers() {
        let specs = vec![
            WorkerSpec::new("b", "second"),
            WorkerSpec::new("a", "first"),
        ];
        let (_pool, handle) = WorkerPool::new(specs, PoolBudget::new(2));
        assert_eq!(handle.worker_ids(), vec!["a".to_string(), "b".to_string()]);
        assert!(!handle.cancel_worker("unknown"));
        assert!(!handle.is_cancelled("a"));
        assert!(handle.cancel_worker("a"));
        assert!(handle.is_cancelled("a"));
        assert!(!handle.is_cancelled("b"));
        handle.cancel_all();
        assert!(handle.is_cancelled("b"));

        assert!(!handle.steer("unknown", "hello"));
        assert!(!handle.steer("b", "   "));
        assert!(handle.steer("b", "first steer"));
        assert!(handle.steer("b", "second steer"));
        assert_eq!(handle.take_steer("b"), vec!["first steer", "second steer"]);
        assert!(handle.take_steer("b").is_empty());
        assert!(handle.take_steer("unknown").is_empty());
    }

    #[test]
    fn blank_result_has_expected_defaults_and_status_serializes() {
        let spec = WorkerSpec::new("w", "prompt");
        let blank = WorkerResult::blank(&spec, WorkerStatus::BudgetExhausted);
        assert_eq!(blank.id, "w");
        assert_eq!(blank.status, WorkerStatus::BudgetExhausted);
        assert_eq!(blank.final_text, "");
        assert_eq!(blank.turns, 0);
        assert_eq!(blank.input_tokens, 0);
        assert_eq!(blank.output_tokens, 0);
        assert_eq!(blank.cost_usd, None);
        assert_eq!(blank.steered, 0);
        assert_eq!(
            serde_json::to_value(WorkerStatus::BudgetExhausted).unwrap(),
            "budget_exhausted"
        );
    }
}
