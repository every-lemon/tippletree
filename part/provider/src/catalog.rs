use crate::registry::{known_providers, ProviderCatalog};
use crate::types::ModelInfo;

fn model(
    provider: &str,
    id: &str,
    context_window: u32,
    max_output_tokens: u32,
    input_cost: f64,
    output_cost: f64,
) -> ModelInfo {
    ModelInfo {
        id: id.to_string(),
        provider: provider.to_string(),
        context_window,
        max_output_tokens: Some(max_output_tokens),
        input_cost_per_million: Some(input_cost),
        output_cost_per_million: Some(output_cost),
    }
}

pub fn curated_models() -> Vec<ModelInfo> {
    let mut models = Vec::new();
    for provider in known_providers() {
        models.extend(curated_models_for(provider));
    }
    models
}

pub fn curated_models_for(provider: &str) -> Vec<ModelInfo> {
    let provider = provider.trim().to_ascii_lowercase();
    match provider.as_str() {
        "anthropic" => vec![
            model("anthropic", "claude-opus-4-1", 200_000, 32_000, 15.0, 75.0),
            model("anthropic", "claude-sonnet-4-5", 200_000, 64_000, 3.0, 15.0),
            model("anthropic", "claude-haiku-4-5", 200_000, 64_000, 1.0, 5.0),
            model(
                "anthropic",
                "claude-3-5-haiku-latest",
                200_000,
                8_192,
                0.8,
                4.0,
            ),
        ],
        "openai" => vec![
            model("openai", "gpt-5", 400_000, 128_000, 1.25, 10.0),
            model("openai", "gpt-5-mini", 400_000, 128_000, 0.25, 2.0),
            model("openai", "gpt-4.1", 1_047_576, 32_768, 2.0, 8.0),
            model("openai", "gpt-4.1-mini", 1_047_576, 32_768, 0.4, 1.6),
            model("openai", "o4-mini", 200_000, 100_000, 1.1, 4.4),
        ],
        "gemini" => vec![
            model("gemini", "gemini-2.5-pro", 1_048_576, 65_536, 1.25, 10.0),
            model("gemini", "gemini-2.5-flash", 1_048_576, 65_536, 0.3, 2.5),
        ],
        "groq" => vec![
            model(
                "groq",
                "llama-3.3-70b-versatile",
                131_072,
                32_768,
                0.59,
                0.79,
            ),
            model("groq", "llama-3.1-8b-instant", 131_072, 8_192, 0.05, 0.08),
        ],
        "deepseek" => vec![
            model("deepseek", "deepseek-chat", 128_000, 8_192, 0.27, 1.1),
            model("deepseek", "deepseek-reasoner", 128_000, 65_536, 0.55, 2.19),
        ],
        "xai" => vec![
            model("xai", "grok-4", 256_000, 32_768, 3.0, 15.0),
            model("xai", "grok-3", 131_072, 16_384, 3.0, 15.0),
        ],
        "mistral" => vec![
            model("mistral", "mistral-large-latest", 131_072, 32_768, 2.0, 6.0),
            model("mistral", "codestral-latest", 256_000, 32_768, 0.3, 0.9),
        ],
        "together" => vec![model(
            "together",
            "meta-llama/Llama-3.3-70B-Instruct-Turbo",
            131_072,
            32_768,
            0.88,
            0.88,
        )],
        "openrouter" => vec![model(
            "openrouter",
            "openrouter/auto",
            128_000,
            8_192,
            0.0,
            0.0,
        )],
        "azure" => vec![
            model("azure", "gpt-4o", 128_000, 16_384, 2.5, 10.0),
            model("azure", "gpt-4o-mini", 128_000, 16_384, 0.15, 0.6),
            model("azure", "gpt-4.1", 1_047_576, 32_768, 2.0, 8.0),
            model("azure", "gpt-5", 400_000, 128_000, 1.25, 10.0),
        ],
        "bedrock" => vec![
            model(
                "bedrock",
                "anthropic.claude-sonnet-4-5-20250929-v1:0",
                200_000,
                64_000,
                3.0,
                15.0,
            ),
            model(
                "bedrock",
                "anthropic.claude-haiku-4-5-20251001-v1:0",
                200_000,
                64_000,
                1.0,
                5.0,
            ),
            model("bedrock", "amazon.nova-pro-v1:0", 300_000, 5_000, 0.8, 3.2),
            model(
                "bedrock",
                "amazon.nova-lite-v1:0",
                300_000,
                5_000,
                0.06,
                0.24,
            ),
            model(
                "bedrock",
                "amazon.nova-micro-v1:0",
                128_000,
                5_000,
                0.035,
                0.14,
            ),
        ],
        "copilot" => vec![
            model("copilot", "gpt-4o", 128_000, 16_384, 2.5, 10.0),
            model("copilot", "claude-3.5-sonnet", 200_000, 8_192, 3.0, 15.0),
            model("copilot", "o3-mini", 200_000, 100_000, 1.1, 4.4),
        ],
        "vertex" => vec![
            model("vertex", "gemini-2.5-pro", 1_048_576, 65_536, 1.25, 10.0),
            model("vertex", "gemini-2.5-flash", 1_048_576, 65_536, 0.3, 2.5),
            model("vertex", "gemini-2.0-flash", 1_048_576, 8_192, 0.15, 0.6),
            model("vertex", "gemini-1.5-pro", 2_097_152, 8_192, 1.25, 5.0),
            model("vertex", "gemini-1.5-flash", 1_048_576, 8_192, 0.075, 0.3),
        ],
        _ => Vec::new(),
    }
}

