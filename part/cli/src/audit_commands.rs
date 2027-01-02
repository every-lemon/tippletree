use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::json;
use tipple_loop::audit::{AuditEntry, ChainProblem};

use crate::{AuditLogAction, AuditLogArgs, AuditLogSearchArgs, Output};

fn audit_path(config: &tipple_config::Config) -> PathBuf {
    config
        .audit
        .path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            tipple_config::paths()
                .state_dir
                .join("audit")
                .join("tool-calls.jsonl")
        })
}

pub fn audit_command(args: AuditLogArgs) -> Output {
    let config = match tipple_config::load() {
        Ok(config) => config,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let path = audit_path(&config);
    let AuditLogArgs {
        action,
        tail,
        json,
        tool,
        verify,
        export,
    } = args;
    if let Some(AuditLogAction::Search(search)) = action {
        return search_entries(&path, search);
    }
    let report = tipple_loop::audit::verify(&path);
    if let Some(target) = export
        .as_deref()
        .map(str::trim)
        .filter(|target| !target.is_empty())
    {
        let entries = select_entries(report.entries, tool.as_deref(), 0);
        return export_entries(&entries, target);
    }
    if verify {
        return verify_output(&report, json);
    }
    let entries = select_entries(report.entries, tool.as_deref(), tail);
    render_entries(&path, &entries, json, &report.problems)
}

fn search_entries(path: &Path, args: AuditLogSearchArgs) -> Output {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0);
    let since = match parse_time_bound(args.since.as_deref(), now_ms) {
        Ok(bound) => bound,
        Err(err) => return Output::error(format!("tipple audit-log: {err}")),
    };
    let until = match parse_time_bound(args.until.as_deref(), now_ms) {
        Ok(bound) => bound,
        Err(err) => return Output::error(format!("tipple audit-log: {err}")),
    };
    let tool = args
        .tool
        .as_deref()
        .map(str::trim)
        .filter(|filter| !filter.is_empty());
    let report = tipple_loop::audit::verify(path);
    let entries = select_entries_in_range(report.entries, tool, since, until, args.tail);
    if args.json {
        let payload = json!({
            "path": path.display().to_string(),
            "intact": report.problems.is_empty(),
            "problems": report.problems,
            "filters": {
                "tool": tool,
                "sinceMs": since,
                "untilMs": until,
            },
            "matches": entries.len(),
            "entries": entries,
        });
        return Output::ok(format!("{payload}\n"));
    }
    render_entries(path, &entries, false, &report.problems)
}

fn parse_time_bound(value: Option<&str>, now_ms: u64) -> Result<Option<u64>, String> {
    let Some(raw) = value else {
        return Ok(None);
    };
    let text = raw.trim();
    if text.is_empty() {
        return Err("time value must not be empty".to_string());
    }
    let (digits, span_ms) = match text.chars().last() {
        Some('s') => (&text[..text.len() - 1], 1_000u64),
        Some('m') => (&text[..text.len() - 1], 60_000),
        Some('h') => (&text[..text.len() - 1], 3_600_000),
        Some('d') => (&text[..text.len() - 1], 86_400_000),
        _ => (text, 0),
    };
    if span_ms > 0 {
        let amount: u64 = digits.trim().parse().map_err(|_| invalid_time(text))?;
        return Ok(Some(now_ms.saturating_sub(amount.saturating_mul(span_ms))));
    }
    let stamp: u64 = text.parse().map_err(|_| invalid_time(text))?;
    Ok(Some(if stamp < 100_000_000_000 {
        stamp.saturating_mul(1_000)
    } else {
        stamp
    }))
}

fn invalid_time(text: &str) -> String {
    format!(
        "invalid time `{text}` (use unix seconds, unix milliseconds, or a span like 30m, 2h, 7d)"
    )
}

fn select_entries_in_range(
    entries: Vec<AuditEntry>,
    tool: Option<&str>,
    since: Option<u64>,
    until: Option<u64>,
    tail: usize,
) -> Vec<AuditEntry> {
    let mut selected: Vec<AuditEntry> = entries
        .into_iter()
        .filter(|entry| tool.map_or(true, |filter| entry.tool == filter))
        .filter(|entry| since.map_or(true, |start| entry.ts_ms >= start))
        .filter(|entry| until.map_or(true, |end| entry.ts_ms <= end))
        .collect();
    if tail > 0 && selected.len() > tail {
        selected = selected.split_off(selected.len() - tail);
    }
    selected
}

fn export_entries(entries: &[AuditEntry], target: &str) -> Output {
    let mut lines = String::new();
    for entry in entries {
        match serde_json::to_string(entry) {
            Ok(line) => {
                lines.push_str(&line);
                lines.push('\n');
            }
            Err(err) => return Output::error(format!("tipple audit-log: {err}")),
        }
    }
    if target == "-" {
        return Output::ok(lines);
    }
    let target_path = PathBuf::from(target);
    if let Some(parent) = target_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        if let Err(err) = std::fs::create_dir_all(parent) {
            return Output::error(format!("tipple audit-log: {err}"));
        }
    }
    match std::fs::write(&target_path, lines) {
        Ok(()) => Output::ok(format!(
            "wrote {} entries to {}\n",
            entries.len(),
            target_path.display()
        )),
        Err(err) => Output::error(format!("tipple audit-log: {err}")),
    }
}

