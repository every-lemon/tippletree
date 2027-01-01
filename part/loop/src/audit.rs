use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

const MAX_ARGS_CHARS: usize = 240;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub ts_ms: u64,
    pub tool: String,
    pub decision: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub args: String,
    #[serde(default)]
    pub error: Option<String>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn summarize_args(args: &Value) -> String {
    let text = serde_json::to_string(args).unwrap_or_else(|_| "{}".to_string());
    if text.chars().count() <= MAX_ARGS_CHARS {
        return text;
    }
    let head: String = text.chars().take(MAX_ARGS_CHARS).collect();
    format!("{head}…")
}

pub fn record(path: &Path, entry: &AuditEntry) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(line) = serde_json::to_string(entry) else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

pub fn read_entries(path: &Path) -> Vec<AuditEntry> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| serde_json::from_str::<AuditEntry>(line.trim()).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarize_truncates_long_arguments() {
        let short = summarize_args(&serde_json::json!({"command": "ls"}));
        assert_eq!(short, "{\"command\":\"ls\"}");
        let long = summarize_args(&serde_json::json!({"command": "x".repeat(500)}));
        assert!(long.chars().count() <= MAX_ARGS_CHARS + 1);
        assert!(long.ends_with('…'));
    }

    #[test]
    fn record_appends_jsonl_and_reads_back() {
        let path = std::env::temp_dir().join(format!(
            "tipple-audit-{}-{}/tool-calls.jsonl",
            std::process::id(),
            now_ms()
        ));
        record(
            &path,
            &AuditEntry {
                ts_ms: 1,
                tool: "shell".to_string(),
                decision: "allow".to_string(),
                session_id: Some("s1".to_string()),
                args: "{\"command\":\"ls\"}".to_string(),
                error: None,
            },
        );
        record(
            &path,
            &AuditEntry {
                ts_ms: 2,
                tool: "write".to_string(),
                decision: "deny".to_string(),
                session_id: None,
                args: "{}".to_string(),
                error: Some("denied by policy".to_string()),
            },
        );
        let entries = read_entries(&path);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].tool, "shell");
        assert_eq!(entries[1].decision, "deny");
        assert_eq!(entries[1].error.as_deref(), Some("denied by policy"));
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}
