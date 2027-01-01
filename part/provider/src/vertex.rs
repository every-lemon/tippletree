use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine as _;
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use serde_json::{json, Value};
use tipple_config::Config;

use crate::catalog::curated_models_for;
use crate::gemini::{build_request_body, GeminiDecoder};
use crate::provider::{sse_response_stream, status_error, ChatStream, Provider};
use crate::types::{ChatRequest, ModelInfo, ProviderError};

pub const DEFAULT_LOCATION: &str = "us-central1";
pub const DEFAULT_TOKEN_URI: &str = "https://oauth2.googleapis.com/token";
const DEFAULT_SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";

#[derive(Debug, Clone)]
enum CredentialKind {
    AccessToken(String),
    ServiceAccount {
        client_email: String,
        private_key: String,
        token_uri: String,
    },
    AuthorizedUser {
        client_id: String,
        client_secret: String,
        refresh_token: String,
        token_uri: String,
    },
}

#[derive(Debug)]
struct CachedToken {
    token: String,
    expires_at: Instant,
}

pub struct VertexProvider {
    name: String,
    project: String,
    location: String,
    base_url: String,
    credentials: CredentialKind,
    token_cache: tokio::sync::Mutex<Option<CachedToken>>,
    client: reqwest::Client,
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.trim().is_empty())
}

fn entry_for(config: &Config) -> Option<&tipple_config::ProviderConfig> {
    config
        .providers
        .get("vertex")
        .or_else(|| config.providers.get("VERTEX"))
}

fn default_adc_path(lookup: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let home = nonempty(lookup("HOME"))?;
    let path = PathBuf::from(home)
        .join(".config")
        .join("gcloud")
        .join("application_default_credentials.json");
    if path.is_file() {
        Some(path)
    } else {
        None
    }
}

fn read_credentials_file(path: &Path) -> Result<CredentialKind, String> {
    let raw = fs::read_to_string(path).map_err(|error| {
        format!(
            "cannot read Vertex credentials file {}: {error}",
            path.display()
        )
    })?;
    let value: Value = serde_json::from_str(&raw).map_err(|error| {
        format!(
            "invalid Vertex credentials JSON at {}: {error}",
            path.display()
        )
    })?;
    if let Some(client_email) = nonempty(
        value
            .get("client_email")
            .and_then(Value::as_str)
            .map(str::to_string),
    ) {
        let private_key = nonempty(
            value
                .get("private_key")
                .and_then(Value::as_str)
                .map(str::to_string),
        )
        .ok_or_else(|| "Vertex service account credentials are missing private_key".to_string())?;
        let token_uri = nonempty(
            value
                .get("token_uri")
                .and_then(Value::as_str)
                .map(str::to_string),
        )
        .unwrap_or_else(|| DEFAULT_TOKEN_URI.to_string());
        return Ok(CredentialKind::ServiceAccount {
            client_email,
            private_key,
            token_uri,
        });
    }
    if let Some(refresh_token) = nonempty(
        value
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_string),
    ) {
        let client_id = nonempty(
            value
                .get("client_id")
                .and_then(Value::as_str)
                .map(str::to_string),
        )
        .ok_or_else(|| "Vertex user credentials are missing client_id".to_string())?;
        let client_secret = nonempty(
            value
                .get("client_secret")
                .and_then(Value::as_str)
                .map(str::to_string),
        )
        .ok_or_else(|| "Vertex user credentials are missing client_secret".to_string())?;
        let token_uri = nonempty(
            value
                .get("token_uri")
                .and_then(Value::as_str)
                .map(str::to_string),
        )
        .unwrap_or_else(|| DEFAULT_TOKEN_URI.to_string());
        return Ok(CredentialKind::AuthorizedUser {
            client_id,
            client_secret,
            refresh_token,
            token_uri,
        });
    }
    Err(format!(
        "unsupported Vertex credentials file {}: expected service account or authorized_user JSON",
        path.display()
    ))
}

