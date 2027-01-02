use std::path::{Path, PathBuf};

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
        if !root.exists() {
            return Ok(ToolOutput::error(
                ToolKind::Glob,
                "glob",
                format!("path not found: {root_text}"),
            ));
        }
        let in_cwd = root
            .strip_prefix(&ctx.cwd)
            .ok()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let mut matches = Vec::new();
        if root.is_file() {
            let name = PathBuf::from(
                root.file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default(),
            );
            if pattern.matches_path(&name) {
                let shown = if in_cwd.as_os_str().is_empty() {
                    name.clone()
                } else {
                    in_cwd.clone()
                };
                matches.push(path_to_display(&shown));
                if let Ok(content) = tipple_sandbox::read_to_string_no_follow(&root) {
                    ctx.record_content(&root, &content);
                }
            }
        } else {
            for relative in walk_search_files(&root) {
                if pattern.matches_path(&relative) {
                    let shown = if in_cwd.as_os_str().is_empty() {
                        relative.clone()
                    } else {
                        in_cwd.join(&relative)
                    };
                    matches.push(path_to_display(&shown));
                    let full_path = root.join(&relative);
                    if let Ok(content) = tipple_sandbox::read_to_string_no_follow(&full_path) {
                        ctx.record_content(&full_path, &content);
                    }
                    if matches.len() >= MAX_RESULTS {
                        break;
                    }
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
    async fn file_search_path_matches_its_own_name() {
        let dir = std::env::temp_dir().join(format!("tipple-glob-file-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        let ctx = ToolContext::new(&dir);
        let hit = GlobTool
            .execute(json!({"pattern": "*.rs", "path": "src/main.rs"}), &ctx)
            .await
            .unwrap();
        assert!(!hit.is_error);
        assert_eq!(hit.content.trim(), "src/main.rs");
        let miss = GlobTool
            .execute(json!({"pattern": "*.md", "path": "src/main.rs"}), &ctx)
            .await
            .unwrap();
        assert!(!miss.is_error);
        assert!(miss.content.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn directory_search_path_reports_paths_from_the_working_directory() {
        let dir = std::env::temp_dir().join(format!("tipple-glob-dir-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("src/deep")).unwrap();
        fs::write(dir.join("src/lib.rs"), "").unwrap();
        fs::write(dir.join("src/deep/nested.rs"), "").unwrap();
        let ctx = ToolContext::new(&dir);
        let output = GlobTool
            .execute(json!({"pattern": "**/*.rs", "path": "src"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("src/lib.rs"), "{}", output.content);
        assert!(
            output.content.contains("src/deep/nested.rs"),
            "{}",
            output.content
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn missing_search_path_is_an_error() {
        let dir = std::env::temp_dir().join(format!("tipple-glob-missing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ctx = ToolContext::new(&dir);
        let output = GlobTool
            .execute(json!({"pattern": "**/*.rs", "path": "missing"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("path not found: missing"));
        let _ = fs::remove_dir_all(&dir);
    }
}
