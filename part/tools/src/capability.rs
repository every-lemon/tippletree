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

    #[test]
    fn trims_and_lowercases_the_provider_while_probing() {
        let report = probe_capabilities("  Anthropic  ", "  claude-sonnet-4-5  ");
        assert_eq!(report.provider, "anthropic");
        assert_eq!(report.model, "claude-sonnet-4-5");
        assert!(report.supports_tools);
    }

    #[test]
    fn recognizes_every_tool_capable_provider_and_rejects_the_rest() {
        for provider in [
            "anthropic",
            "openai",
            "openrouter",
            "groq",
            "deepseek",
            "xai",
            "mistral",
            "together",
            "gemini",
            "azure",
            "ollama",
            "bedrock",
            "copilot",
            "vertex",
            "OPENAI",
            "  Gemini  ",
        ] {
            assert!(supports_tools(provider), "{provider}");
        }
        for provider in ["", "unknown-provider", "anthropic-proxy", "open ai"] {
            assert!(!supports_tools(provider), "{provider}");
        }
    }

    #[test]
    fn formats_unknown_capabilities_without_inventing_pricing() {
        let report = CapabilityReport {
            provider: "custom".to_string(),
            model: "mystery".to_string(),
            context_window: 0,
            max_output_tokens: None,
            supports_tools: false,
            supports_images: false,
            input_cost_per_million: None,
            output_cost_per_million: None,
        };
        let text = format_capabilities(&report);
        assert!(text.contains("context window: unknown"), "{text}");
        assert!(text.contains("max output tokens: unknown"), "{text}");
        assert!(text.contains("tool calling: no"), "{text}");
        assert!(text.contains("image input: no"), "{text}");
        assert!(!text.contains("pricing:"), "{text}");
    }

    #[test]
    fn formats_pricing_only_when_both_rates_are_known() {
        let priced = CapabilityReport {
            provider: "anthropic".to_string(),
            model: "claude-sonnet-4-5".to_string(),
            context_window: 200_000,
            max_output_tokens: Some(64_000),
            supports_tools: true,
            supports_images: true,
            input_cost_per_million: Some(3.0),
            output_cost_per_million: Some(15.0),
        };
        let text = format_capabilities(&priced);
        assert!(
            text.contains("pricing: $3.00/M input · $15.00/M output"),
            "{text}"
        );
        assert!(text.contains("context window: 200000 tokens"), "{text}");
        let half_priced = CapabilityReport {
            output_cost_per_million: None,
            ..priced
        };
        assert!(!format_capabilities(&half_priced).contains("pricing:"));
    }
}
