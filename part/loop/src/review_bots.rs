use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use futures_util::future::join_all;
use serde::Serialize;
use serde_json::{json, Value};
use tipple_config::ReviewBotConfig;
use tipple_provider::Provider;

use crate::routing::Route;
use crate::second_opinion::{review_on_route, SecondOpinionFinding};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewBotRun {
    pub bot: String,
    pub focus: String,
    pub provider: String,
    pub model: String,
    pub summary: String,
    pub findings: Vec<SecondOpinionFinding>,
    pub error: Option<String>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergedFinding {
    pub severity: String,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub reason: String,
    pub bots: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewBotsReport {
    pub bots: Vec<ReviewBotRun>,
    pub findings: Vec<MergedFinding>,
}

pub fn severity_rank(severity: &str) -> u8 {
    match severity.trim().to_ascii_lowercase().as_str() {
        "critical" => 0,
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        _ => 4,
    }
}

pub fn focus_label(bot: &ReviewBotConfig) -> String {
    let focus = bot.focus.trim();
    if focus.is_empty() {
        bot.name.trim().to_string()
    } else {
        focus.to_string()
    }
}

pub fn build_bot_prompt(bot: &ReviewBotConfig, diff: &str) -> String {
    let diff: String = diff.chars().take(24_000).collect();
    let focus = focus_label(bot);
    let instructions = match bot
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(prompt) => prompt.to_string(),
        None => format!("Focus only on {focus} issues."),
    };
    format!(
        "You are the {name} review bot. {instructions}\n\nDo not edit files.\n\nDiff:\n```diff\n{diff}\n```\n\nRespond with JSON only, exactly this shape:\n{{\"summary\":\"one sentence overall verdict\",\"findings\":[{{\"severity\":\"critical|high|medium|low\",\"file\":\"path or null\",\"line\":0,\"reason\":\"what is wrong and why\"}}]}}\nUse an empty findings array when the change is sound.",
        name = bot.name.trim(),
    )
}

pub async fn run_review_bots(
    bots: &[ReviewBotConfig],
    diff: &str,
    providers: &BTreeMap<String, Arc<dyn Provider>>,
    default_provider: &str,
    default_model: &str,
    timeout_secs: u64,
    blocking: &[String],
) -> ReviewBotsReport {
    let runs = join_all(bots.iter().map(|bot| {
        let prompt = build_bot_prompt(bot, diff);
        let provider_name = bot
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(default_provider)
            .to_string();
        let model = bot
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(default_model)
            .to_string();
        let bot_timeout = bot.timeout_secs.unwrap_or(timeout_secs).max(1);
        let provider = providers.get(&provider_name.to_ascii_lowercase()).cloned();
        let blocking = blocking.to_vec();
        let name = bot.name.trim().to_string();
        let focus = focus_label(bot);
        async move {
            let started = Instant::now();
            let Some(provider) = provider else {
                return ReviewBotRun {
                    bot: name,
                    focus,
                    provider: provider_name.clone(),
                    model,
                    summary: String::new(),
                    findings: Vec::new(),
                    error: Some(format!("provider {provider_name} is not available")),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                };
            };
            let route = Route {
                provider: provider_name.clone(),
                model: model.clone(),
                reasoning_effort: None,
                thinking_budget_tokens: None,
            };
            match review_on_route(
                &route,
                provider,
                &prompt,
                &blocking,
                Vec::new(),
                bot_timeout,
            )
            .await
            {
                Ok(report) => ReviewBotRun {
                    bot: name,
                    focus,
                    provider: provider_name,
                    model,
                    summary: report.summary,
                    findings: report.findings,
                    error: None,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                },
                Err(err) => ReviewBotRun {
                    bot: name,
                    focus,
                    provider: provider_name,
                    model,
                    summary: String::new(),
                    findings: Vec::new(),
                    error: Some(err),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                },
            }
        }
    }))
    .await;
    let findings = merge_findings(&runs);
    ReviewBotsReport {
        bots: runs,
        findings,
    }
}

fn dedupe_key(finding: &SecondOpinionFinding) -> (String, Option<usize>, String) {
    let file = finding
        .file
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let mut reason = String::new();
    for ch in finding.reason.to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            reason.push(ch);
        } else if !reason.ends_with(' ') {
            reason.push(' ');
        }
    }
    (file, finding.line, reason.trim().to_string())
}

