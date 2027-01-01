use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::lsp_support;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn resolve_file(ctx: &ToolContext, path: &str) -> Result<PathBuf, ToolError> {
    let trimmed = path.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.contains('\0') {
        return Err(ToolError::InvalidArgs("invalid file path".to_string()));
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute()
        || candidate.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(ToolError::InvalidArgs(
            "path must stay inside the workspace".to_string(),
        ));
    }
    let resolved = workspace_root(ctx).join(candidate);
    if let Some(sandbox) = &ctx.sandbox {
        sandbox
            .check_path(&resolved.to_string_lossy(), tipple_sandbox::PathMode::Read)
            .map_err(|err| ToolError::Denied(err.to_string()))?;
    }
    Ok(resolved)
}

fn preview_content(content: String) -> String {
    content
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(120)
        .collect()
}

pub struct LspTool;

#[async_trait::async_trait]
impl Tool for LspTool {
    fn name(&self) -> &str {
        "lsp"
    }

    fn description(&self) -> &str {
        "Query language server diagnostics, hover, definition, or document symbols for TypeScript, Python, Go, or Rust files"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["diagnostics", "hover", "definition", "symbols"]},
                "path": {"type": "string"},
                "files": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Files to check when action is diagnostics; each language server runs once for its files"
                },
                "line": {"type": "integer", "description": "1-based line number"},
                "character": {"type": "integer", "description": "0-based character column"}
            },
            "required": ["action"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("diagnostics");
        let cwd = workspace_root(ctx).to_path_buf();
        if action == "diagnostics" {
            if let Some(items) = input.get("files").and_then(Value::as_array) {
                let mut files = Vec::new();
                for item in items {
                    let text = item.as_str().ok_or_else(|| {
                        ToolError::InvalidArgs("files must be strings".to_string())
                    })?;
                    files.push(resolve_file(ctx, text)?);
                }
                return match lsp_support::diagnostics_for_files(&cwd, &files).await {
                    Ok(result) => {
                        let content = serde_json::to_string_pretty(&result)
                            .unwrap_or_else(|_| "{}".to_string());
                        Ok(ToolOutput::new(
                            content.clone(),
                            ToolDisplay::new(ToolKind::Other, "lsp diagnostics")
                                .with_preview(preview_content(content)),
                        ))
                    }
                    Err(message) => Ok(ToolOutput::error(ToolKind::Other, "lsp", message)),
                };
            }
        }
        let path_text = input
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("path is required".to_string()))?;
        let path = resolve_file(ctx, path_text)?;
        let line = input
            .get("line")
            .and_then(Value::as_u64)
            .map(|value| value.saturating_sub(1) as u32);
        let character = input
            .get("character")
            .and_then(Value::as_u64)
            .map(|value| value as u32);
        match lsp_support::lsp_action(&cwd, action, &path, line, character).await {
            Ok(result) => {
                let content =
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("lsp {action}"))
                        .with_preview(preview_content(content)),
                ))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "lsp", message)),
        }
    }
}
