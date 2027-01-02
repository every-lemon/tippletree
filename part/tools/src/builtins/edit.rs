use std::fs;

use serde_json::{json, Value};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{line_diff, path_to_display};
use tipple_sandbox::PathMode;

pub struct EditTool;

#[async_trait::async_trait]
impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit"
    }

    fn description(&self) -> &str {
        "Replace an exact string in a file"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Path to the file"},
                "old_string": {"type": "string", "description": "Exact text to replace"},
                "new_string": {"type": "string", "description": "Replacement text"},
                "replace_all": {"type": "boolean", "description": "Replace every occurrence"},
                "force": {"type": "boolean", "description": "Bypass stale-read protection"}
            },
            "required": ["path", "old_string", "new_string"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let path = input
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing path".to_string()))?;
        let old_string = input
            .get("old_string")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing old_string".to_string()))?;
        let new_string = input
            .get("new_string")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing new_string".to_string()))?;
        if old_string.is_empty() {
            return Ok(ToolOutput::error(
                ToolKind::Edit,
                path.to_string(),
                "old_string must not be empty",
            ));
        }
        let replace_all = input
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let force = input.get("force").and_then(Value::as_bool).unwrap_or(false);
        let full_path = ctx.check_path(path, PathMode::Write)?;
        if !force {
            if let Err(message) = ctx.ensure_fresh(&full_path) {
                return Ok(ToolOutput::error(ToolKind::Edit, path.to_string(), message));
            }
        }
        let original = match tipple_sandbox::read_to_string_no_follow(&full_path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ToolOutput::error(
                    ToolKind::Edit,
                    path.to_string(),
                    format!("file not found: {path}"),
                ));
            }
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                let size = fs::metadata(&full_path)
                    .map(|meta| meta.len())
                    .unwrap_or_default();
                return Ok(ToolOutput::error(
                    ToolKind::Edit,
                    path.to_string(),
                    format!("binary file: {path} is not valid UTF-8 ({size} bytes)"),
                ));
            }
            Err(err) => return Err(ToolError::Io(err.to_string())),
        };
        let occurrences = original.matches(old_string).count();
        if occurrences == 0 {
            return Ok(ToolOutput::error(
                ToolKind::Edit,
                path.to_string(),
                "old_string was not found",
            ));
        }
        if occurrences > 1 && !replace_all {
            return Ok(ToolOutput::error(
                ToolKind::Edit,
                path.to_string(),
                format!("old_string matched {occurrences} times; pass replace_all or add context"),
            ));
        }
        let updated = if replace_all {
            original.replace(old_string, new_string)
        } else {
            original.replacen(old_string, new_string, 1)
        };
        tipple_sandbox::write_file_no_follow(&full_path, updated.as_bytes())
            .map_err(|err| ToolError::Io(err.to_string()))?;
        ctx.record_content(&full_path, &updated);
        let diff = line_diff(&original, &updated);
        let display = ToolDisplay::new(ToolKind::Edit, path_to_display(&full_path))
            .with_preview(diff.clone())
            .with_diff(diff);
        let count = if replace_all { occurrences } else { 1 };
        Ok(ToolOutput::new(
            format!("replaced {count} occurrence(s) in {path}"),
            display,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::read::ReadTool;
    use crate::builtins::write::WriteTool;
    use std::fs;
    use std::path::PathBuf;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn refuses_stale_edit_and_allows_reread_or_force() {
        let dir = temp_dir("stale-edit");
        let file = dir.join("sample.txt");
        fs::write(&file, "one\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let read = ReadTool;
        read.execute(json!({"path": "sample.txt"}), &ctx)
            .await
            .unwrap();
        fs::write(&file, "external\n").unwrap();
        let edit = EditTool;
        let refused = edit
            .execute(
                json!({"path": "sample.txt", "old_string": "external", "new_string": "changed"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(refused.is_error);
        assert!(refused
            .content
            .contains("file changed since last read — re-read first"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "external\n");
        read.execute(json!({"path": "sample.txt"}), &ctx)
            .await
            .unwrap();
        let allowed = edit
            .execute(
                json!({"path": "sample.txt", "old_string": "external", "new_string": "changed"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!allowed.is_error);
        assert_eq!(fs::read_to_string(&file).unwrap(), "changed\n");
        fs::write(&file, "external2\n").unwrap();
        let forced = edit
            .execute(
                json!({"path": "sample.txt", "old_string": "external2", "new_string": "forced", "force": true}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!forced.is_error);
        assert_eq!(fs::read_to_string(&file).unwrap(), "forced\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn write_guard_and_new_files() {
        let dir = temp_dir("stale-write");
        let ctx = ToolContext::new(&dir);
        let write = WriteTool;
        let created = write
            .execute(json!({"path": "new.txt", "content": "new\n"}), &ctx)
            .await
            .unwrap();
        assert!(!created.is_error);
        assert_eq!(fs::read_to_string(dir.join("new.txt")).unwrap(), "new\n");
        fs::write(dir.join("unread.txt"), "old\n").unwrap();
        let overwritten = write
            .execute(json!({"path": "unread.txt", "content": "newer\n"}), &ctx)
            .await
            .unwrap();
        assert!(!overwritten.is_error);
        let read = ReadTool;
        read.execute(json!({"path": "unread.txt"}), &ctx)
            .await
            .unwrap();
        fs::write(dir.join("unread.txt"), "external\n").unwrap();
        let refused = write
            .execute(json!({"path": "unread.txt", "content": "clobber\n"}), &ctx)
            .await
            .unwrap();
        assert!(refused.is_error);
        assert!(refused
            .content
            .contains("file changed since last read — re-read first"));
        assert_eq!(
            fs::read_to_string(dir.join("unread.txt")).unwrap(),
            "external\n"
        );
        let forced = write
            .execute(
                json!({"path": "unread.txt", "content": "forced\n", "force": true}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!forced.is_error);
        assert_eq!(
            fs::read_to_string(dir.join("unread.txt")).unwrap(),
            "forced\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn refuses_to_edit_a_binary_file() {
        let dir = temp_dir("binary");
        let ctx = ToolContext::new(&dir);
        let bytes: Vec<u8> = vec![0x89, 0x50, 0x4e, 0x47, 0xff, 0xfe];
        fs::write(dir.join("blob.bin"), &bytes).unwrap();
        let edit = EditTool;
        let output = edit
            .execute(
                json!({"path": "blob.bin", "old_string": "a", "new_string": "b"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output
            .content
            .contains("binary file: blob.bin is not valid UTF-8 (6 bytes)"));
        assert_eq!(fs::read(dir.join("blob.bin")).unwrap(), bytes);
        let _ = fs::remove_dir_all(&dir);
    }
}
