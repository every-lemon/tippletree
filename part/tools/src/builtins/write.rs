use std::fs;

use serde_json::{json, Value};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, path_to_display};
use tipple_sandbox::PathMode;

pub struct WriteTool;

#[async_trait::async_trait]
impl Tool for WriteTool {
    fn name(&self) -> &str {
        "write"
    }

    fn description(&self) -> &str {
        "Write content to a file, creating parent directories as needed"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path to the file"},
                "content": {"type": "string", "description": "Full file content"},
                "force": {"type": "boolean", "description": "Bypass stale-read protection"}
            },
            "required": ["path", "content"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let path = input
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing path".to_string()))?;
        let content = input
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing content".to_string()))?;
        let force = input.get("force").and_then(Value::as_bool).unwrap_or(false);
        let full_path = ctx.check_path(path, PathMode::Write)?;
        if !force {
            if let Err(message) = ctx.ensure_fresh(&full_path) {
                return Ok(ToolOutput::error(
                    ToolKind::Write,
                    path.to_string(),
                    message,
                ));
            }
        }
        if let Some(parent) = full_path.parent() {
            match fs::metadata(parent) {
                Ok(metadata) if metadata.is_dir() => {}
                Ok(_) => {
                    return Ok(ToolOutput::error(
                        ToolKind::Write,
                        path.to_string(),
                        format!("cannot write {path}: parent path is a file"),
                    ));
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    fs::create_dir_all(parent).map_err(|err| {
                        ToolError::Io(format!("cannot create {}: {err}", parent.display()))
                    })?;
                }
                Err(err) => {
                    return Err(ToolError::Io(format!(
                        "cannot access {}: {err}",
                        parent.display()
                    )));
                }
            }
        }
        tipple_sandbox::write_file_no_follow(&full_path, content.as_bytes())
            .map_err(|err| ToolError::Io(format!("cannot write {path}: {err}")))?;
        ctx.record_content(&full_path, content);
        let display = ToolDisplay::new(ToolKind::Write, path_to_display(&full_path))
            .with_preview(first_lines(content, 20));
        Ok(ToolOutput::new(
            format!("wrote {} bytes to {path}", content.len()),
            display,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::edit::EditTool;

    #[tokio::test]
    async fn writes_then_edits_exact_string() {
        let dir = std::env::temp_dir().join(format!("tipple-write-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let ctx = ToolContext::new(&dir);
        let write = WriteTool;
        let written = write
            .execute(
                json!({"path": "nested/a.txt", "content": "hello world\n"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!written.is_error);
        assert_eq!(
            fs::read_to_string(dir.join("nested/a.txt")).unwrap(),
            "hello world\n"
        );

        let edit = EditTool;
        let edited = edit
            .execute(
                json!({"path": "nested/a.txt", "old_string": "world", "new_string": "tipple"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!edited.is_error);
        assert!(edited.display.diff.unwrap().contains("+hello tipple"));
        assert_eq!(
            fs::read_to_string(dir.join("nested/a.txt")).unwrap(),
            "hello tipple\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn reports_a_file_parent_without_partial_writes() {
        let dir = std::env::temp_dir().join(format!("tipple-write-parent-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("blocker"), "keep\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let output = WriteTool
            .execute(
                json!({"path": "blocker/child.txt", "content": "new\n"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("parent path is a file"),
            "{}",
            output.content
        );
        assert_eq!(fs::read_to_string(dir.join("blocker")).unwrap(), "keep\n");
        assert!(!dir.join("blocker").join("child.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
