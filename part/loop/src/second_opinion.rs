use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tipple_config::{ModelRolesConfig, SecondOpinionConfig};
use tipple_provider::{
    ChatRequest, Message, Provider, ProviderError, Role as ProviderRole, StreamEvent,
};

use crate::routing::{resolve_role_routes, ModelRole, Route};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondOpinionFinding {
    pub severity: String,
    pub file: Option<String>,
    pub line: Option<usize>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondOpinionReport {
    pub provider: String,
    pub model: String,
    pub summary: String,
    pub findings: Vec<SecondOpinionFinding>,
    pub blocking: bool,
    pub warnings: Vec<String>,
}

impl SecondOpinionReport {
    pub fn blocking_findings(&self) -> Vec<&SecondOpinionFinding> {
        if !self.blocking {
            return Vec::new();
        }
        let blocking = vec!["critical".to_string(), "high".to_string()];
        self.findings
            .iter()
            .filter(|finding| severity_is_blocking(&finding.severity, &blocking))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondOpinionOverrideRecord {
    pub timestamp_ms: u64,
    pub reason: String,
    pub provider: String,
    pub model: String,
    pub summary: String,
    pub blocking_findings: Vec<SecondOpinionFinding>,
}

pub fn override_log_path() -> std::path::PathBuf {
    tipple_config::paths()
        .state_dir
        .join("second_opinion_overrides.jsonl")
}

pub fn append_override(
    path: &std::path::Path,
    report: &SecondOpinionReport,
    reason: &str,
) -> Result<SecondOpinionOverrideRecord, String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("override requires a non-empty reason".to_string());
    }
    let record = SecondOpinionOverrideRecord {
        timestamp_ms: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0),
        reason: reason.to_string(),
        provider: report.provider.clone(),
        model: report.model.clone(),
        summary: report.summary.clone(),
        blocking_findings: report.blocking_findings().into_iter().cloned().collect(),
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let line = serde_json::to_string(&record).map_err(|err| err.to_string())?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|err| err.to_string())?;
    use std::io::Write;
    writeln!(file, "{line}").map_err(|err| err.to_string())?;
    Ok(record)
}

pub fn log_override(
    report: &SecondOpinionReport,
    reason: &str,
) -> Result<std::path::PathBuf, String> {
    let path = override_log_path();
    append_override(&path, report, reason)?;
    Ok(path)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecondOpinionOutcome {
    Skipped,
    Completed(SecondOpinionReport),
    Unavailable { warnings: Vec<String> },
}

pub fn should_run(
    config: &SecondOpinionConfig,
    task_prompt: &str,
    summary: &str,
    diff: &str,
) -> bool {
    if !config.enabled {
        return false;
    }
    let lines = diff.lines().count();
    if lines == 0 {
        return false;
    }
    match config.trigger.trim().to_ascii_lowercase().as_str() {
        "diff_threshold" | "diff-size-threshold" | "threshold" => {
            lines >= config.min_diff_lines.max(1)
        }
        "commit_or_pr" | "commit-or-pr" | "before_commit_or_pr" | "commit" | "pr" => {
            let text = format!("{task_prompt}\n{summary}").to_ascii_lowercase();
            [
                "commit",
                "pull request",
                "merge request",
                "open a pr",
                "pr title",
                "push",
            ]
            .iter()
            .any(|needle| text.contains(needle))
        }
        _ => true,
    }
}

pub fn reviewer_routes(
    config: &SecondOpinionConfig,
    roles: &ModelRolesConfig,
    general_fallbacks: &[String],
    writer_provider: &str,
    writer_model: &str,
    provider_names: &BTreeSet<String>,
) -> Vec<Route> {
    let mut resolved = roles.clone();
    resolved.enabled = true;
    if let Some(model) = config
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        resolved.reviewer.model = Some(model.to_string());
    }
    if let Some(provider) = config
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        resolved.reviewer.provider = Some(provider.to_string());
    }
    if !config.fallback.is_empty() {
        resolved.reviewer.fallback = config.fallback.clone();
    }
    let routes = resolve_role_routes(
        &resolved,
        general_fallbacks,
        writer_provider,
        writer_model,
        ModelRole::Reviewer,
        None,
        provider_names,
    );
    routes
        .into_iter()
        .filter(|route| {
            !(route.provider.eq_ignore_ascii_case(writer_provider)
                && route.model.eq_ignore_ascii_case(writer_model))
        })
        .collect()
}

