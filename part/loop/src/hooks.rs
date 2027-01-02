use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tipple_config::{HookEntry, HookEvent, HooksConfig};
use tipple_sandbox::{kill_process_group, Sandbox};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

pub const MAX_HOOK_OUTPUT_BYTES: usize = 64 * 1024;
const HOOK_OUTPUT_TRUNCATION_MARKER: &str = "[hook output truncated after 64 KiB]";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookStatus {
    Pass,
    Blocked,
    Warning,
    Error,
}

impl HookStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Blocked => "blocked",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookReport {
    pub event: HookEvent,
    pub matcher: String,
    pub command: String,
    pub status: HookStatus,
    pub message: Option<String>,
    pub context: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct HookOutcome {
    pub denied: Option<String>,
    pub allowed: bool,
    pub tool_result: Option<String>,
    pub args: Option<Value>,
    pub context: Vec<String>,
    pub warnings: Vec<String>,
    pub reports: Vec<HookReport>,
}

#[derive(Debug, Clone)]
pub struct HookEngine {
    entries: Vec<HookEntry>,
}

#[derive(Debug, Clone, Default)]
struct HookReply {
    blocked: Option<String>,
    allowed: bool,
    tool_result: Option<String>,
    args: Option<Value>,
    context: Option<String>,
}

#[derive(Debug, Clone)]
struct HookFailure {
    message: String,
    fail_closed: bool,
}

impl HookEngine {
    pub fn new(entries: Vec<HookEntry>) -> Self {
        Self { entries }
    }

    pub fn from_config(config: &HooksConfig) -> Self {
        Self::new(config.entries.clone())
    }

    pub fn entries(&self) -> &[HookEntry] {
        &self.entries
    }

