use std::path::Path;

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::hotspots::{analyze_hotspots, default_days, default_limit};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

pub struct HotspotsTool;

#[async_trait::async_trait]
impl Tool for HotspotsTool {
    fn name(&self) -> &str {
        "hotspots"
    }

    fn description(&self) -> &str {
        "Rank source files by churn times cyclomatic complexity from git history to find the riskiest hotspots"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "days": {"type": "integer", "description": "History window in days (default 90)"},
                "limit": {"type": "integer", "description": "Maximum hotspots to return (default 20)"},
                "path": {"type": "string", "description": "Optional workspace-relative subdirectory to analyse"},
                "format": {"type": "string", "enum": ["text", "json"], "description": "Output format (default text)"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let workspace = workspace_root(ctx).to_path_buf();
        let days = input
            .get("days")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or_else(default_days);
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or_else(default_limit);
        let subpath = input
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let format = input
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("text");
        match analyze_hotspots(&workspace, days, limit, subpath.as_deref()) {
            Ok(report) => {
                let content = if format == "json" {
                    report.to_json()
                } else {
                    report.format_text()
                };
                let preview: String = content.chars().take(120).collect();
                Ok(ToolOutput::new(
                    content,
                    ToolDisplay::new(ToolKind::Read, "hotspots").with_preview(preview),
                ))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "hotspots", message)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-hotspots-tool-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.email=test@example.com", "-c", "user.name=Test"])
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[tokio::test]
    async fn hotspots_tool_returns_text_and_json() {
        let dir = temp_dir("text");
        git(&dir, &["init", "-q"]);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("src/lib.rs"),
            "pub fn f(x: i32) -> i32 {\n    if x > 0 { 1 } else { 0 }\n}\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "first"]);
        let ctx = ToolContext::new(dir.clone());
        let output = HotspotsTool.execute(json!({}), &ctx).await.unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("src/lib.rs"));
        assert!(output.content.contains("hotspots"));
        let as_json = HotspotsTool
            .execute(json!({"format": "json"}), &ctx)
            .await
            .unwrap();
        let parsed: Value = serde_json::from_str(&as_json.content).unwrap();
        assert_eq!(
            parsed["hotspots"][0]["path"].as_str().unwrap(),
            "src/lib.rs"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
