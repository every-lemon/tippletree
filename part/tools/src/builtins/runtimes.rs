use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

use crate::registry::Tool;
use crate::runtimes;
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

pub struct RuntimeDetectTool;

#[async_trait::async_trait]
impl Tool for RuntimeDetectTool {
    fn name(&self) -> &str {
        "runtime_detect"
    }

    fn description(&self) -> &str {
        "Detect installed language runtimes (nvm, pyenv, uv, rustup, mise), the versions the project requests (.nvmrc, package.json engines, .python-version, pyproject, rust-toolchain.toml, go.mod), which installed runtime satisfies each request, and the PATH that command tools should use"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Optional subdirectory relative to the workspace root"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let root = match resolve_dir(ctx, &input) {
            Ok(dir) => dir,
            Err(message) => {
                return Ok(ToolOutput::error(
                    ToolKind::Other,
                    "runtime detect",
                    message,
                ))
            }
        };
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/"));
        let (installed, requirements, resolutions) = runtimes::detect_all(&root, &home);
        let current_path = std::env::var("PATH").unwrap_or_default();
        let path_prepend = runtimes::path_prepend(&root, &home, &current_path);
        let content = serde_json::to_string_pretty(&json!({
            "root": root.to_string_lossy(),
            "installed": installed,
            "requirements": requirements,
            "resolutions": resolutions,
            "path_prepend": path_prepend,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        let resolved_count = resolutions
            .iter()
            .filter(|resolution| resolution.resolved.is_some())
            .count();
        let preview = format!(
            "{} installed, {} requested, {resolved_count} resolved",
            installed.len(),
            requirements.len()
        );
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Other, "runtime detect").with_preview(preview),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-runtime-tool-{label}-{}-{}",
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
    async fn reports_requirements_and_resolutions() {
        let root = temp_dir("detect");
        std::fs::write(root.join(".nvmrc"), "22\n").unwrap();
        let ctx = ToolContext::new(root.clone());
        let output = RuntimeDetectTool.execute(json!({}), &ctx).await.unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("\".nvmrc\""));
        assert!(output.content.contains("\"node\""));
        assert!(output
            .display
            .preview
            .unwrap_or_default()
            .contains("1 requested"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_parent_traversal_in_path() {
        let root = temp_dir("traversal");
        let ctx = ToolContext::new(root.clone());
        let output = RuntimeDetectTool
            .execute(json!({"path": "../outside"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("inside the workspace"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
