use std::path::Path;

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::audit;
use crate::quality;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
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

pub struct LintTool;

#[async_trait::async_trait]
impl Tool for LintTool {
    fn name(&self) -> &str {
        "lint"
    }

    fn description(&self) -> &str {
        "Run the project linter (cargo clippy, eslint, ruff, go vet, or a configured command) and return structured issues"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Optional command override for this run"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let config = tipple_config::load()
            .map(|config| config.tools.lint)
            .unwrap_or_default();
        let override_command = input
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or(if config.command.trim().is_empty() {
                None
            } else {
                Some(config.command.clone())
            });
        let cwd = workspace_root(ctx);
        match quality::run_lint(cwd, override_command.as_deref(), config.timeout).await {
            Ok(result) => {
                let content =
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, "lint")
                        .with_preview(preview_content(content)),
                ))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "lint", message)),
        }
    }
}

pub struct CoverageTool;

#[async_trait::async_trait]
impl Tool for CoverageTool {
    fn name(&self) -> &str {
        "coverage"
    }

    fn description(&self) -> &str {
        "Run the project coverage tool (cargo llvm-cov, pytest-cov, go cover, jest coverage, or a configured command) and summarise line coverage"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Optional command override for this run"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let config = tipple_config::load()
            .map(|config| config.tools.coverage)
            .unwrap_or_default();
        let override_command = input
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or(if config.command.trim().is_empty() {
                None
            } else {
                Some(config.command.clone())
            });
        let cwd = workspace_root(ctx);
        match quality::run_coverage(cwd, override_command.as_deref(), config.timeout).await {
            Ok(result) => {
                let content =
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, "coverage")
                        .with_preview(preview_content(content)),
                ))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "coverage", message)),
        }
    }
}

pub struct DependencyAuditTool;

#[async_trait::async_trait]
impl Tool for DependencyAuditTool {
    fn name(&self) -> &str {
        "dependency_audit"
    }

    fn description(&self) -> &str {
        "Run the project dependency audit (cargo audit, npm audit, pip-audit, or a configured command) and return known vulnerabilities with severity, fixed versions, and advisory links"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "command": {"type": "string", "description": "Optional command override for this run"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let config = tipple_config::load()
            .map(|config| config.tools.audit)
            .unwrap_or_default();
        let override_command = input
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or(if config.command.trim().is_empty() {
                None
            } else {
                Some(config.command.clone())
            });
        let cwd = workspace_root(ctx);
        match audit::run_audit(cwd, override_command.as_deref(), config.timeout).await {
            Ok(result) => {
                let content =
                    serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, "dependency_audit")
                        .with_preview(preview_content(content)),
                ))
            }
            Err(message) => Ok(ToolOutput::error(
                ToolKind::Other,
                "dependency_audit",
                message,
            )),
        }
    }
}
