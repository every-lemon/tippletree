use std::fs;

use glob::Pattern;
use regex::Regex;
use serde_json::{json, Value};

use crate::registry::Tool;
use tipple_config::Permission;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use tipple_sandbox::PathMode;
use crate::util::{first_lines, path_to_display, walk_files};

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

        let mut files = if target.is_file() {
            vec![target.clone()]
        } else {
            walk_files(&target)
                .into_iter()
                .map(|relative| relative)
                .collect()
        };

        let mut matches = Vec::new();
        let base = if target.is_file() {
            target
                .parent()
                .map(|parent| parent.to_path_buf())
                .unwrap_or_else(|| ctx.cwd.clone())
        } else {
            target.clone()
        };
        files.sort();
        for relative in files {
            let full_path = if target.is_file() {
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
}