fn credentials_from_config(
    config: &Config,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<CredentialKind, String> {
    if let Some(token) = nonempty(lookup("GOOGLE_ACCESS_TOKEN")) {
        return Ok(CredentialKind::AccessToken(token));
    }
    let entry = entry_for(config);
    if let Some(path) = entry
        .and_then(|entry| entry.credentials.as_deref())
        .and_then(|path| nonempty(Some(path.to_string())))
    {
        return read_credentials_file(Path::new(&path));
    }
    if let Some(path) = nonempty(lookup("GOOGLE_APPLICATION_CREDENTIALS")) {
        return read_credentials_file(Path::new(&path));
    }
    if let Some(path) = default_adc_path(lookup) {
        return read_credentials_file(&path);
    }
    if let Some(token) = entry
        .and_then(|entry| entry.api_key.as_deref())
        .and_then(|token| nonempty(Some(token.to_string())))
    {
        return Ok(CredentialKind::AccessToken(token));
    }
    Err("Vertex credentials are missing: set [providers.vertex] credentials, GOOGLE_APPLICATION_CREDENTIALS, GOOGLE_ACCESS_TOKEN, or api_key".to_string())
}

fn apply_token_uri_override(
    credentials: CredentialKind,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> CredentialKind {
    let Some(token_uri) = nonempty(lookup("GOOGLE_OAUTH_TOKEN_URL")) else {
        return credentials;
    };
    match credentials {
        CredentialKind::ServiceAccount {
            client_email,
            private_key,
            ..
        } => CredentialKind::ServiceAccount {
            client_email,
            private_key,
            token_uri,
        },
        CredentialKind::AuthorizedUser {
            client_id,
            client_secret,
            refresh_token,
            ..
        } => CredentialKind::AuthorizedUser {
            client_id,
            client_secret,
            refresh_token,
            token_uri,
        },
        other => other,
    }
}

fn default_base_url(location: &str) -> String {
    if location == "global" {
        "https://aiplatform.googleapis.com".to_string()
    } else {
        format!("https://{location}-aiplatform.googleapis.com")
    }
}

fn epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn pem_der(pem: &str) -> Option<Vec<u8>> {
    let mut body = String::new();
    for line in pem.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("-----") {
            continue;
        }
        body.push_str(line);
    }
    STANDARD.decode(body).ok()
}

fn sign_rs256(private_key_pem: &str, message: &[u8]) -> Result<Vec<u8>, ProviderError> {
    let der = pem_der(private_key_pem)
        .ok_or_else(|| ProviderError::Config("invalid Vertex private key PEM".to_string()))?;
    let key_pair = RsaKeyPair::from_pkcs8(&der).map_err(|error| {
        ProviderError::Config(format!(
            "invalid Vertex service account private key: {error:?}"
        ))
    })?;
    let mut signature = vec![0u8; key_pair.public().modulus_len()];
    let rng = SystemRandom::new();
    key_pair
        .sign(&RSA_PKCS1_SHA256, &rng, message, &mut signature)
        .map_err(|error| ProviderError::Config(format!("Vertex JWT signing failed: {error:?}")))?;
    Ok(signature)
}

pub fn service_account_jwt(
    client_email: &str,
    private_key: &str,
    token_uri: &str,
) -> Result<String, ProviderError> {
    let now = epoch_seconds();
    let header = json!({"alg": "RS256", "typ": "JWT"});
    let claims = json!({
        "iss": client_email,
        "scope": DEFAULT_SCOPE,
        "aud": token_uri,
        "iat": now,
        "exp": now + 3600
    });
    let encoded_header = URL_SAFE_NO_PAD.encode(header.to_string());
    let encoded_claims = URL_SAFE_NO_PAD.encode(claims.to_string());
    let signing_input = format!("{encoded_header}.{encoded_claims}");
    let signature = sign_rs256(private_key, signing_input.as_bytes())?;
    Ok(format!(
        "{signing_input}.{}",
        URL_SAFE_NO_PAD.encode(signature)
    ))
}

fn parse_token_response(status: u16, body: &str) -> Result<(String, Option<u64>), ProviderError> {
    if !(200..300).contains(&status) {
        return Err(ProviderError::Config(format!(
            "Vertex token exchange failed (status {status}): {}",
            body.trim()
        )));
    }
    let value: Value = serde_json::from_str(body)
        .map_err(|error| ProviderError::Parse(format!("Vertex token JSON: {error}")))?;
    let token = nonempty(
        value
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::to_string),
    )
    .ok_or_else(|| {
        ProviderError::Parse("Vertex token response is missing access_token".to_string())
    })?;
    let expires_in = value.get("expires_in").and_then(Value::as_u64).or_else(|| {
        value
            .get("expires_in")
            .and_then(Value::as_str)
            .and_then(|raw| raw.parse::<u64>().ok())
    });
    Ok((token, expires_in))
}