pub fn collect_workspace_diff(cwd: &Path) -> String {
    let report = match tipple_tools::git_ops::status(cwd) {
        Ok(report) => report,
        Err(_) => return String::new(),
    };
    let mut patch = String::new();
    for entry in &report.entries {
        let staged = tipple_tools::git_ops::diff_text(cwd, &entry.path, true).unwrap_or_default();
        let unstaged =
            tipple_tools::git_ops::diff_text(cwd, &entry.path, false).unwrap_or_default();
        if !staged.is_empty() {
            patch.push_str(&staged);
        }
        if !unstaged.is_empty() {
            patch.push_str(&unstaged);
        }
        if entry.untracked() && staged.is_empty() && unstaged.is_empty() {
            if let Ok(bytes) = std::fs::read(cwd.join(&entry.path)) {
                let text = String::from_utf8_lossy(&bytes);
                patch.push_str(&format!("--- /dev/null\n+++ b/{}\n", entry.path));
                for line in text.lines().take(200) {
                    patch.push('+');
                    patch.push_str(line);
                    patch.push('\n');
                }
            }
        }
    }
    patch
}

fn severity_is_blocking(severity: &str, blocking: &[String]) -> bool {
    let value = severity.trim().to_ascii_lowercase();
    blocking
        .iter()
        .any(|candidate| candidate.trim().eq_ignore_ascii_case(&value))
}

fn build_prompt(task_prompt: &str, summary: &str, diff: &str, checklist: Option<&str>) -> String {
    let diff: String = diff.chars().take(24_000).collect();
    let checklist_section = checklist
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| {
            format!(
                "\n\nChecklist the change must satisfy:\n{value}\nWhen a checklist item is not satisfied, add a finding with severity \"high\" whose reason starts with the item id, for example \"R2: missing tests for the new path\"."
            )
        })
        .unwrap_or_default();
    format!(
        "You are the second-opinion reviewer. Review this change for correctness, missed requirements, and risky changes. Do not edit files.\n\nTask prompt:\n{}\n\nAuthor summary:\n{}\n\nDiff:\n```diff\n{}\n```{}\n\nRespond with JSON only, exactly this shape:\n{{\"summary\":\"one sentence overall verdict\",\"findings\":[{{\"severity\":\"critical|high|medium|low\",\"file\":\"path or null\",\"line\":0,\"reason\":\"what is wrong and why\"}}]}}\nUse an empty findings array when the change is sound.",
        task_prompt.trim(),
        summary.trim(),
        diff,
        checklist_section
    )
}

