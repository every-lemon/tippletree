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
        "Query language server diagnostics, hover, definition, symbols, references, rename, or code actions for TypeScript, Python, Go, or Rust files"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["diagnostics", "hover", "definition", "symbols", "references", "rename", "code_action"]},
                "path": {"type": "string"},
                "files": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Files to check when action is diagnostics; each language server runs once for its files"
                },
                "line": {"type": "integer", "description": "1-based line number"},
                "character": {"type": "integer", "description": "0-based character column"},
                "new_name": {"type": "string", "description": "New symbol name for rename"},
                "title": {"type": "string", "description": "Code action title to apply; omit to list actions"},
                "index": {"type": "integer", "description": "Code action index from the listing to apply"},
                "apply": {"type": "boolean", "description": "Apply the returned workspace edits in place (default true); false returns the raw edit"}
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
        let result = if action == "references" || action == "rename" {
            if line.is_none() || character.is_none() {
                return Err(ToolError::InvalidArgs(
                    "line and character are required for references and rename".to_string(),
                ));
            }
            let new_name = input.get("new_name").and_then(Value::as_str);
            let apply = input.get("apply").and_then(Value::as_bool).unwrap_or(true);
            let sandbox = ctx.sandbox.clone();
            let write_check = move |target: &Path| -> Result<(), String> {
                match &sandbox {
                    Some(sandbox) => sandbox
                        .check_path(&target.to_string_lossy(), tipple_sandbox::PathMode::Write)
                        .map(|_| ())
                        .map_err(|err| err.to_string()),
                    None => Ok(()),
                }
            };
            lsp_support::lsp_refactor(
                &cwd,
                action,
                &path,
                line,
                character,
                new_name,
                apply,
                Some(&write_check),
            )
            .await
        } else if action == "code_action" {
            let title = input.get("title").and_then(Value::as_str);
            let index = input
                .get("index")
                .and_then(Value::as_u64)
                .map(|value| value as usize);
            let apply = input.get("apply").and_then(Value::as_bool).unwrap_or(true);
            let sandbox = ctx.sandbox.clone();
            let write_check = move |target: &Path| -> Result<(), String> {
                match &sandbox {
                    Some(sandbox) => sandbox
                        .check_path(&target.to_string_lossy(), tipple_sandbox::PathMode::Write)
                        .map(|_| ())
                        .map_err(|err| err.to_string()),
                    None => Ok(()),
                }
            };
            lsp_support::lsp_code_action(
                &cwd,
                &path,
                line,
                character,
                title,
                index,
                apply,
                Some(&write_check),
            )
            .await
        } else {
            lsp_support::lsp_action(&cwd, action, &path, line, character).await
        };
        match result {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-lsp-tool-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[tokio::test]
    async fn rejects_missing_path_and_escaping_paths() {
        let root = temp_dir("args");
        std::fs::write(root.join("demo.rs"), "fn main() {}\n").unwrap();
        let ctx = ToolContext::new(&root);
        let tool = LspTool;
        let missing = tool
            .execute(json!({"action": "hover"}), &ctx)
            .await
            .unwrap_err();
        assert!(missing.to_string().contains("path is required"));
        let escaping = tool
            .execute(json!({"action": "hover", "path": "../outside.rs"}), &ctx)
            .await
            .unwrap_err();
        assert!(escaping.to_string().contains("inside the workspace"));
        let absolute = tool
            .execute(json!({"action": "hover", "path": "/etc/passwd"}), &ctx)
            .await
            .unwrap_err();
        assert!(absolute.to_string().contains("inside the workspace"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn references_and_rename_require_a_position() {
        let root = temp_dir("position");
        std::fs::write(root.join("demo.rs"), "fn alpha() {}\n").unwrap();
        let ctx = ToolContext::new(&root);
        let tool = LspTool;
        for action in ["references", "rename"] {
            let error = tool
                .execute(json!({"action": action, "path": "demo.rs"}), &ctx)
                .await
                .unwrap_err();
            assert!(error
                .to_string()
                .contains("line and character are required"));
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
