use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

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
    #[serde(default)]
    pub prev_hash: String,
    #[serde(default)]
    pub hash: String,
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
    let Some((key, raw_value)) = candidate.split_once('=') else {
        return line.to_string();
    };
    let key = key.trim();
    let trimmed_value = raw_value.trim_start();
    let (has_value, tail) = match trimmed_value.chars().next() {
        Some(quote @ ('"' | '\'' | '`')) => match trimmed_value[1..].find(quote) {
            Some(close) => (true, &trimmed_value[close + 2..]),
            None => (false, ""),
        },
        Some(_) => {
            let end = trimmed_value
                .find(char::is_whitespace)
                .unwrap_or(trimmed_value.len());
            (end > 0, &trimmed_value[end..])
        }
        None => (false, ""),
    };
    if key.is_empty()
        || !has_value
        || !key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
        || !sensitive_field(key)
    {
        return line.to_string();
    }
    format!("{}{export}{key}={REDACTED}{tail}", &line[..indent_len])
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

static CHAIN_LOCK: Mutex<()> = Mutex::new(());

pub fn record(path: &Path, entry: &AuditEntry) {
    let _guard = CHAIN_LOCK.lock().unwrap_or_else(|err| err.into_inner());
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut chained = entry.clone();
    chained.prev_hash = tail_hash(path);
    chained.hash = entry_hash(&chained);
    let Ok(line) = serde_json::to_string(&chained) else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{line}");
    }
}

pub fn read_entries(path: &Path) -> Vec<AuditEntry> {
    verify(path).entries
}

const TAIL_WINDOW_BYTES: u64 = 64 * 1024;

fn last_hash_in(bytes: &[u8]) -> Option<String> {
    bytes
        .split(|byte| *byte == b'\n')
        .rev()
        .filter_map(|line| serde_json::from_slice::<AuditEntry>(line).ok())
        .map(|entry| entry.hash)
        .find(|hash| !hash.is_empty())
}

fn tail_hash(path: &Path) -> String {
    if let Ok(mut file) = std::fs::File::open(path) {
        if let Ok(metadata) = file.metadata() {
            let start = metadata.len().saturating_sub(TAIL_WINDOW_BYTES);
            if start == 0 || file.seek(SeekFrom::Start(start)).is_ok() {
                let mut bytes = Vec::new();
                if file.read_to_end(&mut bytes).is_ok() {
                    if let Some(hash) = last_hash_in(&bytes) {
                        return hash;
                    }
                }
            }
        }
    }
    let Ok(bytes) = std::fs::read(path) else {
        return String::new();
    };
    last_hash_in(&bytes).unwrap_or_default()
}

fn hash_field(hasher: &mut Sha256, value: &str) {
    hasher.update((value.len() as u64).to_be_bytes());
    hasher.update(value.as_bytes());
}

fn hash_optional(hasher: &mut Sha256, value: Option<&str>) {
    hash_field(hasher, if value.is_some() { "1" } else { "0" });
    hash_field(hasher, value.unwrap_or_default());
}

