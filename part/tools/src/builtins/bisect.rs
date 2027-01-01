use std::path::Path;

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::bisect::{run_bisect, BisectOptions};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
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

pub struct BisectTool;

#[async_trait::async_trait]
impl Tool for BisectTool {
    fn name(&self) -> &str {
        "bisect"
    }

    fn description(&self) -> &str {
        "Bisect git history in throwaway worktrees with a failing test command to find the commit that introduced a failure, returning the culprit diff and revert hint"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "test": {"type": "string", "description": "Shell command that exits non-zero on the failing commit and zero on good commits"},
                "good": {"type": "string", "description": "Optional known good revision (auto-searched when omitted)"},
                "bad": {"type": "string", "description": "Known bad revision (defaults to HEAD)"},
                "max_steps": {"type": "integer", "description": "Maximum commits tested (default 20)"},
                "timeout_ms": {"type": "integer", "description": "Per-commit test timeout in milliseconds (default 120000)"}
            },
            "required": ["test"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        None
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let test = input
            .get("test")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("test is required".to_string()))?;
        let options = BisectOptions {
            test: test.to_string(),
            good: input
                .get("good")
                .and_then(Value::as_str)
                .map(str::to_string),
            bad: input.get("bad").and_then(Value::as_str).map(str::to_string),
            max_steps: input
                .get("max_steps")
                .and_then(Value::as_u64)
                .map(|value| value as usize)
                .unwrap_or(20),
            timeout_ms: input
                .get("timeout_ms")
                .and_then(Value::as_u64)
                .unwrap_or(120_000),
        };
        let root = workspace_root(ctx);
        match run_bisect(root, &options).await {
            Ok(result) => {
                let content =
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
                let preview = if result.get("found").and_then(Value::as_bool) == Some(true) {
                    format!(
                        "culprit {} {}",
                        result["culprit"]["short"].as_str().unwrap_or(""),
                        result["culprit"]["subject"].as_str().unwrap_or("")
                    )
                } else {
                    preview_content(content.clone())
                };
                Ok(ToolOutput::new(
                    content,
                    ToolDisplay::new(ToolKind::Other, "bisect").with_preview(preview),
                ))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "bisect", message)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-bisect-tool-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn commit(dir: &Path, content: &str, message: &str) -> String {
        std::fs::write(dir.join("app.txt"), content).unwrap();
        git(dir, &["add", "app.txt"]);
        git(dir, &["commit", "-q", "-m", message]);
        git(dir, &["rev-parse", "HEAD"]).trim().to_string()
    }

    fn synthetic_repo(label: &str) -> (PathBuf, String, String) {
        let dir = temp_dir(label);
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.email", "test@example.com"]);
        git(&dir, &["config", "user.name", "Test User"]);
        let good = commit(&dir, "ok\n", "good commit");
        let bad = commit(&dir, "broken\n", "breaking commit");
        (dir, good, bad)
    }

    #[tokio::test]
    async fn missing_test_argument_is_invalid_args() {
        let dir = temp_dir("missing");
        let tool = BisectTool;
        let ctx = ToolContext::new(dir.clone());
        let err = tool.execute(json!({}), &ctx).await.unwrap_err();
        assert!(err.to_string().contains("test is required"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn blank_test_reports_tool_error() {
        let dir = temp_dir("blank");
        let tool = BisectTool;
        let ctx = ToolContext::new(dir.clone());
        let output = tool.execute(json!({"test": "   "}), &ctx).await.unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("bisect requires a test command"),
            "{}",
            output.content
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn non_git_directory_reports_tool_error() {
        let dir = temp_dir("nogit");
        let tool = BisectTool;
        let ctx = ToolContext::new(dir.clone());
        let output = tool.execute(json!({"test": "false"}), &ctx).await.unwrap();
        assert!(output.is_error);
        assert!(!output.content.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn finds_culprit_and_sets_preview_from_result() {
        let (dir, good, bad) = synthetic_repo("tool");
        let tool = BisectTool;
        let ctx = ToolContext::new(dir.clone());
        let output = tool
            .execute(
                json!({
                    "test": "sh -c '! grep -q broken app.txt'",
                    "good": good,
                    "bad": bad,
                    "max_steps": 5,
                    "timeout_ms": 5000
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        let value: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(value["found"], true);
        assert_eq!(value["culprit"]["subject"], "breaking commit");
        let preview = output.display.preview.as_deref().unwrap_or("");
        assert!(preview.starts_with("culprit "), "{preview}");
        assert!(preview.contains("breaking commit"), "{preview}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
