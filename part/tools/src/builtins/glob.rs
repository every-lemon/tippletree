use std::fs;

use glob::Pattern;
use serde_json::{json, Value};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, path_to_display, walk_search_files};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

const MAX_RESULTS: usize = 1000;

pub struct GlobTool;

#[async_trait::async_trait]
impl Tool for GlobTool {
    fn name(&self) -> &str {
        "glob"
    }

    fn description(&self) -> &str {
        "Find files matching a glob pattern relative to the working directory"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string", "description": "Glob pattern such as **/*.rs"},
                "path": {"type": "string", "description": "Directory to search"}
            },
            "required": ["pattern"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let pattern_text = input
            .get("pattern")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing pattern".to_string()))?;
        let pattern =
            Pattern::new(pattern_text).map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
        let root_text = input
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| ctx.cwd.to_string_lossy().to_string());
        let root = ctx.check_path(&root_text, PathMode::Read)?;
        match fs::metadata(&root) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => {
                return Ok(ToolOutput::error(
                    ToolKind::Glob,
                    root_text.clone(),
                    format!("not a directory: {root_text}"),
                ));
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ToolOutput::error(
                    ToolKind::Glob,
                    root_text.clone(),
                    format!("path not found: {root_text}"),
                ));
            }
            Err(err) => return Err(ToolError::Io(err.to_string())),
        }
        let mut matches = Vec::new();
        for relative in walk_search_files(&root) {
            if pattern.matches_path(&relative) {
                matches.push(path_to_display(&relative));
                let full_path = root.join(&relative);
                if let Ok(content) = fs::read_to_string(&full_path) {
                    ctx.record_content(&full_path, &content);
                }
                if matches.len() >= MAX_RESULTS {
                    break;
                }
            }
        }
        let content = matches.join("\n");
        let title = format!("{pattern_text} in {}", path_to_display(&root));
        let preview = first_lines(&content, 20);
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Glob, title).with_preview(preview),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn finds_matching_files() {
        let dir = std::env::temp_dir().join(format!("tipple-glob-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        fs::write(dir.join("readme.md"), "").unwrap();
        let ctx = ToolContext::new(&dir);
        let tool = GlobTool;
        let output = tool
            .execute(json!({"pattern": "**/*.rs"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("src/main.rs"));
        assert!(output.content.contains("src/lib.rs"));
        assert!(!output.content.contains("readme.md"));
        assert_eq!(output.display.kind, ToolKind::Glob);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn missing_and_non_directory_roots_are_errors() {
        let dir = std::env::temp_dir().join(format!("tipple-glob-root-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("readme.md"), "text").unwrap();
        let ctx = ToolContext::new(&dir);
        let tool = GlobTool;
        let missing = tool
            .execute(json!({"pattern": "**/*.rs", "path": "missing"}), &ctx)
            .await
            .unwrap();
        assert!(missing.is_error);
        assert!(
            missing.content.contains("path not found: missing"),
            "{}",
            missing.content
        );
        let file_root = tool
            .execute(json!({"pattern": "**/*.rs", "path": "readme.md"}), &ctx)
            .await
            .unwrap();
        assert!(file_root.is_error);
        assert!(
            file_root.content.contains("not a directory: readme.md"),
            "{}",
            file_root.content
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
