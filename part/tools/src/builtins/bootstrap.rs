use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

use crate::bootstrap;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn resolve_dir(ctx: &ToolContext, input: &Value) -> Result<PathBuf, String> {
    let root = workspace_root(ctx);
    let Some(path) = input
        .get("path")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(root.to_path_buf());
    };
    let candidate = Path::new(path);
    if candidate.is_absolute()
        || candidate
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return Err("path must stay inside the workspace".to_string());
    }
    let resolved = root.join(candidate);
    if let Some(sandbox) = &ctx.sandbox {
        sandbox
            .check_path(&resolved.to_string_lossy(), PathMode::Read)
            .map_err(|err| err.to_string())?;
    }
    Ok(resolved)
}

pub struct ToolchainBootstrapTool;

#[async_trait::async_trait]
impl Tool for ToolchainBootstrapTool {
    fn name(&self) -> &str {
        "toolchain_bootstrap"
    }

    fn description(&self) -> &str {
        "Detect missing Rust, Node.js, Python, and Go toolchains and offer to install them with rustup, nvm, uv, or the Go tarball; returns a plan first and only runs installers with confirm: true and an approved permission prompt"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "runtime": {"type": "string", "description": "rust, node, python, go, missing (default), or all"},
                "dry_run": {"type": "boolean", "description": "Return the install plan without running it"},
                "confirm": {"type": "boolean", "description": "Must be true to run the installers"},
                "path": {"type": "string", "description": "Optional subdirectory relative to the workspace root"},
                "timeout_ms": {"type": "integer", "description": "Installer timeout in milliseconds"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let cwd = match resolve_dir(ctx, &input) {
            Ok(dir) => dir,
            Err(message) => {
                return Ok(ToolOutput::error(
                    ToolKind::Other,
                    "toolchain bootstrap",
                    message,
                ))
            }
        };
        let path_env = std::env::var("PATH").unwrap_or_default();
        let requested = input.get("runtime").and_then(Value::as_str);
        let dry_run = input
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let confirm = input
            .get("confirm")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let timeout_ms = input.get("timeout_ms").and_then(Value::as_u64).unwrap_or(0);
        match bootstrap::plan_bootstrap(&cwd, &path_env, requested, dry_run, confirm, timeout_ms)
            .await
        {
            Ok(report) => {
                let content =
                    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "{}".to_string());
                let display = ToolDisplay::new(ToolKind::Other, "toolchain bootstrap")
                    .with_preview(summarize(&report));
                let failed = report
                    .get("results")
                    .and_then(Value::as_array)
                    .map(|results| {
                        results
                            .iter()
                            .any(|result| result.get("ok").and_then(Value::as_bool) == Some(false))
                    })
                    .unwrap_or(false);
                if failed {
                    Ok(ToolOutput {
                        content,
                        is_error: true,
                        display,
                        images: Vec::new(),
                        usage: None,
                        cost_usd: None,
                    })
                } else {
                    Ok(ToolOutput::new(content, display))
                }
            }
            Err(message) => Ok(ToolOutput::error(
                ToolKind::Other,
                "toolchain bootstrap",
                message,
            )),
        }
    }
}

fn summarize(report: &Value) -> String {
    if let Some(plan) = report.get("plan").and_then(Value::as_array) {
        let names: Vec<String> = plan
            .iter()
            .filter_map(|item| item.get("runtime").and_then(Value::as_str))
            .map(|name| name.to_string())
            .collect();
        if names.is_empty() {
            return "all toolchains already installed".to_string();
        }
        return format!("plan: install {}", names.join(", "));
    }
    let still_missing: Vec<String> = report
        .get("still_missing")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(|name| name.to_string())
                .collect()
        })
        .unwrap_or_default();
    if still_missing.is_empty() {
        "installers finished".to_string()
    } else {
        format!("still missing: {}", still_missing.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-bootstrap-tool-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn dry_run_lists_the_install_plan() {
        let root = temp_dir("plan");
        let ctx = ToolContext::new(root.clone());
        let output = ToolchainBootstrapTool
            .execute(json!({"runtime": "rust", "dry_run": true}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert!(output.content.contains("sh.rustup.rs"));
        assert!(output
            .display
            .preview
            .unwrap_or_default()
            .contains("plan: install rust"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_unknown_runtime() {
        let root = temp_dir("unknown");
        let ctx = ToolContext::new(root.clone());
        let output = ToolchainBootstrapTool
            .execute(json!({"runtime": "java", "dry_run": true}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("unknown runtime"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_parent_traversal() {
        let root = temp_dir("traversal");
        let ctx = ToolContext::new(root.clone());
        let output = ToolchainBootstrapTool
            .execute(json!({"path": "../up", "dry_run": true}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("inside the workspace"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
