use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

use crate::registry::Tool;
use crate::repo_map::build_repo_map;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

const DEFAULT_LIMIT: usize = 30;
const DEFAULT_SYMBOLS: usize = 8;

pub struct RepoMapTool;

#[async_trait::async_trait]
impl Tool for RepoMapTool {
    fn name(&self) -> &str {
        "repo_map"
    }

    fn description(&self) -> &str {
        "Build a repository map that ranks source files by dependency centrality and lists each file's symbols, dependencies, and dependents"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Optional workspace-relative directory to map"},
                "limit": {"type": "integer", "description": "Maximum files to show (default 30)"},
                "symbols": {"type": "integer", "description": "Maximum symbols per file (default 8)"},
                "format": {"type": "string", "enum": ["text", "json"], "description": "Output format (default text)"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let target_text = input
            .get("path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| ctx.cwd.to_string_lossy().to_string());
        let target = ctx.check_path(&target_text, PathMode::Read)?;
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_LIMIT);
        let symbols = input
            .get("symbols")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_SYMBOLS);
        let format = input
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("text");
        let map = build_repo_map(&target);
        let content = if format == "json" {
            map.to_json()
        } else {
            map.format_text(limit, symbols)
        };
        let preview: String = content.chars().take(120).collect();
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Read, "repo_map").with_preview(preview),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tipple-map-tool-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn repo_map_tool_formats_text_and_json() {
        let dir = temp_dir("text");
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("src/main.rs"),
            "mod lib;\nuse crate::lib::entry;\nfn main() { entry(); }\n",
        )
        .unwrap();
        fs::write(dir.join("src/lib.rs"), "pub fn entry() {}\n").unwrap();
        let ctx = ToolContext::new(dir.clone());
        let output = RepoMapTool
            .execute(json!({"limit": 5, "symbols": 3}), &ctx)
            .await
            .unwrap();
        assert!(output.content.contains("src/lib.rs"));
        assert!(output.content.contains("fn entry:1"));
        assert!(output.content.contains("links"));
        let as_json = RepoMapTool
            .execute(json!({"format": "json"}), &ctx)
            .await
            .unwrap();
        let parsed: Value = serde_json::from_str(&as_json.content).unwrap();
        assert_eq!(parsed["files"].as_array().unwrap().len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
