use std::fs;

use serde_json::{json, Value};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use tipple_sandbox::PathMode;
use crate::util::{line_diff, path_to_display};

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
                "replace_all": {"type": "boolean", "description": "Replace every occurrence"}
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
        let full_path = ctx.check_path(path, PathMode::Write)?;
        let original = match fs::read_to_string(&full_path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(ToolOutput::error(
                    ToolKind::Edit,
                    path.to_string(),
                    format!("file not found: {path}"),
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
        fs::write(&full_path, &updated).map_err(|err| ToolError::Io(err.to_string()))?;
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
