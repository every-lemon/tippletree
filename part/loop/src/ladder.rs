use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use tipple_provider::ProviderError;
use tipple_tools::failure_triage::{classify_failure, FailureCategory};

pub const DEFAULT_MAX_ATTEMPTS: usize = 3;
pub const NETWORK_BACKOFF_BASE_MS: u64 = 250;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClass {
    CompileError,
    TestFailure,
    Lint,
    Network,
    Provider,
    Permission,
}

impl FailureClass {
    pub const ALL: [FailureClass; 6] = [
        Self::CompileError,
        Self::TestFailure,
        Self::Lint,
        Self::Network,
        Self::Provider,
        Self::Permission,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::CompileError => "compile_error",
            Self::TestFailure => "test_failure",
            Self::Lint => "lint",
            Self::Network => "network",
            Self::Provider => "provider",
            Self::Permission => "permission",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CompileError => "compile error",
            Self::TestFailure => "test failure",
            Self::Lint => "lint",
            Self::Network => "network",
            Self::Provider => "provider",
            Self::Permission => "permission",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|class| class.as_str() == name)
    }

    pub fn from_category(category: FailureCategory) -> Option<Self> {
        match category {
            FailureCategory::Build => Some(Self::CompileError),
            FailureCategory::Test => Some(Self::TestFailure),
            FailureCategory::Lint => Some(Self::Lint),
            FailureCategory::Network => Some(Self::Network),
            FailureCategory::Provider => Some(Self::Provider),
            FailureCategory::Permission => Some(Self::Permission),
            _ => None,
        }
    }

    pub fn max_attempts(self) -> usize {
        match self {
            Self::CompileError | Self::TestFailure => 3,
            Self::Lint | Self::Network | Self::Provider => 2,
            Self::Permission => 0,
        }
    }
}

pub fn classify_tool_failure(tool: &str, content: &str) -> Option<FailureClass> {
    if content.trim().is_empty() {
        return None;
    }
    let lower = content.to_ascii_lowercase();
    if lower.contains("permission denied") && lower.contains("tool") {
        return Some(FailureClass::Permission);
    }
    let triage = classify_failure(content, Some(tool), None);
    FailureClass::from_category(triage.category)
}

pub fn classify_provider_failure(message: &str) -> FailureClass {
    classify_payload(message)
}

pub fn classify_provider_error(error: &ProviderError) -> FailureClass {
    match error {
        ProviderError::Network(_) => FailureClass::Network,
        ProviderError::Status { body, .. } => classify_payload(body),
        ProviderError::Protocol {
            message, status, ..
        } => {
            if status.is_some() && classify_payload(message) != FailureClass::Network {
                FailureClass::Provider
            } else {
                classify_payload(message)
            }
        }
        ProviderError::Http(message) => classify_payload(message),
        ProviderError::Auth(_)
        | ProviderError::RateLimit { .. }
        | ProviderError::ContextOverflow(_)
        | ProviderError::Parse(_)
        | ProviderError::Config(_)
        | ProviderError::Unsupported(_) => FailureClass::Provider,
    }
}

fn classify_payload(text: &str) -> FailureClass {
    let triage = classify_failure(text, None, None);
    match FailureClass::from_category(triage.category) {
        Some(FailureClass::Network) => FailureClass::Network,
        _ => FailureClass::Provider,
    }
}

pub fn jitter_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as u64)
        .unwrap_or(0)
}

pub fn network_backoff_ms(attempt: usize, jitter_seed: u64) -> u64 {
    let shift = attempt.saturating_sub(1).min(6) as u32;
    let base = NETWORK_BACKOFF_BASE_MS.saturating_mul(1u64 << shift);
    let jitter = jitter_seed % NETWORK_BACKOFF_BASE_MS;
    base.saturating_add(jitter)
}

pub fn strategy_hint(class: FailureClass, attempt: usize, max: usize) -> String {
    let body = match class {
        FailureClass::CompileError => {
            "read the first compiler error, fix that source line, and rebuild before running any test"
        }
        FailureClass::TestFailure => {
            "rerun only the failing test and fix the implementation rather than the test expectation"
        }
        FailureClass::Lint => "run the formatter and linter fixer, then resolve the remaining warnings",
        FailureClass::Network => {
            "check connectivity and retry once; if the request is still blocked, report the blocked host"
        }
        FailureClass::Provider => {
            "retry on the fallback route or after a short backoff; do not repeat the same failing request"
        }
        FailureClass::Permission => {
            "do not repeat the call; ask the user for permission or take a permitted alternative"
        }
    };
    format!("{body} (rung {attempt} of {max})")
}

