use std::path::Path;

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::health;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

pub struct RepoHealthTool;

#[async_trait::async_trait]
impl Tool for RepoHealthTool {
    fn name(&self) -> &str {
        "repo_health"
    }

    fn description(&self) -> &str {
        "Summarise repository health: test files and cases, coverage report, dependency count and lockfile age, open issues, and git churn hotspots"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "days": {"type": "integer", "description": "Days for hotspot and dependency age analysis (default 90)"},
                "limit": {"type": "integer", "description": "Maximum hotspots to return (default 10)"},
                "skip_issues": {"type": "boolean", "description": "Skip the open issue query"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let mut options = health::HealthOptions::default();
        if let Some(days) = input.get("days").and_then(Value::as_u64) {
            options.days = days;
        }
        if let Some(limit) = input.get("limit").and_then(Value::as_u64) {
            options.limit = limit as usize;
        }
        if input
            .get("skip_issues")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            options.skip_issues = true;
        }
        let report = health::collect(workspace_root(ctx), &options).await;
        let content = serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string());
        let preview = content.chars().take(120).collect::<String>();
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Other, "repo_health").with_preview(preview),
        ))
    }
}
