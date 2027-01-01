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

const REDACTED: &str = "[redacted]";

const SENSITIVE_FIELDS: [&str; 11] = [
    "token",
    "secret",
    "password",
    "passwd",
    "api_key",
    "apikey",
    "authorization",
    "credential",
    "private_key",
    "cookie",
    "bearer",
];

const SECRET_PREFIXES: [&str; 14] = [
    "ghp_",
    "gho_",
    "ghs_",
    "ghu_",
    "github_pat_",
    "sk-",
    "sk_live_",
    "sk_test_",
    "xoxb-",
    "xoxp-",
    "AKIA",
    "AIza",
    "glpat-",
    "npm_",
];

fn sensitive_field(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    SENSITIVE_FIELDS.iter().any(|needle| lower.contains(needle))
}

fn scrub_value(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| {
                    if sensitive_field(key) && matches!(value, Value::String(_)) {
                        (key.clone(), Value::String(REDACTED.to_string()))
                    } else {
                        (key.clone(), scrub_value(value))
                    }
                })
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(scrub_value).collect()),
        Value::String(text) => Value::String(scrub_text(text)),
        other => other.clone(),
    }
}

fn scrub_text(text: &str) -> String {
    text.split('\n')
        .map(scrub_line)
        .collect::<Vec<_>>()
        .join("\n")
}

fn scrub_line(line: &str) -> String {
    let line = scrub_assignment(line);
    let line = scrub_bearer(&line);
    let line = scrub_query_params(&line);
    scrub_tokens(&line)
}

fn scrub_assignment(line: &str) -> String {
    let trimmed = line.trim_start();
    let indent_len = line.len() - trimmed.len();
    let (export, candidate) = match trimmed.strip_prefix("export ") {
        Some(rest) => ("export ", rest),
        None => ("", trimmed),
    };
    let Some((key, value)) = candidate.split_once('=') else {
        return line.to_string();
    };
    let key = key.trim();
    if key.is_empty()
        || value.is_empty()
        || value.contains(char::is_whitespace)
        || !key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        || !sensitive_field(key)
    {
        return line.to_string();
    }
    format!("{}{export}{key}={REDACTED}", &line[..indent_len])
}

fn scrub_bearer(line: &str) -> String {
    let lower = line.to_ascii_lowercase();
    let mut out = String::new();
    let mut cursor = 0usize;
    while let Some(found) = lower[cursor..].find("bearer ") {
        let start = cursor + found + "bearer ".len();
        out.push_str(&line[cursor..start]);
        let end = line[start..]
            .find(|ch: char| ch.is_whitespace() || ch == '"' || ch == '\'')
            .map(|offset| start + offset)
            .unwrap_or(line.len());
        if end > start {
            out.push_str(REDACTED);
        }
        cursor = end;
    }
    out.push_str(&line[cursor..]);
    out
}

fn scrub_query_params(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut out = String::new();
    let mut cursor = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        let marker = bytes[index];
        if (marker == b'?' || marker == b'&') && index + 1 < bytes.len() {
            let name_start = index + 1;
            let mut name_end = name_start;
            while name_end < bytes.len()
                && (bytes[name_end].is_ascii_alphanumeric()
                    || bytes[name_end] == b'_'
                    || bytes[name_end] == b'-')
            {
                name_end += 1;
            }
            if name_end < bytes.len()
                && bytes[name_end] == b'='
                && sensitive_field(&line[name_start..name_end])
            {
                let value_start = name_end + 1;
                let mut value_end = value_start;
                while value_end < bytes.len()
                    && !matches!(
                        bytes[value_end],
                        b'&' | b' ' | b'"' | b'\'' | b'\n' | b'#' | b','
                    )
                {
                    value_end += 1;
                }
                out.push_str(&line[cursor..value_start]);
                out.push_str(REDACTED);
                cursor = value_end;
                index = value_end;
                continue;
            }
        }
        index += 1;
    }
    out.push_str(&line[cursor..]);
    out
}

fn scrub_tokens(line: &str) -> String {
    line.split(' ')
        .map(|token| {
            let trimmed = token.trim_matches(|ch: char| {
                matches!(ch, '\'' | '"' | '`' | '(' | ')' | ',' | ';' | '[' | ']')
            });
            if SECRET_PREFIXES
                .iter()
                .any(|prefix| trimmed.starts_with(prefix))
            {
                REDACTED.to_string()
            } else {
                token.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn summarize_args(args: &Value) -> String {
    let scrubbed = scrub_value(args);
    let text = serde_json::to_string(&scrubbed).unwrap_or_else(|_| "{}".to_string());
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
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    bytes
        .split(|byte| *byte == b'\n')
        .filter_map(|line| serde_json::from_slice::<AuditEntry>(line).ok())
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
    fn summarize_redacts_secrets_in_arguments() {
        let env = summarize_args(&serde_json::json!({
            "path": ".env",
            "content": "API_KEY=sk-live-abc123\nPORT=3000"
        }));
        assert!(!env.contains("sk-live-abc123"), "{env}");
        assert!(env.contains("PORT=3000"), "{env}");
        assert!(env.contains("[redacted]"), "{env}");

        let header = summarize_args(&serde_json::json!({
            "command": "curl -H 'Authorization: Bearer ghp_abc123' https://api.example.com"
        }));
        assert!(!header.contains("ghp_abc123"), "{header}");

        let query = summarize_args(&serde_json::json!({
            "url": "https://example.com/x?token=abc123&page=2"
        }));
        assert!(!query.contains("abc123"), "{query}");
        assert!(query.contains("page=2"), "{query}");

        let headers = summarize_args(&serde_json::json!({
            "headers": {"Authorization": "Bearer top-secret-value"}
        }));
        assert!(!headers.contains("top-secret-value"), "{headers}");

        let plain = summarize_args(&serde_json::json!({"command": "cargo test --workspace"}));
        assert_eq!(plain, "{\"command\":\"cargo test --workspace\"}");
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

    #[test]
    fn read_entries_keeps_valid_lines_around_binary_garbage() {
        let path = std::env::temp_dir().join(format!(
            "tipple-audit-garbage-{}-{}/tool-calls.jsonl",
            std::process::id(),
            now_ms()
        ));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(br#"{"ts_ms":1,"tool":"shell","decision":"allow","args":"{}"}"#);
        bytes.push(b'\n');
        bytes.extend_from_slice(b"\xff\xfe not json\n");
        bytes.extend_from_slice(b"{truncated\n");
        bytes.extend_from_slice(
            br#"{"ts_ms":2,"tool":"write","decision":"deny","args":"{}","error":"blocked"}"#,
        );
        bytes.push(b'\n');
        std::fs::write(&path, bytes).unwrap();

        let entries = read_entries(&path);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].ts_ms, 1);
        assert_eq!(entries[0].tool, "shell");
        assert_eq!(entries[1].ts_ms, 2);
        assert_eq!(entries[1].error.as_deref(), Some("blocked"));
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}
