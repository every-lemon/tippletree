use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::registry::Tool;
use crate::rust_support;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn resolve_file(ctx: &ToolContext, path: &str) -> Result<PathBuf, ToolError> {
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

pub struct RustProjectTool;

#[async_trait::async_trait]
impl Tool for RustProjectTool {
    fn name(&self) -> &str {
        "rust_project"
    }

    fn description(&self) -> &str {
        "Detect Rust workspace root, packages, targets, and edition"
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let root = workspace_root(ctx);
        match rust_support::detect_project(root) {
            Some(info) => {
                let content = serde_json::to_string_pretty(&json!({
                    "root": info.root,
                    "edition": info.edition,
                    "workspace_members": info.workspace_members,
                    "packages": info.packages,
                    "targets": info.targets,
                }))
                .unwrap_or_else(|_| "{}".to_string());
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, "rust project")
                        .with_preview(preview_content(content)),
                ))
            }
            None => Ok(ToolOutput::error(
                ToolKind::Other,
                "rust project",
                "no Cargo.toml found for this workspace",
            )),
        }
    }
}

pub struct RustCheckTool;

#[async_trait::async_trait]
impl Tool for RustCheckTool {
    fn name(&self) -> &str {
        "rust_check"
    }

    fn description(&self) -> &str {
        "Run cargo check with JSON diagnostics and return structured Rust errors and warnings"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "files": {"type": "array", "items": {"type": "string"}}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let root = workspace_root(ctx);
        if rust_support::detect_project(root).is_none() {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "rust check",
                "no Cargo.toml found",
            ));
        }
        let args = vec![
            "check".to_string(),
            "--message-format=json".to_string(),
            "--quiet".to_string(),
        ];
        match rust_support::run_cargo(root, &args) {
            Ok((ok, stdout, stderr)) => {
                let diagnostics = rust_support::parse_cargo_messages(&stdout);
                let content = serde_json::to_string_pretty(&json!({
                    "ok": ok,
                    "errors": diagnostics.iter().filter(|item| item.level == "error").count(),
                    "warnings": diagnostics.iter().filter(|item| item.level == "warning").count(),
                    "diagnostics": diagnostics.iter().map(|item| json!({
                        "level": item.level,
                        "message": item.message,
                        "code": item.code,
                        "file": item.file,
                        "line": item.line,
                        "column": item.column,
                        "rendered": item.rendered,
                    })).collect::<Vec<_>>(),
                    "stderr": stderr.chars().take(4000).collect::<String>(),
                }))
                .unwrap_or_else(|_| "{}".to_string());
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, "cargo check")
                        .with_preview(preview_content(content)),
                ))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "rust check", message)),
        }
    }
}

pub struct CargoTaskTool;

#[async_trait::async_trait]
impl Tool for CargoTaskTool {
    fn name(&self) -> &str {
        "cargo_task"
    }

    fn description(&self) -> &str {
        "Run a Cargo task: build, check, test, clippy, or fmt with structured diagnostics"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "task": {"type": "string", "enum": ["build", "check", "test", "clippy", "fmt"]},
                "args": {"type": "array", "items": {"type": "string"}},
                "check": {"type": "boolean", "description": "For fmt, use --check instead of writing files"}
            },
            "required": ["task"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let root = workspace_root(ctx);
        let task = input.get("task").and_then(Value::as_str).unwrap_or("check");
        if rust_support::detect_project(root).is_none() {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "cargo task",
                "no Cargo.toml found",
            ));
        }
        if !matches!(task, "build" | "check" | "test" | "clippy" | "fmt") {
            return Err(ToolError::InvalidArgs(format!(
                "unknown cargo task `{task}`"
            )));
        }
        let mut args = vec![task.to_string()];
        let extra: Vec<String> = input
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
        if task == "fmt" {
            if input.get("check").and_then(Value::as_bool).unwrap_or(false) {
                args.push("--check".to_string());
            }
            args.extend(extra);
        } else {
            args.push("--message-format=json".to_string());
            args.extend(extra);
        }
        match rust_support::run_cargo(root, &args) {
            Ok((ok, stdout, stderr)) => {
                let diagnostics = if task == "fmt" {
                    Vec::new()
                } else {
                    rust_support::parse_cargo_messages(&stdout)
                };
                let content = serde_json::to_string_pretty(&json!({
                    "task": task,
                    "ok": ok,
                    "diagnostics": diagnostics.iter().map(|item| json!({
                        "level": item.level,
                        "message": item.message,
                        "code": item.code,
                        "file": item.file,
                        "line": item.line,
                        "column": item.column,
                    })).collect::<Vec<_>>(),
                    "stderr": stderr.chars().take(4000).collect::<String>(),
                }))
                .unwrap_or_else(|_| "{}".to_string());
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("cargo {task}"))
                        .with_preview(preview_content(content)),
                ))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "cargo task", message)),
        }
    }
}

