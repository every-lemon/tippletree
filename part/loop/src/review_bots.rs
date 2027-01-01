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