pub(crate) fn parse_reviewer_output(
    text: &str,
    provider: &str,
    model: &str,
    blocking: &[String],
    warnings: Vec<String>,
) -> Result<SecondOpinionReport, String> {
    let trimmed = text.trim();
    let unfenced = if trimmed.starts_with("```") {
        let without_open = trimmed
            .split_once('\n')
            .map(|(_, rest)| rest)
            .unwrap_or(trimmed);
        without_open
            .rsplit_once("```")
            .map(|(body, _)| body)
            .unwrap_or(without_open)
            .trim()
    } else {
        trimmed
    };
    let json_text = match (unfenced.find('{'), unfenced.rfind('}')) {
        (Some(start), Some(end)) if end > start => &unfenced[start..=end],
        _ => unfenced,
    };
    let value: Value = serde_json::from_str(json_text)
        .map_err(|err| format!("reviewer returned invalid JSON: {err}"))?;
    let summary = value
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("review completed")
        .to_string();
    let mut findings = Vec::new();
    if let Some(items) = value.get("findings").and_then(Value::as_array) {
        for item in items {
            let severity = item
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("medium")
                .trim()
                .to_ascii_lowercase();
            let file = item
                .get("file")
                .or_else(|| item.get("path"))
                .and_then(Value::as_str)
                .filter(|value| !value.trim().is_empty())
                .map(str::to_string);
            let line = item
                .get("line")
                .and_then(Value::as_u64)
                .and_then(|value| usize::try_from(value).ok());
            let reason = item
                .get("reason")
                .or_else(|| item.get("message"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if reason.is_empty() {
                continue;
            }
            findings.push(SecondOpinionFinding {
                severity,
                file,
                line,
                reason,
            });
        }
    }
    let blocking = findings
        .iter()
        .any(|finding| severity_is_blocking(&finding.severity, blocking));
    Ok(SecondOpinionReport {
        provider: provider.to_string(),
        model: model.to_string(),
        summary,
        findings,
        blocking,
        warnings,
    })
}

pub(crate) async fn review_on_route(
    route: &Route,
    provider: Arc<dyn Provider>,
    prompt: &str,
    blocking: &[String],
    warnings: Vec<String>,
    timeout_secs: u64,
) -> Result<SecondOpinionReport, String> {
    let request = ChatRequest {
        model: route.model.clone(),
        messages: vec![Message::new(
            ProviderRole::User,
            vec![tipple_provider::Content::text(format!(
                "Review this diff and return JSON findings.\n\n{prompt}"
            ))],
        )],
        system: Some("You are a strict code reviewer. Output JSON only.".to_string()),
        tools: Vec::new(),
        max_tokens: Some(1600),
        temperature: Some(0.0),
        stop_sequences: Vec::new(),
        thinking_budget_tokens: route.thinking_budget_tokens,
    };
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let collect = async {
        let mut stream = provider
            .stream_chat(request)
            .await
            .map_err(|err: ProviderError| err.to_string())?;
        let mut text = String::new();
        while let Some(event) = stream.next().await {
            match event.map_err(|err| err.to_string())? {
                StreamEvent::TextDelta { text: delta } => text.push_str(&delta),
                StreamEvent::Done { .. } => break,
                _ => {}
            }
        }
        Ok::<String, String>(text)
    };
    let text = tokio::time::timeout(timeout, collect)
        .await
        .map_err(|_| format!("timed out after {}s", timeout.as_secs()))??;
    parse_reviewer_output(&text, &route.provider, &route.model, blocking, warnings)
}

pub async fn run_second_opinion(
    config: &SecondOpinionConfig,
    task_prompt: &str,
    summary: &str,
    diff: &str,
    routes: &[Route],
    providers: &BTreeMap<String, Arc<dyn Provider>>,
) -> SecondOpinionOutcome {
    run_second_opinion_with_checklist(config, task_prompt, summary, diff, None, routes, providers)
        .await
}

pub async fn run_second_opinion_with_checklist(
    config: &SecondOpinionConfig,
    task_prompt: &str,
    summary: &str,
    diff: &str,
    checklist: Option<&str>,
    routes: &[Route],
    providers: &BTreeMap<String, Arc<dyn Provider>>,
) -> SecondOpinionOutcome {
    if !should_run(config, task_prompt, summary, diff) {
        return SecondOpinionOutcome::Skipped;
    }
    if routes.is_empty() {
        return SecondOpinionOutcome::Unavailable {
            warnings: vec!["no different reviewer model route is configured".to_string()],
        };
    }
    let prompt = build_prompt(task_prompt, summary, diff, checklist);
    let mut warnings = Vec::new();
    for (index, route) in routes.iter().enumerate() {
        let wanted = route.provider.to_ascii_lowercase();
        let provider = match providers.get(&wanted) {
            Some(provider) => provider.clone(),
            None => {
                warnings.push(format!(
                    "reviewer provider {} is not available; trying next route",
                    route.provider
                ));
                continue;
            }
        };
        let warnings_before = warnings.clone();
        let result = review_on_route(
            route,
            provider,
            &prompt,
            &config.blocking_severities,
            warnings.clone(),
            config.timeout_secs,
        )
        .await;
        match result {
            Ok(report) => return SecondOpinionOutcome::Completed(report),
            Err(err) => {
                let suffix = if index + 1 < routes.len() {
                    "; trying next route"
                } else {
                    ""
                };
                warnings = warnings_before;
                warnings.push(format!("reviewer {} failed: {err}{suffix}", route.label()));
            }
        }
    }
    SecondOpinionOutcome::Unavailable { warnings }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsensusDecision {
    pub approved: bool,
    pub reason: String,
    pub provider: String,
    pub model: String,
}

fn strip_fenced(text: &str) -> &str {
    let trimmed = text.trim();
    if trimmed.starts_with("```") {
        let without_open = trimmed
            .split_once('\n')
            .map(|(_, rest)| rest)
            .unwrap_or(trimmed);
        without_open
            .rsplit_once("```")
            .map(|(body, _)| body)
            .unwrap_or(without_open)
            .trim()
    } else {
        trimmed
    }
}

pub fn parse_consensus_output(
    text: &str,
    provider: &str,
    model: &str,
) -> Result<ConsensusDecision, String> {
    let unfenced = strip_fenced(text);
    let json_text = match (unfenced.find('{'), unfenced.rfind('}')) {
        (Some(start), Some(end)) if end > start => &unfenced[start..=end],
        _ => unfenced,
    };
    let value: Value = serde_json::from_str(json_text)
        .map_err(|err| format!("consensus reviewer returned invalid JSON: {err}"))?;
    let approved = match value.get("approved") {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => verdict_is_approved(value)?,
        _ => match value.get("verdict").and_then(Value::as_str) {
            Some(value) => verdict_is_approved(value)?,
            None => return Err("consensus reviewer response is missing approved".to_string()),
        },
    };
    let reason = value
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let reason = if reason.is_empty() {
        if approved {
            "approved by consensus reviewer".to_string()
        } else {
            "rejected by consensus reviewer".to_string()
        }
    } else {
        reason
    };
    Ok(ConsensusDecision {
        approved,
        reason,
        provider: provider.to_string(),
        model: model.to_string(),
    })
}

fn verdict_is_approved(value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "approve" | "approved" => Ok(true),
        "false" | "no" | "reject" | "rejected" => Ok(false),
        other => Err(format!(
            "consensus reviewer returned unknown verdict `{other}`"
        )),
    }
}

pub async fn review_consensus(
    config: &SecondOpinionConfig,
    tool: &str,
    args: &Value,
    routes: &[Route],
    providers: &BTreeMap<String, Arc<dyn Provider>>,
) -> Result<ConsensusDecision, String> {
    if routes.is_empty() {
        return Err("no different reviewer model route is configured".to_string());
    }
    let proposed = serde_json::to_string_pretty(args).unwrap_or_default();
    let proposed: String = proposed.chars().take(24_000).collect();
    let prompt = format!(
        "Approve or reject this proposed code change before it is applied.\n\nTool: {tool}\nArguments:\n```json\n{proposed}\n```\nRespond with JSON only: {{\"approved\":true,\"reason\":\"one sentence\"}}"
    );
    let mut last_error = String::new();
    for route in routes {
        let wanted = route.provider.to_ascii_lowercase();
        let Some(provider) = providers.get(&wanted).cloned() else {
            last_error = format!(
                "consensus reviewer provider {} is not available",
                route.provider
            );
            continue;
        };
        let request = ChatRequest {
            model: route.model.clone(),
            messages: vec![Message::new(
                ProviderRole::User,
                vec![tipple_provider::Content::text(prompt.clone())],
            )],
            system: Some(
                "You are a second-model reviewer. Approve only changes that are safe and correct. Output JSON only."
                    .to_string(),
            ),
            tools: Vec::new(),
            max_tokens: Some(400),
            temperature: Some(0.0),
            stop_sequences: Vec::new(),
            thinking_budget_tokens: route.thinking_budget_tokens,
        };
        let timeout = Duration::from_secs(config.timeout_secs.max(1));
        let collect = async {
            let mut stream = provider
                .stream_chat(request)
                .await
                .map_err(|err: ProviderError| err.to_string())?;
            let mut text = String::new();
            while let Some(event) = stream.next().await {
                match event.map_err(|err| err.to_string())? {
                    StreamEvent::TextDelta { text: delta } => text.push_str(&delta),
                    StreamEvent::Done { .. } => break,
                    _ => {}
                }
            }
            Ok::<String, String>(text)
        };
        match tokio::time::timeout(timeout, collect).await {
            Ok(Ok(text)) => match parse_consensus_output(&text, &route.provider, &route.model) {
                Ok(decision) => return Ok(decision),
                Err(err) => last_error = err,
            },
            Ok(Err(err)) => last_error = format!("reviewer {} failed: {err}", route.label()),
            Err(_) => last_error = format!("reviewer {} timed out", route.label()),
        }
    }
    Err(last_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tipple_provider::{ModelInfo, TokenUsage};

    #[test]
    fn consensus_parses_approve_and_reject_responses() {
        let approved = parse_consensus_output(
            "```json\n{\"approved\":true,\"reason\":\"safe edit\"}\n```",
            "mock",
            "reviewer",
        )
        .unwrap();
        assert!(approved.approved);
        assert_eq!(approved.reason, "safe edit");
        assert_eq!(approved.provider, "mock");
        assert_eq!(approved.model, "reviewer");
        let rejected = parse_consensus_output(
            "{\"verdict\":\"reject\",\"reason\":\"drops the guard\"}",
            "mock",
            "reviewer",
        )
        .unwrap();
        assert!(!rejected.approved);
        assert_eq!(rejected.reason, "drops the guard");
        assert!(parse_consensus_output("not json", "mock", "reviewer").is_err());
        assert!(parse_consensus_output("{\"approved\":\"maybe\"}", "mock", "reviewer").is_err());
    }

    #[tokio::test]
    async fn consensus_review_fails_open_when_no_routes_and_rejects_with_provider() {
        let empty: BTreeMap<String, Arc<dyn Provider>> = BTreeMap::new();
        assert!(review_consensus(
            &config(),
            "write",
            &serde_json::json!({"path": "a.txt", "content": "x"}),
            &[],
            &empty,
        )
        .await
        .is_err());

        let provider = Arc::new(ScriptedProvider::new(vec![Ok(reply(
            "{\"approved\":false,\"reason\":\"drops the guard\"}",
        ))]));
        let mut providers: BTreeMap<String, Arc<dyn Provider>> = BTreeMap::new();
        providers.insert("mock".to_string(), provider);
        let decision = review_consensus(
            &config(),
            "edit",
            &serde_json::json!({"path": "src/lib.rs"}),
            &routes(),
            &providers,
        )
        .await
        .unwrap();
        assert!(!decision.approved);
        assert_eq!(decision.reason, "drops the guard");
        assert_eq!(decision.provider, "mock");
        assert_eq!(decision.model, "reviewer-1");
    }

    struct ScriptedProvider {
        replies: Mutex<Vec<Result<Vec<StreamEvent>, ProviderError>>>,
        last_prompt: Mutex<String>,
    }

    impl ScriptedProvider {
        fn new(replies: Vec<Result<Vec<StreamEvent>, ProviderError>>) -> Self {
            Self {
                replies: Mutex::new(replies.into_iter().rev().collect()),
                last_prompt: Mutex::new(String::new()),
            }
        }
    }

    #[async_trait::async_trait]
    impl Provider for ScriptedProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(
            &self,
            request: ChatRequest,
        ) -> Result<tipple_provider::ChatStream, ProviderError> {
            if let Some(message) = request.messages.first() {
                *self.last_prompt.lock().unwrap() = message.text();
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
                stop_reason: tipple_provider::StopReason::EndTurn,
            },
        ]
    }

    fn config() -> SecondOpinionConfig {
        SecondOpinionConfig {
            enabled: true,
            provider: Some("mock".to_string()),
            model: Some("reviewer-1".to_string()),
            trigger: "always".to_string(),
            blocking_severities: vec!["critical".to_string(), "high".to_string()],
            timeout_secs: 2,
            ..Default::default()
        }
    }

    fn routes() -> Vec<Route> {
        vec![Route::new("mock", "reviewer-1", None)]
    }

    fn providers(provider: Arc<ScriptedProvider>) -> BTreeMap<String, Arc<dyn Provider>> {
        let mut map = BTreeMap::new();
        map.insert("mock".to_string(), provider as Arc<dyn Provider>);
        map
    }

    #[test]
    fn trigger_modes_and_off_mode_do_nothing() {
        let mut cfg = config();
        assert!(!should_run(&cfg, "fix", "done", ""));
        assert!(should_run(&cfg, "fix", "done", "+line\n"));
        cfg.trigger = "diff_threshold".to_string();
        cfg.min_diff_lines = 5;
        assert!(!should_run(&cfg, "fix", "done", "+1\n+2\n"));
        assert!(should_run(&cfg, "fix", "done", "+1\n+2\n+3\n+4\n+5\n"));
        cfg.trigger = "commit_or_pr".to_string();
        assert!(!should_run(&cfg, "fix the bug", "done", "+1\n"));
        assert!(should_run(&cfg, "commit this", "done", "+1\n"));
        cfg.enabled = false;
        assert!(!should_run(&cfg, "commit", "done", "+1\n"));
    }

    #[test]
    fn routes_always_differ_from_writer_when_possible() {
        let mut cfg = config();
        cfg.fallback = vec![tipple_config::ModelRouteConfig {
            model: "reviewer-2".to_string(),
            provider: Some("mock".to_string()),
            reasoning_effort: None,
        }];
        let roles = ModelRolesConfig::default();
        let names: BTreeSet<String> = ["mock".to_string()].into_iter().collect();
        let routes = reviewer_routes(&cfg, &roles, &[], "mock", "writer-1", &names);
        assert_eq!(routes[0].model, "reviewer-1");
        let same = reviewer_routes(&cfg, &roles, &[], "mock", "reviewer-1", &names);
        assert!(same.iter().all(|route| route.model != "reviewer-1"));
    }

    #[tokio::test]
    async fn reviewer_invoked_with_task_summary_and_diff_and_reports_blocking() {
        let output = r#"```json
{"summary":"Found a bug","findings":[{"severity":"high","file":"src/lib.rs","line":12,"reason":"drops the last item"}]}
```"#;
        let provider = Arc::new(ScriptedProvider::new(vec![Ok(reply(output))]));
        let outcome = run_second_opinion(
            &config(),
            "Fix the parser",
            "Updated parser loop",
            "+for item in items {",
            &routes(),
            &providers(provider.clone()),
        )
        .await;
        let prompt = provider.last_prompt.lock().unwrap().clone();
        assert!(prompt.contains("Fix the parser"));
        assert!(prompt.contains("Updated parser loop"));
        assert!(prompt.contains("+for item in items {"));
        match outcome {
            SecondOpinionOutcome::Completed(report) => {
                assert!(report.blocking);
                assert_eq!(report.findings.len(), 1);
                assert_eq!(report.findings[0].severity, "high");
                assert_eq!(report.findings[0].file.as_deref(), Some("src/lib.rs"));
                assert_eq!(report.findings[0].line, Some(12));
                assert!(report.summary.contains("Found a bug"));
            }
            other => panic!("expected completed review, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn fallback_route_and_timeout_degrade_gracefully() {
        let provider = Arc::new(ScriptedProvider::new(vec![
            Err(ProviderError::Network("offline".to_string())),
            Ok(reply(r#"{"summary":"ok","findings":[]}"#)),
        ]));
        let mut cfg = config();
        cfg.fallback = vec![tipple_config::ModelRouteConfig {
            model: "reviewer-2".to_string(),
            provider: Some("mock".to_string()),
            reasoning_effort: None,
        }];
        let fallback_routes = vec![
            Route::new("mock", "reviewer-1", None),
            Route::new("mock", "reviewer-2", None),
        ];
        let outcome = run_second_opinion(
            &cfg,
            "Fix",
            "Done",
            "+line",
            &fallback_routes,
            &providers(provider),
        )
        .await;
        match outcome {
            SecondOpinionOutcome::Completed(report) => {
                assert_eq!(report.model, "reviewer-2");
                assert!(report
                    .warnings
                    .iter()
                    .any(|warning| warning.contains("failed")));
                assert!(!report.blocking);
            }
            other => panic!("expected fallback review, got {other:?}"),
        }

        let mut timeout = config();
        timeout.timeout_secs = 1;
        timeout.fallback = Vec::new();
        let slow = Arc::new(SlowProvider);
        let mut map = BTreeMap::new();
        map.insert("mock".to_string(), slow as Arc<dyn Provider>);
        let outcome = run_second_opinion(&timeout, "Fix", "Done", "+line", &routes(), &map).await;
        assert!(matches!(
            outcome,
            SecondOpinionOutcome::Unavailable { warnings } if warnings.iter().any(|w| w.contains("timed out"))
        ));
    }

    #[test]
    fn overrides_append_to_the_log_with_a_required_reason() {
        let path = std::env::temp_dir().join(format!(
            "tipple-second-opinion-overrides-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let report = SecondOpinionReport {
            provider: "mock".to_string(),
            model: "reviewer-1".to_string(),
            summary: "Found one issue".to_string(),
            findings: vec![SecondOpinionFinding {
                severity: "high".to_string(),
                file: Some("src/lib.rs".to_string()),
                line: Some(7),
                reason: "unchecked error".to_string(),
            }],
            blocking: true,
            warnings: Vec::new(),
        };
        assert!(append_override(&path, &report, "   ").is_err());
        let record = append_override(&path, &report, "verified manually").unwrap();
        assert_eq!(record.reason, "verified manually");
        assert_eq!(record.blocking_findings.len(), 1);
        let logged = std::fs::read_to_string(&path).unwrap();
        assert!(logged.contains("verified manually"));
        let _ = std::fs::remove_file(&path);
    }

    struct SlowProvider;

    #[async_trait::async_trait]
    impl Provider for SlowProvider {
        fn name(&self) -> &str {
            "mock"
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
            Ok(Vec::new())
        }

        async fn stream_chat(
            &self,
            _request: ChatRequest,
        ) -> Result<tipple_provider::ChatStream, ProviderError> {
            Ok(Box::pin(futures_util::stream::pending()))
        }
    }
}
