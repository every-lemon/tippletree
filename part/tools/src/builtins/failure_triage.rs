use serde_json::{json, Value};
use tipple_config::Permission;

use crate::failure_triage::classify_failure;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

pub struct TriageFailureTool;

#[async_trait::async_trait]
impl Tool for TriageFailureTool {
    fn name(&self) -> &str {
        "triage_failure"
    }

    fn description(&self) -> &str {
        "Classify a command or build failure into a category with likely causes and next steps"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "output": {"type": "string", "description": "Captured stdout/stderr of the failed command"},
                "command": {"type": "string", "description": "The command that failed"},
                "exit_code": {"type": "integer", "description": "Process exit code"}
            },
            "required": ["output"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let output = input
            .get("output")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("output is required".to_string()))?;
        let command = input
            .get("command")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let exit_code = input
            .get("exit_code")
            .and_then(Value::as_i64)
            .and_then(|value| i32::try_from(value).ok());
        let triage = classify_failure(output, command, exit_code);
        let mut text = format!(
            "failure category: {}\nsummary: {}",
            triage.category.as_str(),
            triage.summary
        );
        if let Some(command) = &triage.command {
            text.push_str(&format!("\ncommand: {command}"));
        }
        if let Some(code) = triage.exit_code {
            text.push_str(&format!("\nexit code: {code}"));
        }
        if !triage.hints.is_empty() {
            text.push_str("\nnext steps:");
            for hint in &triage.hints {
                text.push_str(&format!("\n- {hint}"));
            }
        }
        Ok(ToolOutput::new(
            text,
            ToolDisplay::new(
                ToolKind::Other,
                format!("failure triage: {}", triage.category.as_str()),
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tool_reports_category_and_next_steps() {
        let ctx = ToolContext::new(".");
        let output = TriageFailureTool
            .execute(
                json!({"output": "error[E0308]: mismatched types\n", "command": "cargo check", "exit_code": 101}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("failure category: build"));
        assert!(output.content.contains("command: cargo check"));
        assert!(output.content.contains("next steps:"));
    }
}
