use std::path::Path;

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

use crate::fix_loop::{self, FixLoopOptions};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn resolve_dir(ctx: &ToolContext, input: &Value) -> Result<std::path::PathBuf, String> {
    let root = workspace_root(ctx);
    let Some(path) = input
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(root.to_path_buf());
    };
    let candidate = Path::new(path);
    if candidate.is_absolute()
        || candidate
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("path must stay inside the workspace".to_string());
    }
    let resolved = root.join(candidate);
    if let Some(sandbox) = &ctx.sandbox {
        sandbox
            .check_path(&resolved.to_string_lossy(), PathMode::Read)
            .map_err(|err| err.to_string())?;
    }
    Ok(resolved)
}

pub struct FixBuildTool;

#[async_trait::async_trait]
impl Tool for FixBuildTool {
    fn name(&self) -> &str {
        "fix_build"
    }

    fn description(&self) -> &str {
        "Run the project's build check, apply the project's automatic fixer (cargo fix, eslint --fix, ruff --fix, gofmt), and loop until the build is clean, the error signature stops changing, or the attempt cap is reached"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Optional build command override for this run"},
                "fix_command": {"type": "string", "description": "Optional auto-fix command override"},
                "max_attempts": {"type": "integer", "description": "Build attempts before stopping (1-5, default 3)"},
                "path": {"type": "string", "description": "Optional subdirectory relative to the workspace root"},
                "timeout_ms": {"type": "integer", "description": "Per-command timeout in milliseconds"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let cwd = match resolve_dir(ctx, &input) {
            Ok(dir) => dir,
            Err(message) => return Ok(ToolOutput::error(ToolKind::Other, "fix build", message)),
        };
        let defaults = FixLoopOptions::default();
        let options = FixLoopOptions {
            build_command: input
                .get("command")
                .and_then(Value::as_str)
                .map(str::to_string),
            fix_command: input
                .get("fix_command")
                .and_then(Value::as_str)
                .map(str::to_string),
            max_attempts: input
                .get("max_attempts")
                .and_then(Value::as_u64)
                .map(|value| value as usize)
                .unwrap_or(defaults.max_attempts),
            timeout_ms: input
                .get("timeout_ms")
                .and_then(Value::as_u64)
                .unwrap_or(defaults.timeout_ms),
        };
        match fix_loop::fix_build(&cwd, &options).await {
            Ok(report) => {
                let ok = report.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let label = report
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("fix build")
                    .to_string();
                let summary = format_summary(&report);
                let content =
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string());
                let display = ToolDisplay::new(ToolKind::Other, label).with_preview(summary);
                if ok {
                    Ok(ToolOutput::new(content, display))
                } else {
                    Ok(ToolOutput {
                        content,
                        is_error: true,
                        display,
                        images: Vec::new(),
                        usage: None,
                        cost_usd: None,
                    })
                }
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "fix build", message)),
        }
    }
}

fn format_summary(report: &Value) -> String {
    let stopped = report
        .get("stopped")
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let attempts = report.get("attempts").and_then(Value::as_u64).unwrap_or(0);
    let errors = report
        .get("error_count")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    format!("{stopped} after {attempts} attempt(s), {errors} error(s) remaining")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-build-fix-tool-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn reports_missing_build_command_as_error_output() {
        let root = temp_dir("none");
        let ctx = ToolContext::new(root.clone());
        let output = FixBuildTool.execute(json!({}), &ctx).await.unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("no build command detected"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn runs_the_loop_with_command_overrides() {
        let root = temp_dir("override");
        std::fs::write(
            root.join("build.sh"),
            "#!/bin/sh\nif [ -f ok.flag ]; then echo built; exit 0; fi\necho 'error: missing flag'\nexit 1\n",
        )
        .unwrap();
        std::fs::write(root.join("fix.sh"), "#!/bin/sh\ntouch ok.flag\n").unwrap();
        let ctx = ToolContext::new(root.clone());
        let output = FixBuildTool
            .execute(
                json!({"command": "sh build.sh", "fix_command": "sh fix.sh", "max_attempts": 2, "timeout_ms": 10000}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert!(output.content.contains("\"stopped\": \"fixed\""));
        assert!(output
            .display
            .preview
            .unwrap_or_default()
            .contains("fixed after 2 attempt(s)"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
