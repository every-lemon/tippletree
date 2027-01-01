use serde_json::{json, Value};
use tipple_config::Permission;

use crate::capability::{format_capabilities, probe_capabilities};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

pub struct ProbeCapabilitiesTool;

#[async_trait::async_trait]
impl Tool for ProbeCapabilitiesTool {
    fn name(&self) -> &str {
        "probe_capabilities"
    }

    fn description(&self) -> &str {
        "Report a model's context window, tool-calling support, and image input support"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "provider": {"type": "string", "description": "Provider name; defaults to [general] default_provider"},
                "model": {"type": "string", "description": "Model id; defaults to [general] default_model"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let config = tipple_config::load().unwrap_or_default();
        let provider = input
            .get("provider")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| config.general.default_provider.clone())
            .unwrap_or_else(|| "anthropic".to_string());
        let model = input
            .get("model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .or_else(|| config.general.default_model.clone())
            .ok_or_else(|| {
                ToolError::InvalidArgs(
                    "model is required (pass model or set general.default_model)".to_string(),
                )
            })?;
        let report = probe_capabilities(&provider, &model);
        let text = format_capabilities(&report);
        Ok(ToolOutput::new(
            text,
            ToolDisplay::new(
                ToolKind::Other,
                format!("capabilities: {}/{}", report.provider, report.model),
            ),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tool_reports_capabilities_for_explicit_model() {
        let ctx = ToolContext::new(".");
        let output = ProbeCapabilitiesTool
            .execute(
                json!({"provider": "anthropic", "model": "claude-sonnet-4-5"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("context window:"));
        assert!(output.content.contains("tool calling: yes"));
    }
}
