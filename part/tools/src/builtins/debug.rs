use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use tipple_config::Permission;
use tokio::sync::Mutex;

use crate::dap::DebugManager;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn resolve_path(ctx: &ToolContext, path: &str) -> Result<PathBuf, ToolError> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.contains('\0') {
        return Err(ToolError::InvalidArgs("invalid file path".to_string()));
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute()
        || candidate.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(ToolError::InvalidArgs(
            "path must stay inside the workspace".to_string(),
        ));
    }
    let resolved = workspace_root(ctx).join(candidate);
    if let Some(sandbox) = &ctx.sandbox {
        sandbox
            .check_path(&resolved.to_string_lossy(), tipple_sandbox::PathMode::Read)
            .map_err(|err| ToolError::Denied(err.to_string()))?;
    }
    Ok(resolved)
}

fn preview_content(content: String) -> String {
    content
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(120)
        .collect()
}

fn json_output(result: Value, title: &str, preview: Option<String>) -> ToolOutput {
    let content = serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
    let preview = preview.unwrap_or_else(|| preview_content(content.clone()));
    ToolOutput::new(
        content,
        ToolDisplay::new(ToolKind::Other, title).with_preview(preview),
    )
}

fn debug_config() -> tipple_config::DebugConfig {
    tipple_config::load()
        .map(|config| config.tools.debug)
        .unwrap_or_default()
}

pub struct DebugLaunchTool {
    manager: Arc<Mutex<DebugManager>>,
}

impl DebugLaunchTool {
    pub fn new(manager: Arc<Mutex<DebugManager>>) -> Self {
        Self { manager }
    }
}

#[async_trait::async_trait]
impl Tool for DebugLaunchTool {
    fn name(&self) -> &str {
        "debug_launch"
    }

    fn description(&self) -> &str {
        "Launch a debug session (LLDB for Rust/C/C++, debugpy for Python, js-debug for Node) and return the session id"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "program": {"type": "string", "description": "Workspace-relative program or script to debug"},
                "args": {"type": "array", "items": {"type": "string"}, "description": "Program arguments"},
                "stop_on_entry": {"type": "boolean", "description": "Stop at the program entry point"},
                "adapter": {"type": "string", "description": "Optional debug adapter command override"}
            },
            "required": ["program"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let program_text = input
            .get("program")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("program is required".to_string()))?;
        let program = resolve_path(ctx, program_text)?;
        if !program.exists() {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "debug_launch",
                format!("program not found: {}", program.display()),
            ));
        }
        let args: Vec<String> = input
            .get("args")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let stop_on_entry = input
            .get("stop_on_entry")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let config = debug_config();
        let adapter = input
            .get("adapter")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or(if config.adapter.trim().is_empty() {
                None
            } else {
                Some(config.adapter.clone())
            });
        let workspace = workspace_root(ctx).to_path_buf();
        let mut manager = self.manager.lock().await;
        match manager
            .launch(
                &workspace,
                &program,
                args,
                stop_on_entry,
                adapter.as_deref(),
                config.timeout,
            )
            .await
        {
            Ok(result) => {
                let preview = preview_content(serde_json::to_string(&result).unwrap_or_default());
                Ok(json_output(result, "debug launch", Some(preview)))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "debug_launch", message)),
        }
    }
}

pub struct DebugBreakpointTool {
    manager: Arc<Mutex<DebugManager>>,
}

impl DebugBreakpointTool {
    pub fn new(manager: Arc<Mutex<DebugManager>>) -> Self {
        Self { manager }
    }
}

#[async_trait::async_trait]
impl Tool for DebugBreakpointTool {
    fn name(&self) -> &str {
        "debug_breakpoint"
    }

