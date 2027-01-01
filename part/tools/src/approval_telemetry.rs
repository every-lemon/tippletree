use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tipple_config::Permission;

pub const APPROVALS_FILE: &str = "approvals.jsonl";
pub const DEFAULT_THRESHOLD: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRecord {
    pub timestamp_ms: u64,
    pub tool: String,
    pub pattern: String,
    pub decision: String,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSuggestion {
    pub tool: String,
    pub pattern: String,
    pub approvals: usize,
    pub denials: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ApprovalStats {
    pub total: usize,
    pub allowed: usize,
    pub always_allowed: usize,
    pub denied: usize,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn approvals_path(state_dir: &Path) -> PathBuf {
    state_dir.join(APPROVALS_FILE)
}

pub fn decision_label(decision: &str) -> &'static str {
    match decision.trim().to_ascii_lowercase().as_str() {
        "always" | "always_allow" | "alwaysallow" => "always_allow",
        "deny" | "denied" | "reject" => "deny",
        _ => "allow_once",
    }
}

pub fn default_pattern(tool: &str, input: &Value) -> String {
    let text = |keys: &[&str]| -> Option<String> {
        keys.iter()
            .find_map(|key| input.get(*key).and_then(Value::as_str))
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    match tool {
        "shell" => {
            let Some(command) = text(&["command"]) else {
                return "*".to_string();
            };
            let mut words = command.split_whitespace();
            let Some(first) = words.next() else {
                return "*".to_string();
            };
            if words.next().is_some() {
                format!("{first} *")
            } else {
                first.to_string()
            }
        }
        "read" | "read_image" | "write" | "edit" | "apply_patch" => {
            text(&["path", "file"]).unwrap_or_else(|| "*".to_string())
        }
        "glob" | "grep" => text(&["pattern", "path"]).unwrap_or_else(|| "*".to_string()),
        "web_fetch" | "web_search" => text(&["url", "query"]).unwrap_or_else(|| "*".to_string()),
        _ => "*".to_string(),
    }
}

pub fn record_approval(
    state_dir: &Path,
    tool: &str,
    pattern: &str,
    decision: &str,
    source: &str,
) -> Result<PathBuf, String> {
    fs::create_dir_all(state_dir).map_err(|err| format!("cannot create state dir: {err}"))?;
    let path = approvals_path(state_dir);
    let record = ApprovalRecord {
        timestamp_ms: now_ms(),
        tool: tool.to_string(),
        pattern: pattern.to_string(),
        decision: decision_label(decision).to_string(),
        source: source.to_string(),
    };
    let line = serde_json::to_string(&record)
        .map_err(|err| format!("cannot encode approval record: {err}"))?;
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|err| format!("cannot open {}: {err}", path.display()))?;
    writeln!(file, "{line}").map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    Ok(path)
}

pub fn load_approvals(state_dir: &Path) -> Vec<ApprovalRecord> {
    fs::read_to_string(approvals_path(state_dir))
        .map(|text| {
            text.lines()
                .filter_map(|line| serde_json::from_str::<ApprovalRecord>(line.trim()).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub fn summarize(records: &[ApprovalRecord]) -> ApprovalStats {
    let mut stats = ApprovalStats {
        total: records.len(),
        ..ApprovalStats::default()
    };
    for record in records {
        match record.decision.as_str() {
            "deny" => stats.denied += 1,
            "always_allow" => stats.always_allowed += 1,
            _ => stats.allowed += 1,
        }
    }
    stats
}

pub fn suggest_rules(records: &[ApprovalRecord], threshold: usize) -> Vec<RuleSuggestion> {
    let threshold = threshold.max(1);
    let mut counts: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
    for record in records {
        let tool = record.tool.trim();
        let pattern = record.pattern.trim();
        if tool.is_empty() || pattern.is_empty() {
            continue;
        }
        let entry = counts
            .entry((tool.to_string(), pattern.to_string()))
            .or_insert((0, 0));
        if record.decision == "deny" {
            entry.1 += 1;
        } else {
            entry.0 += 1;
        }
    }
    let mut suggestions: Vec<RuleSuggestion> = counts
        .into_iter()
        .filter(|(_, (approvals, denials))| *approvals >= threshold && *denials == 0)
        .map(|((tool, pattern), (approvals, denials))| RuleSuggestion {
            tool,
            pattern,
            approvals,
            denials,
        })
        .collect();
    suggestions.sort_by(|left, right| {
        right
            .approvals
            .cmp(&left.approvals)
            .then_with(|| left.tool.cmp(&right.tool))
            .then_with(|| left.pattern.cmp(&right.pattern))
    });
    suggestions
}

pub fn existing_rule(
    rules: &BTreeMap<String, BTreeMap<String, Permission>>,
    tool: &str,
    pattern: &str,
) -> bool {
    rules
        .get(tool)
        .map(|patterns| patterns.contains_key(pattern))
        .unwrap_or(false)
}

pub fn pending_suggestions(
    records: &[ApprovalRecord],
    threshold: usize,
    rules: &BTreeMap<String, BTreeMap<String, Permission>>,
) -> Vec<RuleSuggestion> {
    suggest_rules(records, threshold)
        .into_iter()
        .filter(|suggestion| !existing_rule(rules, &suggestion.tool, &suggestion.pattern))
        .collect()
}

pub fn suggestions_toml(suggestions: &[RuleSuggestion]) -> String {
    let mut grouped: BTreeMap<&str, Vec<&RuleSuggestion>> = BTreeMap::new();
    for suggestion in suggestions {
        grouped
            .entry(suggestion.tool.as_str())
            .or_default()
            .push(suggestion);
    }
    let mut text = String::new();
    for (tool, items) in grouped {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("[tools.rules.{tool}]\n"));
        for item in items {
            text.push_str(&format!(
                "\"{}\" = \"allow\"\n",
                item.pattern.replace('\\', "\\\\").replace('"', "\\\"")
            ));
        }
    }
    text
}

pub fn format_report(
    records: &[ApprovalRecord],
    suggestions: &[RuleSuggestion],
    threshold: usize,
) -> String {
    let stats = summarize(records);
    let mut text = format!(
        "approvals: {} recorded ({} allow once, {} always allow, {} denied)\n",
        stats.total, stats.allowed, stats.always_allowed, stats.denied
    );
    if suggestions.is_empty() {
        text.push_str(&format!(
            "no policy rules suggested (need at least {threshold} approvals of the same tool and pattern with no denials)\n"
        ));
        return text;
    }
    text.push_str(&format!(
        "suggested policy rules (approved at least {threshold} times, never denied):\n"
    ));
    for suggestion in suggestions {
        text.push_str(&format!(
            "  {} `{}` approved {} times\n",
            suggestion.tool, suggestion.pattern, suggestion.approvals
        ));
    }
    text.push_str("\nTOML:\n");
    text.push_str(&suggestions_toml(suggestions));
    text
}

pub fn report_json(records: &[ApprovalRecord], suggestions: &[RuleSuggestion]) -> Value {
    let stats = summarize(records);
    json!({
        "total": stats.total,
        "allowed": stats.allowed,
        "always_allowed": stats.always_allowed,
        "denied": stats.denied,
        "suggestions": suggestions.iter().map(|suggestion| json!({
            "tool": suggestion.tool,
            "pattern": suggestion.pattern,
            "approvals": suggestion.approvals,
            "denials": suggestion.denials,
        })).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(tool: &str, pattern: &str, decision: &str) -> ApprovalRecord {
        ApprovalRecord {
            timestamp_ms: 1,
            tool: tool.to_string(),
            pattern: pattern.to_string(),
            decision: decision.to_string(),
            source: "test".to_string(),
        }
    }

    #[test]
    fn records_and_loads_approvals() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-approvals-{}-{}",
            std::process::id(),
            now_ms()
        ));
        record_approval(&dir, "shell", "cargo *", "AlwaysAllow", "tui").unwrap();
        record_approval(&dir, "shell", "git push*", "Deny", "tui").unwrap();
        let records = load_approvals(&dir);
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].decision, "always_allow");
        assert_eq!(records[1].decision, "deny");
        let stats = summarize(&records);
        assert_eq!(stats.total, 2);
        assert_eq!(stats.always_allowed, 1);
        assert_eq!(stats.denied, 1);
        let _ = fs::remove_dir_all(&dir);
        assert!(load_approvals(&dir).is_empty());
    }

    #[test]
    fn suggests_rules_from_repeated_approvals() {
        let records = vec![
            record("shell", "cargo *", "allow_once"),
            record("shell", "cargo *", "always_allow"),
            record("shell", "cargo *", "allow_once"),
            record("shell", "rm *", "allow_once"),
            record("shell", "rm *", "deny"),
            record("web_fetch", "https://docs.rs", "allow_once"),
        ];
        let suggestions = suggest_rules(&records, 3);
        assert_eq!(suggestions.len(), 1);
        assert_eq!(suggestions[0].tool, "shell");
        assert_eq!(suggestions[0].pattern, "cargo *");
        assert_eq!(suggestions[0].approvals, 3);

        let mut rules: BTreeMap<String, BTreeMap<String, Permission>> = BTreeMap::new();
        rules
            .entry("shell".to_string())
            .or_default()
            .insert("cargo *".to_string(), Permission::Allow);
        assert!(pending_suggestions(&records, 3, &rules).is_empty());
        assert!(existing_rule(&rules, "shell", "cargo *"));
        assert!(!existing_rule(&rules, "shell", "rm *"));
    }

    #[test]
    fn formats_toml_and_report() {
        let records = vec![
            record("shell", "cargo *", "allow_once"),
            record("shell", "cargo *", "allow_once"),
            record("shell", "cargo *", "allow_once"),
            record("read", "src/lib.rs", "always_allow"),
            record("read", "src/main.rs", "always_allow"),
            record("read", "src/cli.rs", "always_allow"),
        ];
        let suggestions = suggest_rules(&records, 3);
        assert_eq!(suggestions.len(), 2);
        let toml = suggestions_toml(&suggestions);
        assert!(toml.contains("[tools.rules.shell]"), "{toml}");
        assert!(toml.contains("\"cargo *\" = \"allow\""), "{toml}");
        assert!(toml.contains("[tools.rules.read]"), "{toml}");
        let report = format_report(&records, &suggestions, 3);
        assert!(report.contains("approvals: 6 recorded"), "{report}");
        assert!(report.contains("suggested policy rules"), "{report}");
        let value = report_json(&records, &suggestions);
        assert_eq!(value["total"], 6);
        assert_eq!(value["suggestions"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn derives_default_patterns() {
        assert_eq!(
            default_pattern("shell", &json!({"command": "cargo test --workspace"})),
            "cargo *"
        );
        assert_eq!(default_pattern("shell", &json!({"command": "pwd"})), "pwd");
        assert_eq!(
            default_pattern("write", &json!({"path": "src/lib.rs", "content": "x"})),
            "src/lib.rs"
        );
        assert_eq!(
            default_pattern("web_fetch", &json!({"url": "https://example.com"})),
            "https://example.com"
        );
        assert_eq!(default_pattern("unknown", &json!({"x": 1})), "*");
        assert_eq!(decision_label("AlwaysAllow"), "always_allow");
        assert_eq!(decision_label("deny"), "deny");
        assert_eq!(decision_label("whatever"), "allow_once");
    }
}
