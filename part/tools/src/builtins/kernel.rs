use std::collections::BTreeMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};
use tokio::sync::Mutex;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, read_line_bounded, truncate_output, BoundedLine};

const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 600_000;
const MAX_OUTPUT_CHARS: usize = 20_000;
const MAX_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

const PYTHON_RUNNER: &str = r#"import ast, contextlib, io, json, sys

namespace = {"__name__": "__main__"}
for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    try:
        request = json.loads(line)
    except Exception:
        break
    if request.get("action") == "exit":
        break
    code = request.get("code", "")
    stdout = io.StringIO()
    stderr = io.StringIO()
    result = {"stdout": "", "stderr": "", "value": None, "error": None}
    try:
        tree = ast.parse(code, filename="<kernel>", mode="exec")
        last_expr = None
        if tree.body and isinstance(tree.body[-1], ast.Expr):
            last_expr = ast.Expression(body=tree.body.pop().value)
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            if tree.body:
                exec(compile(tree, "<kernel>", "exec"), namespace)
            if last_expr is not None:
                value = eval(compile(last_expr, "<kernel>", "eval"), namespace)
                if value is not None:
                    result["value"] = repr(value)
    except BaseException:
        exc = sys.exc_info()[1]
        result["error"] = "%s: %s" % (type(exc).__name__ if exc is not None else "Error", exc)
    result["stdout"] = stdout.getvalue()
    result["stderr"] = stderr.getvalue()
    sys.stdout.write(json.dumps(result) + "\n")
    sys.stdout.flush()
"#;

const NODE_RUNNER: &str = r#"const readline = require("node:readline");
const util = require("node:util");
const vm = require("node:vm");
const rl = readline.createInterface({ input: process.stdin, terminal: false });
const context = vm.createContext({});
rl.on("line", (line) => {
  if (!line.trim()) return;
  let request;
  try {
    request = JSON.parse(line);
  } catch (error) {
    process.exit(0);
  }
  if (request.action === "exit") process.exit(0);
  const outChunks = [];
  const errChunks = [];
  context.console = {
    log: (...args) => outChunks.push(args.map((item) => (typeof item === "string" ? item : util.inspect(item))).join(" ") + "\n"),
    info: (...args) => outChunks.push(args.map((item) => (typeof item === "string" ? item : util.inspect(item))).join(" ") + "\n"),
    error: (...args) => errChunks.push(args.map((item) => (typeof item === "string" ? item : util.inspect(item))).join(" ") + "\n"),
    warn: (...args) => errChunks.push(args.map((item) => (typeof item === "string" ? item : util.inspect(item))).join(" ") + "\n"),
  };
  const result = { stdout: "", stderr: "", value: null, error: null };
  try {
    const value = vm.runInContext(request.code, context, { filename: "<kernel>" });
    if (value !== undefined) result.value = util.inspect(value);
  } catch (error) {
    const name = error && error.name ? error.name : "Error";
    const message = error && error.message ? error.message : String(error);
    result.error = name + ": " + message;
  }
  result.stdout = outChunks.join("");
  result.stderr = errChunks.join("");
  process.stdout.write(JSON.stringify(result) + "\n");
});
"#;

const RUBY_RUNNER: &str = r##"require "json"
require "stringio"

STDIN.each_line do |line|
  line = line.strip
  next if line.empty?
  begin
    request = JSON.parse(line)
  rescue StandardError
    break
  end
  break if request["action"] == "exit"
  stdout = StringIO.new
  stderr = StringIO.new
  result = {"stdout" => "", "stderr" => "", "value" => nil, "error" => nil}
  saved_out = $stdout
  saved_err = $stderr
  begin
    $stdout = stdout
    $stderr = stderr
    value = TOPLEVEL_BINDING.eval(request["code"].to_s)
    result["value"] = value.inspect unless value.nil?
  rescue Exception => error
    result["error"] = "#{error.class}: #{error.message}"
  ensure
    $stdout = saved_out
    $stderr = saved_err
  end
  result["stdout"] = stdout.string
  result["stderr"] = stderr.string
  STDOUT.puts(JSON.generate(result))
  STDOUT.flush
end
"##;

type SessionHandle = Arc<Mutex<KernelSession>>;

#[derive(Clone)]
struct KernelEntry {
    language: Interpreter,
    session: SessionHandle,
}

pub struct KernelTool {
    sessions: Arc<Mutex<BTreeMap<String, KernelEntry>>>,
}