    fn description(&self) -> &str {
        "Set, clear, or list breakpoints in the active debug session"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["set", "clear", "list"]},
                "session": {"type": "string"},
                "path": {"type": "string"},
                "line": {"type": "integer", "description": "1-based line number"},
                "lines": {"type": "array", "items": {"type": "integer"}},
                "condition": {"type": "string"}
            },
            "required": ["action"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let session = input.get("session").and_then(Value::as_str);
        let config = debug_config();
        let mut manager = self.manager.lock().await;
        match action {
            "set" => {
                let path_text = input
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArgs("path is required".to_string()))?;
                let path = resolve_path(ctx, path_text)?;
                let mut lines: Vec<i64> = input
                    .get("lines")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().filter_map(Value::as_i64).collect())
                    .unwrap_or_default();
                if let Some(line) = input.get("line").and_then(Value::as_i64) {
                    lines.push(line);
                }
                if lines.is_empty() {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "debug_breakpoint",
                        "line or lines is required for set",
                    ));
                }
                let condition = input.get("condition").and_then(Value::as_str);
                match manager
                    .set_breakpoints(session, &path, lines, condition, config.timeout)
                    .await
                {
                    Ok(result) => Ok(json_output(result, "debug breakpoint", None)),
                    Err(message) => Ok(ToolOutput::error(
                        ToolKind::Other,
                        "debug_breakpoint",
                        message,
                    )),
                }
            }
            "clear" => {
                let path = match input.get("path").and_then(Value::as_str) {
                    Some(path) => Some(resolve_path(ctx, path)?),
                    None => None,
                };
                match manager.clear_breakpoints(session, path.as_deref()) {
                    Ok(result) => Ok(json_output(result, "debug breakpoint", None)),
                    Err(message) => Ok(ToolOutput::error(
                        ToolKind::Other,
                        "debug_breakpoint",
                        message,
                    )),
                }
            }
            "list" => match manager.list_breakpoints(session) {
                Ok(result) => Ok(json_output(result, "debug breakpoint", None)),
                Err(message) => Ok(ToolOutput::error(
                    ToolKind::Other,
                    "debug_breakpoint",
                    message,
                )),
            },
            other => Ok(ToolOutput::error(
                ToolKind::Other,
                "debug_breakpoint",
                format!("unknown debug_breakpoint action `{other}`"),
            )),
        }
    }
}

pub struct DebugStepTool {
    manager: Arc<Mutex<DebugManager>>,
}

impl DebugStepTool {
    pub fn new(manager: Arc<Mutex<DebugManager>>) -> Self {
        Self { manager }
    }
}

#[async_trait::async_trait]
impl Tool for DebugStepTool {
    fn name(&self) -> &str {
        "debug_step"
    }

    fn description(&self) -> &str {
        "Resume or step a debug session: continue, next, stepIn, stepOut, or pause"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["continue", "next", "stepIn", "stepOut", "pause"]},
                "session": {"type": "string"}
            },
            "required": ["action"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("action is required".to_string()))?;
        let _ = ctx;
        let session = input.get("session").and_then(Value::as_str);
        let config = debug_config();
        let mut manager = self.manager.lock().await;
        match manager.step(session, action, config.timeout).await {
            Ok(result) => {
                let panel = result
                    .get("panel")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                Ok(json_output(result, &format!("debug {action}"), panel))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "debug_step", message)),
        }
    }
}

pub struct DebugInspectTool {
    manager: Arc<Mutex<DebugManager>>,
}

impl DebugInspectTool {
    pub fn new(manager: Arc<Mutex<DebugManager>>) -> Self {
        Self { manager }
    }
}

#[async_trait::async_trait]
impl Tool for DebugInspectTool {
    fn name(&self) -> &str {
        "debug_inspect"
    }

    fn description(&self) -> &str {
        "Inspect a debug session: stack frames, local variables, evaluate an expression, or manage watches"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["stack", "locals", "evaluate", "watch", "unwatch", "watches", "list"]},
                "session": {"type": "string"},
                "expression": {"type": "string"},
                "frame_id": {"type": "integer"}
            },
            "required": ["action"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("stack");
        let session = input.get("session").and_then(Value::as_str);
        let frame_id = input.get("frame_id").and_then(Value::as_i64);
        let expression = input.get("expression").and_then(Value::as_str);
        let config = debug_config();
        let mut manager = self.manager.lock().await;
        match action {
            "stack" => match manager.stack(session, config.timeout).await {
                Ok(result) => Ok(json_output(result, "debug stack", None)),
                Err(message) => Ok(ToolOutput::error(ToolKind::Other, "debug_inspect", message)),
            },
            "locals" => match manager.locals(session, frame_id, config.timeout).await {
                Ok(result) => {
                    let panel = result
                        .get("panel")
                        .and_then(Value::as_str)
                        .map(str::to_string);
                    Ok(json_output(result, "debug variables", panel))
                }
                Err(message) => Ok(ToolOutput::error(ToolKind::Other, "debug_inspect", message)),
            },
            "evaluate" => {
                let Some(expression) = expression else {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "debug_inspect",
                        "expression is required for evaluate",
                    ));
                };
                match manager
                    .evaluate(session, expression, frame_id, config.timeout)
                    .await
                {
                    Ok(result) => {
                        let preview = result
                            .get("result")
                            .and_then(Value::as_str)
                            .map(|value| format!("{expression} = {value}"));
                        Ok(json_output(result, "debug evaluate", preview))
                    }
                    Err(message) => {
                        Ok(ToolOutput::error(ToolKind::Other, "debug_inspect", message))
                    }
                }
            }
            "watch" => {
                let Some(expression) = expression else {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "debug_inspect",
                        "expression is required for watch",
                    ));
                };
                match manager.add_watch(session, expression).await {
                    Ok(result) => Ok(json_output(result, "debug watch", None)),
                    Err(message) => {
                        Ok(ToolOutput::error(ToolKind::Other, "debug_inspect", message))
                    }
                }
            }
            "unwatch" => {
                let Some(expression) = expression else {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "debug_inspect",
                        "expression is required for unwatch",
                    ));
                };
                match manager.remove_watch(session, expression) {
                    Ok(result) => Ok(json_output(result, "debug watch", None)),
                    Err(message) => {
                        Ok(ToolOutput::error(ToolKind::Other, "debug_inspect", message))
                    }
                }
            }
            "watches" => match manager.watches(session, config.timeout).await {
                Ok(result) => {
                    let panel = result
                        .get("watches")
                        .and_then(Value::as_array)
                        .map(|watches| {
                            watches
                                .iter()
                                .map(|watch| {
                                    let expression = watch
                                        .get("expression")
                                        .and_then(Value::as_str)
                                        .unwrap_or("?");
                                    let value = watch
                                        .get("value")
                                        .and_then(Value::as_str)
                                        .or_else(|| watch.get("error").and_then(Value::as_str))
                                        .unwrap_or("?");
                                    format!("{expression} = {value}")
                                })
                                .collect::<Vec<_>>()
                                .join("  |  ")
                        });
                    Ok(json_output(result, "debug watches", panel))
                }
                Err(message) => Ok(ToolOutput::error(ToolKind::Other, "debug_inspect", message)),
            },
            "list" => Ok(json_output(manager.list(), "debug sessions", None)),
            other => Ok(ToolOutput::error(
                ToolKind::Other,
                "debug_inspect",
                format!("unknown debug_inspect action `{other}`"),
            )),
        }
    }
}

