use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use futures_util::StreamExt;
use tipple_config::ReviewBotConfig;
use tipple_loop::review_bots::{
    build_bot_prompt, format_report, merge_findings, run_review_bots, MergedFinding, ReviewBotRun,
};
use tipple_loop::second_opinion::SecondOpinionFinding;
use tipple_provider::{
    ChatRequest, ChatStream, ModelInfo, Provider, ProviderError, StopReason, StreamEvent,
    TokenUsage,
};

struct StubProvider {
    name: &'static str,
    replies: Mutex<VecDeque<String>>,
    prompts: Mutex<Vec<String>>,
}

impl StubProvider {
    fn new(name: &'static str, replies: Vec<String>) -> Self {
        Self {
            name,
            replies: Mutex::new(replies.into()),
            prompts: Mutex::new(Vec::new()),
        }
    }

    fn prompts(&self) -> Vec<String> {
        self.prompts.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl Provider for StubProvider {
    fn name(&self) -> &str {
        self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(Vec::new())
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        if let Some(message) = request.messages.first() {
            self.prompts.lock().unwrap().push(message.text());
        }
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| "{\"summary\":\"ok\",\"findings\":[]}".to_string());
        let events = vec![
            StreamEvent::TextDelta { text: reply },
            StreamEvent::Usage(TokenUsage::default()),
            StreamEvent::Done {
                stop_reason: StopReason::EndTurn,
            },
        ];
        Ok(futures_util::stream::iter(events.into_iter().map(Ok)).boxed())
    }
}

struct PendingProvider {
    name: &'static str,
}

#[async_trait::async_trait]
impl Provider for PendingProvider {
    fn name(&self) -> &str {
        self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(Vec::new())
    }

    async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
        Ok(Box::pin(futures_util::stream::pending()))
    }
}

fn bot(name: &str, focus: &str) -> ReviewBotConfig {
    ReviewBotConfig {
        name: name.to_string(),
        focus: focus.to_string(),
        ..ReviewBotConfig::default()
    }
}

fn finding(severity: &str, file: &str, line: usize, reason: &str) -> SecondOpinionFinding {
    SecondOpinionFinding {
        severity: severity.to_string(),
        file: Some(file.to_string()),
        line: Some(line),
        reason: reason.to_string(),
    }
}

fn review_json(findings: &str) -> String {
    format!("{{\"summary\":\"reviewed\",\"findings\":{findings}}}")
}

#[tokio::test]
async fn fans_out_to_every_bot_and_merges_findings() {
    let correctness = Arc::new(StubProvider::new(
        "correctness-provider",
        vec![review_json(
            r#"[{"severity":"high","file":"src/lib.rs","line":10,"reason":"off by one in loop bound"}]"#,
        )],
    ));
    let security = Arc::new(StubProvider::new(
        "security-provider",
        vec![review_json(
            r#"[{"severity":"critical","file":"src/auth.rs","line":42,"reason":"shell command built from user input"}]"#,
        )],
    ));
    let mut providers: BTreeMap<String, Arc<dyn Provider>> = BTreeMap::new();
    providers.insert("correctness-provider".to_string(), correctness.clone());
    providers.insert("security-provider".to_string(), security.clone());
    let bots = vec![
        ReviewBotConfig {
            provider: Some("correctness-provider".to_string()),
            model: Some("model-a".to_string()),
            ..bot("correctness", "correctness")
        },
        ReviewBotConfig {
            provider: Some("security-provider".to_string()),
            model: Some("model-b".to_string()),
            ..bot("security", "security")
        },
    ];
    let report = run_review_bots(
        &bots,
        "diff --git a/src/lib.rs b/src/lib.rs\n+let x = 1;\n",
        &providers,
        "default-provider",
        "default-model",
        5,
        &["critical".to_string(), "high".to_string()],
    )
    .await;
    assert_eq!(report.bots.len(), 2);
    assert!(report.bots.iter().all(|run| run.error.is_none()));
    let correctness_run = report
        .bots
        .iter()
        .find(|run| run.bot == "correctness")
        .unwrap();
    assert_eq!(correctness_run.provider, "correctness-provider");
    assert_eq!(correctness_run.model, "model-a");
    assert_eq!(correctness_run.summary, "reviewed");
    assert_eq!(report.findings.len(), 2);
    assert_eq!(report.findings[0].severity, "critical");
    assert_eq!(report.findings[0].file.as_deref(), Some("src/auth.rs"));
    assert_eq!(report.findings[0].line, Some(42));
    assert_eq!(report.findings[0].bots, vec!["security".to_string()]);
    assert_eq!(report.findings[1].severity, "high");
    let prompts = correctness.prompts();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("correctness review bot"));
    assert!(prompts[0].contains("Focus only on correctness issues."));
    assert!(prompts[0].contains("src/lib.rs"));
    let text = format_report(&report);
    assert!(text.contains("review bots (2):"));
    assert!(text.contains("[critical] src/auth.rs:42"));
    assert!(text.contains("(bots: security)"));
}

