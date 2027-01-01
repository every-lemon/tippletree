use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tipple_session::{SessionStore, SessionSummary, UsageLedger};
use tipple_tools::health::{self, HealthOptions};

#[derive(Debug, Clone)]
pub struct DashboardOptions {
    pub days: u64,
    pub limit: usize,
    pub skip_issues: bool,
    pub session_limit: usize,
}

impl Default for DashboardOptions {
    fn default() -> Self {
        Self {
            days: 90,
            limit: 5,
            skip_issues: false,
            session_limit: 10,
        }
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn canonical_string(path: &PathBuf) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.clone())
        .to_string_lossy()
        .into_owned()
}

fn same_workspace(session_cwd: &str, workspace: &str) -> bool {
    if session_cwd == workspace {
        return true;
    }
    let session_path =
        std::fs::canonicalize(session_cwd).unwrap_or_else(|_| PathBuf::from(session_cwd));
    let workspace_path = PathBuf::from(workspace);
    session_path == workspace_path || session_path.starts_with(&workspace_path)
}

fn session_row(summary: &SessionSummary, usage: Option<&(f64, u64, u64)>) -> Value {
    let (cost, tokens, requests) = usage.cloned().unwrap_or((0.0, 0, 0));
    json!({
        "id": summary.id,
        "title": summary.title,
        "cwd": summary.cwd,
        "model": summary.model,
        "messages": summary.message_count,
        "updated_at_ms": summary.updated_at,
        "cost_usd": cost,
        "tokens": tokens,
        "requests": requests,
    })
}

pub fn collect_sessions(
    limit: usize,
    days: u64,
) -> (
    Vec<SessionSummary>,
    BTreeMap<String, (f64, u64, u64)>,
    Vec<Value>,
) {
    let now_ms = now_millis();
    let window_start = now_ms.saturating_sub(days.max(1) * 86_400_000);
    let entries = UsageLedger::default_state().entries().unwrap_or_default();
    let mut usage_by_session: BTreeMap<String, (f64, u64, u64)> = BTreeMap::new();
    for record in &entries {
        if record.timestamp < window_start {
            continue;
        }
        let Some(session) = &record.session else {
            continue;
        };
        if session.is_empty() {
            continue;
        }
        let entry = usage_by_session
            .entry(session.clone())
            .or_insert((0.0, 0, 0));
        entry.0 += record.cost_usd;
        entry.1 += record.input_tokens as u64 + record.output_tokens as u64;
        entry.2 += 1;
    }
    let mut summaries = SessionStore::default_store().list().unwrap_or_default();
    summaries.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    let rows: Vec<Value> = summaries
        .iter()
        .take(limit.max(1))
        .map(|summary| session_row(summary, usage_by_session.get(&summary.id)))
        .collect();
    (summaries, usage_by_session, rows)
}

pub async fn collect(paths: &[PathBuf], options: &DashboardOptions) -> Value {
    let now_ms = now_millis();
    let health_options = HealthOptions {
        days: options.days,
        limit: options.limit,
        skip_issues: options.skip_issues,
        ..HealthOptions::default()
    };
    let (summaries, usage_by_session, session_rows) =
        collect_sessions(options.session_limit, options.days);
    let mut reports = Vec::new();
    for path in paths {
        let workspace = canonical_string(path);
        let mut report = health::collect(path, &health_options).await;
        let matching: Vec<&SessionSummary> = summaries
            .iter()
            .filter(|summary| same_workspace(&summary.cwd, &workspace))
            .collect();
        let mut messages = 0u64;
        let mut cost = 0.0f64;
        let mut tokens = 0u64;
        let mut requests = 0u64;
        let mut last_active = 0u64;
        for summary in &matching {
            messages += summary.message_count as u64;
            last_active = last_active.max(summary.updated_at);
            if let Some((session_cost, session_tokens, session_requests)) =
                usage_by_session.get(&summary.id)
            {
                cost += session_cost;
                tokens += session_tokens;
                requests += session_requests;
            }
        }
        let workspace_sessions: Vec<Value> = matching
            .iter()
            .take(options.session_limit.max(1))
            .map(|summary| session_row(summary, usage_by_session.get(&summary.id)))
            .collect();
        if let Some(object) = report.as_object_mut() {
            object.insert("workspace".to_string(), json!(workspace));
            object.insert(
                "activity".to_string(),
                json!({
                    "sessions": matching.len(),
                    "messages": messages,
                    "cost_usd": cost,
                    "tokens": tokens,
                    "requests": requests,
                    "last_active_ms": if last_active == 0 {
                        Value::Null
                    } else {
                        json!(last_active)
                    },
                }),
            );
            object.insert("workspace_sessions".to_string(), json!(workspace_sessions));
        }
        reports.push(report);
    }
    json!({
        "generated_at_ms": now_ms,
        "window_days": options.days,
        "workspaces": reports,
        "sessions": session_rows,
    })
}