pub fn enrich_model(provider: &str, id: &str) -> Option<ModelInfo> {
    let models = curated_models_for(provider);
    if let Some(exact) = models
        .iter()
        .find(|candidate| candidate.id.eq_ignore_ascii_case(id.trim()))
    {
        return Some(exact.clone());
    }
    let provider_lower = provider.to_ascii_lowercase();
    let lower = id.trim().to_ascii_lowercase();
    let unprefixed = lower
        .strip_prefix(&format!("{provider_lower}/"))
        .or_else(|| lower.strip_prefix(&format!("{provider_lower}:")))
        .unwrap_or(&lower);
    models
        .into_iter()
        .filter(|candidate| {
            let candidate_id = candidate.id.to_ascii_lowercase();
            let matches_prefix = |prefix: &str, value: &str| {
                value == prefix
                    || value
                        .strip_prefix(prefix)
                        .map(|rest| {
                            rest.starts_with('-')
                                || rest.starts_with(':')
                                || rest.starts_with('@')
                                || rest.starts_with('.')
                        })
                        .unwrap_or(false)
            };
            matches_prefix(&candidate_id, unprefixed) || matches_prefix(unprefixed, &candidate_id)
        })
        .max_by_key(|candidate| candidate.id.len())
}

pub fn model_with_fallback(provider: &str, id: &str) -> ModelInfo {
    enrich_model(provider, id)
        .unwrap_or_else(|| ModelInfo::new(id, provider.trim().to_ascii_lowercase(), 0))
}

pub fn static_catalog() -> Vec<ProviderCatalog> {
    known_providers()
        .iter()
        .map(|provider| ProviderCatalog {
            provider: (*provider).to_string(),
            live: false,
            models: curated_models_for(provider),
            error: None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curated_models_cover_key_providers() {
        assert!(curated_models_for("anthropic")
            .iter()
            .any(|m| m.id == "claude-sonnet-4-5"));
        assert!(curated_models_for("openai").iter().any(|m| m.id == "gpt-5"));
        assert!(curated_models_for("gemini")
            .iter()
            .any(|m| m.id == "gemini-2.5-pro"));
        assert!(curated_models_for("deepseek")
            .iter()
            .any(|m| m.id == "deepseek-reasoner"));
        assert!(curated_models().len() >= 15);
    }

    #[test]
    fn curated_entries_carry_context_and_pricing() {
        let sonnet = enrich_model("anthropic", "claude-sonnet-4-5").unwrap();
        assert_eq!(sonnet.context_window, 200_000);
        assert_eq!(sonnet.input_cost_per_million, Some(3.0));
        assert_eq!(sonnet.output_cost_per_million, Some(15.0));
    }

    #[test]
    fn fallback_for_unknown_model_keeps_provider() {
        let info = model_with_fallback("ollama", "llama3.2");
        assert_eq!(info.id, "llama3.2");
        assert_eq!(info.provider, "ollama");
        assert_eq!(info.context_window, 0);
        assert_eq!(info.input_cost_per_million, None);
    }

    #[test]
    fn catalog_lookups_ignore_provider_case() {
        assert!(curated_models_for("Anthropic")
            .iter()
            .any(|model| model.id == "claude-sonnet-4-5"));
        let info = enrich_model("OpenAI", "GPT-4.1").unwrap();
        assert_eq!(info.input_cost_per_million, Some(2.0));
        assert_eq!(info.context_window, 1_047_576);
        assert_eq!(model_with_fallback("Ollama", "llama3.2").provider, "ollama");
    }

    #[test]
    fn static_catalog_lists_every_known_provider() {
        let catalog = static_catalog();
        assert_eq!(catalog.len(), known_providers().len());
        assert!(catalog.iter().any(|entry| entry.provider == "openai"));
        assert!(catalog
            .iter()
            .all(|entry| !entry.live && entry.error.is_none()));
    }
}
