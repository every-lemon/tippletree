use std::path::Path;

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::registry::Tool;
use crate::test_impact::{changed_files_from_git, impacted_tests};
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

pub struct TestImpactTool;

#[async_trait::async_trait]
impl Tool for TestImpactTool {
    fn name(&self) -> &str {
        "test_impact"
    }

    fn description(&self) -> &str {
        "Map changed workspace files to the tests likely to be affected, using test naming conventions and the file dependency graph"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "files": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Changed files to map (defaults to working-tree changes from git)"
                },
                "format": {"type": "string", "enum": ["text", "json"], "description": "Output format (default text)"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let workspace = workspace_root(ctx).to_path_buf();
        let files: Vec<String> = match input.get("files").and_then(Value::as_array) {
            Some(items) => items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect(),
            None => changed_files_from_git(&workspace),
        };
        let format = input
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("text");
        let report = impacted_tests(&workspace, &files);
        let content = if format == "json" {
            report.to_json()
        } else {
            report.format_text()
        };
        let preview: String = content.chars().take(120).collect();
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Read, "test_impact").with_preview(preview),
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
            std::env::temp_dir().join(format!("tipple-impact-tool-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn test_impact_tool_maps_files_and_emits_json() {
        let dir = temp_dir("text");
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/lib.rs"), "pub fn compute() -> i32 { 1 }\n").unwrap();
        fs::write(
            dir.join("src/lib_test.rs"),
            "#[test]\nfn compute_works() {}\n",
        )
        .unwrap();
        let ctx = ToolContext::new(dir.clone());
        let output = TestImpactTool
            .execute(json!({"files": ["src/lib.rs"]}), &ctx)
            .await
            .unwrap();
        assert!(output.content.contains("src/lib_test.rs"));
        assert!(output.content.contains("named test for src/lib.rs"));
        let as_json = TestImpactTool
            .execute(json!({"files": ["src/lib.rs"], "format": "json"}), &ctx)
            .await
            .unwrap();
        let parsed: Value = serde_json::from_str(&as_json.content).unwrap();
        assert_eq!(parsed["tests"][0].as_str().unwrap(), "src/lib_test.rs");
        let _ = fs::remove_dir_all(&dir);
    }
}