fn format_count(value: u64) -> String {
    let text = value.to_string();
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index > 0 && (text.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn summary_line(report: &Value) -> String {
    let test_files = report
        .pointer("/tests/files")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let test_cases = report
        .pointer("/tests/cases")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let coverage = match report.pointer("/coverage/percent").and_then(Value::as_f64) {
        Some(percent) => format!("{percent:.1}%"),
        None => report
            .pointer("/coverage/tool")
            .and_then(Value::as_str)
            .map(|tool| format!("no report ({tool})"))
            .unwrap_or_else(|| "none".to_string()),
    };
    let deps = report
        .pointer("/dependencies/count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let lock = match report.pointer("/dependencies/lockfile") {
        Some(value) => format!(
            "{} {}d",
            value.get("path").and_then(Value::as_str).unwrap_or(""),
            value.get("age_days").and_then(Value::as_u64).unwrap_or(0)
        ),
        None => "no lockfile".to_string(),
    };
    let issues = match report.pointer("/issues/count").and_then(Value::as_u64) {
        Some(count) => format!("{count} open"),
        None => "unavailable".to_string(),
    };
    format!(
        "{test_files} test files / {test_cases} cases | coverage {coverage} | {deps} deps ({lock}) | issues {issues}"
    )
}

pub fn format_dashboard(value: &Value) -> String {
    let workspaces = value
        .get("workspaces")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let sessions = value
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let days = value
        .get("window_days")
        .and_then(Value::as_u64)
        .unwrap_or(90);
    let mut lines = vec![format!(
        "Workspace dashboard ({} workspaces, {} sessions, last {days} days)",
        workspaces.len(),
        sessions.len()
    )];
    for report in &workspaces {
        let repo = report.get("repo").and_then(Value::as_str).unwrap_or("repo");
        let workspace = report
            .get("workspace")
            .and_then(Value::as_str)
            .or_else(|| report.get("path").and_then(Value::as_str))
            .unwrap_or("");
        lines.push(String::new());
        lines.push(format!("== {repo} ({workspace}) =="));
        lines.push(format!("  health: {}", summary_line(report)));
        let activity = report.get("activity");
        let session_count = activity
            .and_then(|value| value.get("sessions"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let messages = activity
            .and_then(|value| value.get("messages"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let cost = activity
            .and_then(|value| value.get("cost_usd"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let tokens = activity
            .and_then(|value| value.get("tokens"))
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let last_active = activity
            .and_then(|value| value.get("last_active_ms"))
            .and_then(Value::as_u64)
            .map(crate::format_timestamp)
            .unwrap_or_else(|| "never".to_string());
        lines.push(format!(
            "  activity: {session_count} sessions, {messages} messages, ${cost:.4}, {} tokens, last active {last_active}",
            format_count(tokens)
        ));
        let hotspots: Vec<String> = report
            .pointer("/hotspots/files")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .take(3)
                    .map(|file| {
                        format!(
                            "{} ({})",
                            file.get("file").and_then(Value::as_str).unwrap_or(""),
                            file.get("commits").and_then(Value::as_u64).unwrap_or(0)
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !hotspots.is_empty() {
            lines.push(format!("  hotspots: {}", hotspots.join(", ")));
        }
        if let Some(workspace_sessions) = report.get("workspace_sessions").and_then(Value::as_array)
        {
            if !workspace_sessions.is_empty() {
                lines.push("  sessions:".to_string());
                for session in workspace_sessions {
                    lines.push(format!(
                        "    {}  {}  {}  {} msgs  ${:.4}  {}",
                        session
                            .get("updated_at_ms")
                            .and_then(Value::as_u64)
                            .map(crate::format_timestamp)
                            .unwrap_or_default(),
                        session
                            .get("title")
                            .and_then(Value::as_str)
                            .or_else(|| session.get("id").and_then(Value::as_str))
                            .unwrap_or(""),
                        session.get("model").and_then(Value::as_str).unwrap_or(""),
                        session.get("messages").and_then(Value::as_u64).unwrap_or(0),
                        session
                            .get("cost_usd")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.0),
                        session.get("id").and_then(Value::as_str).unwrap_or("")
                    ));
                }
            }
        }
    }
    lines.join("\n")
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn render_html(value: &Value, reports: &[Value]) -> String {
    let sessions = value
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut rows = String::new();
    for session in &sessions {
        rows.push_str(&format!(
            "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td align=\"right\">{}</td><td align=\"right\">${:.4}</td></tr>",
            escape_html(session.get("title").and_then(Value::as_str).unwrap_or("")),
            escape_html(session.get("cwd").and_then(Value::as_str).unwrap_or("")),
            escape_html(session.get("model").and_then(Value::as_str).unwrap_or("")),
            session.get("messages").and_then(Value::as_u64).unwrap_or(0),
            format_count(session.get("tokens").and_then(Value::as_u64).unwrap_or(0)),
            session.get("cost_usd").and_then(Value::as_f64).unwrap_or(0.0),
        ));
    }
    let tail = format!(
        "<h2 style=\"margin:28px 0 12px;font-size:18px\">Recent sessions</h2><table style=\"width:100%;border-collapse:collapse;font-size:13px;background:#171a21;border:1px solid #262b36\"><thead><tr><th align=\"left\">Title</th><th align=\"left\">Workspace</th><th align=\"left\">Model</th><th align=\"left\">Messages</th><th align=\"right\">Tokens</th><th align=\"right\">Spend</th></tr></thead><tbody>{rows}</tbody></table>"
    );
    tipple_tools::health::render_html_with_tail(reports, &tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_report() -> Value {
        json!({
            "repo": "demo",
            "path": "/tmp/demo",
            "workspace": "/tmp/demo",
            "tests": {"files": 2, "cases": 4},
            "coverage": {"percent": 87.5, "tool": "cargo llvm-cov"},
            "dependencies": {"count": 3, "lockfile": {"path": "Cargo.lock", "age_days": 5}},
            "issues": {"available": true, "count": 2},
            "hotspots": {"files": [{"file": "src/lib.rs", "commits": 4, "lines": 10, "score": 40}]},
            "activity": {
                "sessions": 1,
                "messages": 6,
                "cost_usd": 0.5,
                "tokens": 1000,
                "requests": 2,
                "last_active_ms": 1_700_000_000_000u64,
            },
            "workspace_sessions": [{
                "id": "abc123",
                "title": "Fix parser",
                "cwd": "/tmp/demo",
                "model": "claude",
                "messages": 6,
                "updated_at_ms": 1_700_000_000_000u64,
                "cost_usd": 0.5,
                "tokens": 1000,
                "requests": 2,
            }],
        })
    }

    #[test]
    fn formats_and_renders_dashboard() {
        let value = json!({
            "generated_at_ms": 1_700_000_000_000u64,
            "window_days": 90,
            "workspaces": [sample_report()],
            "sessions": [{
                "id": "abc123",
                "title": "Fix parser",
                "cwd": "/tmp/demo",
                "model": "claude",
                "messages": 6,
                "updated_at_ms": 1_700_000_000_000u64,
                "cost_usd": 0.5,
                "tokens": 1000,
                "requests": 2,
            }],
        });
        let text = format_dashboard(&value);
        assert!(text.contains("Workspace dashboard (1 workspaces, 1 sessions"));
        assert!(text.contains("== demo (/tmp/demo) =="));
        assert!(text.contains("coverage 87.5%"));
        assert!(text.contains("1 sessions, 6 messages, $0.5000"));
        assert!(text.contains("Fix parser"));
        let html = render_html(&value, &[sample_report()]);
        assert!(html.contains("<!doctype html>"));
        assert!(html.contains("Recent sessions"));
        assert!(html.contains("Fix parser"));
    }
}