impl KernelTool {
    pub fn new() -> Self {
        Self {
            sessions: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }
}

impl Default for KernelTool {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Interpreter {
    Python,
    Node,
    Ruby,
}

impl Interpreter {
    fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "python" | "python3" | "py" => Some(Self::Python),
            "node" | "nodejs" | "javascript" | "js" => Some(Self::Node),
            "ruby" | "rb" => Some(Self::Ruby),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Python => "python",
            Self::Node => "node",
            Self::Ruby => "ruby",
        }
    }

    fn binary(self) -> &'static str {
        match self {
            Self::Python => "python3",
            Self::Node => "node",
            Self::Ruby => "ruby",
        }
    }

    fn args(self) -> Vec<&'static str> {
        match self {
            Self::Python => vec!["-u", "-c", PYTHON_RUNNER],
            Self::Node => vec!["-e", NODE_RUNNER],
            Self::Ruby => vec!["-e", RUBY_RUNNER],
        }
    }
}

struct KernelSession {
    language: Interpreter,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl KernelSession {
    async fn spawn(
        interpreter: Interpreter,
        cwd: &Path,
        ctx: &ToolContext,
    ) -> Result<Self, String> {
        let mut command = tokio::process::Command::new(interpreter.binary());
        command
            .args(interpreter.args())
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        if let Some(sandbox) = &ctx.sandbox {
            command.env_clear();
            for (key, value) in sandbox.scrubbed_env() {
                command.env(key, value);
            }
        }
        let mut child = command.spawn().map_err(|err| {
            format!(
                "{} is not installed or not available on PATH: {err}",
                interpreter.binary()
            )
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("{} stdin unavailable", interpreter.binary()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("{} stdout unavailable", interpreter.binary()))?;
        Ok(Self {
            language: interpreter,
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    async fn run(&mut self, code: &str, timeout_ms: u64) -> Result<Value, (bool, String)> {
        let request = json!({"code": code}).to_string();
        self.stdin
            .write_all(format!("{request}\n").as_bytes())
            .await
            .map_err(|err| (false, err.to_string()))?;
        self.stdin
            .flush()
            .await
            .map_err(|err| (false, err.to_string()))?;
        let line = tokio::time::timeout(
            Duration::from_millis(timeout_ms),
            read_line_bounded(&mut self.stdout, MAX_RESPONSE_BYTES),
        )
        .await
        .map_err(|_| (true, format!("timed out after {timeout_ms} ms")))?
        .map_err(|err| (false, err.to_string()))?;
        let line = match line {
            BoundedLine::Line(line) => line,
            BoundedLine::Skipped => {
                return Err((false, "kernel response exceeds size limit".to_string()))
            }
            BoundedLine::Eof => return Err((false, "kernel process exited".to_string())),
        };
        serde_json::from_str(line.trim())
            .map_err(|err| (false, format!("invalid kernel response: {err}")))
    }

    async fn shutdown(&mut self) {
        let _ = self.stdin.shutdown().await;
        let _ = self.child.kill().await;
    }

    fn status(&mut self) -> String {
        match self.child.try_wait() {
            Ok(None) => match self.child.id() {
                Some(pid) => format!("running (pid {pid})"),
                None => "running".to_string(),
            },
            Ok(Some(status)) => format!("exited ({status})"),
            Err(err) => format!("unknown ({err})"),
        }
    }
}

async fn stop_session(session: SessionHandle) {
    let mut guard = session.lock().await;
    guard.shutdown().await;
}

fn render_result(value: &Value) -> (String, bool) {
    let stdout = value.get("stdout").and_then(Value::as_str).unwrap_or("");
    let stderr = value.get("stderr").and_then(Value::as_str).unwrap_or("");
    let result_value = value
        .get("value")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    let error = value
        .get("error")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty());
    if let Some(error) = error {
        let mut content = format!("error: {error}");
        if !stdout.trim().is_empty() {
            content.push_str(&format!("\nstdout:\n{}", stdout.trim_end()));
        }
        if !stderr.trim().is_empty() {
            content.push_str(&format!("\nstderr:\n{}", stderr.trim_end()));
        }
        return (content, true);
    }
    let mut lines = Vec::new();
    if !stdout.trim().is_empty() {
        lines.push(stdout.trim_end().to_string());
    }
    if !stderr.trim().is_empty() {
        lines.push(format!("stderr:\n{}", stderr.trim_end()));
    }
    if let Some(result_value) = result_value {
        lines.push(format!("=> {result_value}"));
    }
    if lines.is_empty() {
        lines.push("(no output)".to_string());
    }
    (lines.join("\n"), false)
}

#[async_trait::async_trait]
impl Tool for KernelTool {
    fn name(&self) -> &str {
        "kernel"
    }

    fn description(&self) -> &str {
        "Run snippets in long-lived python, node, or ruby interpreter sessions so variables and imports persist across calls, with timeouts, restart, and clean close"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["run", "restart", "list", "close"],
                    "description": "Operation to perform (default run)"
                },
                "language": {
                    "type": "string",
                    "enum": ["python", "node", "ruby"],
                    "description": "Interpreter for the session (default python)"
                },
                "session": {
                    "type": "string",
                    "description": "Session name (defaults to the language name)"
                },
                "code": {"type": "string", "description": "Snippet to execute for action=run"},
                "timeout_ms": {
                    "type": "integer",
                    "description": "Execution timeout in milliseconds (default 30000, max 600000)"
                }
            }
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input.get("action").and_then(Value::as_str).unwrap_or("run");
        let language_name = input
            .get("language")
            .and_then(Value::as_str)
            .unwrap_or("python");
        let session_input = input.get("session").and_then(Value::as_str);
        let timeout_ms = input
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .min(MAX_TIMEOUT_MS);
        match action {
            "list" => {
                let entries: Vec<(String, KernelEntry)> = {
                    let guard = self.sessions.lock().await;
                    if guard.is_empty() {
                        return Ok(ToolOutput {
                            is_error: false,
                            display: ToolDisplay::new(ToolKind::Other, "kernel list")
                                .with_preview("no kernel sessions"),
                            content: "no kernel sessions".to_string(),
                            images: Vec::new(),
                            usage: None,
                            cost_usd: None,
                        });
                    }
                    guard
                        .iter()
                        .map(|(name, entry)| (name.clone(), entry.clone()))
                        .collect()
                };
                let mut lines = Vec::new();
                for (name, entry) in entries {
                    let status = match entry.session.try_lock() {
                        Ok(mut session) => session.status(),
                        Err(_) => "running (busy)".to_string(),
                    };
                    lines.push(format!("{name}  {}  {status}", entry.language.name()));
                }
                let content = lines.join("\n");
                Ok(ToolOutput {
                    is_error: false,
                    display: ToolDisplay::new(ToolKind::Other, "kernel list")
                        .with_preview(first_lines(&content, 6)),
                    content,
                    images: Vec::new(),
                    usage: None,
                    cost_usd: None,
                })
            }
            "close" => {
                let removed: Vec<(String, KernelEntry)> = {
                    let mut guard = self.sessions.lock().await;
                    match session_input {
                        Some(name) => guard
                            .remove(name)
                            .map(|entry| (name.to_string(), entry))
                            .into_iter()
                            .collect(),
                        None => std::mem::take(&mut *guard).into_iter().collect(),
                    }
                };
                if let Some(name) = session_input {
                    if removed.is_empty() {
                        return Ok(ToolOutput::error(
                            ToolKind::Other,
                            "kernel close",
                            format!("no kernel session named {name}"),
                        ));
                    }
                    for (_, entry) in removed {
                        stop_session(entry.session).await;
                    }
                    let content = format!("closed session: {name}");
                    return Ok(ToolOutput {
                        is_error: false,
                        display: ToolDisplay::new(ToolKind::Other, "kernel close")
                            .with_preview(content.clone()),
                        content,
                        images: Vec::new(),
                        usage: None,
                        cost_usd: None,
                    });
                }
                let count = removed.len();
                for (_, entry) in removed {
                    stop_session(entry.session).await;
                }
                let content = format!("closed {count} session(s)");
                Ok(ToolOutput {
                    is_error: false,
                    display: ToolDisplay::new(ToolKind::Other, "kernel close")
                        .with_preview(content.clone()),
                    content,
                    images: Vec::new(),
                    usage: None,
                    cost_usd: None,
                })
            }
            "restart" => {
                let interpreter = Interpreter::parse(language_name).ok_or_else(|| {
                    ToolError::InvalidArgs(format!(
                        "unsupported language: {language_name} (use python, node, or ruby)"
                    ))
                })?;
                let session_key = session_input
                    .map(str::to_string)
                    .unwrap_or_else(|| interpreter.name().to_string());
                let existing = {
                    let mut guard = self.sessions.lock().await;
                    guard.remove(&session_key)
                };
                if let Some(existing) = existing {
                    stop_session(existing.session).await;
                }
                match KernelSession::spawn(interpreter, &ctx.cwd, ctx).await {
                    Ok(session) => {
                        self.sessions.lock().await.insert(
                            session_key.clone(),
                            KernelEntry {
                                language: interpreter,
                                session: Arc::new(Mutex::new(session)),
                            },
                        );
                        let content =
                            format!("restarted session: {session_key} ({})", interpreter.name());
                        Ok(ToolOutput {
                            is_error: false,
                            display: ToolDisplay::new(ToolKind::Other, "kernel restart")
                                .with_preview(content.clone()),
                            content,
                            images: Vec::new(),
                            usage: None,
                            cost_usd: None,
                        })
                    }
                    Err(message) => Ok(ToolOutput::error(
                        ToolKind::Other,
                        "kernel restart",
                        message,
                    )),
                }
            }
            "run" => {
                let code = input
                    .get("code")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArgs("missing code".to_string()))?;
                let interpreter = Interpreter::parse(language_name).ok_or_else(|| {
                    ToolError::InvalidArgs(format!(
                        "unsupported language: {language_name} (use python, node, or ruby)"
                    ))
                })?;
                let session_key = session_input
                    .map(str::to_string)
                    .unwrap_or_else(|| interpreter.name().to_string());
                let handle = {
                    let mut guard = self.sessions.lock().await;
                    if let Some(existing) = guard.get(&session_key) {
                        if existing.language != interpreter {
                            return Err(ToolError::InvalidArgs(format!(
                                "session {session_key} runs {}, not {}",
                                existing.language.name(),
                                interpreter.name()
                            )));
                        }
                        existing.session.clone()
                    } else {
                        match KernelSession::spawn(interpreter, &ctx.cwd, ctx).await {
                            Ok(session) => {
                                let handle = Arc::new(Mutex::new(session));
                                guard.insert(
                                    session_key.clone(),
                                    KernelEntry {
                                        language: interpreter,
                                        session: handle.clone(),
                                    },
                                );
                                handle
                            }
                            Err(message) => {
                                return Ok(ToolOutput::error(
                                    ToolKind::Other,
                                    format!("kernel {session_key}"),
                                    message,
                                ));
                            }
                        }
                    }
                };
                let outcome = {
                    let mut session = handle.lock().await;
                    session.run(code, timeout_ms).await
                };
                match outcome {
                    Ok(value) => {
                        let (content, failed) = render_result(&value);
                        let content = truncate_output(&content, MAX_OUTPUT_CHARS);
                        Ok(ToolOutput {
                            is_error: failed,
                            display: ToolDisplay::new(
                                ToolKind::Other,
                                format!("kernel {session_key}"),
                            )
                            .with_preview(first_lines(&content, 8)),
                            content,
                            images: Vec::new(),
                            usage: None,
                            cost_usd: None,
                        })
                    }
                    Err((timed_out, message)) => {
                        let removed = {
                            let mut guard = self.sessions.lock().await;
                            guard.remove(&session_key)
                        };
                        if let Some(entry) = removed {
                            stop_session(entry.session).await;
                        }
                        Ok(ToolOutput::error(
                            ToolKind::Other,
                            format!("kernel {session_key}"),
                            format!("{message}; session {session_key} was stopped"),
                        ))
                    }
                }
            }
            other => Err(ToolError::InvalidArgs(format!(
                "unknown action: {other} (use run, restart, list, or close)"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-kernel-tool-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn parses_interpreter_names() {
        assert_eq!(Interpreter::parse("python"), Some(Interpreter::Python));
        assert_eq!(Interpreter::parse("PYTHON3"), Some(Interpreter::Python));
        assert_eq!(Interpreter::parse("node"), Some(Interpreter::Node));
        assert_eq!(Interpreter::parse("ruby"), Some(Interpreter::Ruby));
        assert_eq!(Interpreter::parse("cobol"), None);
    }

    #[tokio::test]
    async fn keeps_python_state_across_calls_and_restarts() {
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let root = temp_dir("python");
        let tool = KernelTool::new();
        let ctx = ToolContext::new(&root);
        let first = tool
            .execute(json!({"code": "x = 41\nprint('ready')"}), &ctx)
            .await
            .unwrap();
        assert!(!first.is_error, "{}", first.content);
        assert!(first.content.contains("ready"));
        let second = tool.execute(json!({"code": "x + 1"}), &ctx).await.unwrap();
        assert!(!second.is_error, "{}", second.content);
        assert!(second.content.contains("=> 42"));
        let failure = tool.execute(json!({"code": "1 / 0"}), &ctx).await.unwrap();
        assert!(failure.is_error);
        assert!(failure.content.contains("ZeroDivisionError"));
        let restarted = tool
            .execute(json!({"action": "restart"}), &ctx)
            .await
            .unwrap();
        assert!(!restarted.is_error, "{}", restarted.content);
        let after_restart = tool.execute(json!({"code": "x"}), &ctx).await.unwrap();
        assert!(after_restart.is_error);
        assert!(after_restart.content.contains("NameError"));
        let listed = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert!(listed.content.contains("python"));
        let closed = tool
            .execute(json!({"action": "close"}), &ctx)
            .await
            .unwrap();
        assert!(closed.content.contains("closed 1 session(s)"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn times_out_and_stops_the_stuck_session() {
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let root = temp_dir("timeout");
        let tool = KernelTool::new();
        let ctx = ToolContext::new(&root);
        let timed_out = tool
            .execute(
                json!({"code": "import time\ntime.sleep(5)", "timeout_ms": 150}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(timed_out.is_error);
        assert!(timed_out.content.contains("timed out after 150 ms"));
        assert!(timed_out.content.contains("session python was stopped"));
        let fresh = tool.execute(json!({"code": "2 + 2"}), &ctx).await.unwrap();
        assert!(!fresh.is_error, "{}", fresh.content);
        assert!(fresh.content.contains("=> 4"));
        let _ = tool
            .execute(json!({"action": "close"}), &ctx)
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn dead_session_is_stopped_and_respawned() {
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let root = temp_dir("dead");
        let tool = KernelTool::new();
        let ctx = ToolContext::new(&root);
        let crashed = tool
            .execute(json!({"code": "import os\nos._exit(1)"}), &ctx)
            .await
            .unwrap();
        assert!(crashed.is_error);
        assert!(crashed.content.contains("kernel process exited"));
        assert!(crashed.content.contains("session python was stopped"));
        let fresh = tool.execute(json!({"code": "3 * 3"}), &ctx).await.unwrap();
        assert!(!fresh.is_error, "{}", fresh.content);
        assert!(fresh.content.contains("=> 9"));
        let _ = tool
            .execute(json!({"action": "close"}), &ctx)
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn running_one_session_does_not_block_another() {
        if std::process::Command::new("python3")
            .arg("--version")
            .output()
            .is_err()
        {
            return;
        }
        let root = temp_dir("parallel-sessions");
        let tool = KernelTool::new();
        let ctx = ToolContext::new(&root);
        let slow = tool.execute(
            json!({"session": "slow", "code": "import time\ntime.sleep(1.5)", "timeout_ms": 5000}),
            &ctx,
        );
        let fast = tool.execute(json!({"session": "fast", "code": "6 * 7"}), &ctx);
        let started = std::time::Instant::now();
        let (_, fast_result) = tokio::join!(slow, async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let result = fast.await.unwrap();
            (started.elapsed(), result)
        });
        let (elapsed, output) = fast_result;
        assert!(!output.is_error, "{}", output.content);
        assert!(output.content.contains("=> 42"));
        assert!(
            elapsed < Duration::from_millis(1200),
            "second session waited {elapsed:?} for the first"
        );
        let _ = tool
            .execute(json!({"action": "close"}), &ctx)
            .await
            .unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_unknown_language_and_missing_code() {
        let root = temp_dir("errors");
        let tool = KernelTool::new();
        let ctx = ToolContext::new(&root);
        let unknown = tool
            .execute(json!({"language": "cobol", "code": "DISPLAY 1"}), &ctx)
            .await;
        assert!(unknown.is_err());
        let missing = tool.execute(json!({}), &ctx).await;
        assert!(missing.is_err());
        let closed = tool
            .execute(json!({"action": "close", "session": "nope"}), &ctx)
            .await
            .unwrap();
        assert!(closed.is_error);
        let _ = std::fs::remove_dir_all(&root);
    }
}
