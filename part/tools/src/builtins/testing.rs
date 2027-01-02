use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

use crate::registry::Tool;
use crate::test_runner;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn resolve_dir(ctx: &ToolContext, input: &Value) -> Result<PathBuf, String> {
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

pub struct TestRunTool;

#[async_trait::async_trait]
impl Tool for TestRunTool {
    fn name(&self) -> &str {
        "test_run"
    }

    fn description(&self) -> &str {
        "Run the project's test runner (cargo test, vitest, jest, npm test, pytest, or go test) and return structured results with pass/fail counts and failing test names, files, lines, and messages"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "filter": {"type": "string", "description": "Optional test name filter passed to the runner"},
                "path": {"type": "string", "description": "Optional subdirectory relative to the workspace root"},
                "timeout_ms": {"type": "integer", "description": "Test run timeout in milliseconds"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let cwd = match resolve_dir(ctx, &input) {
            Ok(dir) => dir,
            Err(message) => return Ok(ToolOutput::error(ToolKind::Other, "test run", message)),
        };
        let filter = input.get("filter").and_then(Value::as_str);
        let timeout_ms = input.get("timeout_ms").and_then(Value::as_u64).unwrap_or(0);
        match test_runner::run_tests(&cwd, filter, None, timeout_ms).await {
            Ok(report) => {
                let ok = report.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let title = report
                    .get("runner")
                    .and_then(Value::as_str)
                    .unwrap_or("test run")
                    .to_string();
                let summary = format_summary(&report);
                let content =
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string());
                let display = ToolDisplay::new(ToolKind::Other, title).with_preview(summary);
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
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "test run", message)),
        }
    }
}

fn format_summary(report: &Value) -> String {
    let passed = report.get("passed").and_then(Value::as_u64);
    let failed = report.get("failed").and_then(Value::as_u64).unwrap_or(0);
    let ignored = report.get("ignored").and_then(Value::as_u64);
    let mut parts = Vec::new();
    if let Some(passed) = passed {
        parts.push(format!("{passed} passed"));
    }
    parts.push(format!("{failed} failed"));
    if let Some(ignored) = ignored {
        if ignored > 0 {
            parts.push(format!("{ignored} ignored"));
        }
    }
    let failures = report
        .get("failures")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(3)
                .filter_map(|item| item.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    if failures.is_empty() {
        parts.join(", ")
    } else {
        format!("{} ({failures})", parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-testing-tool-{label}-{}-{}",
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
    async fn reports_missing_runner_as_error_output() {
        let root = temp_dir("none");
        let ctx = ToolContext::new(root.clone());
        let output = TestRunTool.execute(json!({}), &ctx).await.unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("no test runner detected"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn ignores_model_supplied_command() {
        let root = temp_dir("override");
        std::fs::write(
            root.join("check.sh"),
            "#!/bin/sh\necho 'test one ... ok'\necho 'test two ... FAILED'\nexit 101\n",
        )
        .unwrap();
        let ctx = ToolContext::new(root.clone());
        let output = TestRunTool
            .execute(
                json!({"command": "sh check.sh", "timeout_ms": 10_000}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("no test runner detected"),
            "{}",
            output.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn runner_still_supports_configured_override_command() {
        let root = temp_dir("configured");
        std::fs::write(
            root.join("check.sh"),
            "#!/bin/sh\necho 'test one ... ok'\necho 'test two ... FAILED'\necho 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'\nexit 101\n",
        )
        .unwrap();
        let report = test_runner::run_tests(&root, None, Some("sh check.sh"), 10_000)
            .await
            .unwrap();
        assert_eq!(report["failed"], 1);
        assert_eq!(report["runner"], "custom test");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_parent_traversal_in_path() {
        let root = temp_dir("traversal");
        let ctx = ToolContext::new(root.clone());
        let output = TestRunTool
            .execute(json!({"path": "../elsewhere"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("inside the workspace"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn model_commands_cannot_override_test_run() {
        let schema = TestRunTool.input_schema();
        assert!(schema["properties"].get("command").is_none());
        assert!(schema["properties"].get("filter").is_some());
    }
}