pub struct DebugStopTool {
    manager: Arc<Mutex<DebugManager>>,
}

impl DebugStopTool {
    pub fn new(manager: Arc<Mutex<DebugManager>>) -> Self {
        Self { manager }
    }
}

#[async_trait::async_trait]
impl Tool for DebugStopTool {
    fn name(&self) -> &str {
        "debug_stop"
    }

    fn description(&self) -> &str {
        "Terminate the active debug session cleanly"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {"session": {"type": "string"}}
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let session = input.get("session").and_then(Value::as_str);
        let mut manager = self.manager.lock().await;
        match manager.stop(session).await {
            Ok(result) => Ok(json_output(result, "debug stop", None)),
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "debug_stop", message)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-debug-{label}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn manager() -> Arc<Mutex<DebugManager>> {
        Arc::new(Mutex::new(DebugManager::new()))
    }

    #[tokio::test]
    async fn launch_rejects_missing_and_escaped_program_paths() {
        let root = temp_root("launch");
        let ctx = ToolContext::new(&root);
        let tool = DebugLaunchTool::new(manager());

        let missing = tool.execute(json!({}), &ctx).await.err().unwrap();
        assert!(matches!(missing, ToolError::InvalidArgs(_)));
        assert!(missing.to_string().contains("program is required"));

        for path in ["/etc/passwd", "../escape.rs", "-x", "  "] {
            let error = tool
                .execute(json!({"program": path}), &ctx)
                .await
                .err()
                .unwrap();
            assert!(
                matches!(error, ToolError::InvalidArgs(_)),
                "{path} should be rejected, got {error}"
            );
        }

        let absent = tool
            .execute(json!({"program": "main.rs"}), &ctx)
            .await
            .unwrap();
        assert!(absent.is_error);
        assert!(
            absent.content.contains("program not found"),
            "{}",
            absent.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn breakpoint_set_requires_a_path_and_a_line() {
        let root = temp_root("breakpoint");
        let ctx = ToolContext::new(&root);
        let tool = DebugBreakpointTool::new(manager());

        let no_path = tool
            .execute(json!({"action": "set"}), &ctx)
            .await
            .err()
            .unwrap();
        assert!(no_path.to_string().contains("path is required"));

        let no_line = tool
            .execute(json!({"action": "set", "path": "main.rs"}), &ctx)
            .await
            .unwrap();
        assert!(no_line.is_error);
        assert!(
            no_line.content.contains("line or lines is required"),
            "{}",
            no_line.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn stepping_without_a_session_reports_no_active_session() {
        let root = temp_root("step");
        let ctx = ToolContext::new(&root);
        let step = DebugStepTool::new(manager());

        let missing_action = step.execute(json!({}), &ctx).await.err().unwrap();
        assert!(missing_action.to_string().contains("action is required"));

        let output = step
            .execute(json!({"action": "continue"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("no active debug session"),
            "{}",
            output.content
        );

        let inspect = DebugInspectTool::new(manager());
        let output = inspect.execute(json!({}), &ctx).await.unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("no active debug session"),
            "{}",
            output.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
