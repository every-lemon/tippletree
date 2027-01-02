use serde_json::Value;

use crate::catalog::model_with_fallback;
use crate::openai::{build_request_body, OpenAiDecoder};
use crate::provider::{sse_response_stream, ChatStream, Provider};
use crate::types::{ChatRequest, ModelInfo, ProviderError};

pub const DEFAULT_BASE_URL: &str = "https://api.githubcopilot.com";
pub const EDITOR_VERSION: &str = concat!("Tipple/", env!("CARGO_PKG_VERSION"));
pub const EDITOR_PLUGIN_VERSION: &str = concat!("tipple-core/", env!("CARGO_PKG_VERSION"));
pub const INTEGRATION_ID: &str = "tipple";

#[derive(Debug, Clone)]
pub struct CopilotProvider {
    name: String,
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl CopilotProvider {
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_base_url(api_key, None)
    }

    pub fn with_base_url(api_key: impl Into<String>, base_url: Option<String>) -> Self {
        let base_url = base_url
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_string())
            .trim_end_matches('/')
            .to_string();
        Self {
            name: "copilot".to_string(),
            api_key: api_key.into(),
            base_url,
            client: reqwest::Client::new(),
        }
    }

    pub fn completions_endpoint(&self) -> String {
        format!("{}/chat/completions", self.base_url)
    }

    pub fn models_endpoint(&self) -> String {
        format!("{}/models", self.base_url)
    }

    pub fn request_headers(&self) -> Vec<(String, String)> {
        vec![
            (
                "authorization".to_string(),
                format!("Bearer {}", self.api_key),
            ),
            ("editor-version".to_string(), EDITOR_VERSION.to_string()),
            (
                "editor-plugin-version".to_string(),
                EDITOR_PLUGIN_VERSION.to_string(),
            ),
            (
                "copilot-integration-id".to_string(),
                INTEGRATION_ID.to_string(),
            ),
            ("user-agent".to_string(), "tipple".to_string()),
        ]
    }

    fn apply_headers(
        &self,
        mut builder: reqwest::RequestBuilder,
        accept: &str,
    ) -> reqwest::RequestBuilder {
        for (name, value) in self.request_headers() {
            builder = builder.header(name, value);
        }
        builder.header("accept", accept)
    }
}

#[async_trait::async_trait]
impl Provider for CopilotProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        let response = self
            .apply_headers(self.client.get(self.models_endpoint()), "application/json")
            .send()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let body = response.text().await.unwrap_or_default();
            return Err(crate::provider::status_error(
                status,
                body,
                retry_after.as_deref(),
            ));
        }
        let payload: Value = response
            .json()
            .await
            .map_err(|err| ProviderError::Parse(err.to_string()))?;
        let items = payload
            .get("data")
            .and_then(Value::as_array)
            .or_else(|| payload.as_array());
        let mut models = Vec::new();
        if let Some(items) = items {
            for item in items {
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    models.push(model_with_fallback(&self.name, id));
                }
            }
        }
        Ok(models)
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let body = build_request_body(&request);
        let response = self
            .apply_headers(
                self.client
                    .post(self.completions_endpoint())
                    .header("content-type", "application/json")
                    .json(&body),
                "text/event-stream",
            )
            .send()
            .await
            .map_err(|err| ProviderError::Network(err.to_string()))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let body = response.text().await.unwrap_or_default();
            return Err(crate::provider::status_error(
                status,
                body,
                retry_after.as_deref(),
            ));
        }
        Ok(sse_response_stream(
            response.bytes_stream(),
            OpenAiDecoder::new(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sends_copilot_headers() {
        let provider =
            CopilotProvider::with_base_url("ghu_test", Some("https://example.test/".to_string()));
        let headers = provider.request_headers();
        assert!(headers
            .iter()
            .any(|(name, value)| name == "authorization" && value == "Bearer ghu_test"));
        assert!(headers.iter().any(|(name, _)| name == "editor-version"));
        assert!(headers
            .iter()
            .any(|(name, _)| name == "editor-plugin-version"));
        assert!(headers
            .iter()
            .any(|(name, value)| name == "copilot-integration-id" && value == "tipple"));
        assert_eq!(
            provider.completions_endpoint(),
            "https://example.test/chat/completions"
        );
        assert_eq!(provider.models_endpoint(), "https://example.test/models");
        assert_eq!(provider.name(), "copilot");
    }
}