pub fn merge_findings(runs: &[ReviewBotRun]) -> Vec<MergedFinding> {
    let mut merged: BTreeMap<(String, Option<usize>, String), MergedFinding> = BTreeMap::new();
    for run in runs {
        for finding in &run.findings {
            let key = dedupe_key(finding);
            match merged.get_mut(&key) {
                Some(existing) => {
                    if severity_rank(&finding.severity) < severity_rank(&existing.severity) {
                        existing.severity = finding.severity.clone();
                    }
                    if !existing.bots.iter().any(|name| name == &run.bot) {
                        existing.bots.push(run.bot.clone());
                    }
                }
                None => {
                    merged.insert(
                        key,
                        MergedFinding {
                            severity: finding.severity.clone(),
                            file: finding.file.clone(),
                            line: finding.line,
                            reason: finding.reason.clone(),
                            bots: vec![run.bot.clone()],
                        },
                    );
                }
            }
        }
    }
    let mut findings: Vec<MergedFinding> = merged.into_values().collect();
    findings.sort_by(|a, b| {
        severity_rank(&a.severity)
            .cmp(&severity_rank(&b.severity))
            .then_with(|| a.file.cmp(&b.file))
            .then_with(|| a.line.cmp(&b.line))
            .then_with(|| a.reason.cmp(&b.reason))
    });
    findings
}

pub fn format_report(report: &ReviewBotsReport) -> String {
    let mut out = format!("review bots ({}):\n", report.bots.len());
    for run in &report.bots {
        match &run.error {
            Some(error) => out.push_str(&format!(
                "- {} [{}]: failed ({error})\n",
                run.bot, run.focus
            )),
            None => out.push_str(&format!(
                "- {} [{}]: {} ({} finding(s), {}ms)\n",
                run.bot,
                run.focus,
                run.summary,
                run.findings.len(),
                run.elapsed_ms
            )),
        }
    }
    out.push('\n');
    if report.findings.is_empty() {
        out.push_str("no findings\n");
        return out;
    }
    for finding in &report.findings {
        let location = match (&finding.file, finding.line) {
            (Some(file), Some(line)) => format!("{file}:{line}"),
            (Some(file), None) => file.clone(),
            (None, _) => "(no file)".to_string(),
        };
        out.push_str(&format!(
            "[{}] {} - {} (bots: {})\n",
            finding.severity,
            location,
            finding.reason,
            finding.bots.join(", ")
        ));
    }
    out
}