impl VertexProvider {
    pub fn from_config(config: &Config) -> Result<Self, ProviderError> {
        Self::from_config_with_env(config, &|key| std::env::var(key).ok())
    }

    pub fn from_config_with_env(
        config: &Config,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, ProviderError> {
        let entry = entry_for(config);
        let project = nonempty(entry.and_then(|entry| entry.project.clone()))
            .or_else(|| nonempty(lookup("GOOGLE_CLOUD_PROJECT")))
            .or_else(|| nonempty(lookup("GCLOUD_PROJECT")))
            .ok_or_else(|| {
                ProviderError::Config(
                    "Vertex project is missing: set [providers.vertex] project or GOOGLE_CLOUD_PROJECT"
                        .to_string(),
                )
            })?;
        let location = nonempty(entry.and_then(|entry| entry.location.clone()))
            .or_else(|| nonempty(lookup("GOOGLE_CLOUD_LOCATION")))
            .or_else(|| nonempty(lookup("VERTEX_LOCATION")))
            .unwrap_or_else(|| DEFAULT_LOCATION.to_string());
        let credentials = apply_token_uri_override(
            credentials_from_config(config, lookup).map_err(ProviderError::Config)?,
            lookup,
        );
        let base_url = entry
            .and_then(|entry| entry.base_url.clone())
            .filter(|url| url.starts_with("http"))
            .unwrap_or_else(|| default_base_url(&location))
            .trim_end_matches('/')
            .to_string();
        Ok(Self {
            name: "vertex".to_string(),
            project,
            location,
            base_url,
            credentials,
            token_cache: tokio::sync::Mutex::new(None),
            client: reqwest::Client::new(),
        })
    }

    pub fn project(&self) -> &str {
        &self.project
    }

    pub fn location(&self) -> &str {
        &self.location
    }

    pub fn generate_endpoint(&self, model: &str) -> String {
        format!(
            "{}/v1/projects/{}/locations/{}/publishers/google/models/{}:generateContent",
            self.base_url, self.project, self.location, model
        )
    }

    pub fn stream_endpoint(&self, model: &str) -> String {
        format!(
            "{}/v1/projects/{}/locations/{}/publishers/google/models/{}:streamGenerateContent?alt=sse",
            self.base_url, self.project, self.location, model
        )
    }

    pub async fn access_token(&self) -> Result<String, ProviderError> {
        if let CredentialKind::AccessToken(token) = &self.credentials {
            return Ok(token.clone());
        }
        {
            let cached = self.token_cache.lock().await;
            if let Some(cached) = cached.as_ref() {
                if Instant::now() < cached.expires_at {
                    return Ok(cached.token.clone());
                }
            }
        }
        let (token, expires_in) = self.exchange_token().await?;
        let seconds = expires_in.unwrap_or(3600);
        let ttl = if seconds > 60 { seconds - 60 } else { seconds };
        let expires_at = Instant::now() + Duration::from_secs(ttl);
        let mut cached = self.token_cache.lock().await;
        *cached = Some(CachedToken {
            token: token.clone(),
            expires_at,
        });
        Ok(token)
    }

    async fn exchange_token(&self) -> Result<(String, Option<u64>), ProviderError> {
        match &self.credentials {
            CredentialKind::AccessToken(token) => Ok((token.clone(), None)),
            CredentialKind::ServiceAccount {
                client_email,
                private_key,
                token_uri,
            } => {
                let assertion = service_account_jwt(client_email, private_key, token_uri)?;
                let response = self
                    .client
                    .post(token_uri)
                    .form(&[
                        ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                        ("assertion", assertion.as_str()),
                    ])
                    .send()
                    .await
                    .map_err(|error| {
                        ProviderError::Network(format!("Vertex token exchange failed: {error}"))
                    })?;
                let status = response.status().as_u16();
                let body = response.text().await.unwrap_or_default();
                parse_token_response(status, &body)
            }
            CredentialKind::AuthorizedUser {
                client_id,
                client_secret,
                refresh_token,
                token_uri,
            } => {
                let response = self
                    .client
                    .post(token_uri)
                    .form(&[
                        ("grant_type", "refresh_token"),
                        ("client_id", client_id.as_str()),
                        ("client_secret", client_secret.as_str()),
                        ("refresh_token", refresh_token.as_str()),
                    ])
                    .send()
                    .await
                    .map_err(|error| {
                        ProviderError::Network(format!("Vertex token refresh failed: {error}"))
                    })?;
                let status = response.status().as_u16();
                let body = response.text().await.unwrap_or_default();
                parse_token_response(status, &body)
            }
        }
    }
}

#[async_trait::async_trait]
impl Provider for VertexProvider {
    fn name(&self) -> &str {
        &self.name
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ProviderError> {
        Ok(curated_models_for("vertex"))
    }

    async fn stream_chat(&self, request: ChatRequest) -> Result<ChatStream, ProviderError> {
        let token = self.access_token().await?;
        let body = build_request_body(&request);
        let response = self
            .client
            .post(self.stream_endpoint(&request.model))
            .bearer_auth(token)
            .header("content-type", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|error| ProviderError::Network(error.to_string()))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(str::to_string);
            let body = response.text().await.unwrap_or_default();
            return Err(status_error(status, body, retry_after.as_deref()));
        }
        Ok(sse_response_stream(
            response.bytes_stream(),
            GeminiDecoder::new(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const TEST_PRIVATE_KEY_B64: &str = "LS0tLS1CRUdJTiBQUklWQVRFIEtFWS0tLS0tCk1JSUV2UUlCQURBTkJna3Foa2lHOXcwQkFRRUZBQVNDQktjd2dnU2pBZ0VBQW9JQkFRREpBRUswYVpSRVBWNmgKM0l3WThZbW1nQ3JUZS9SUGJjSU0wVEZwdEd6U3lXT3pRMVRGY2dFQS90U0x4QzZSb2lrbmU1YitkN0RGdXhqWQpOYWR0YXR2UkJOZkplUktURlFQTEsvbHBIQWtXTnhVVjZWd1pYTkdUNWZXT2RENHh1YTBScDhEanBFMzRyblU2CmdEa2Q2MUtmbEJXWmQwOEYxNE9lbFExM0phY1BKTWNJVVpkaksxRXlUOU44QUVhckxJcDkyVmVBL3NEdFNHb0wKK2Y1TzJERithVW5RNnFqSVlUY1o1YllNWnBnOUhqYjAweVN3NEpNZGEzS2xpdkFxSmtMU1ZDaXJmbTJXOFl4eQpVaTBHSHhMeWJnVUdiNjdFZnpPTWFGd3FQMERNT2ZkUDZOaXlMdnp3ZE5kTmdxN0p5ZDhxUnF3ZEREUXZNMEpMCmtGblhKSU90QWdNQkFBRUNnZ0VBR0pGdUZkUXoyYlZ3bkRNemNwY1BYcWthMHZlN01IdzNkRTZiamhLT0hLT2UKQ3BySHdVeUNmK2NsL3FGdm1jQnE3RmNJYVRrakE4QXZOTG8yS1VNZTlDajE0VHZwdjgyWlJadXQ1Q0dYb0w0QgoxMGhMU0JSV3o0K1RtS0p2dWE4NnpzWWs1dzQ5czVCTFp1ZW1VNWhnWkgzNnQrUGo1bEJsMTV2YlpmMVZzcDF5CkxrUHAzZ0grOTlXYTBneEFXeWJTTjlJUTY0UzFuNGVLeDROSnpGdXQzZk5HdDlRN3ZUa25RZkFPWHdidDdPVkoKc1Q1ZUozMUdUcERobUVkZDlmMkk0aVhOZnI5VVNucXVYQjZUdjZoRm5qeHZ6eG53R1BFTFgvZnVwTjdLYm5hagp3Rk9Lejc4RUZXM0ljdnZIN2VVSDNXMEV5WkRnS3RXbFloY09ORUFCRVFLQmdRRHRNQk9PcE9Ed1NieEx2ektICkszajQxbUs0Wkk0bE1LZ2lSQ2pidnprUFFnQlRNY1VxZytYVHZZUGtBU1ZzMGsvN2ZKYkRtVG1teWwwK3BlRTEKRGIrWHJpTDBUZDlrWG5GbGkzK3l6TWpZRml1Z0ZidlkxeFEzdzZIbmh4VEN2dzU5Q2dUODg1bDd5eW5lUm0raAo1RHJjYmJPdXUxLzFmZ3pLcDVXeE9BMTdaUUtCZ1FEWThYQXdKbTRqOEIyMlAySEwrMGNQUHFud1Ava2MxdmhnCi9tSVdPSFR0Q2FQYlQyV05ES3V4ZnRLbmpaWDg0RHFKQy8zejFSWHZtdkJwdnp5ZVVrQWhrblVnZUdBd2RKRVEKR3grZzNxZTY2b0xKMEl0M1hneXVZYWNaNWhhV3Z6UzA1ckdSWnB2bXlqK2x4TFRHNHhFekV4YWVRWFF5OE5FUgpodXBOZjgvMnFRS0JnQ0FTcGpKZHZVVUEwNE55b1VTQjdtUEhxYVhCZ3k4b096UVcvMmRubmpHZi9TZEN6YVNJCkhXWGFkS0U2UG5OT3BSNGVwTXhpUmRkMStkSGs0R1VxTE1RMytlWUxPYS82elY2cjFHSzdLbFY5K2Z3MXRDY0kKUG1Xa0FKcXNPM1J5SFdWdkcybVJEeW9jT05janN5aXpFZnFJb3dsM3NPd2pWVnQ1K2RYeS9HKzVBb0dBUm8rZwo4Y2hPSXBwQ3o3Z2wwdmJUMGYyTHdIek9SYmNWNmxaVENPOHIrTDBkOG9NTWdLZ1NZQlRqNTJPQjJWSUZOL1lTCmozQkxSamVhNG9vMDZUblBhaHY4eEtiaWdtQW5ucGx6M0JzUGF4aERtZWlldENCKzkya0R0TVRGckJwY3hrb1MKanp4VWtPaFBjMWRiaFNUdHZ6TUNORThOd0ZQYmJGdjVjV09VL0tFQ2dZRUEwRC9uc2tuZXhXaHVWN0ltWW5vMwpmdno4UFhtWm9sWC9adHMxQVF0WXJhK252QlF3Rk52ajRUTDllbERCbGpYVU1oYitvR0toRWVKcURCYkdUS2N2CmozeTEvbitTcEMzWTVQVm1adkJOSkN3QzlERmF0eXJBczRRUGFUYXZUSnh5ZU9LK2lzUlZncTQ5ZWRrMjl6WlMKZFR0WXdsVElmajdqTGVVZGRsellJbDQ9Ci0tLS0tRU5EIFBSSVZBVEUgS0VZLS0tLS0K";

    fn test_private_key() -> String {
        String::from_utf8(STANDARD.decode(TEST_PRIVATE_KEY_B64).unwrap()).unwrap()
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-vertex-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn config_with(path: &str, project: Option<&str>) -> Config {
        let mut config = Config::default();
        let provider = tipple_config::ProviderConfig {
            project: project.map(str::to_string),
            credentials: Some(path.to_string()),
            ..Default::default()
        };
        config.providers.insert("vertex".to_string(), provider);
        config
    }

    fn form_value(body: &str, key: &str) -> Option<String> {
        body.split('&').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            if name == key {
                Some(value.replace("%3A", ":").replace("%2F", "/"))
            } else {
                None
            }
        })
    }

    async fn mock_token_server(response_body: String) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let captured = requests.clone();
        tokio::spawn(async move {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let mut buffer = vec![0u8; 65536];
            let read = stream.read(&mut buffer).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buffer[..read]).to_string();
            let body = request
                .split("\r\n\r\n")
                .nth(1)
                .unwrap_or_default()
                .to_string();
            captured.lock().unwrap().push(body);
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                response_body.len(),
                response_body
            );
            let _ = stream.write_all(response.as_bytes()).await;
            let _ = stream.flush().await;
        });
        (format!("http://{address}/token"), requests)
    }

