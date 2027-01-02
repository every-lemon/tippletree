use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{json, Value};
use tipple_config::Permission;

use crate::commit::{format_secret_scan, scan_paths, scan_staged_or_all};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace(ctx: &ToolContext) -> PathBuf {
    ctx.sandbox
        .as_ref()
        .map(|sandbox| sandbox.workspace_root().to_path_buf())
        .unwrap_or_else(|| ctx.cwd.clone())
}

fn string_list(input: &Value, key: &str) -> Vec<String> {
    input
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub struct SecretScanTool;

#[async_trait]
impl Tool for SecretScanTool {
    fn name(&self) -> &str {
        "secret_scan"
    }

    fn description(&self) -> &str {
        "Scan staged changes, or given files and directories, for potential secrets before committing"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "paths": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Files or directories to scan; defaults to the staged diff"
                },
                "include_unstaged": {"type": "boolean", "description": "Scan the whole working tree diff"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let cwd = workspace(ctx);
        let paths = string_list(&input, "paths");
        let report = if paths.is_empty() {
            let include_unstaged = input
                .get("include_unstaged")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            match scan_staged_or_all(&cwd, include_unstaged) {
                Ok(report) => report,
                Err(error) => return Ok(ToolOutput::error(ToolKind::Other, "secret_scan", error)),
            }
        } else {
            let mut resolved = Vec::with_capacity(paths.len());
            for path in &paths {
                match ctx.check_path(path, tipple_sandbox::PathMode::Read) {
                    Ok(full) => resolved.push(full.to_string_lossy().to_string()),
                    Err(err) => {
                        return Ok(ToolOutput::error(
                            ToolKind::Other,
                            "secret_scan",
                            err.to_string(),
                        ))
                    }
                }
            }
            match scan_paths(&cwd, &resolved) {
                Ok(report) => report,
                Err(error) => return Ok(ToolOutput::error(ToolKind::Other, "secret_scan", error)),
            }
        };
        Ok(ToolOutput::new(
            format_secret_scan(&report),
            ToolDisplay::new(
                ToolKind::Other,
                format!("secret_scan · {} finding(s)", report.findings.len()),
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tipple_sandbox::Sandbox;

    #[tokio::test]
    async fn secret_scan_rejects_paths_outside_the_workspace() {
        let base = std::env::temp_dir().join(format!("tipple-secret-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("key.txt"),
            "ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
        )
        .unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, workspace.join("link")).unwrap();
        let sandbox = Arc::new(Sandbox::new(workspace.clone()));
        let ctx = ToolContext::new(workspace.clone()).with_sandbox(sandbox);
        let resolved = ctx
            .check_path("link/key.txt", tipple_sandbox::PathMode::Read)
            .unwrap_err();
        assert!(resolved.to_string().contains("outside workspace"));
        let outcome = SecretScanTool
            .execute(
                json!({"paths": [outside.to_string_lossy().to_string()]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(outcome.is_error);
        assert!(outcome.content.contains("outside workspace"));
        let scanned = SecretScanTool
            .execute(json!({"paths": ["link"]}), &ctx)
            .await
            .unwrap();
        assert!(scanned.is_error);
        let _ = std::fs::remove_dir_all(&base);
    }
}