pub fn report_value(report: &ReviewBotsReport) -> Value {
    serde_json::to_value(report).unwrap_or_else(|_| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tipple_provider::{ChatRequest, ProviderError, StopReason, StreamEvent, TokenUsage};

    struct ScriptedProvider {
        replies: Mutex<Vec<Result<Vec<StreamEvent>, ProviderError>>>,
        prompts: Mutex<Vec<String>>,
    }

    impl ScriptedProvider {
        fn new(replies: Vec<Result<Vec<StreamEvent>, ProviderError>>) -> Self {
            Self {
                replies: Mutex::new(replies.into_iter().rev().collect()),
                prompts: Mutex::new(Vec::new()),
            }
        }

        fn prompts(&self) -> Vec<String> {
            self.prompts.lock().unwrap().clone()
        }
    }

    #[async_trait::async_trait]
    impl Provider for ScriptedProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<tipple_provider::ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(
            &self,
            request: ChatRequest,
        ) -> Result<tipple_provider::ChatStream, ProviderError> {
            if let Some(message) = request.messages.first() {
                self.prompts.lock().unwrap().push(message.text());
            }
            match self.replies.lock().unwrap().pop() {
                Some(Ok(events)) => Ok(Box::pin(futures_util::stream::iter(
                    events.into_iter().map(Ok),
                ))),
                Some(Err(err)) => Err(err),
                None => Err(ProviderError::Config("no scripted reply".to_string())),
            }
        }
    }

    fn reply(text: &str) -> Vec<StreamEvent> {
        vec![
            StreamEvent::TextDelta {
                text: text.to_string(),
            },
            StreamEvent::Usage(TokenUsage::default()),
            StreamEvent::Done {
                stop_reason: StopReason::EndTurn,
            },
        ]
    }

    fn bot(name: &str, focus: &str) -> ReviewBotConfig {
        ReviewBotConfig {
            name: name.to_string(),
            focus: focus.to_string(),
            ..Default::default()
        }
    }

    fn finding(
        severity: &str,
        file: Option<&str>,
        line: Option<usize>,
        reason: &str,
    ) -> SecondOpinionFinding {
        SecondOpinionFinding {
            severity: severity.to_string(),
            file: file.map(str::to_string),
            line,
            reason: reason.to_string(),
        }
    }

    fn run(name: &str, findings: Vec<SecondOpinionFinding>) -> ReviewBotRun {
        ReviewBotRun {
            bot: name.to_string(),
            focus: "security".to_string(),
            provider: "mock".to_string(),
            model: "mock-1".to_string(),
            summary: "ok".to_string(),
            findings,
            error: None,
            elapsed_ms: 3,
        }
    }

    fn providers(provider: Arc<ScriptedProvider>) -> BTreeMap<String, Arc<dyn Provider>> {
        let mut map: BTreeMap<String, Arc<dyn Provider>> = BTreeMap::new();
        map.insert("mock".to_string(), provider);
        map
    }

    #[test]
    fn severity_rank_orders_known_levels_and_tails_unknown() {
        assert_eq!(severity_rank("Critical"), 0);
        assert_eq!(severity_rank(" high "), 1);
        assert_eq!(severity_rank("medium"), 2);
        assert_eq!(severity_rank("LOW"), 3);
        assert_eq!(severity_rank("nit"), 4);
        assert!(severity_rank("critical") < severity_rank("high"));
        assert!(severity_rank("low") < severity_rank("unknown"));
    }

    #[test]
    fn focus_label_falls_back_to_the_bot_name() {
        assert_eq!(
            focus_label(&bot("perf-bot", "  performance ")),
            "performance"
        );
        assert_eq!(focus_label(&bot("perf-bot", "   ")), "perf-bot");
    }

    #[test]
    fn build_bot_prompt_uses_default_instructions_and_truncates_long_diffs() {
        let prompt = build_bot_prompt(&bot("sec-bot", "security"), "+let token = 1;\n");
        assert!(
            prompt.starts_with("You are the sec-bot review bot. Focus only on security issues.")
        );
        assert!(prompt.contains("Do not edit files."));
        assert!(prompt.contains("+let token = 1;"));
        assert!(prompt.contains("\"findings\""));
        let mut custom = bot("sec-bot", "security");
        custom.prompt = Some("Check for secrets only.".to_string());
        let prompt = build_bot_prompt(&custom, "diff");
        assert!(prompt.contains("Check for secrets only."));
        assert!(!prompt.contains("Focus only on security"));

        let long_diff = "x".repeat(30_000);
        let prompt = build_bot_prompt(&bot("sec-bot", "security"), &long_diff);
        assert!(prompt.contains(&"x".repeat(24_000)));
        assert!(!prompt.contains(&"x".repeat(24_001)));
    }

    #[test]
    fn merge_findings_dedupes_normalizes_and_escalates_severity() {
        let runs = vec![
            run(
                "security",
                vec![
                    finding(
                        "Medium",
                        Some("src/lib.rs"),
                        Some(12),
                        "Token is logged, verbatim",
                    ),
                    finding("High", Some("src/lib.rs"), Some(4), "unescaped input"),
                ],
            ),
            run(
                "correctness",
                vec![
                    finding(
                        "critical",
                        Some(" SRC/lib.rs "),
                        Some(12),
                        "token is logged verbatim!",
                    ),
                    finding("low", Some("src/lib.rs"), Some(4), "Unescaped  input"),
                    finding("low", None, None, "no file here"),
                ],
            ),
        ];
        let merged = merge_findings(&runs);
        assert_eq!(merged.len(), 3);
        assert_eq!(merged[0].severity, "critical");
        assert_eq!(merged[0].line, Some(12));
        assert_eq!(
            merged[0].bots,
            vec!["security".to_string(), "correctness".to_string()]
        );
        assert_eq!(merged[1].severity, "low");
        assert_eq!(merged[1].line, Some(4));
        assert_eq!(merged[2].reason, "no file here");
        assert_eq!(merged[2].file, None);
        assert_eq!(merged[2].line, None);
    }

    #[test]
    fn merge_findings_keeps_one_entry_per_bot_name() {
        let runs = vec![
            run(
                "security",
                vec![finding("high", Some("a.rs"), Some(1), "same reason")],
            ),
            run(
                "security",
                vec![finding("high", Some("a.rs"), Some(1), "same reason")],
            ),
        ];
        let merged = merge_findings(&runs);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].bots, vec!["security".to_string()]);
    }

    #[test]
    fn merge_findings_sorts_by_severity_then_location() {
        let runs = vec![run(
            "security",
            vec![
                finding("low", Some("b.rs"), Some(2), "b"),
                finding("high", Some("a.rs"), Some(9), "a2"),
                finding("high", Some("a.rs"), Some(3), "a1"),
                finding("critical", None, None, "c"),
            ],
        )];
        let merged = merge_findings(&runs);
        let order: Vec<(String, Option<usize>)> = merged
            .iter()
            .map(|finding| (finding.severity.clone(), finding.line))
            .collect();
        assert_eq!(
            order,
            vec![
                ("critical".to_string(), None),
                ("high".to_string(), Some(3)),
                ("high".to_string(), Some(9)),
                ("low".to_string(), Some(2)),
            ]
        );
    }

    #[test]
    fn format_report_renders_runs_findings_and_errors() {
        let mut failed = run("docs", Vec::new());
        failed.error = Some("provider docs is not available".to_string());
        let report = ReviewBotsReport {
            bots: vec![run("security", Vec::new()), failed],
            findings: vec![MergedFinding {
                severity: "high".to_string(),
                file: Some("src/lib.rs".to_string()),
                line: None,
                reason: "unescaped input".to_string(),
                bots: vec!["security".to_string(), "correctness".to_string()],
            }],
        };
        let text = format_report(&report);
        assert!(text.contains("review bots (2):"));
        assert!(text.contains("- security [security]: ok (0 finding(s), 3ms)"));
        assert!(text.contains("- docs [security]: failed (provider docs is not available)"));
        assert!(text.contains("[high] src/lib.rs - unescaped input (bots: security, correctness)"));
        let empty = ReviewBotsReport {
            bots: Vec::new(),
            findings: Vec::new(),
        };
        let text = format_report(&empty);
        assert!(text.contains("review bots (0):"));
        assert!(text.contains("no findings"));
    }

    #[test]
    fn format_report_marks_findings_without_a_file() {
        let report = ReviewBotsReport {
            bots: Vec::new(),
            findings: vec![MergedFinding {
                severity: "low".to_string(),
                file: None,
                line: Some(7),
                reason: "stray note".to_string(),
                bots: vec!["security".to_string()],
            }],
        };
        let text = format_report(&report);
        assert!(text.contains("[low] (no file) - stray note"));
    }

    #[test]
    fn report_value_serializes_runs_and_findings() {
        let report = ReviewBotsReport {
            bots: vec![run(
                "security",
                vec![finding("high", Some("src/lib.rs"), Some(2), "bad")],
            )],
            findings: merge_findings(&[run(
                "security",
                vec![finding("high", Some("src/lib.rs"), Some(2), "bad")],
            )]),
        };
        let value = report_value(&report);
        assert_eq!(value["bots"][0]["bot"], "security");
        assert_eq!(value["bots"][0]["findings"][0]["severity"], "high");
        assert_eq!(value["findings"][0]["bots"][0], "security");
    }

    #[tokio::test]
    async fn run_review_bots_reports_missing_providers_and_merges_bot_output() {
        let provider = Arc::new(ScriptedProvider::new(vec![Ok(reply(
            "{\"summary\":\"found one issue\",\"findings\":[{\"severity\":\"high\",\"file\":\"src/lib.rs\",\"line\":5,\"reason\":\"token logged\"}]}",
        ))]));
        let missing = ReviewBotConfig {
            provider: Some("nope".to_string()),
            ..bot("missing-bot", "docs")
        };
        let mut custom = bot("security", "security");
        custom.model = Some("mock-2".to_string());
        let report = run_review_bots(
            &[custom, missing],
            "+let token = 1;",
            &providers(provider.clone()),
            "mock",
            "mock-1",
            5,
            &[],
        )
        .await;
        assert_eq!(report.bots.len(), 2);
        let failed = report
            .bots
            .iter()
            .find(|run| run.bot == "missing-bot")
            .unwrap();
        assert_eq!(
            failed.error.as_deref(),
            Some("provider nope is not available")
        );
        assert_eq!(failed.provider, "nope");
        assert_eq!(failed.model, "mock-1");
        let ok = report
            .bots
            .iter()
            .find(|run| run.bot == "security")
            .unwrap();
        assert_eq!(ok.error, None);
        assert_eq!(ok.model, "mock-2");
        assert_eq!(ok.summary, "found one issue");
        assert_eq!(ok.findings.len(), 1);
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].severity, "high");
        assert_eq!(report.findings[0].line, Some(5));
        assert_eq!(report.findings[0].bots, vec!["security".to_string()]);
        let prompts = provider.prompts();
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("+let token = 1;"));
    }

    #[tokio::test]
    async fn run_review_bots_records_provider_failures() {
        let provider = Arc::new(ScriptedProvider::new(vec![Err(ProviderError::Config(
            "exploded".to_string(),
        ))]));
        let report = run_review_bots(
            &[bot("security", "security")],
            "+line",
            &providers(provider),
            "mock",
            "mock-1",
            5,
            &["high".to_string()],
        )
        .await;
        assert_eq!(report.bots.len(), 1);
        assert!(report.bots[0].error.is_some());
        assert!(report.findings.is_empty());
    }
}