pub struct RustFixTool;

#[async_trait::async_trait]
impl Tool for RustFixTool {
    fn name(&self) -> &str {
        "rust_fix"
    }

    fn description(&self) -> &str {
        "Run rustfmt and/or iterative cargo clippy --fix, then re-check diagnostics"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "mode": {"type": "string", "enum": ["fmt", "clippy", "all"]},
                "max_rounds": {"type": "integer"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let root = workspace_root(ctx);
        if rust_support::detect_project(root).is_none() {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "rust fix",
                "no Cargo.toml found",
            ));
        }
        let mode = input.get("mode").and_then(Value::as_str).unwrap_or("all");
        let rounds = input
            .get("max_rounds")
            .and_then(Value::as_u64)
            .unwrap_or(2)
            .clamp(1, 4) as usize;
        let mut steps = Vec::new();
        if matches!(mode, "fmt" | "all") {
            match rust_support::run_cargo(root, &["fmt".to_string()]) {
                Ok((ok, _, stderr)) => steps.push(json!({"step": "cargo fmt", "ok": ok, "stderr": stderr.chars().take(2000).collect::<String>()})),
                Err(message) => steps.push(json!({"step": "cargo fmt", "ok": false, "stderr": message})),
            }
        }
        if matches!(mode, "clippy" | "all") {
            for round in 0..rounds {
                let args = vec![
                    "clippy".to_string(),
                    "--fix".to_string(),
                    "--allow-dirty".to_string(),
                    "--allow-staged".to_string(),
                    "--allow-no-vcs".to_string(),
                    "--message-format=json".to_string(),
                ];
                match rust_support::run_cargo(root, &args) {
                    Ok((ok, stdout, stderr)) => {
                        let diagnostics = rust_support::parse_cargo_messages(&stdout);
                        let fixed = diagnostics
                            .iter()
                            .filter(|item| item.level == "warning")
                            .count();
                        steps.push(json!({"step": format!("clippy fix round {}", round + 1), "ok": ok, "diagnostics": diagnostics.len(), "stderr": stderr.chars().take(1000).collect::<String>()}));
                        if ok || fixed == 0 {
                            break;
                        }
                    }
                    Err(message) => {
                        steps.push(json!({"step": format!("clippy fix round {}", round + 1), "ok": false, "stderr": message}));
                        break;
                    }
                }
            }
        }
        let check = rust_support::run_cargo(
            root,
            &[
                "check".to_string(),
                "--message-format=json".to_string(),
                "--quiet".to_string(),
            ],
        );
        let (ok, diagnostics) = match check {
            Ok((ok, stdout, stderr)) => (
                ok,
                json!({
                    "diagnostics": rust_support::parse_cargo_messages(&stdout).iter().map(|item| json!({
                        "level": item.level, "message": item.message, "file": item.file, "line": item.line
                    })).collect::<Vec<_>>(),
                    "stderr": stderr.chars().take(2000).collect::<String>(),
                }),
            ),
            Err(message) => (false, json!({"stderr": message})),
        };
        let content = serde_json::to_string_pretty(
            &json!({"ok": ok, "mode": mode, "steps": steps, "check": diagnostics}),
        )
        .unwrap_or_else(|_| "{}".to_string());
        Ok(ToolOutput::new(
            content.clone(),
            ToolDisplay::new(ToolKind::Other, "rust fix").with_preview(preview_content(content)),
        ))
    }
}