fn verify_output(report: &tipple_loop::audit::ChainReport, json: bool) -> Output {
    if json {
        if report.problems.is_empty() {
            let payload = json!({
                "intact": true,
                "entries": report.entries.len(),
                "legacy_entries": report.legacy_entries,
                "problems": [],
            });
            return Output::ok(format!("{payload}\n"));
        }
        let details: Vec<String> = report
            .problems
            .iter()
            .map(|problem| format!("line {}: {}", problem.line, problem.reason))
            .collect();
        return Output {
            stdout: format!(
                "{}\n",
                json!({"error": format!("audit chain broken: {}", details.join("; "))})
            ),
            stderr: String::new(),
            code: 1,
        };
    }
    if report.problems.is_empty() {
        return Output::ok(format!(
            "audit chain intact ({} entries, {} legacy)\n",
            report.entries.len(),
            report.legacy_entries
        ));
    }
    let mut out = String::new();
    for problem in &report.problems {
        out.push_str(&format!("line {}: {}\n", problem.line, problem.reason));
    }
    Output {
        stdout: out,
        stderr: String::new(),
        code: 1,
    }
}

fn select_entries(
    mut entries: Vec<AuditEntry>,
    tool: Option<&str>,
    tail: usize,
) -> Vec<AuditEntry> {
    if let Some(filter) = tool.map(str::trim).filter(|filter| !filter.is_empty()) {
        entries.retain(|entry| entry.tool == filter);
    }
    if tail > 0 && entries.len() > tail {
        entries = entries.split_off(entries.len() - tail);
    }
    entries
}

