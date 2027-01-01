use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilityReport {
    pub provider: String,
    pub model: String,
    pub context_window: u32,
    pub max_output_tokens: Option<u32>,
    pub supports_tools: bool,
    pub supports_images: bool,
    pub input_cost_per_million: Option<f64>,
    pub output_cost_per_million: Option<f64>,
}

pub fn supports_tools(provider: &str) -> bool {
    matches!(
        provider.trim().to_ascii_lowercase().as_str(),
        "anthropic"
            | "openai"
            | "openrouter"
            | "groq"
            | "deepseek"
            | "xai"
            | "mistral"
            | "together"
            | "gemini"
            | "azure"
            | "ollama"
            | "bedrock"
            | "copilot"
            | "vertex"
    )
}

pub fn probe_capabilities(provider: &str, model: &str) -> CapabilityReport {
    let provider = provider.trim().to_ascii_lowercase();
    let model = model.trim().to_string();
    let info = tipple_provider::model_with_fallback(&provider, &model);
    CapabilityReport {
        supports_tools: supports_tools(&provider),
        supports_images: tipple_provider::supports_images(&provider, &model),
        context_window: info.context_window,
        max_output_tokens: info.max_output_tokens,
        input_cost_per_million: info.input_cost_per_million,
        output_cost_per_million: info.output_cost_per_million,
        provider,
        model,
    }
}

pub fn format_capabilities(report: &CapabilityReport) -> String {
    let mut lines = vec![
        format!("provider: {}", report.provider),
        format!("model: {}", report.model),
        format!(
            "context window: {}",
            if report.context_window > 0 {
                format!("{} tokens", report.context_window)
            } else {
                "unknown".to_string()
            }
        ),
        format!(
            "max output tokens: {}",
            report
                .max_output_tokens
                .map(|value| value.to_string())
                .unwrap_or_else(|| "unknown".to_string())
        ),
        format!(
            "tool calling: {}",
            if report.supports_tools { "yes" } else { "no" }
        ),
        format!(
            "image input: {}",
            if report.supports_images { "yes" } else { "no" }
        ),
    ];
    if let (Some(input), Some(output)) = (
        report.input_cost_per_million,
        report.output_cost_per_million,
    ) {
        lines.push(format!(
            "pricing: ${input:.2}/M input · ${output:.2}/M output"
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_known_model_capabilities() {
        let report = probe_capabilities("Anthropic", "claude-sonnet-4-5");
        assert_eq!(report.provider, "anthropic");
        assert!(report.supports_tools);
        assert!(report.supports_images);
        assert!(report.context_window > 0);
        let text = format_capabilities(&report);
        assert!(text.contains("context window:"));
        assert!(text.contains("tool calling: yes"));
        let unknown = probe_capabilities("unknown-provider", "mystery");
        assert!(!unknown.supports_tools);
        assert!(!unknown.supports_images);
    }
}