pub fn escalation_text(class: FailureClass, attempts: usize) -> String {
    format!(
        "failure ladder exhausted for {} after {} rung(s); escalating to the user",
        class.label(),
        attempts
    )
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LadderRecord {
    pub class: FailureClass,
    pub rung: usize,
    pub resolved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LadderStep {
    pub class: FailureClass,
    pub attempt: usize,
    pub max: usize,
    pub escalate: bool,
    pub guidance: String,
}

#[derive(Debug, Clone)]
pub struct FailureLadder {
    cap: usize,
    attempts: BTreeMap<FailureClass, usize>,
    active: Option<FailureClass>,
    records: Vec<LadderRecord>,
}

impl Default for FailureLadder {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_ATTEMPTS)
    }
}

impl FailureLadder {
    pub fn new(max_attempts: usize) -> Self {
        Self {
            cap: max_attempts,
            attempts: BTreeMap::new(),
            active: None,
            records: Vec::new(),
        }
    }

    pub fn limit(&self, class: FailureClass) -> usize {
        class.max_attempts().min(self.cap)
    }

    pub fn attempts(&self, class: FailureClass) -> usize {
        self.attempts.get(&class).copied().unwrap_or(0)
    }

    pub fn active(&self) -> Option<FailureClass> {
        self.active
    }

    pub fn records(&self) -> &[LadderRecord] {
        &self.records
    }

    pub fn on_failure(&mut self, class: FailureClass) -> LadderStep {
        let attempt = {
            let counter = self.attempts.entry(class).or_insert(0);
            *counter += 1;
            *counter
        };
        let limit = self.limit(class);
        if attempt <= limit {
            self.active = Some(class);
            LadderStep {
                class,
                attempt,
                max: limit,
                escalate: false,
                guidance: strategy_hint(class, attempt, limit),
            }
        } else {
            self.active = None;
            self.records.push(LadderRecord {
                class,
                rung: attempt,
                resolved: false,
            });
            LadderStep {
                class,
                attempt,
                max: limit,
                escalate: true,
                guidance: escalation_text(class, attempt),
            }
        }
    }

    pub fn escalate_now(&mut self, class: FailureClass) -> LadderStep {
        let attempt = self.attempts.get(&class).copied().unwrap_or(1).max(1);
        self.active = None;
        self.records.push(LadderRecord {
            class,
            rung: attempt,
            resolved: false,
        });
        LadderStep {
            class,
            attempt,
            max: self.limit(class),
            escalate: true,
            guidance: escalation_text(class, attempt),
        }
    }

    pub fn on_success(&mut self) -> Option<LadderRecord> {
        let class = self.active.take()?;
        let rung = self.attempts.get(&class).copied().unwrap_or(1).max(1);
        self.attempts.remove(&class);
        let record = LadderRecord {
            class,
            rung,
            resolved: true,
        };
        self.records.push(record.clone());
        Some(record)
    }