    #[tokio::test]
    async fn builds_vertex_endpoints_and_lists_common_models() {
        let config = {
            let mut config = Config::default();
            let provider = tipple_config::ProviderConfig {
                project: Some("my-project".to_string()),
                location: Some("europe-west4".to_string()),
                api_key: Some("token".to_string()),
                ..Default::default()
            };
            config.providers.insert("vertex".to_string(), provider);
            config
        };
        let provider = VertexProvider::from_config_with_env(&config, &|_| None).unwrap();
        assert_eq!(
            provider.stream_endpoint("gemini-2.5-pro"),
            "https://europe-west4-aiplatform.googleapis.com/v1/projects/my-project/locations/europe-west4/publishers/google/models/gemini-2.5-pro:streamGenerateContent?alt=sse"
        );
        assert!(provider
            .generate_endpoint("gemini-2.5-pro")
            .ends_with(":generateContent"));
        let models = provider.list_models().await.unwrap();
        assert!(models.iter().any(|model| model.id == "gemini-2.5-pro"));
    }

    #[tokio::test]
    async fn mints_and_caches_service_account_token() {
        let (token_uri, requests) = mock_token_server(
            r#"{"access_token":"vertex-token","expires_in":3600,"token_type":"Bearer"}"#
                .to_string(),
        )
        .await;
        let dir = temp_dir("sa");
        let path = dir.join("service-account.json");
        let credentials = json!({
            "type": "service_account",
            "client_email": "vertex@example.iam.gserviceaccount.com",
            "private_key": test_private_key(),
            "token_uri": token_uri
        });
        fs::write(&path, credentials.to_string()).unwrap();
        let config = config_with(&path.to_string_lossy(), Some("my-project"));
        let provider = VertexProvider::from_config_with_env(&config, &|_| None).unwrap();
        assert_eq!(provider.access_token().await.unwrap(), "vertex-token");
        assert_eq!(provider.access_token().await.unwrap(), "vertex-token");
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let body = &requests[0];
        assert_eq!(
            form_value(body, "grant_type").as_deref(),
            Some("urn:ietf:params:oauth:grant-type:jwt-bearer")
        );
        let assertion = form_value(body, "assertion").unwrap();
        let parts: Vec<&str> = assertion.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(header["alg"], "RS256");
        assert_eq!(claims["iss"], "vertex@example.iam.gserviceaccount.com");
        assert_eq!(claims["scope"], DEFAULT_SCOPE);
        assert_eq!(claims["aud"], token_uri);
        assert!(claims["exp"].as_u64().unwrap() > claims["iat"].as_u64().unwrap());
        assert!(!URL_SAFE_NO_PAD.decode(parts[2]).unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn refreshes_adc_authorized_user_token() {
        let (token_uri, requests) = mock_token_server(
            r#"{"access_token":"adc-token","expires_in":3600,"token_type":"Bearer"}"#.to_string(),
        )
        .await;
        let dir = temp_dir("adc");
        let path = dir.join("application_default_credentials.json");
        let credentials = json!({
            "type": "authorized_user",
            "client_id": "client-id",
            "client_secret": "client-secret",
            "refresh_token": "refresh-token",
            "token_uri": token_uri
        });
        fs::write(&path, credentials.to_string()).unwrap();
        let config = config_with(&path.to_string_lossy(), Some("my-project"));
        let provider = VertexProvider::from_config_with_env(&config, &|_| None).unwrap();
        assert_eq!(provider.access_token().await.unwrap(), "adc-token");
        let requests = requests.lock().unwrap();
        let body = &requests[0];
        assert_eq!(
            form_value(body, "grant_type").as_deref(),
            Some("refresh_token")
        );
        assert_eq!(form_value(body, "client_id").as_deref(), Some("client-id"));
        assert_eq!(
            form_value(body, "refresh_token").as_deref(),
            Some("refresh-token")
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn accepts_static_access_token_and_reports_missing_config() {
        let env = |key: &str| match key {
            "GOOGLE_ACCESS_TOKEN" => Some("static-token".to_string()),
            _ => None,
        };
        let mut config = Config::default();
        let provider = tipple_config::ProviderConfig {
            project: Some("my-project".to_string()),
            ..Default::default()
        };
        config.providers.insert("vertex".to_string(), provider);
        let vertex = VertexProvider::from_config_with_env(&config, &env).unwrap();
        assert_eq!(vertex.access_token().await.unwrap(), "static-token");

        let missing_project = VertexProvider::from_config_with_env(&Config::default(), &|_| None);
        assert!(missing_project
            .err()
            .unwrap()
            .to_string()
            .contains("project is missing"));

        let mut project_only = Config::default();
        project_only.providers.insert(
            "vertex".to_string(),
            tipple_config::ProviderConfig {
                project: Some("my-project".to_string()),
                ..Default::default()
            },
        );
        let missing_credentials = VertexProvider::from_config_with_env(&project_only, &|_| None);
        assert!(missing_credentials
            .err()
            .unwrap()
            .to_string()
            .contains("credentials are missing"));
    }

    #[test]
    fn decodes_vertex_stream_fixture() {
        use crate::provider::StreamDecoder;
        use crate::sse::SseEvent;
        use crate::types::StreamEvent;
        let fixture = json!({
            "candidates": [{
                "content": {"parts": [{"text": "hello"}, {"functionCall": {"name": "read", "args": {"path": "a.txt"}}}]},
                "finishReason": "STOP"
            }],
            "usageMetadata": {"promptTokenCount": 12, "candidatesTokenCount": 4}
        });
        let mut decoder = GeminiDecoder::new();
        let events = decoder.decode(&SseEvent {
            event: None,
            data: fixture.to_string(),
        });
        assert!(events.iter().any(|event| matches!(
            event,
            Ok(StreamEvent::TextDelta { text }) if text == "hello"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            Ok(StreamEvent::ToolCallDone { name, .. }) if name == "read"
        )));
        assert!(events.iter().any(|event| matches!(
            event,
            Ok(StreamEvent::Usage(usage)) if usage.input_tokens == 12 && usage.output_tokens == 4
        )));
    }
}