fn entry_hash(entry: &AuditEntry) -> String {
    let mut hasher = Sha256::new();
    hash_field(&mut hasher, &entry.prev_hash);
    hash_field(&mut hasher, &entry.ts_ms.to_string());
    hash_field(&mut hasher, &entry.tool);
    hash_field(&mut hasher, &entry.decision);
    hash_optional(&mut hasher, entry.session_id.as_deref());
    hash_field(&mut hasher, &entry.args);
    hash_optional(&mut hasher, entry.error.as_deref());
    format!("{:x}", hasher.finalize())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChainProblem {
    pub line: usize,
    pub reason: String,
}

#[derive(Debug, Clone, Default)]
pub struct ChainReport {
    pub entries: Vec<AuditEntry>,
    pub problems: Vec<ChainProblem>,
    pub legacy_entries: usize,
}

impl ChainReport {
    pub fn intact(&self) -> bool {
        self.problems.is_empty()
    }
}

pub fn verify(path: &Path) -> ChainReport {
    let Ok(bytes) = std::fs::read(path) else {
        return ChainReport::default();
    };
    let mut report = ChainReport::default();
    let mut previous = String::new();
    for (index, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
        if line.iter().all(|byte| byte.is_ascii_whitespace()) {
            continue;
        }
        let line_number = index + 1;
        let Ok(entry) = serde_json::from_slice::<AuditEntry>(line) else {
            report.problems.push(ChainProblem {
                line: line_number,
                reason: "record is not valid JSON".to_string(),
            });
            continue;
        };
        if entry.hash.is_empty() && entry.prev_hash.is_empty() {
            report.legacy_entries += 1;
            report.entries.push(entry);
            continue;
        }
        if entry.prev_hash != previous {
            report.problems.push(ChainProblem {
                line: line_number,
                reason: "previous hash does not match the preceding record".to_string(),
            });
        } else if entry_hash(&entry) != entry.hash {
            report.problems.push(ChainProblem {
                line: line_number,
                reason: "hash does not match the record contents".to_string(),
            });
        }
        previous = entry.hash.clone();
        report.entries.push(entry);
    }
    report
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

        let quoted = summarize_args(&serde_json::json!({
            "command": "PASSWORD='correct horse battery staple'\nOPENAI_API_KEY=\"sk-proj-abc123\""
        }));
        assert!(!quoted.contains("correct horse battery staple"), "{quoted}");
        assert!(!quoted.contains("sk-proj-abc123"), "{quoted}");
        assert!(quoted.contains("[redacted]"), "{quoted}");
    }

    #[test]
    fn record_appends_jsonl_and_reads_back() {
        let path = test_dir("append").join("tool-calls.jsonl");
        record(
            &path,
            &AuditEntry {
                ts_ms: 1,
                tool: "shell".to_string(),
                decision: "allow".to_string(),
                session_id: Some("s1".to_string()),
                args: "{\"command\":\"ls\"}".to_string(),
                error: None,
                prev_hash: String::new(),
                hash: String::new(),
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
                prev_hash: String::new(),
                hash: String::new(),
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
        let path = test_dir("garbage").join("tool-calls.jsonl");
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

    fn test_dir(label: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::env::temp_dir().join(format!(
            "tipple-audit-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ))
    }

    fn chain_path(name: &str) -> std::path::PathBuf {
        test_dir(&format!("chain-{name}")).join("tool-calls.jsonl")
    }

    fn entry(tool: &str, decision: &str) -> AuditEntry {
        AuditEntry {
            ts_ms: 1,
            tool: tool.to_string(),
            decision: decision.to_string(),
            session_id: Some("s1".to_string()),
            args: "{}".to_string(),
            error: None,
            prev_hash: String::new(),
            hash: String::new(),
        }
    }

    #[test]
    fn record_chains_each_entry_to_the_previous_hash() {
        let path = chain_path("chain");
        record(&path, &entry("shell", "allow"));
        record(&path, &entry("write", "deny"));
        let report = verify(&path);
        assert!(report.intact(), "{:?}", report.problems);
        assert_eq!(report.entries.len(), 2);
        assert!(report.entries[0].prev_hash.is_empty());
        assert_eq!(report.entries[1].prev_hash, report.entries[0].hash);
        assert!(!report.entries[0].hash.is_empty());
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn chains_past_a_large_log_without_reading_the_whole_file() {
        let path = chain_path("large");
        let filler = "x".repeat(MAX_ARGS_CHARS);
        for index in 0..400 {
            let mut entry = entry("shell", "allow");
            entry.args = format!("{{\"index\":{index},\"filler\":\"{filler}\"}}");
            record(&path, &entry);
        }
        let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        assert!(
            size > TAIL_WINDOW_BYTES,
            "log should exceed the tail window, was {size}"
        );
        record(&path, &entry("write", "deny"));
        let report = verify(&path);
        assert!(report.intact(), "{:?}", report.problems);
        assert_eq!(report.entries.len(), 401);
        let last = report.entries.last().unwrap();
        let previous = report.entries.get(399).unwrap();
        assert_eq!(last.prev_hash, previous.hash);
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn concurrent_records_keep_the_chain_intact() {
        let path = chain_path("concurrent");
        let workers: Vec<_> = (0..8)
            .map(|index| {
                let path = path.clone();
                std::thread::spawn(move || {
                    for round in 0..8 {
                        record(&path, &entry("shell", &format!("allow-{index}-{round}")));
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.join().unwrap();
        }
        let report = verify(&path);
        assert!(report.intact(), "{:?}", report.problems);
        assert_eq!(report.entries.len(), 64);
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn verify_reports_a_tampered_record() {
        let path = chain_path("tampered");
        record(&path, &entry("shell", "allow"));
        record(&path, &entry("write", "allow"));
        let text = std::fs::read_to_string(&path).unwrap();
        let tampered = text.replace("\"decision\":\"allow\"", "\"decision\":\"deny\"");
        assert_ne!(text, tampered);
        std::fs::write(&path, tampered).unwrap();
        let report = verify(&path);
        assert!(!report.intact());
        assert_eq!(report.problems[0].line, 1);
        assert!(report.problems[0].reason.contains("hash does not match"));
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn verify_reports_a_deleted_record() {
        let path = chain_path("deleted");
        record(&path, &entry("shell", "allow"));
        record(&path, &entry("write", "allow"));
        record(&path, &entry("read", "allow"));
        let text = std::fs::read_to_string(&path).unwrap();
        let mut lines: Vec<&str> = text.lines().collect();
        lines.remove(1);
        std::fs::write(&path, format!("{}\n", lines.join("\n"))).unwrap();
        let report = verify(&path);
        assert!(!report.intact());
        assert_eq!(report.problems[0].line, 2);
        assert!(report.problems[0].reason.contains("previous hash"));
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    #[test]
    fn legacy_records_without_hashes_are_not_tampering() {
        let path = chain_path("legacy");
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(
            &path,
            "{\"ts_ms\":1,\"tool\":\"shell\",\"decision\":\"allow\",\"args\":\"{}\"}\n",
        )
        .unwrap();
        let report = verify(&path);
        assert!(report.intact(), "{:?}", report.problems);
        assert_eq!(report.legacy_entries, 1);
        record(&path, &entry("write", "allow"));
        let after = verify(&path);
        assert!(after.intact(), "{:?}", after.problems);
        assert_eq!(after.entries.len(), 2);
        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}