    pub fn summary(&self) -> String {
        self.records
            .iter()
            .map(|record| {
                let outcome = if record.resolved {
                    "resolved"
                } else {
                    "escalated"
                };
                format!("{}@{} ({outcome})", record.class.as_str(), record.rung)
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_each_ladder_class_from_tool_output() {
        let compile = classify_tool_failure(
            "shell",
            "error[E0425]: cannot find value `x`\nerror: could not compile `demo`",
        );
        assert_eq!(compile, Some(FailureClass::CompileError));

        let test = classify_tool_failure(
            "shell",
            "test result: FAILED. 1 passed; 1 failed\nfailures:\n  adds_numbers",
        );
        assert_eq!(test, Some(FailureClass::TestFailure));

        let lint = classify_tool_failure(
            "shell",
            "warning: this expression borrows a reference\n  = note: `#[warn(clippy::needless_borrow)]`",
        );
        assert_eq!(lint, Some(FailureClass::Lint));

        let network =
            classify_tool_failure("shell", "curl: (6) Could not resolve host: example.com");
        assert_eq!(network, Some(FailureClass::Network));

        let permission = classify_tool_failure(
            "write",
            "permission denied for tool write: file is outside the workspace",
        );
        assert_eq!(permission, Some(FailureClass::Permission));

        assert_eq!(classify_tool_failure("read", ""), None);
        assert_eq!(classify_tool_failure("read", "file not found"), None);
    }

    #[test]
    fn classifies_provider_and_network_stream_failures() {
        assert_eq!(
            classify_provider_failure("provider error: overloaded_error from upstream"),
            FailureClass::Provider
        );
        assert_eq!(
            classify_provider_failure("rate limit exceeded for model"),
            FailureClass::Provider
        );
        assert_eq!(
            classify_provider_failure("connection refused while streaming"),
            FailureClass::Network
        );
        assert_eq!(
            classify_provider_failure("unexpected end of stream"),
            FailureClass::Provider
        );
    }

    #[test]
    fn classifies_provider_error_payloads_from_real_bodies() {
        assert_eq!(
            classify_provider_error(&ProviderError::Status {
                status: 429,
                body: r#"{"error":{"type":"rate_limit_error","message":"rate limit exceeded"}}"#
                    .to_string(),
            }),
            FailureClass::Provider
        );
        assert_eq!(
            classify_provider_error(&ProviderError::Status {
                status: 400,
                body: r#"{"error":{"type":"invalid_request_error","message":"maximum context length exceeded"}}"#
                    .to_string(),
            }),
            FailureClass::Provider
        );
        assert_eq!(
            classify_provider_error(&ProviderError::Auth("invalid_api_key: bad key".to_string())),
            FailureClass::Provider
        );
        assert!(ProviderError::Auth("bad key".to_string()).is_auth());
        assert_eq!(
            classify_provider_error(&ProviderError::RateLimit {
                message: "slow down".to_string(),
                retry_after_ms: Some(1000),
            }),
            FailureClass::Provider
        );
        assert_eq!(
            classify_provider_error(&ProviderError::ContextOverflow(
                "prompt is too long".to_string()
            )),
            FailureClass::Provider
        );
        assert_eq!(
            classify_provider_error(&ProviderError::Network("connection refused".to_string())),
            FailureClass::Network
        );
        assert_eq!(
            classify_provider_error(&ProviderError::Http(
                "could not resolve host: api.anthropic.com".to_string()
            )),
            FailureClass::Network
        );
        assert_eq!(
            classify_provider_error(&ProviderError::Status {
                status: 503,
                body: "service unavailable".to_string(),
            }),
            FailureClass::Provider
        );
    }

    #[test]
    fn network_backoff_grows_with_attempts_and_stays_bounded() {
        for attempt in 1..=4usize {
            let base = NETWORK_BACKOFF_BASE_MS * (1u64 << (attempt - 1));
            for seed in [0u64, 7, 249, 12_345, u64::MAX] {
                let delay = network_backoff_ms(attempt, seed);
                assert!(
                    delay >= base && delay < base + NETWORK_BACKOFF_BASE_MS,
                    "attempt {attempt} seed {seed} delay {delay}"
                );
            }
        }
        assert!(network_backoff_ms(64, 0) <= NETWORK_BACKOFF_BASE_MS * 65);
    }

    #[test]
    fn compile_ladder_retries_then_escalates() {
        let mut ladder = FailureLadder::new(DEFAULT_MAX_ATTEMPTS);
        for attempt in 1..=3 {
            let step = ladder.on_failure(FailureClass::CompileError);
            assert!(!step.escalate);
            assert_eq!(step.attempt, attempt);
            assert_eq!(step.max, 3);
            assert!(step.guidance.contains(&format!("rung {attempt} of 3")));
        }
        let step = ladder.on_failure(FailureClass::CompileError);
        assert!(step.escalate);
        assert!(step.guidance.contains("escalating to the user"));
        assert_eq!(
            ladder.records(),
            &[LadderRecord {
                class: FailureClass::CompileError,
                rung: 4,
                resolved: false,
            }]
        );
    }

    #[test]
    fn success_records_the_rung_that_resolved_the_failure() {
        let mut ladder = FailureLadder::default();
        ladder.on_failure(FailureClass::TestFailure);
        ladder.on_failure(FailureClass::TestFailure);
        let record = ladder.on_success().expect("resolution");
        assert_eq!(
            record,
            LadderRecord {
                class: FailureClass::TestFailure,
                rung: 2,
                resolved: true,
            }
        );
        assert!(ladder.on_success().is_none());
        assert!(ladder.summary().contains("test_failure@2 (resolved)"));
    }

    #[test]
    fn permission_failures_escalate_without_retrying() {
        let mut ladder = FailureLadder::default();
        let step = ladder.on_failure(FailureClass::Permission);
        assert!(step.escalate);
        assert_eq!(step.max, 0);
        assert_eq!(ladder.attempts(FailureClass::Permission), 1);
        assert!(ladder.active().is_none());
    }

    #[test]
    fn escalate_now_records_an_escalation_at_the_current_rung() {
        let mut ladder = FailureLadder::default();
        let first = ladder.on_failure(FailureClass::Provider);
        assert!(!first.escalate);
        let step = ladder.escalate_now(FailureClass::Provider);
        assert!(step.escalate);
        assert_eq!(step.attempt, 1);
        assert!(ladder.active().is_none());
        assert!(ladder.summary().contains("provider@1 (escalated)"));
    }

    #[test]
    fn ladder_cap_limits_per_class_defaults() {
        let ladder = FailureLadder::new(1);
        assert_eq!(ladder.limit(FailureClass::CompileError), 1);
        assert_eq!(ladder.limit(FailureClass::Lint), 1);
        assert_eq!(ladder.limit(FailureClass::Permission), 0);
        let default_ladder = FailureLadder::default();
        assert_eq!(default_ladder.limit(FailureClass::CompileError), 3);
        assert_eq!(default_ladder.limit(FailureClass::Lint), 2);
    }
}
