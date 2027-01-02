use std::fs;
use std::path::{Path, PathBuf};

use glob::Pattern;
use regex::Regex;
use serde_json::{json, Value};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, path_to_display, walk_search_files};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

const MAX_MATCHES: usize = 500;

pub struct GrepTool;

#[async_trait::async_trait]
impl Tool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }

    fn description(&self) -> &str {
        "Search files for a regular expression and return matching lines"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": {"type": "string", "description": "Regular expression"},
                "path": {"type": "string", "description": "File or directory to search"},
                "glob": {"type": "string", "description": "Glob filter for file paths"}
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
        let regex =
            Regex::new(pattern_text).map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
        let glob_filter = match input.get("glob").and_then(Value::as_str) {
            Some(glob_text) => Some(
                Pattern::new(glob_text).map_err(|err| ToolError::InvalidArgs(err.to_string()))?,
            ),
            None => None,
        };
        let target_text = input
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| ctx.cwd.to_string_lossy().to_string());
        let target = ctx.check_path(&target_text, PathMode::Read)?;
        if !target.exists() {
            return Ok(ToolOutput::error(
                ToolKind::Grep,
                "grep",
                format!("path not found: {target_text}"),
            ));
        }

        let single_file = target.is_file();
        let mut files: Vec<PathBuf> = if single_file {
            vec![target
                .strip_prefix(&ctx.cwd)
                .map(Path::to_path_buf)
                .unwrap_or_else(|_| {
                    target
                        .file_name()
                        .map(PathBuf::from)
                        .unwrap_or_else(|| target.clone())
                })]
        } else {
            walk_search_files(&target)
        };

        let mut matches = Vec::new();
        let base = if single_file {
            target
                .parent()
                .map(|parent| parent.to_path_buf())
                .unwrap_or_else(|| ctx.cwd.clone())
        } else {
            target.clone()
        };
        files.sort();
        for relative in files {
            let full_path = if single_file {
                target.clone()
            } else {
                target.join(&relative)
            };
            let display_path = path_to_display(&relative);
            if let Some(filter) = &glob_filter {
                if !filter.matches_path(&relative) {
                    continue;
                }
            }
            let content = match fs::read_to_string(&full_path) {
                Ok(content) => content,
                Err(_) => continue,
            };
            ctx.record_content(&full_path, &content);
            for (line_number, line) in content.lines().enumerate() {
                if regex.is_match(line) {
                    matches.push(format!("{display_path}:{}:{line}", line_number + 1));
                    if matches.len() >= MAX_MATCHES {
                        break;
                    }
                }
            }
            if matches.len() >= MAX_MATCHES {
                break;
            }
        }
        let content = matches.join("\n");
        let title = format!("{pattern_text} in {}", path_to_display(&base));
        let preview = first_lines(&content, 20);
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Grep, title).with_preview(preview),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn searches_files_for_regex() {
        let dir = std::env::temp_dir().join(format!("tipple-grep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), "alpha\nneedle one\n").unwrap();
        fs::write(dir.join("b.md"), "needle two\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let tool = GrepTool;
        let output = tool
            .execute(json!({"pattern": "needle \\w+"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("a.txt:2:needle one"));
        assert!(output.content.contains("b.md:1:needle two"));
        assert_eq!(output.display.kind, ToolKind::Grep);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn missing_search_path_is_an_error() {
        let dir = std::env::temp_dir().join(format!("tipple-grep-missing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ctx = ToolContext::new(&dir);
        let output = GrepTool
            .execute(json!({"pattern": "needle", "path": "src/missing"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("path not found: src/missing"));
        let file_output = tool_missing_file(&ctx).await;
        assert!(file_output.is_error);
        assert!(file_output.content.contains("path not found: nope.txt"));
        let _ = fs::remove_dir_all(&dir);
    }

    async fn tool_missing_file(ctx: &ToolContext) -> ToolOutput {
        GrepTool
            .execute(json!({"pattern": "needle", "path": "nope.txt"}), ctx)
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn explicit_file_target_uses_relative_display_and_glob_filter() {
        let dir = std::env::temp_dir().join(format!("tipple-grep-file-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        fs::write(&file, "alpha\nneedle one\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let tool = GrepTool;
        let output = tool
            .execute(
                json!({"pattern": "needle", "path": file.display().to_string(), "glob": "*.txt"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            output.content.contains("a.txt:2:needle one"),
            "{}",
            output.content
        );
        assert!(!output.content.contains(&dir.display().to_string()));
        let skipped = tool
            .execute(
                json!({"pattern": "needle", "path": file.display().to_string(), "glob": "*.rs"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(skipped.content.is_empty(), "{}", skipped.content);
        let _ = fs::remove_dir_all(&dir);
    }
}