#[tokio::test]
async fn missing_provider_is_reported_per_bot() {
    let ok = Arc::new(StubProvider::new("ok-provider", vec![review_json("[]")]));
    let mut providers: BTreeMap<String, Arc<dyn Provider>> = BTreeMap::new();
    providers.insert("ok-provider".to_string(), ok);
    let bots = vec![
        bot("docs", "docs"),
        ReviewBotConfig {
            provider: Some("missing-provider".to_string()),
            ..bot("security", "security")
        },
    ];
    let report = run_review_bots(
        &bots,
        "diff --git a/a b/a\n+1\n",
        &providers,
        "ok-provider",
        "model-default",
        5,
        &[],
    )
    .await;
    let docs = report.bots.iter().find(|run| run.bot == "docs").unwrap();
    assert!(docs.error.is_none());
    assert_eq!(docs.provider, "ok-provider");
    assert_eq!(docs.model, "model-default");
    let security = report
        .bots
        .iter()
        .find(|run| run.bot == "security")
        .unwrap();
    assert!(security
        .error
        .as_deref()
        .unwrap_or("")
        .contains("provider missing-provider is not available"));
    assert!(format_report(&report).contains("failed (provider missing-provider"));
}

#[tokio::test]
async fn slow_bot_times_out_without_blocking_others() {
    let fast = Arc::new(StubProvider::new("fast-provider", vec![review_json("[]")]));
    let mut providers: BTreeMap<String, Arc<dyn Provider>> = BTreeMap::new();
    providers.insert("fast-provider".to_string(), fast);
    providers.insert(
        "slow-provider".to_string(),
        Arc::new(PendingProvider {
            name: "slow-provider",
        }),
    );
    let bots = vec![
        ReviewBotConfig {
            provider: Some("slow-provider".to_string()),
            timeout_secs: Some(1),
            ..bot("performance", "performance")
        },
        bot("tests", "tests"),
    ];
    let report = run_review_bots(
        &bots,
        "diff --git a/a b/a\n+1\n",
        &providers,
        "fast-provider",
        "model",
        30,
        &[],
    )
    .await;
    let performance = report
        .bots
        .iter()
        .find(|run| run.bot == "performance")
        .unwrap();
    assert!(performance
        .error
        .as_deref()
        .unwrap_or("")
        .contains("timed out after 1s"));
    let tests = report.bots.iter().find(|run| run.bot == "tests").unwrap();
    assert!(tests.error.is_none());
}

#[test]
fn dedupes_findings_and_keeps_highest_severity() {
    let runs = vec![
        ReviewBotRun {
            bot: "correctness".to_string(),
            focus: "correctness".to_string(),
            provider: "p".to_string(),
            model: "m".to_string(),
            summary: "one".to_string(),
            findings: vec![
                finding("medium", "src/x.rs", 5, "Index can be out of bounds."),
                finding("low", "src/y.rs", 7, "Dead code left behind."),
            ],
            error: None,
            elapsed_ms: 10,
        },
        ReviewBotRun {
            bot: "security".to_string(),
            focus: "security".to_string(),
            provider: "p".to_string(),
            model: "m".to_string(),
            summary: "two".to_string(),
            findings: vec![
                finding("high", "src/x.rs", 5, "index can be out of bounds"),
                finding("critical", "src/z.rs", 1, "Path traversal."),
            ],
            error: None,
            elapsed_ms: 12,
        },
    ];
    let merged = merge_findings(&runs);
    assert_eq!(merged.len(), 3);
    let merged: Vec<MergedFinding> = merged;
    assert_eq!(merged[0].severity, "critical");
    assert_eq!(merged[0].file.as_deref(), Some("src/z.rs"));
    assert_eq!(merged[1].severity, "high");
    assert_eq!(merged[1].file.as_deref(), Some("src/x.rs"));
    assert_eq!(
        merged[1].bots,
        vec!["correctness".to_string(), "security".to_string()]
    );
    assert_eq!(merged[2].severity, "low");
    assert_eq!(merged[2].file.as_deref(), Some("src/y.rs"));
}

#[test]
fn prompt_falls_back_to_focus_when_no_instructions() {
    let bot = bot("docs", "docs");
    let prompt = build_bot_prompt(&bot, "diff");
    assert!(prompt.contains("You are the docs review bot."));
    assert!(prompt.contains("Focus only on docs issues."));
    assert!(prompt.contains("```diff\ndiff\n```"));
}