pub struct RustLspTool;

#[async_trait::async_trait]
impl Tool for RustLspTool {
    fn name(&self) -> &str {
        "rust_lsp"
    }

    fn description(&self) -> &str {
        "Query rust-analyzer diagnostics, hover, definition, or document symbols"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["diagnostics", "hover", "definition", "symbols"]},
                "path": {"type": "string"},
                "line": {"type": "integer", "description": "1-based line number"},
                "character": {"type": "integer", "description": "0-based character column"}
            },
            "required": ["action", "path"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("diagnostics");
        let path_text = input
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("path is required".to_string()))?;
        let path = resolve_file(ctx, path_text)?;
        let line = input
            .get("line")
            .and_then(Value::as_u64)
            .map(|value| value.saturating_sub(1) as u32);
        let character = input
            .get("character")
            .and_then(Value::as_u64)
            .map(|value| value as u32);
        let cwd = workspace_root(ctx).to_path_buf();
        match rust_support::lsp_action(&cwd, action, &path, line, character).await {
            Ok(result) => {
                let content =
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("rust-analyzer {action}"))
                        .with_preview(preview_content(content)),
                ))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "rust-analyzer", message)),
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
            "tipple-rust-tool-{label}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[tokio::test]
    async fn tools_report_when_the_workspace_has_no_cargo_manifest() {
        let root = temp_root("no-manifest");
        let ctx = ToolContext::new(&root);

        let project = RustProjectTool.execute(json!({}), &ctx).await.unwrap();
        assert!(project.is_error);
        assert!(
            project.content.contains("no Cargo.toml"),
            "{}",
            project.content
        );

        let check = RustCheckTool.execute(json!({}), &ctx).await.unwrap();
        assert!(check.is_error);
        assert!(
            check.content.contains("no Cargo.toml found"),
            "{}",
            check.content
        );

        let task = CargoTaskTool
            .execute(json!({"task": "test"}), &ctx)
            .await
            .unwrap();
        assert!(task.is_error);
        assert!(
            task.content.contains("no Cargo.toml found"),
            "{}",
            task.content
        );

        let fix = RustFixTool
            .execute(json!({"mode": "fmt"}), &ctx)
            .await
            .unwrap();
        assert!(fix.is_error);
        assert!(
            fix.content.contains("no Cargo.toml found"),
            "{}",
            fix.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn cargo_task_rejects_an_unknown_task_inside_a_cargo_project() {
        let root = temp_root("unknown-task");
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        let ctx = ToolContext::new(&root);
        let error = CargoTaskTool
            .execute(json!({"task": "deploy"}), &ctx)
            .await
            .err()
            .unwrap();
        assert!(matches!(error, ToolError::InvalidArgs(_)));
        assert!(
            error.to_string().contains("unknown cargo task `deploy`"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_file_rejects_paths_outside_the_workspace() {
        let root = temp_root("paths");
        let ctx = ToolContext::new(&root);
        for path in ["", "  ", "-x", "/etc/passwd", "../escape.rs"] {
            let error = resolve_file(&ctx, path).err().unwrap();
            assert!(
                matches!(error, ToolError::InvalidArgs(_)),
                "{path:?} should be rejected, got {error}"
            );
        }
        let resolved = resolve_file(&ctx, "src/lib.rs").unwrap();
        assert_eq!(resolved, root.join("src/lib.rs"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
