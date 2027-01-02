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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn empty_workspace(label: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("tipple-repo-health-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn schema_and_permission_contract() {
        let tool = RepoHealthTool;
        assert_eq!(tool.name(), "repo_health");
        assert_eq!(tool.default_permission(), Some(Permission::Allow));
        let schema = tool.input_schema();
        let properties = schema["properties"].as_object().expect("schema properties");
        assert!(properties.contains_key("days"));
        assert!(properties.contains_key("limit"));
        assert!(properties.contains_key("skip_issues"));
        assert!(schema.get("required").is_none());
    }

    #[tokio::test]
    async fn reports_json_for_an_empty_workspace() {
        let root = empty_workspace("empty");
        let ctx = ToolContext::new(&root);
        let output = (&RepoHealthTool as &dyn Tool)
            .execute(json!({"skip_issues": true}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        let parsed: Value = serde_json::from_str(&output.content).expect("health JSON");
        assert!(parsed.is_object());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn accepts_zero_and_large_numeric_options_without_panicking() {
        let root = empty_workspace("options");
        let ctx = ToolContext::new(&root);
        for input in [
            json!({"days": 0, "limit": 0, "skip_issues": true}),
            json!({"days": 3650, "limit": 500, "skip_issues": true}),
            json!({"days": "not-a-number", "skip_issues": true}),
        ] {
            let output = (&RepoHealthTool as &dyn Tool)
                .execute(input.clone(), &ctx)
                .await
                .unwrap();
            assert!(!output.is_error, "{input}");
            assert!(
                serde_json::from_str::<Value>(&output.content).is_ok(),
                "{input}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