    pub fn list(&self) -> Vec<HookEntry> {
        self.entries.clone()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn matching(&self, event: HookEvent, target: &str) -> Vec<&HookEntry> {
        self.entries
            .iter()
            .filter(|entry| entry_applies(entry, event, target))
            .collect()
    }

    pub async fn run(
        &self,
        event: HookEvent,
        session_id: Option<&str>,
        target: &str,
        payload: Value,
        sandbox: &Sandbox,
    ) -> HookOutcome {
        let mut outcome = HookOutcome::default();
        let mut current_args = payload.get("tool_args").cloned();
        for entry in &self.entries {
            if !entry_applies(entry, event, target) {
                continue;
            }
            let mut request = payload.clone();
            if let Some(object) = request.as_object_mut() {
                object.insert("event".to_string(), json!(event.as_str()));
                object.insert(
                    "session_id".to_string(),
                    session_id.map_or(Value::Null, |id| json!(id)),
                );
                object
                    .entry("cwd".to_string())
                    .or_insert_with(|| json!(sandbox.workspace_root().display().to_string()));
                object
                    .entry("recent_context".to_string())
                    .or_insert_with(|| json!([]));
                if let Some(args) = &current_args {
                    object.insert("tool_args".to_string(), args.clone());
                }
            }
            let target_name = request
                .get("tool_name")
                .and_then(Value::as_str)
                .unwrap_or(target)
                .to_string();
            match run_hook(entry, event, session_id, &target_name, &request, sandbox).await {
                Ok(reply) => {
                    if reply.allowed {
                        outcome.allowed = true;
                    }
                    if let Some(tool_result) = reply.tool_result {
                        outcome.tool_result = Some(tool_result);
                    }
                    if let Some(args) = reply.args {
                        current_args = Some(args.clone());
                        outcome.args = Some(args);
                    }
                    let context = reply.context.filter(|context| !context.trim().is_empty());
                    if let Some(context) = context.clone() {
                        outcome.context.push(context);
                    }
                    if let Some(reason) = reply.blocked {
                        let blocks_call =
                            matches!(event, HookEvent::PreToolUse | HookEvent::PermissionDecision);
                        outcome.reports.push(HookReport {
                            event,
                            matcher: entry.matcher.clone(),
                            command: entry.command.clone(),
                            status: HookStatus::Blocked,
                            message: Some(reason.clone()),
                            context,
                        });
                        if blocks_call {
                            outcome.denied = Some(reason);
                            break;
                        }
                        let message = format!("hook for {} blocked: {reason}", event.as_str());
                        outcome
                            .context
                            .push(format!("Hook blocked {}: {reason}", event.as_str()));
                        outcome.warnings.push(message);
                        continue;
                    }
                    outcome.reports.push(HookReport {
                        event,
                        matcher: entry.matcher.clone(),
                        command: entry.command.clone(),
                        status: HookStatus::Pass,
                        message: None,
                        context,
                    });
                }
                Err(failure) => {
                    let message = format!(
                        "hook for {} ({}) failed: {}",
                        event.as_str(),
                        entry.command,
                        failure.message
                    );
                    let fail_closed = failure.fail_closed
                        && matches!(event, HookEvent::PreToolUse | HookEvent::PermissionDecision);
                    outcome.reports.push(HookReport {
                        event,
                        matcher: entry.matcher.clone(),
                        command: entry.command.clone(),
                        status: if fail_closed {
                            HookStatus::Error
                        } else {
                            HookStatus::Warning
                        },
                        message: Some(failure.message),
                        context: None,
                    });
                    if fail_closed {
                        outcome.denied = Some(message);
                        break;
                    }
                    outcome.warnings.push(message);
                }
            }
        }
        outcome
    }
}

async fn run_hook(
    entry: &HookEntry,
    event: HookEvent,
    session_id: Option<&str>,
    tool_name: &str,
    payload: &Value,
    sandbox: &Sandbox,
) -> Result<HookReply, HookFailure> {
    if entry.command.trim().is_empty() {
        return Err(HookFailure {
            message: "empty command".to_string(),
            fail_closed: true,
        });
    }
    let mut command = tokio::process::Command::new("bash");
    command
        .arg("-c")
        .arg(&entry.command)
        .current_dir(sandbox.workspace_root())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tipple_sandbox::isolate_process_group(&mut command);
    command.env_clear();
    for (key, value) in sandbox.scrubbed_env() {
        command.env(key, value);
    }
    command.env("TIPPLETREE_HOOK_EVENT", event.as_str());
    command.env("TIPPLETREE_HOOK_TOOL_NAME", tool_name);
    command.env(
        "TIPPLETREE_HOOK_CWD",
        sandbox.workspace_root().display().to_string(),
    );
    if let Some(session) = session_id {
        command.env("TIPPLETREE_HOOK_SESSION_ID", session);
    }
    command.env("TIPPLE_HOOK_EVENT", event.as_str());
    command.env("TIPPLE_HOOK_TOOL_NAME", tool_name);
    command.env(
        "TIPPLE_HOOK_CWD",
        sandbox.workspace_root().display().to_string(),
    );
    if let Some(session) = session_id {
        command.env("TIPPLE_HOOK_SESSION_ID", session);
    }
    let limits = *sandbox.limits();
    tipple_sandbox::apply_start_limits(&mut command, &limits);
    let mut child = command.spawn().map_err(|err| HookFailure {
        message: format!("spawn failed: {err}"),
        fail_closed: true,
    })?;
    let pid = child.id();
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let payload_bytes = payload.to_string().into_bytes();
    let writer = async move {
        if let Some(mut stdin) = stdin {
            let _ = stdin.write_all(&payload_bytes).await;
            let _ = stdin.shutdown().await;
        }
    };
    let read_stdout = read_capped(stdout, MAX_HOOK_OUTPUT_BYTES);
    let read_stderr = read_capped(stderr, MAX_HOOK_OUTPUT_BYTES);
    let timeout_ms = entry.timeout.max(1);
    let joined = {
        let child = &mut child;
        tokio::time::timeout(Duration::from_millis(timeout_ms), async {
            let wait = child.wait();
            let (_, out, err, status) = tokio::join!(writer, read_stdout, read_stderr, wait);
            (out, err, status)
        })
        .await
    };
    let (stdout_bytes, stdout_truncated, stderr_bytes, stderr_truncated, status) = match joined {
        Ok(((out, out_truncated), (err, err_truncated), Ok(status))) => {
            (out, out_truncated, err, err_truncated, status)
        }
        Ok((_, _, Err(err))) => {
            return Err(HookFailure {
                message: format!("wait failed: {err}"),
                fail_closed: true,
            })
        }
        Err(_) => {
            if let Some(pid) = pid {
                kill_process_group(pid);
            }
            let _ = child.start_kill();
            let _ = child.wait().await;
            return Err(HookFailure {
                message: format!("timed out after {timeout_ms} ms"),
                fail_closed: true,
            });
        }
    };
    let stdout = decode_hook_output(&stdout_bytes, stdout_truncated);
    let stderr = decode_hook_output(&stderr_bytes, stderr_truncated);
    match status.code() {
        Some(0) => parse_success(event, &stdout, &stderr),
        Some(2) => {
            let reason = if stderr.is_empty() {
                if stdout.is_empty() {
                    "blocked by hook".to_string()
                } else {
                    stdout
                }
            } else {
                stderr
            };
            Ok(HookReply {
                blocked: Some(reason),
                allowed: false,
                tool_result: None,
                args: None,
                context: None,
            })
        }
        Some(code) => {
            let detail = if stderr.is_empty() { stdout } else { stderr };
            Err(HookFailure {
                message: if detail.is_empty() {
                    format!("exited with status {code}")
                } else {
                    format!("exited with status {code}: {detail}")
                },
                fail_closed: false,
            })
        }
        None => Err(HookFailure {
            message: "terminated by signal".to_string(),
            fail_closed: false,
        }),
    }
}

fn decode_hook_output(bytes: &[u8], truncated: bool) -> String {
    let mut text = clean_hook_text(&String::from_utf8_lossy(bytes))
        .trim()
        .to_string();
    if truncated {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(HOOK_OUTPUT_TRUNCATION_MARKER);
    }
    text
}

fn entry_applies(entry: &HookEntry, event: HookEvent, target: &str) -> bool {
    if entry.event != event {
        return false;
    }
    match event {
        HookEvent::PreToolUse | HookEvent::PostToolUse | HookEvent::PermissionDecision => {
            matcher_matches(&entry.matcher, target)
        }
        HookEvent::SessionStart | HookEvent::UserPromptSubmit | HookEvent::AgentStop => true,
    }
}

fn parse_success(event: HookEvent, stdout: &str, _stderr: &str) -> Result<HookReply, HookFailure> {
    if stdout.is_empty() {
        return Ok(HookReply {
            blocked: None,
            allowed: false,
            tool_result: None,
            args: None,
            context: None,
        });
    }
    let Ok(value) = serde_json::from_str::<Value>(stdout) else {
        if matches!(event, HookEvent::SessionStart | HookEvent::UserPromptSubmit) {
            return Ok(HookReply {
                blocked: None,
                allowed: false,
                tool_result: None,
                args: None,
                context: Some(stdout.to_string()),
            });
        }
        return Ok(HookReply {
            blocked: None,
            allowed: false,
            tool_result: None,
            args: None,
            context: None,
        });
    };
    let Some(object) = value.as_object() else {
        return Ok(HookReply {
            blocked: None,
            allowed: false,
            tool_result: None,
            args: None,
            context: None,
        });
    };
    let mut reply = HookReply::default();
    if let Some(decision) = object.get("decision").and_then(Value::as_str) {
        match decision.trim().to_ascii_lowercase().as_str() {
            "allow" | "pass" => reply.allowed = true,
            "" => {}
            "deny" | "block" => {
                let reason = object
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("denied by hook")
                    .to_string();
                reply.blocked = Some(reason);
            }
            _ => {}
        }
    }
    reply.tool_result = object
        .get("tool_result")
        .or_else(|| object.get("result"))
        .and_then(Value::as_str)
        .map(str::to_string);
    reply.args = object
        .get("args")
        .or_else(|| object.get("modified_args"))
        .cloned();
    reply.context = object
        .get("context")
        .or_else(|| object.get("additional_context"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok(reply)
}

fn clean_hook_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '\n' | '\t' => out.push(ch),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

async fn read_capped<R: AsyncRead + Unpin>(reader: Option<R>, max_bytes: usize) -> (Vec<u8>, bool) {
    let Some(mut reader) = reader else {
        return (Vec::new(), false);
    };
    let mut kept = Vec::new();
    let mut truncated = false;
    let mut buffer = [0u8; 4096];
    loop {
        match reader.read(&mut buffer).await {
            Ok(0) => break,
            Ok(read) => {
                if kept.len() < max_bytes {
                    let take = read.min(max_bytes - kept.len());
                    kept.extend_from_slice(&buffer[..take]);
                    if take < read {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (kept, truncated)
}

pub fn matcher_matches(pattern: &str, target: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() || pattern == "*" {
        return true;
    }
    let pattern: Vec<char> = pattern.chars().collect();
    let target: Vec<char> = target.chars().collect();
    let mut reachable = vec![false; target.len() + 1];
    reachable[0] = true;
    for token in pattern {
        let mut next = vec![false; target.len() + 1];
        match token {
            '*' => {
                let mut seen = false;
                for index in 0..=target.len() {
                    if reachable[index] {
                        seen = true;
                    }
                    next[index] = seen;
                }
            }
            '?' => {
                for index in 1..=target.len() {
                    if reachable[index - 1] {
                        next[index] = true;
                    }
                }
            }
            literal => {
                for index in 1..=target.len() {
                    if reachable[index - 1] && target[index - 1] == literal {
                        next[index] = true;
                    }
                }
            }
        }
        reachable = next;
    }
    reachable[target.len()]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("tipple-hooks-{label}-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn entry(event: HookEvent, matcher: &str, command: &str, timeout: u64) -> HookEntry {
        HookEntry {
            event,
            matcher: matcher.to_string(),
            command: command.to_string(),
            timeout,
        }
    }

    fn sandbox(dir: &TempDir) -> Sandbox {
        Sandbox::new(&dir.path)
    }

    #[test]
    fn matcher_matches_supports_wildcards_and_literals() {
        assert!(matcher_matches("", "shell"));
        assert!(matcher_matches("   ", "shell"));
        assert!(matcher_matches("*", "shell"));
        assert!(matcher_matches("*", ""));
        assert!(matcher_matches("shell", "shell"));
        assert!(!matcher_matches("shell", "Shell"));
        assert!(matcher_matches("sh*", "shell"));
        assert!(!matcher_matches("sh*", "ba"));
        assert!(matcher_matches("*ell", "shell"));
        assert!(matcher_matches("*sh*", "bash tool"));
        assert!(matcher_matches("s?ell", "shell"));
        assert!(!matcher_matches("s?ell", "sell"));
        assert!(matcher_matches("**", "anything"));
        assert!(matcher_matches("write_file", "write_file"));
        assert!(!matcher_matches("write_file", "write"));
        assert!(matcher_matches(" * ", "shell"));
    }

    #[test]
    fn parse_success_reads_decisions_args_and_context() {
        let empty = parse_success(HookEvent::PreToolUse, "", "").unwrap();
        assert!(empty.blocked.is_none());
        assert!(empty.args.is_none());
        assert!(empty.context.is_none());

        let plain = parse_success(HookEvent::SessionStart, "remember the plan", "").unwrap();
        assert_eq!(plain.context.as_deref(), Some("remember the plan"));
        let plain_ignored = parse_success(HookEvent::PreToolUse, "remember the plan", "").unwrap();
        assert!(plain_ignored.context.is_none());
        let prompt = parse_success(HookEvent::UserPromptSubmit, "be brief", "").unwrap();
        assert_eq!(prompt.context.as_deref(), Some("be brief"));

        let non_object = parse_success(HookEvent::PreToolUse, "[1,2]", "").unwrap();
        assert!(non_object.context.is_none());
        let string_value = parse_success(HookEvent::PreToolUse, "\"text\"", "").unwrap();
        assert!(string_value.context.is_none());

        let denied = parse_success(
            HookEvent::PreToolUse,
            r#"{"decision":"deny","reason":"nope"}"#,
            "",
        )
        .unwrap();
        assert_eq!(denied.blocked.as_deref(), Some("nope"));
        let blocked_default =
            parse_success(HookEvent::PreToolUse, r#"{"decision":" BLOCK "}"#, "").unwrap();
        assert_eq!(blocked_default.blocked.as_deref(), Some("denied by hook"));
        let allowed = parse_success(
            HookEvent::PreToolUse,
            r#"{"decision":"allow","args":{"path":"a.txt"},"tool_result":"redacted","context":"checked"}"#,
            "",
        )
        .unwrap();
        assert!(allowed.blocked.is_none());
        assert!(allowed.allowed);
        assert_eq!(allowed.args, Some(json!({"path": "a.txt"})));
        assert_eq!(allowed.tool_result.as_deref(), Some("redacted"));
        assert_eq!(allowed.context.as_deref(), Some("checked"));
        let aliases = parse_success(
            HookEvent::PreToolUse,
            r#"{"modified_args":{"path":"b.txt"},"additional_context":"also"}"#,
            "",
        )
        .unwrap();
        assert_eq!(aliases.args, Some(json!({"path": "b.txt"})));
        assert_eq!(aliases.context.as_deref(), Some("also"));
        let unknown = parse_success(HookEvent::PreToolUse, r#"{"decision":"later"}"#, "").unwrap();
        assert!(unknown.blocked.is_none());
    }

    #[test]
    fn engine_lists_and_filters_entries() {
        let entries = vec![
            entry(HookEvent::PreToolUse, "write*", "true", 500),
            entry(HookEvent::PostToolUse, "", "true", 500),
        ];
        let engine = HookEngine::new(entries.clone());
        assert_eq!(engine.entries(), entries.as_slice());
        assert_eq!(engine.list(), entries);
        assert!(!engine.is_empty());
        assert_eq!(
            engine.matching(HookEvent::PreToolUse, "write_file").len(),
            1
        );
        assert!(engine.matching(HookEvent::PreToolUse, "read").is_empty());
        assert_eq!(engine.matching(HookEvent::PostToolUse, "anything").len(), 1);
        assert!(engine.matching(HookEvent::AgentStop, "anything").is_empty());
        let from_config = HookEngine::from_config(&HooksConfig {
            entries: entries.clone(),
        });
        assert_eq!(from_config.list(), entries);
        assert!(HookEngine::from_config(&HooksConfig::default()).is_empty());
    }

    #[tokio::test]
    async fn pre_tool_use_hooks_receive_payload_env_and_block_on_deny() {
        let dir = TempDir::new("payload");
        let sandbox = sandbox(&dir);
        let engine = HookEngine::new(vec![entry(
            HookEvent::PreToolUse,
            "shell",
            r#"payload=$(cat); case "$payload" in *'"event":"pre_tool_use"'*) ;; *) echo '{"decision":"deny","reason":"payload missing event"}'; exit 0;; esac; case "$payload" in *'"session_id":"sess-1"'*) ;; *) echo '{"decision":"deny","reason":"payload missing session"}'; exit 0;; esac; if [ "$TIPPLETREE_HOOK_EVENT" != "pre_tool_use" ] || [ "$TIPPLETREE_HOOK_TOOL_NAME" != "shell" ] || [ "$TIPPLETREE_HOOK_SESSION_ID" != "sess-1" ] || [ "$TIPPLE_HOOK_TOOL_NAME" != "shell" ]; then echo '{"decision":"deny","reason":"env missing"}'; exit 0; fi; echo '{"decision":"allow","context":"hook saw shell"}'"#,
            5_000,
        )]);
        let outcome = engine
            .run(
                HookEvent::PreToolUse,
                Some("sess-1"),
                "shell",
                json!({"tool_name": "shell", "tool_args": {"command": "ls"}}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.is_none(), "denied: {:?}", outcome.denied);
        assert_eq!(outcome.context, vec!["hook saw shell".to_string()]);
        assert_eq!(outcome.reports.len(), 1);
        assert_eq!(outcome.reports[0].status, HookStatus::Pass);
        assert!(outcome.reports[0].command.starts_with("payload=$(cat)"));
    }

    #[tokio::test]
    async fn deny_decisions_block_tool_events_and_warn_on_lifecycle_events() {
        let dir = TempDir::new("deny");
        let sandbox = sandbox(&dir);
        let blocking = HookEngine::new(vec![entry(
            HookEvent::PermissionDecision,
            "shell",
            r#"echo '{"decision":"deny","reason":"not today"}'"#,
            5_000,
        )]);
        let outcome = blocking
            .run(
                HookEvent::PermissionDecision,
                None,
                "shell",
                json!({"tool_name": "shell"}),
                &sandbox,
            )
            .await;
        assert_eq!(outcome.denied.as_deref(), Some("not today"));
        assert_eq!(outcome.reports[0].status, HookStatus::Blocked);
        assert_eq!(outcome.reports[0].message.as_deref(), Some("not today"));

        let lifecycle = HookEngine::new(vec![entry(
            HookEvent::AgentStop,
            "*",
            r#"echo '{"decision":"block","reason":"tests not run"}'"#,
            5_000,
        )]);
        let outcome = lifecycle
            .run(
                HookEvent::AgentStop,
                None,
                "agent",
                json!({"summary": "done"}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.is_none());
        assert_eq!(outcome.reports[0].status, HookStatus::Blocked);
        assert_eq!(outcome.warnings.len(), 1);
        assert!(outcome.warnings[0].contains("tests not run"));
        assert!(outcome
            .context
            .iter()
            .any(|line| line.contains("Hook blocked agent_stop")));
    }

    #[tokio::test]
    async fn exit_code_two_blocks_with_stderr_stdout_or_default_reason() {
        let dir = TempDir::new("exit2");
        let sandbox = sandbox(&dir);
        let cases = [
            ("echo danger >&2; exit 2", "danger"),
            ("echo stdout reason; exit 2", "stdout reason"),
            ("exit 2", "blocked by hook"),
        ];
        for (command, expected) in cases {
            let engine = HookEngine::new(vec![entry(HookEvent::PreToolUse, "", command, 5_000)]);
            let outcome = engine
                .run(
                    HookEvent::PreToolUse,
                    None,
                    "shell",
                    json!({"tool_name": "shell"}),
                    &sandbox,
                )
                .await;
            assert_eq!(outcome.denied.as_deref(), Some(expected), "for {command}");
        }
    }

    #[tokio::test]
    async fn failing_hooks_warn_while_empty_commands_fail_closed() {
        let dir = TempDir::new("failing");
        let sandbox = sandbox(&dir);
        let failing = HookEngine::new(vec![entry(
            HookEvent::PreToolUse,
            "",
            "echo boom >&2; exit 1",
            5_000,
        )]);
        let outcome = failing
            .run(
                HookEvent::PreToolUse,
                None,
                "shell",
                json!({"tool_name": "shell"}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.is_none());
        assert_eq!(outcome.warnings.len(), 1);
        assert!(outcome.warnings[0].contains("hook for pre_tool_use"));
        assert!(outcome.warnings[0].contains("exited with status 1: boom"));
        assert_eq!(outcome.reports[0].status, HookStatus::Warning);

        let warned = HookEngine::new(vec![entry(
            HookEvent::PostToolUse,
            "",
            "echo boom >&2; exit 1",
            5_000,
        )]);
        let outcome = warned
            .run(
                HookEvent::PostToolUse,
                None,
                "shell",
                json!({"tool_name": "shell"}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.is_none());
        assert_eq!(outcome.reports[0].status, HookStatus::Warning);
        assert_eq!(outcome.warnings.len(), 1);

        let empty = HookEngine::new(vec![entry(HookEvent::PreToolUse, "", "   ", 5_000)]);
        let outcome = empty
            .run(
                HookEvent::PreToolUse,
                None,
                "shell",
                json!({"tool_name": "shell"}),
                &sandbox,
            )
            .await;
        let denied = outcome.denied.unwrap_or_default();
        assert!(denied.contains("empty command"), "{denied}");
        assert_eq!(outcome.reports[0].status, HookStatus::Error);
    }

    #[tokio::test]
    async fn hooks_skip_other_events_and_propagate_modified_args() {
        let dir = TempDir::new("args");
        let sandbox = sandbox(&dir);
        let other = HookEngine::new(vec![entry(
            HookEvent::PostToolUse,
            "*",
            r#"echo '{"decision":"deny","reason":"wrong event"}'"#,
            5_000,
        )]);
        let outcome = other
            .run(
                HookEvent::PreToolUse,
                None,
                "write",
                json!({"tool_name": "write"}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.is_none());
        assert!(outcome.reports.is_empty());

        let engine = HookEngine::new(vec![
            entry(
                HookEvent::PreToolUse,
                "write",
                r#"echo '{"args":{"path":"safe.txt"}}'"#,
                5_000,
            ),
            entry(
                HookEvent::PreToolUse,
                "write",
                r#"payload=$(cat); case "$payload" in *'"path":"safe.txt"'*) echo '{"context":"saw rewrite"}' ;; *) echo '{"decision":"deny","reason":"args not propagated"}' ;; esac"#,
                5_000,
            ),
        ]);
        let outcome = engine
            .run(
                HookEvent::PreToolUse,
                None,
                "write",
                json!({"tool_name": "write", "tool_args": {"path": "../evil"}}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.is_none());
        assert_eq!(outcome.args, Some(json!({"path": "safe.txt"})));
        assert_eq!(outcome.context, vec!["saw rewrite".to_string()]);
        assert_eq!(outcome.reports.len(), 2);
    }

    #[tokio::test]
    async fn slow_hooks_time_out_and_block_tool_events() {
        let dir = TempDir::new("timeout");
        let sandbox = sandbox(&dir);
        let engine = HookEngine::new(vec![entry(HookEvent::PreToolUse, "", "sleep 5", 50)]);
        let outcome = engine
            .run(
                HookEvent::PreToolUse,
                None,
                "shell",
                json!({"tool_name": "shell"}),
                &sandbox,
            )
            .await;
        let denied = outcome.denied.unwrap_or_default();
        assert!(denied.contains("timed out after 50 ms"), "{denied}");
        assert_eq!(outcome.reports[0].status, HookStatus::Error);

        let slow_lifecycle = HookEngine::new(vec![entry(HookEvent::AgentStop, "", "sleep 5", 50)]);
        let outcome = slow_lifecycle
            .run(
                HookEvent::AgentStop,
                None,
                "agent",
                json!({"summary": "done"}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.is_none());
        assert_eq!(outcome.reports[0].status, HookStatus::Warning);
        assert_eq!(outcome.warnings.len(), 1);
    }

    #[tokio::test]
    async fn timed_out_hook_child_is_reaped() {
        let dir = TempDir::new("timeout-reap");
        let sandbox = sandbox(&dir);
        let pid_file = dir.path.join("shell.pid");
        let command = format!("echo $$ > '{}'; sleep 5", pid_file.display());
        let engine = HookEngine::new(vec![entry(HookEvent::PreToolUse, "", &command, 100)]);
        let outcome = engine
            .run(
                HookEvent::PreToolUse,
                None,
                "shell",
                json!({"tool_name": "shell"}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.unwrap_or_default().contains("timed out"));
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .expect("pid file")
            .trim()
            .parse()
            .expect("pid");
        #[cfg(target_os = "linux")]
        assert!(
            !std::path::Path::new(&format!("/proc/{pid}")).exists(),
            "timed out hook child {pid} was not reaped"
        );
        #[cfg(not(target_os = "linux"))]
        let _ = pid;
    }

    #[tokio::test]
    async fn lifecycle_events_ignore_tool_matchers() {
        let dir = TempDir::new("lifecycle-matcher");
        let sandbox = sandbox(&dir);
        let engine = HookEngine::new(vec![entry(
            HookEvent::SessionStart,
            "shell",
            "printf 'lifecycle context'",
            5_000,
        )]);
        assert_eq!(
            engine
                .matching(HookEvent::SessionStart, "session_start")
                .len(),
            1
        );
        let outcome = engine
            .run(
                HookEvent::SessionStart,
                None,
                HookEvent::SessionStart.as_str(),
                json!({"recent_context": []}),
                &sandbox,
            )
            .await;
        assert_eq!(outcome.context, vec!["lifecycle context".to_string()]);
        assert_eq!(outcome.reports.len(), 1);
    }

    #[tokio::test]
    async fn oversized_hook_output_is_capped_with_a_marker() {
        let dir = TempDir::new("output-cap");
        let sandbox = sandbox(&dir);
        let engine = HookEngine::new(vec![entry(
            HookEvent::SessionStart,
            "",
            "printf 'a%.0s' {1..70000}",
            5_000,
        )]);
        let outcome = engine
            .run(
                HookEvent::SessionStart,
                None,
                HookEvent::SessionStart.as_str(),
                json!({"recent_context": []}),
                &sandbox,
            )
            .await;
        let context = outcome.context.join("\n");
        assert!(context.ends_with(HOOK_OUTPUT_TRUNCATION_MARKER));
        assert!(context.len() < MAX_HOOK_OUTPUT_BYTES + 200);

        let engine = HookEngine::new(vec![entry(
            HookEvent::PreToolUse,
            "",
            "printf 'e%.0s' {1..70000} >&2; exit 2",
            5_000,
        )]);
        let outcome = engine
            .run(
                HookEvent::PreToolUse,
                None,
                "shell",
                json!({"tool_name": "shell"}),
                &sandbox,
            )
            .await;
        let denied = outcome.denied.unwrap_or_default();
        assert!(denied.ends_with(HOOK_OUTPUT_TRUNCATION_MARKER));
        assert!(denied.len() < MAX_HOOK_OUTPUT_BYTES + 200);
    }

    #[tokio::test]
    async fn session_start_plain_output_lands_in_context() {
        let dir = TempDir::new("session-start");
        let sandbox = sandbox(&dir);
        let engine = HookEngine::new(vec![entry(
            HookEvent::SessionStart,
            "",
            "echo remember the conventions",
            5_000,
        )]);
        let outcome = engine
            .run(
                HookEvent::SessionStart,
                Some("sess-2"),
                "session",
                json!({"foo": "bar"}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.is_none());
        assert_eq!(
            outcome.context,
            vec!["remember the conventions".to_string()]
        );
        assert_eq!(outcome.reports[0].status, HookStatus::Pass);
        assert_eq!(outcome.reports[0].event, HookEvent::SessionStart);
    }

    #[tokio::test]
    async fn hook_output_has_terminal_control_sequences_stripped() {
        let dir = TempDir::new("control-strip");
        let sandbox = sandbox(&dir);
        let engine = HookEngine::new(vec![entry(
            HookEvent::PreToolUse,
            "",
            "printf '\\033[2J\\033[Hblocked clear\\033]0;title\\007' >&2\nexit 2",
            5_000,
        )]);
        let outcome = engine
            .run(
                HookEvent::PreToolUse,
                None,
                "write",
                json!({"tool_name": "write"}),
                &sandbox,
            )
            .await;
        let reason = outcome.denied.expect("denied");
        assert_eq!(reason, "blocked clear");
        assert!(!outcome.reports[0]
            .message
            .clone()
            .unwrap_or_default()
            .contains('\u{1b}'));

        let noisy = HookEngine::new(vec![entry(
            HookEvent::SessionStart,
            "",
            "printf 'kept \\033[31mred\\033[0m text\\n'",
            5_000,
        )]);
        let outcome = noisy
            .run(
                HookEvent::SessionStart,
                None,
                HookEvent::SessionStart.as_str(),
                json!({"recent_context": []}),
                &sandbox,
            )
            .await;
        assert_eq!(outcome.context, vec!["kept red text".to_string()]);
    }

    #[tokio::test]
    async fn hook_cwd_defaults_to_the_sandbox_workspace() {
        let dir = TempDir::new("cwd");
        let sandbox = sandbox(&dir);
        let engine = HookEngine::new(vec![entry(
            HookEvent::PreToolUse,
            "",
            r#"payload=$(cat); expected=$(printf '%s' "$TIPPLETREE_HOOK_CWD"); case "$payload" in *"$expected"*) echo '{"context":"cwd reported"}' ;; *) echo '{"decision":"deny","reason":"cwd missing"}' ;; esac"#,
            5_000,
        )]);
        let outcome = engine
            .run(
                HookEvent::PreToolUse,
                None,
                "shell",
                json!({"tool_name": "shell"}),
                &sandbox,
            )
            .await;
        assert!(outcome.denied.is_none(), "denied: {:?}", outcome.denied);
        assert_eq!(outcome.context, vec!["cwd reported".to_string()]);
    }
}
