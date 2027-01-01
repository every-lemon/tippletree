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
    use tipple_provider::{
        ChatRequest, ChatStream, ModelInfo, ProviderError, StopReason, StreamEvent,
    };

    fn bot(name: &str, focus: &str) -> ReviewBotConfig {
        ReviewBotConfig {
            name: name.to_string(),
            focus: focus.to_string(),
            prompt: None,
            provider: None,
            model: None,
            timeout_secs: None,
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

    struct JsonProvider {
        reply: Mutex<String>,
    }

    #[async_trait::async_trait]
    impl Provider for JsonProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(&self, _request: ChatRequest) -> Result<ChatStream, ProviderError> {
            let text = self.reply.lock().unwrap().clone();
            Ok(Box::pin(futures_util::stream::iter(vec![
                Ok(StreamEvent::TextDelta { text }),
                Ok(StreamEvent::Done {
                    stop_reason: StopReason::EndTurn,
                }),
            ])))
        }
    }

    #[test]
    fn severity_rank_orders_known_and_unknown_values() {
        assert_eq!(severity_rank(" CRITICAL "), 0);
        assert_eq!(severity_rank("high"), 1);
        assert_eq!(severity_rank("Medium"), 2);
        assert_eq!(severity_rank("low"), 3);
        assert_eq!(severity_rank("info"), 4);
        assert_eq!(severity_rank(""), 4);
    }

    #[test]
    fn focus_label_prefers_focus_then_bot_name() {
        assert_eq!(focus_label(&bot("security", "  auth flows ")), "auth flows");
        assert_eq!(focus_label(&bot("  lint bot ", "")), "lint bot");
    }

    #[test]
    fn build_bot_prompt_uses_default_or_custom_instructions_and_caps_diff() {
        let default_prompt = build_bot_prompt(&bot("security", "auth"), "diff");
        assert!(
            default_prompt.contains("You are the security review bot. Focus only on auth issues.")
        );
        assert!(default_prompt.contains("Do not edit files."));
        assert!(default_prompt.contains("```diff\ndiff\n```"));

        let mut custom = bot("lint", "style");
        custom.prompt = Some("  Check naming only.  ".to_string());
        let prompt = build_bot_prompt(&custom, &"x".repeat(30_000));
        assert!(prompt.contains("Check naming only."));
        assert!(!prompt.contains("Focus only on"));
        assert!(prompt.contains(&"x".repeat(24_000)));
        assert!(!prompt.contains(&"x".repeat(24_001)));
    }

    #[test]
    fn merge_findings_dedupes_normalizes_and_sorts() {
        let runs = vec![
            ReviewBotRun {
                bot: "security".to_string(),
                focus: "security".to_string(),
                provider: "mock".to_string(),
                model: "m".to_string(),
                summary: String::new(),
                findings: vec![
                    finding(
                        "medium",
                        Some("src/Lib.rs"),
                        Some(10),
                        "Drops the last item!",
                    ),
                    finding("low", None, None, "style issue"),
                ],
                error: None,
                elapsed_ms: 1,
            },
            ReviewBotRun {
                bot: "tests".to_string(),
                focus: "tests".to_string(),
                provider: "mock".to_string(),
                model: "m".to_string(),
                summary: String::new(),
                findings: vec![finding(
                    "high",
                    Some(" src/lib.rs "),
                    Some(10),
                    "drops the last item",
                )],
                error: None,
                elapsed_ms: 1,
            },
        ];
        let merged = merge_findings(&runs);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].severity, "high");
        assert_eq!(merged[0].file.as_deref(), Some("src/Lib.rs"));
        assert_eq!(
            merged[0].bots,
            vec!["security".to_string(), "tests".to_string()]
        );
        assert_eq!(merged[1].severity, "low");
        assert_eq!(merged[1].file, None);
    }

    #[test]
    fn format_report_and_json_cover_success_failure_and_empty_cases() {
        let empty = ReviewBotsReport {
            bots: vec![ReviewBotRun {
                bot: "security".to_string(),
                focus: "security".to_string(),
                provider: "mock".to_string(),
                model: "m".to_string(),
                summary: "looks good".to_string(),
                findings: Vec::new(),
                error: None,
                elapsed_ms: 12,
            }],
            findings: Vec::new(),
        };
        let text = format_report(&empty);
        assert!(text.contains("review bots (1):"));
        assert!(text.contains("security [security]: looks good (0 finding(s), 12ms)"));
        assert!(text.ends_with("no findings\n"));
        assert_eq!(report_value(&empty)["bots"].as_array().unwrap().len(), 1);

        let report = ReviewBotsReport {
            bots: vec![ReviewBotRun {
                bot: "missing".to_string(),
                focus: "tests".to_string(),
                provider: "none".to_string(),
                model: "m".to_string(),
                summary: String::new(),
                findings: Vec::new(),
                error: Some("provider none is not available".to_string()),
                elapsed_ms: 3,
            }],
            findings: vec![
                MergedFinding {
                    severity: "high".to_string(),
                    file: Some("src/lib.rs".to_string()),
                    line: Some(4),
                    reason: "bad".to_string(),
                    bots: vec!["security".to_string()],
                },
                MergedFinding {
                    severity: "low".to_string(),
                    file: Some("README.md".to_string()),
                    line: None,
                    reason: "typo".to_string(),
                    bots: vec!["docs".to_string()],
                },
                MergedFinding {
                    severity: "medium".to_string(),
                    file: None,
                    line: None,
                    reason: "vague".to_string(),
                    bots: vec!["lint".to_string()],
                },
            ],
        };
        let text = format_report(&report);
        assert!(text.contains("missing [tests]: failed (provider none is not available)"));
        assert!(text.contains("[high] src/lib.rs:4 - bad (bots: security)"));
        assert!(text.contains("[low] README.md - typo (bots: docs)"));
        assert!(text.contains("[medium] (no file) - vague (bots: lint)"));
    }

    #[tokio::test]
    async fn run_review_bots_reports_missing_provider_and_merges_successful_bot() {
        let mut providers: BTreeMap<String, Arc<dyn Provider>> = BTreeMap::new();
        providers.insert(
            "mock".to_string(),
            Arc::new(JsonProvider {
                reply: Mutex::new(
                    r#"{"summary":"found one issue","findings":[{"severity":"high","file":"src/lib.rs","line":3,"reason":"bad check"}]}"#
                        .to_string(),
                ),
            }),
        );
        let mut success = bot("security", "security");
        success.provider = Some("mock".to_string());
        success.model = Some("reviewer".to_string());
        let mut missing = bot("tests", "tests");
        missing.provider = Some("missing".to_string());
        let report = run_review_bots(
            &[success, missing],
            "diff",
            &providers,
            "mock",
            "default-model",
            2,
            &["high".to_string()],
        )
        .await;
        assert_eq!(report.bots.len(), 2);
        assert!(report
            .bots
            .iter()
            .any(|run| run.bot == "security" && run.error.is_none()));
        assert!(report
            .bots
            .iter()
            .any(|run| run.bot == "tests" && run.error.as_deref().unwrap().contains("missing")));
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].severity, "high");
        assert_eq!(report.findings[0].bots, vec!["security".to_string()]);
    }
}
