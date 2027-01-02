use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::ast;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn resolve_path(
    ctx: &ToolContext,
    path: &str,
    mode: tipple_sandbox::PathMode,
) -> Result<PathBuf, ToolError> {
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
            .check_path(&resolved.to_string_lossy(), mode)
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

fn json_output(result: Value, title: &str) -> ToolOutput {
    let content = serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
    ToolOutput::new(
        content.clone(),
        ToolDisplay::new(ToolKind::Other, title).with_preview(preview_content(content)),
    )
}

pub struct AstSearchTool;

#[async_trait::async_trait]
impl Tool for AstSearchTool {
    fn name(&self) -> &str {
        "ast_search"
    }

    fn description(&self) -> &str {
        "Run a tree-sitter structural query across Rust, TypeScript/JavaScript, Python, or Go files and return capture matches"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "tree-sitter S-expression query with named captures"},
                "path": {"type": "string", "description": "Optional workspace-relative file or directory to search"},
                "glob": {"type": "string", "description": "Optional workspace-relative glob filter"}
            },
            "required": ["query"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let query = input
            .get("query")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("query is required".to_string()))?;
        let path = match input.get("path").and_then(Value::as_str) {
            Some(path) => Some(resolve_path(ctx, path, tipple_sandbox::PathMode::Read)?),
            None => None,
        };
        let glob = input.get("glob").and_then(Value::as_str);
        let root = workspace_root(ctx);
        match ast::structural_search(root, query, path.as_deref(), glob) {
            Ok(result) => Ok(json_output(result, "ast search")),
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "ast_search", message)),
        }
    }
}

pub struct AstEditTool;

#[async_trait::async_trait]
impl Tool for AstEditTool {
    fn name(&self) -> &str {
        "ast_edit"
    }

