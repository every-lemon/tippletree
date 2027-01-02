use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use tipple_config::{env_var_for_provider, resolve_api_key_with_store, Config};

use crate::anthropic::AnthropicProvider;
use crate::bedrock::BedrockProvider;
use crate::catalog::curated_models_for;
use crate::copilot::CopilotProvider;
use crate::gemini::GeminiProvider;
use crate::openai::{OpenAiApiMode, OpenAiProvider};
use crate::provider::Provider;
use crate::retry::{RetryPolicy, RetryingProvider};
use crate::types::{ModelInfo, ProviderError};
use crate::vertex::VertexProvider;

pub const KNOWN_PROVIDERS: &[&str] = &[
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
    "llamacpp",
    "bedrock",
    "copilot",
    "vertex",
];

pub fn known_providers() -> &'static [&'static str] {
    KNOWN_PROVIDERS
}

pub fn validate_base_url(base_url: &str) -> Result<(), String> {
    let trimmed = base_url.trim();
    if trimmed.is_empty() {
        return Err("base_url cannot be empty".to_string());
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|err| format!("invalid base_url `{trimmed}`: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "invalid base_url `{trimmed}`: expected an http or https URL"
        ));
    }
    if parsed.host_str().map(str::is_empty).unwrap_or(true) {
        return Err(format!("invalid base_url `{trimmed}`: missing host"));
    }
    Ok(())
}

fn url_is_local(base_url: &str) -> bool {
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .map(|host| {
            matches!(
                host.to_ascii_lowercase().as_str(),
                "localhost" | "127.0.0.1" | "::1" | "[::1]"
            )
        })
        .unwrap_or(false)
}

fn provider_is_local(name: &str, base_url: Option<&str>) -> bool {
    match base_url {
        Some(url) => url_is_local(url),
        None => name == "ollama",
    }
}

fn build_openai_provider(
    name: String,
    api_key: Option<String>,
    base_url: Option<String>,
    entry: Option<&tipple_config::ProviderConfig>,
) -> Result<OpenAiProvider, ProviderError> {
    let mut provider = OpenAiProvider::new(name, api_key, base_url)?;
    if let Some(entry) = entry {
        if !entry.api.trim().is_empty() {
            let mode = OpenAiApiMode::parse(&entry.api).ok_or_else(|| {
                ProviderError::Config(format!("invalid openai api mode: {}", entry.api))
            })?;
            provider = provider.with_api(mode);
        }
        if let Some(version) = &entry.api_version {
            provider = provider.with_api_version(version.clone());
        }
        provider = provider.with_deployment(entry.deployment.clone());
    }
    Ok(provider)
}