fn render_entries(
    path: &Path,
    entries: &[AuditEntry],
    json: bool,
    problems: &[ChainProblem],
) -> Output {
    if json {
        let payload = json!({
            "path": path.display().to_string(),
            "intact": problems.is_empty(),
            "problems": problems,
            "entries": entries,
        });
        return Output::ok(format!("{payload}\n"));
    }
    if entries.is_empty() && problems.is_empty() {
        return Output::ok(format!("no audit entries at {}\n", path.display()));
    }
    let mut out = String::new();
    for problem in problems {
        out.push_str(&format!(
            "warning: audit chain broken at line {}: {}\n",
            problem.line, problem.reason
        ));
    }
    for entry in entries {
        out.push_str(&format!(
            "{}\t{}\t{}",
            entry.ts_ms, entry.decision, entry.tool
        ));
        if let Some(session) = &entry.session_id {
            out.push_str(&format!("\tsession={session}"));
        }
        if !entry.args.is_empty() {
            out.push_str(&format!("\t{}", entry.args));
        }
        if let Some(error) = &entry.error {
            out.push_str(&format!("\terror={error}"));
        }
        out.push('\n');
    }
    Output::ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(ts_ms: u64, tool: &str, decision: &str, args: &str) -> AuditEntry {
        AuditEntry {
            ts_ms,
            tool: tool.to_string(),
            decision: decision.to_string(),
            session_id: None,
            args: args.to_string(),
            error: None,
            prev_hash: String::new(),
            hash: String::new(),
        }
    }

    #[test]
    fn audit_path_prefers_configured_path_and_falls_back_to_state_dir() {
        let mut config = tipple_config::Config::default();
        config.audit.path = Some("  /tmp/audit.jsonl  ".to_string());
        assert_eq!(audit_path(&config), PathBuf::from("/tmp/audit.jsonl"));
        config.audit.path = Some("   ".to_string());
        let fallback = audit_path(&config);
        assert!(fallback.ends_with("audit/tool-calls.jsonl"));
    }

    #[test]
    fn select_entries_filters_by_tool_and_tail() {
        let entries = vec![
            entry(1, "shell", "allow", "{}"),
            entry(2, "read", "allow", "{}"),
            entry(3, "shell", "deny", "{}"),
        ];
        let filtered = select_entries(entries.clone(), Some(" shell "), 0);
        assert_eq!(filtered.len(), 2);
        assert!(filtered.iter().all(|entry| entry.tool == "shell"));
        let tailed = select_entries(entries.clone(), None, 1);
        assert_eq!(tailed.len(), 1);
        assert_eq!(tailed[0].ts_ms, 3);
        let combined = select_entries(entries.clone(), Some("shell"), 1);
        assert_eq!(combined.len(), 1);
        assert_eq!(combined[0].ts_ms, 3);
        assert_eq!(select_entries(entries.clone(), Some("   "), 0).len(), 3);
        assert_eq!(select_entries(entries, None, 10).len(), 3);
    }

    #[test]
    fn render_entries_reports_when_empty() {
        let path = Path::new("/tmp/audit.jsonl");
        let output = render_entries(path, &[], false, &[]);
        assert_eq!(output.code, 0);
        assert_eq!(output.stdout, "no audit entries at /tmp/audit.jsonl\n");
    }

    #[test]
    fn render_entries_formats_text_fields() {
        let path = Path::new("/tmp/audit.jsonl");
        let mut first = entry(100, "shell", "allow", "{\"cmd\":\"ls\"}");
        first.session_id = Some("s1".to_string());
        let mut second = entry(200, "read", "deny", "");
        second.error = Some("blocked".to_string());
        let output = render_entries(path, &[first, second], false, &[]);
        assert_eq!(output.code, 0);
        assert_eq!(
            output.stdout,
            "100\tallow\tshell\tsession=s1\t{\"cmd\":\"ls\"}\n200\tdeny\tread\terror=blocked\n"
        );
    }

    #[test]
    fn render_entries_emits_json_payload() {
        let path = Path::new("/tmp/audit.jsonl");
        let output = render_entries(path, &[entry(100, "shell", "allow", "{}")], true, &[]);
        assert_eq!(output.code, 0);
        let value: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        assert_eq!(value["path"], "/tmp/audit.jsonl");
        assert_eq!(value["entries"][0]["tool"], "shell");
        assert_eq!(value["entries"][0]["ts_ms"], 100);
        assert_eq!(value["intact"], true);
    }

    #[test]
    fn render_entries_warns_about_a_broken_chain() {
        let path = Path::new("/tmp/audit.jsonl");
        let problems = vec![ChainProblem {
            line: 2,
            reason: "hash does not match the record contents".to_string(),
        }];
        let output = render_entries(
            path,
            &[entry(100, "shell", "allow", "{}")],
            false,
            &problems,
        );
        assert_eq!(output.code, 0);
        assert!(output
            .stdout
            .starts_with("warning: audit chain broken at line 2: hash does not match"));
    }

    #[test]
    fn verify_output_exits_non_zero_when_broken() {
        let report = tipple_loop::audit::ChainReport {
            entries: Vec::new(),
            problems: vec![ChainProblem {
                line: 1,
                reason: "record is not valid JSON".to_string(),
            }],
            legacy_entries: 0,
        };
        let output = verify_output(&report, false);
        assert_eq!(output.code, 1);
        assert_eq!(output.stdout, "line 1: record is not valid JSON\n");
    }

    #[test]
    fn parses_time_bounds() {
        assert_eq!(parse_time_bound(None, 1_000).unwrap(), None);
        assert_eq!(
            parse_time_bound(Some("1700000000"), 0).unwrap(),
            Some(1_700_000_000_000)
        );
        assert_eq!(
            parse_time_bound(Some("1700000000123"), 0).unwrap(),
            Some(1_700_000_000_123)
        );
        assert_eq!(
            parse_time_bound(Some(" 30m "), 10_000_000).unwrap(),
            Some(8_200_000)
        );
        assert_eq!(parse_time_bound(Some("2h"), 7_200_000).unwrap(), Some(0));
        assert!(parse_time_bound(Some(""), 0).is_err());
        assert!(parse_time_bound(Some("soon"), 0).is_err());
        assert!(parse_time_bound(Some("m"), 0).is_err());
    }

    #[test]
    fn select_entries_in_range_filters_tool_and_time() {
        let entries = vec![
            entry(1_000, "shell", "allow", "{}"),
            entry(2_000, "read", "allow", "{}"),
            entry(3_000, "shell", "deny", "{}"),
        ];
        let ranged = select_entries_in_range(entries.clone(), None, Some(2_000), Some(3_000), 0);
        assert_eq!(ranged.len(), 2);
        assert_eq!(ranged[0].ts_ms, 2_000);
        let by_tool = select_entries_in_range(entries.clone(), Some("shell"), None, Some(2_500), 0);
        assert_eq!(by_tool.len(), 1);
        assert_eq!(by_tool[0].ts_ms, 1_000);
        let tailed = select_entries_in_range(entries, None, None, None, 1);
        assert_eq!(tailed.len(), 1);
        assert_eq!(tailed[0].ts_ms, 3_000);
    }

    #[test]
    fn search_entries_validates_time_and_emits_json_filters() {
        let path = Path::new("/tmp/tipple-audit-search-missing.jsonl");
        let output = search_entries(
            path,
            AuditLogSearchArgs {
                tail: 5,
                json: true,
                tool: Some("shell".to_string()),
                since: Some("900".to_string()),
                until: None,
            },
        );
        assert_eq!(output.code, 0, "{}", output.stderr);
        let value: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        assert_eq!(value["filters"]["tool"], "shell");
        assert_eq!(value["filters"]["sinceMs"], 900_000);
        assert_eq!(value["entries"].as_array().unwrap().len(), 0);
        let bad = search_entries(
            path,
            AuditLogSearchArgs {
                tail: 5,
                json: false,
                tool: None,
                since: Some("soon".to_string()),
                until: None,
            },
        );
        assert_eq!(bad.code, 1);
        assert!(bad.stderr.contains("invalid time"), "{}", bad.stderr);
    }
}