    fn description(&self) -> &str {
        "Apply AST-aware edits: replace a query capture with a template, or rename an identifier across matched files"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["replace", "rename"]},
                "path": {"type": "string", "description": "Workspace-relative file or directory"},
                "glob": {"type": "string", "description": "Optional glob filter for rename"},
                "query": {"type": "string", "description": "tree-sitter query for replace"},
                "capture": {"type": "string", "description": "Capture name whose node is replaced"},
                "replacement": {"type": "string", "description": "Replacement text; {capture} placeholders expand to sibling captures"},
                "from": {"type": "string", "description": "Identifier to rename for action=rename"},
                "to": {"type": "string", "description": "New identifier for action=rename"},
                "write": {"type": "boolean", "description": "Write changes to disk (default true)"}
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("replace");
        let write = input.get("write").and_then(Value::as_bool).unwrap_or(true);
        let root = workspace_root(ctx);
        let mode = if write {
            tipple_sandbox::PathMode::Write
        } else {
            tipple_sandbox::PathMode::Read
        };
        match action {
            "replace" => {
                let path_text = input
                    .get("path")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArgs("path is required".to_string()))?;
                let path = resolve_path(ctx, path_text, mode)?;
                let query = input
                    .get("query")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArgs("query is required".to_string()))?;
                let capture = input
                    .get("capture")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArgs("capture is required".to_string()))?;
                let replacement = input
                    .get("replacement")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match ast::replace_capture(&path, query, capture, replacement, write) {
                    Ok(result) => Ok(json_output(result, "ast replace")),
                    Err(message) => Ok(ToolOutput::error(ToolKind::Other, "ast_edit", message)),
                }
            }
            "rename" => {
                let from = input
                    .get("from")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| ToolError::InvalidArgs("from is required".to_string()))?;
                let to = input
                    .get("to")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                    .ok_or_else(|| ToolError::InvalidArgs("to is required".to_string()))?;
                if !ast::valid_identifier(from.trim()) {
                    return Err(ToolError::InvalidArgs(format!(
                        "from `{from}` is not a valid identifier"
                    )));
                }
                if !ast::valid_identifier(to.trim()) {
                    return Err(ToolError::InvalidArgs(format!(
                        "to `{to}` is not a valid identifier"
                    )));
                }
                let path = match input.get("path").and_then(Value::as_str) {
                    Some(path) => Some(resolve_path(ctx, path, tipple_sandbox::PathMode::Read)?),
                    None => None,
                };
                let glob = input.get("glob").and_then(Value::as_str);
                let targets = match ast::target_files(root, path.as_deref(), glob) {
                    Ok(targets) => targets,
                    Err(message) => {
                        return Ok(ToolOutput::error(ToolKind::Other, "ast_edit", message));
                    }
                };
                if targets.is_empty() {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "ast_edit",
                        "no supported source files matched",
                    ));
                }
                let mut files = Vec::new();
                let mut renamed = 0usize;
                for target in targets {
                    if write {
                        ctx.check_path(&target.to_string_lossy(), tipple_sandbox::PathMode::Write)?;
                    }
                    match ast::rename_identifier(&target, from, to, write) {
                        Ok(result) => {
                            renamed +=
                                result.get("renamed").and_then(Value::as_u64).unwrap_or(0) as usize;
                            if result.get("renamed").and_then(Value::as_u64).unwrap_or(0) > 0 {
                                files.push(result);
                            }
                        }
                        Err(message) => {
                            return Ok(ToolOutput::error(ToolKind::Other, "ast_edit", message));
                        }
                    }
                }
                Ok(json_output(
                    json!({
                        "action": "rename",
                        "from": from,
                        "to": to,
                        "renamed": renamed,
                        "written": write && renamed > 0,
                        "files": files,
                    }),
                    "ast rename",
                ))
            }
            other => Ok(ToolOutput::error(
                ToolKind::Other,
                "ast_edit",
                format!("unknown ast_edit action `{other}`"),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn ctx() -> ToolContext {
        let root = std::env::temp_dir().join(format!("tipple-ast-tool-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        ToolContext::new(&root)
    }

    fn temp_dir(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("tipple-tool-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[tokio::test]
    async fn ast_search_requires_a_query_and_a_safe_path() {
        let ctx = ctx();
        let missing = (&AstSearchTool as &dyn Tool)
            .execute(json!({}), &ctx)
            .await
            .unwrap_err();
        assert!(
            matches!(missing, ToolError::InvalidArgs(ref message) if message == "query is required"),
            "{missing:?}"
        );

        for path in ["", " -x", "../escape.rs", "/etc/passwd", "src/\0bad.rs"] {
            let refused = (&AstSearchTool as &dyn Tool)
                .execute(json!({"query": "(identifier) @id", "path": path}), &ctx)
                .await
                .unwrap_err();
            assert!(
                matches!(refused, ToolError::InvalidArgs(_)),
                "path {path:?} was not refused: {refused:?}"
            );
        }
    }

    fn search_workspace(name: &str) -> (PathBuf, ToolContext) {
        let root =
            std::env::temp_dir().join(format!("tipple-ast-search-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/lib.rs"), "fn hello() { let value = 1; }\n").unwrap();
        let ctx = ToolContext::new(&root);
        (root, ctx)
    }

    #[tokio::test]
    async fn ast_search_finds_matches_in_the_workspace() {
        let (root, ctx) = search_workspace("finds-matches");
        let output = (&AstSearchTool as &dyn Tool)
            .execute(json!({"query": "(identifier) @id", "path": "src"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        let parsed: Value = serde_json::from_str(&output.content).expect("search JSON");
        assert!(
            parsed["count"].as_u64().unwrap_or(0) >= 1,
            "{}",
            output.content
        );
        assert_eq!(parsed["errors"].as_array().map(Vec::len), Some(0));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn ast_search_reports_query_errors_without_failing() {
        let (root, ctx) = search_workspace("query-errors");
        let output = (&AstSearchTool as &dyn Tool)
            .execute(json!({"query": "((((", "path": "src"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        let parsed: Value = serde_json::from_str(&output.content).expect("search JSON");
        assert!(
            parsed["errors"]
                .as_array()
                .map(|errors| !errors.is_empty())
                .unwrap_or(false),
            "{}",
            output.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn ast_edit_replace_requires_path_query_and_capture() {
        let ctx = ctx();
        let cases = [
            (json!({}), "path is required"),
            (json!({"path": "src/lib.rs"}), "query is required"),
            (
                json!({"path": "src/lib.rs", "query": "(identifier) @id"}),
                "capture is required",
            ),
        ];
        for (input, expected) in cases {
            let error = (&AstEditTool as &dyn Tool)
                .execute(input, &ctx)
                .await
                .unwrap_err();
            assert!(
                matches!(error, ToolError::InvalidArgs(ref message) if message == expected),
                "{error:?}"
            );
        }
    }

    #[tokio::test]
    async fn ast_edit_rename_requires_from_and_to() {
        let ctx = ctx();
        for input in [
            json!({"action": "rename"}),
            json!({"action": "rename", "from": "  "}),
            json!({"action": "rename", "from": "old"}),
            json!({"action": "rename", "from": "old", "to": " "}),
        ] {
            let error = (&AstEditTool as &dyn Tool)
                .execute(input.clone(), &ctx)
                .await
                .unwrap_err();
            assert!(
                matches!(error, ToolError::InvalidArgs(_)),
                "{input} -> {error:?}"
            );
        }
    }

    #[tokio::test]
    async fn ast_edit_rejects_an_unknown_action() {
        let output = (&AstEditTool as &dyn Tool)
            .execute(json!({"action": "explode"}), &ctx())
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("unknown ast_edit action `explode`"),
            "{}",
            output.content
        );
    }

    #[tokio::test]
    async fn ast_edit_rename_refuses_sensitive_write_targets() {
        let root = temp_dir("ast-deny");
        let ssh = root.join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        let target = ssh.join("keys.rs");
        std::fs::write(&target, "fn alpha() {}\n").unwrap();
        let sandbox = Arc::new(tipple_sandbox::Sandbox::new(&root).with_home_dir(&root));
        let ctx = ToolContext::new(root.clone()).with_sandbox(sandbox);
        let error = AstEditTool
            .execute(
                json!({"action": "rename", "path": ".ssh", "from": "alpha", "to": "beta"}),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("writes to ~/.ssh are forbidden"),
            "{error}"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "fn alpha() {}\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn ast_edit_reports_a_parse_error_instead_of_editing() {
        let root = temp_dir("ast-broken");
        let file = root.join("broken.rs");
        let broken = "fn alpha() {\n    let value = 1;\n";
        std::fs::write(&file, broken).unwrap();
        let sandbox = Arc::new(tipple_sandbox::Sandbox::new(&root));
        let ctx = ToolContext::new(root.clone()).with_sandbox(sandbox);
        let output = AstEditTool
            .execute(
                json!({
                    "action": "replace",
                    "path": "broken.rs",
                    "query": "(function_item name: (identifier) @name)",
                    "capture": "name",
                    "replacement": "beta"
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(output.is_error, "{}", output.content);
        assert!(output.content.contains("broken.rs"), "{}", output.content);
        assert!(
            output.content.contains("parse error at line"),
            "{}",
            output.content
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), broken);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn ast_edit_replace_keeps_writes_inside_the_workspace() {
        let root = temp_dir("ast-replace");
        let file = root.join("lib.rs");
        std::fs::write(&file, "fn hello() {}\n").unwrap();
        let sandbox = Arc::new(tipple_sandbox::Sandbox::new(&root));
        let ctx = ToolContext::new(root.clone()).with_sandbox(sandbox);
        let output = AstEditTool
            .execute(
                json!({
                    "action": "replace",
                    "path": "lib.rs",
                    "query": "(function_item name: (identifier) @name)",
                    "capture": "name",
                    "replacement": "greet"
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "fn greet() {}\n");
        let _ = std::fs::remove_dir_all(&root);
    }
}