fn local_runtime_base_url(config: &Config, name: &str) -> Option<String> {
    let runtime = crate::local::resolve_runtime(config);
    if runtime.provider_name() == name {
        return Some(crate::local::local_provider_base_url(config, runtime));
    }
    None
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderCatalog {
    pub provider: String,
    pub live: bool,
    pub models: Vec<ModelInfo>,
    pub error: Option<String>,
}

pub struct ProviderRegistry {
    config: Config,
    adapters: BTreeMap<String, Arc<dyn Provider>>,
    offline: bool,
}

impl ProviderRegistry {
    pub fn from_config(config: &Config) -> Self {
        Self::from_config_with_env(config, &|key| std::env::var(key).ok())
    }

    pub fn from_config_with_env(config: &Config, lookup: &dyn Fn(&str) -> Option<String>) -> Self {
        let secret_store = tipple_config::default_store();
        let offline = tipple_config::offline_mode(config);
        let mut adapters: BTreeMap<String, Arc<dyn Provider>> = BTreeMap::new();
        let mut names: BTreeSet<String> = known_providers()
            .iter()
            .map(|name| (*name).to_string())
            .collect();
        names.extend(config.providers.keys().map(|name| name.to_lowercase()));
        for name in names {
            let entry = config.provider_config(&name);
            let api_key = resolve_api_key_with_store(config, &name, lookup, secret_store.as_ref())
                .or_else(|| {
                    if name == "azure" {
                        lookup("AZURE_OPENAI_API_KEY")
                            .map(|value| value.trim().to_string())
                            .filter(|value| !value.is_empty())
                    } else {
                        None
                    }
                });
            let base_url = entry
                .and_then(|provider| provider.base_url.clone())
                .or_else(|| {
                    if name == "azure" {
                        lookup("AZURE_OPENAI_ENDPOINT")
                            .map(|value| value.trim().to_string())
                            .filter(|value| !value.is_empty())
                    } else {
                        None
                    }
                })
                .or_else(|| local_runtime_base_url(config, &name));
            let prompt_cache = entry.map(|provider| provider.prompt_cache).unwrap_or(true);
            if offline && !provider_is_local(&name, base_url.as_deref()) {
                continue;
            }
            if name == "anthropic" {
                if let Some(api_key) = api_key {
                    adapters.insert(
                        name,
                        Arc::new(
                            AnthropicProvider::with_base_url(api_key, base_url)
                                .with_prompt_cache(prompt_cache),
                        ),
                    );
                }
                continue;
            }
            if name == "gemini" {
                if let Some(api_key) = api_key {
                    adapters.insert(
                        name,
                        Arc::new(GeminiProvider::with_base_url(api_key, base_url)),
                    );
                }
                continue;
            }
            if name == "bedrock" {
                if let Some(provider) = BedrockProvider::from_config_with_env(config, lookup) {
                    adapters.insert(name, Arc::new(provider));
                }
                continue;
            }
            if name == "vertex" {
                if let Ok(provider) = VertexProvider::from_config_with_env(config, lookup) {
                    adapters.insert(name, Arc::new(provider));
                }
                continue;
            }
            if name == "copilot" {
                let token = api_key.or_else(|| {
                    lookup("GITHUB_COPILOT_TOKEN").filter(|value| !value.trim().is_empty())
                });
                if let Some(token) = token {
                    adapters.insert(
                        name,
                        Arc::new(CopilotProvider::with_base_url(token, base_url)),
                    );
                }
                continue;
            }
            if name == "gemini-openai" {
                let key = api_key
                    .or_else(|| lookup("GEMINI_API_KEY").filter(|value| !value.trim().is_empty()));
                if key.is_none() && base_url.is_none() {
                    continue;
                }
                if let Ok(provider) = build_openai_provider(name.clone(), key, base_url, entry) {
                    adapters.insert(name, Arc::new(provider));
                }
                continue;
            }
            let requires_key = !matches!(name.as_str(), "ollama" | "llamacpp");
            let has_custom_endpoint = base_url.is_some();
            if requires_key && api_key.is_none() && !has_custom_endpoint {
                continue;
            }
            if let Ok(provider) = build_openai_provider(name.clone(), api_key, base_url, entry) {
                adapters.insert(name, Arc::new(provider));
            }
        }
        let adapters = adapters
            .into_iter()
            .map(|(name, provider)| {
                let max_concurrent = config.max_concurrent_for(&name);
                (
                    name,
                    Arc::new(RetryingProvider::with_limit(
                        provider,
                        RetryPolicy::default(),
                        max_concurrent,
                    )) as Arc<dyn Provider>,
                )
            })
            .collect();
        Self {
            config: config.clone(),
            adapters,
            offline,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn names(&self) -> Vec<String> {
        self.adapters.keys().cloned().collect()
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Provider>> {
        self.adapters
            .get(name)
            .or_else(|| self.adapters.get(&name.to_lowercase()))
            .cloned()
    }

    fn base_url_for(&self, name: &str) -> Option<String> {
        self.config
            .provider_config(name)
            .and_then(|provider| provider.base_url.clone())
    }

    pub fn is_offline(&self) -> bool {
        self.offline
    }

    pub fn availability(&self, name: &str) -> Option<String> {
        if self.get(name).is_some() {
            return None;
        }
        if self.offline && !provider_is_local(name, self.base_url_for(name).as_deref()) {
            return Some(format!(
                "offline mode: provider `{name}` requires network access; use a local model such as ollama"
            ));
        }
        Some(match name {
            "bedrock" => "missing AWS credentials: set AWS_ACCESS_KEY_ID and AWS_SECRET_ACCESS_KEY (and AWS_REGION) or configure [providers.bedrock]".to_string(),
            "vertex" => "missing Vertex AI project or credentials: set [providers.vertex] project, location, credentials, or GOOGLE_APPLICATION_CREDENTIALS / GOOGLE_ACCESS_TOKEN".to_string(),
            "azure" => "missing API key or endpoint: set AZURE_API_KEY and configure [providers.azure] base_url, deployment, and api_version".to_string(),
            "copilot" => "missing token: set GITHUB_COPILOT_TOKEN or configure [providers.copilot]".to_string(),
            "gemini-openai" => format!(
                "missing API key: set {} or configure [providers.gemini-openai]",
                env_var_for_provider("gemini")
            ),
            other => format!(
                "missing API key: set {} or configure [providers.{other}]",
                env_var_for_provider(other)
            ),
        })
    }

    pub fn resolve(&self, name: &str) -> Result<Arc<dyn Provider>, ProviderError> {
        if let Some(provider) = self.get(name) {
            return Ok(provider);
        }
        let reason = self.availability(name).unwrap_or_else(|| {
            format!("provider {name} is not configured; set an API key or base_url")
        });
        Err(ProviderError::Config(reason))
    }

    pub fn has_known_provider(&self, name: &str) -> bool {
        known_providers().contains(&name)
    }

    pub async fn catalog(&self) -> Vec<ProviderCatalog> {
        let mut entries = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for (name, provider) in &self.adapters {
            seen.insert(name.clone());
            match provider.list_models().await {
                Ok(models) if !models.is_empty() => entries.push(ProviderCatalog {
                    provider: name.clone(),
                    live: true,
                    models,
                    error: None,
                }),
                Ok(_) => entries.push(ProviderCatalog {
                    provider: name.clone(),
                    live: false,
                    models: curated_models_for(name),
                    error: None,
                }),
                Err(err) => entries.push(ProviderCatalog {
                    provider: name.clone(),
                    live: false,
                    models: curated_models_for(name),
                    error: Some(err.to_string()),
                }),
            }
        }
        for name in known_providers() {
            if seen.contains(*name) {
                continue;
            }
            entries.push(ProviderCatalog {
                provider: (*name).to_string(),
                live: false,
                models: curated_models_for(name),
                error: self.availability(name),
            });
        }
        entries.sort_by(|left, right| left.provider.cmp(&right.provider));
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_config::{GeneralConfig, ProviderConfig, ToolsConfig};

    fn config_with(providers: Vec<(&str, ProviderConfig)>) -> Config {
        let mut config = Config {
            config_version: tipple_config::CONFIG_VERSION,
            general: GeneralConfig::default(),
            providers: BTreeMap::new(),
            databases: Default::default(),
            local: Default::default(),
            secrets: Default::default(),
            lsp: Default::default(),
            tools: ToolsConfig::default(),
            mcp: Default::default(),
            compaction: Default::default(),
            subagents: Default::default(),
            teams: Default::default(),
            hooks: Default::default(),
            review: Default::default(),
            safeguard: Default::default(),
            safe_mode: Default::default(),
            telemetry: Default::default(),
            second_opinion: Default::default(),
            review_bots: Default::default(),
            auto_pr: Default::default(),
            pr_review: Default::default(),
            ci_watch: Default::default(),
            commit: Default::default(),
            approval_push: Default::default(),
            changelog: Default::default(),
            issue_pr: Default::default(),
            release: Default::default(),
            issues: Default::default(),
            long_session: Default::default(),
            sessions: Default::default(),
            sync: Default::default(),
            sync_server: Default::default(),
            workspace: Default::default(),
            multi_repo: Default::default(),
            budget: Default::default(),
            roles: Default::default(),
            routing: Default::default(),
            policy: Default::default(),
            audit: Default::default(),
            remote: Default::default(),
            semantic_search: Default::default(),
            marketplace: Default::default(),
            keys: Default::default(),
        };
        for (name, entry) in providers {
            config.providers.insert(name.to_string(), entry);
        }
        config
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn offline_mode_keeps_only_local_providers() {
        let mut config = config_with(vec![
            (
                "anthropic",
                ProviderConfig {
                    api_key: Some("sk-ant".to_string()),
                    ..Default::default()
                },
            ),
            (
                "openai",
                ProviderConfig {
                    base_url: Some("http://localhost:1234/v1".to_string()),
                    ..Default::default()
                },
            ),
            (
                "openrouter",
                ProviderConfig {
                    api_key: Some("key".to_string()),
                    base_url: Some("https://openrouter.ai/api/v1".to_string()),
                    ..Default::default()
                },
            ),
        ]);
        config.general.offline = true;
        let registry = ProviderRegistry::from_config_with_env(&config, &no_env);
        assert!(registry.is_offline());
        assert!(registry.get("anthropic").is_none());
        assert!(registry.get("openrouter").is_none());
        assert!(registry.get("ollama").is_some());
        assert!(registry.get("openai").is_some());
        let error = match registry.resolve("anthropic") {
            Ok(_) => panic!("offline mode should reject remote provider"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("offline mode"));
        assert!(registry
            .availability("openrouter")
            .unwrap_or_default()
            .contains("offline mode"));
    }

    #[test]
    fn builds_adapters_for_configured_providers() {
        let config = config_with(vec![
            (
                "anthropic",
                ProviderConfig {
                    region: None,
                    project: None,
                    location: None,
                    credentials: None,
                    max_concurrent: None,
                    api: "chat".to_string(),
                    deployment: None,
                    api_version: None,
                    prompt_cache: true,
                    api_key: Some("sk-ant".to_string()),
                    base_url: None,
                },
            ),
            (
                "openrouter",
                ProviderConfig {
                    region: None,
                    project: None,
                    location: None,
                    credentials: None,
                    max_concurrent: None,
                    api: "chat".to_string(),
                    deployment: None,
                    api_version: None,
                    prompt_cache: true,
                    api_key: Some("sk-or".to_string()),
                    base_url: None,
                },
            ),
            (
                "ollama",
                ProviderConfig {
                    region: None,
                    project: None,
                    location: None,
                    credentials: None,
                    max_concurrent: None,
                    api: "chat".to_string(),
                    deployment: None,
                    api_version: None,
                    prompt_cache: true,
                    api_key: None,
                    base_url: None,
                },
            ),
        ]);
        let registry = ProviderRegistry::from_config_with_env(&config, &no_env);
        let names = registry.names();
        assert!(names.contains(&"anthropic".to_string()));
        assert!(names.contains(&"openrouter".to_string()));
        assert!(names.contains(&"ollama".to_string()));
        assert!(!names.contains(&"openai".to_string()));
        assert!(registry.resolve("anthropic").is_ok());
        assert!(registry.resolve("openai").is_err());
    }

    #[test]
    fn env_key_enables_provider_without_config_entry() {
        let config = Config::default();
        let env = |key: &str| {
            if key == "OPENAI_API_KEY" {
                Some("sk-env".to_string())
            } else {
                None
            }
        };
        let registry = ProviderRegistry::from_config_with_env(&config, &env);
        assert!(registry.get("openai").is_some());
        assert!(registry.get("anthropic").is_none());
    }

    #[test]
    fn azure_registers_with_env_key_and_config_endpoint() {
        let config = config_with(vec![(
            "azure",
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: Some("prod".to_string()),
                api_version: Some("2024-10-21".to_string()),
                prompt_cache: true,
                api_key: None,
                base_url: Some("https://example.openai.azure.com".to_string()),
            },
        )]);
        let env = |key: &str| match key {
            "AZURE_OPENAI_API_KEY" => Some("az-key".to_string()),
            _ => None,
        };
        let registry = ProviderRegistry::from_config_with_env(&config, &env);
        assert!(registry.get("azure").is_some());
        assert!(registry.availability("azure").is_none());
    }

    #[test]
    fn unknown_configured_provider_uses_openai_compatible_adapter() {
        let config = config_with(vec![(
            "local-llm",
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("key".to_string()),
                base_url: Some("http://127.0.0.1:8080/v1".to_string()),
            },
        )]);
        let registry = ProviderRegistry::from_config_with_env(&config, &no_env);
        assert!(registry.get("local-llm").is_some());
    }

    #[test]
    fn llamacpp_registers_without_key_and_uses_local_base_url() {
        let registry = ProviderRegistry::from_config_with_env(&Config::default(), &no_env);
        assert!(registry.get("llamacpp").is_some());
        assert!(registry.availability("llamacpp").is_none());
        let config = Config {
            local: tipple_config::LocalConfig {
                runtime: "llamacpp".to_string(),
                base_url: Some("http://gpu-box:9000".to_string()),
                ..Default::default()
            },
            ..Config::default()
        };
        let registry = ProviderRegistry::from_config_with_env(&config, &no_env);
        assert!(registry.get("llamacpp").is_some());
    }

    #[test]
    fn custom_base_url_without_key_is_allowed() {
        let config = config_with(vec![(
            "custom",
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: None,
                base_url: Some("http://127.0.0.1:8080/v1".to_string()),
            },
        )]);
        let registry = ProviderRegistry::from_config_with_env(&config, &no_env);
        assert!(registry.get("custom").is_some());
    }

    #[test]
    fn availability_explains_missing_keys() {
        let registry = ProviderRegistry::from_config_with_env(&Config::default(), &no_env);
        assert!(registry
            .availability("anthropic")
            .unwrap()
            .contains("ANTHROPIC_API_KEY"));
        assert!(registry
            .availability("gemini")
            .unwrap()
            .contains("GEMINI_API_KEY"));
        assert!(registry
            .availability("copilot")
            .unwrap()
            .contains("GITHUB_COPILOT_TOKEN"));
        assert!(registry
            .availability("bedrock")
            .unwrap()
            .contains("AWS_ACCESS_KEY_ID"));
        assert!(registry
            .availability("azure")
            .unwrap()
            .contains("AZURE_API_KEY"));
        assert!(registry
            .availability("vertex")
            .unwrap()
            .contains("Vertex AI"));
        assert!(registry.availability("ollama").is_none());
    }

    #[test]
    fn resolve_uses_provider_specific_credential_hints() {
        let registry = ProviderRegistry::from_config_with_env(&Config::default(), &no_env);
        let reason = |name: &str| match registry.resolve(name) {
            Err(err) => err.to_string(),
            Ok(_) => panic!("expected `{name}` to be unconfigured"),
        };
        let bedrock = reason("bedrock");
        assert!(bedrock.contains("AWS_ACCESS_KEY_ID"), "{bedrock}");
        let vertex = reason("vertex");
        assert!(vertex.contains("[providers.vertex]"), "{vertex}");
        let openai = reason("openai");
        assert!(openai.contains("OPENAI_API_KEY"), "{openai}");
        assert!(openai.contains("[providers.openai]"), "{openai}");
    }

    #[test]
    fn vertex_registers_with_project_and_access_token() {
        let config = config_with(vec![(
            "vertex",
            ProviderConfig {
                project: Some("my-project".to_string()),
                ..Default::default()
            },
        )]);
        let env = |key: &str| match key {
            "GOOGLE_ACCESS_TOKEN" => Some("token".to_string()),
            _ => None,
        };
        let registry = ProviderRegistry::from_config_with_env(&config, &env);
        assert!(registry.get("vertex").is_some());
        assert!(registry.availability("vertex").is_none());
    }

    #[test]
    fn native_gemini_copilot_and_bedrock_adapters_register() {
        let env = |key: &str| match key {
            "GEMINI_API_KEY" => Some("gem-key".to_string()),
            "GITHUB_COPILOT_TOKEN" => Some("ghu-token".to_string()),
            "AWS_ACCESS_KEY_ID" => Some("AKIA".to_string()),
            "AWS_SECRET_ACCESS_KEY" => Some("SECRET".to_string()),
            "AWS_REGION" => Some("us-west-2".to_string()),
            _ => None,
        };
        let registry = ProviderRegistry::from_config_with_env(&Config::default(), &env);
        assert!(registry.get("gemini").is_some());
        assert!(registry.get("copilot").is_some());
        assert!(registry.get("bedrock").is_some());
        assert!(registry.availability("gemini").is_none());
        assert!(registry.availability("copilot").is_none());
        assert!(registry.availability("bedrock").is_none());
    }

    #[test]
    fn bedrock_accepts_credentials_from_config() {
        let config = config_with(vec![(
            "bedrock",
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("AK:SK".to_string()),
                base_url: Some("us-east-2".to_string()),
            },
        )]);
        let registry = ProviderRegistry::from_config_with_env(&config, &no_env);
        assert!(registry.get("bedrock").is_some());
    }

    #[test]
    fn provider_config_keys_match_case_insensitively() {
        let config = config_with(vec![(
            "Anthropic",
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: Some(5),
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("sk-upper".to_string()),
                base_url: None,
            },
        )]);
        let registry = ProviderRegistry::from_config_with_env(&config, &no_env);
        assert!(registry.get("anthropic").is_some());
        assert!(registry.get("Anthropic").is_some());
        assert_eq!(config.max_concurrent_for("anthropic"), 5);
        assert!(registry.availability("anthropic").is_none());
    }

    #[test]
    fn provider_names_match_lookup_case() {
        let config = config_with(vec![(
            "anthropic",
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("k".to_string()),
                base_url: None,
            },
        )]);
        let registry = ProviderRegistry::from_config_with_env(&config, &no_env);
        assert!(registry.get("Anthropic").is_some());
        assert!(registry.has_known_provider("openai"));
        assert!(!registry.has_known_provider("nope"));
    }
}
