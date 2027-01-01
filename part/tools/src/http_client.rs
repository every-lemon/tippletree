use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tipple_config::Config;
use tipple_sandbox::WebPolicy;

pub const DEFAULT_TIMEOUT_SECS: u64 = 30;
pub const MAX_TIMEOUT_SECS: u64 = 300;
pub const DEFAULT_MAX_BODY_BYTES: usize = 16_384;
pub const MAX_MAX_BODY_BYTES: usize = 200_000;
pub const MAX_REDIRECTS: usize = 5;
const REDACTED: &str = "***";
const SENSITIVE_HEADERS: [&str; 6] = [
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
    "api-key",
];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HttpAuth {
    pub kind: String,
    pub secret: String,
    pub username: Option<String>,
    pub header: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HttpRequestSpec {
    pub method: String,
    pub url: String,
    pub query: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub body: Option<String>,
    pub json: Option<Value>,
    pub form: BTreeMap<String, String>,
    pub auth: Option<HttpAuth>,
    pub timeout_secs: Option<u64>,
    pub follow_redirects: Option<bool>,
    pub max_body_bytes: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HttpResponse {
    pub status: u16,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    pub truncated: bool,
    pub redacted_headers: Vec<String>,
}

pub fn resolve_secret(reference: &str, config: &Config) -> Result<String, String> {
    let reference = reference.trim();
    if reference.is_empty() {
        return Err("secret reference is empty".to_string());
    }
    if let Some(name) = reference.strip_prefix("env:") {
        let name = name.trim();
        if name.is_empty() {
            return Err("env secret reference is missing its variable name".to_string());
        }
        let value =
            std::env::var(name).map_err(|_| format!("environment variable {name} is not set"))?;
        let value = value.trim().to_string();
        if value.is_empty() {
            return Err(format!("environment variable {name} is empty"));
        }
        return Ok(value);
    }
    if reference.starts_with("op://")
        || reference.starts_with("bw:")
        || reference.starts_with("bitwarden:")
    {
        return lookup_reference(reference, config);
    }
    if let Some(key) = config
        .secrets
        .refs
        .get(reference)
        .or_else(|| config.secrets.refs.get(&reference.to_ascii_lowercase()))
    {
        let key = key.trim();
        if key.starts_with("op://") || key.starts_with("bw:") || key.starts_with("bitwarden:") {
            return lookup_reference(key, config);
        }
        if let Some(name) = key.strip_prefix("env:") {
            return resolve_secret(&format!("env:{}", name.trim()), config);
        }
        return Ok(key.to_string());
    }
    let known: Vec<&str> = config.secrets.refs.keys().map(String::as_str).collect();
    if known.is_empty() {
        return Err(format!(
            "unknown secret reference `{reference}` (use env:NAME or add it under [secrets] refs)"
        ));
    }
    Err(format!(
        "unknown secret reference `{reference}` (known refs: {})",
        known.join(", ")
    ))
}

fn lookup_reference(reference: &str, config: &Config) -> Result<String, String> {
    let provider = config
        .secrets
        .refs
        .iter()
        .find(|(_, value)| value.trim() == reference)
        .map(|(key, _)| key.clone())
        .unwrap_or_else(|| reference.to_string());
    match tipple_config::lookup_secret_manager(&config.secrets, &provider)? {
        Some(value) => Ok(value),
        None => Err(format!(
            "secret manager returned no value for `{reference}` (is the manager CLI installed and unlocked?)"
        )),
    }
}

pub fn is_sensitive_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    SENSITIVE_HEADERS.iter().any(|entry| *entry == lower)
}

pub fn redact_secrets(text: &str, secrets: &[String]) -> String {
    let mut output = text.to_string();
    for secret in secrets {
        let secret = secret.trim();
        if secret.len() < 4 {
            continue;
        }
        if output.contains(secret) {
            output = output.replace(secret, REDACTED);
        }
    }
    output
}

fn basic_token(username: &str, password: &str) -> String {
    let raw = format!("{username}:{password}");
    base64_encode(raw.as_bytes())
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn apply_auth(
    spec: &HttpRequestSpec,
    config: &Config,
    headers: &mut BTreeMap<String, String>,
    secrets: &mut Vec<String>,
) -> Result<(), String> {
    let auth = match &spec.auth {
        Some(auth) => auth,
        None => return Ok(()),
    };
    let kind = auth.kind.trim().to_ascii_lowercase();
    let secret = resolve_secret(&auth.secret, config)?;
    match kind.as_str() {
        "bearer" => {
            headers.insert("Authorization".to_string(), format!("Bearer {secret}"));
            secrets.push(secret);
        }
        "basic" => {
            let username = auth.username.clone().unwrap_or_default();
            let token = basic_token(&username, &secret);
            headers.insert("Authorization".to_string(), format!("Basic {token}"));
            secrets.push(secret);
            secrets.push(token);
        }
        "header" => {
            let name = auth
                .header
                .clone()
                .filter(|name| !name.trim().is_empty())
                .ok_or_else(|| "auth kind `header` needs a header name".to_string())?;
            headers.insert(name, secret.clone());
            secrets.push(secret);
        }
        other => {
            return Err(format!(
                "unsupported auth kind `{other}` (use bearer, basic, or header)"
            ));
        }
    }
    Ok(())
}

fn validate_spec(spec: &HttpRequestSpec) -> Result<String, String> {
    let url = spec.url.trim();
    if url.is_empty() {
        return Err("missing url".to_string());
    }
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return Err(format!("unsupported url `{url}` (use http:// or https://)"));
    }
    let bodies = [
        spec.json.is_some(),
        !spec.form.is_empty(),
        spec.body.as_ref().is_some_and(|body| !body.is_empty()),
    ]
    .into_iter()
    .filter(|present| *present)
    .count();
    if bodies > 1 {
        return Err("send only one of json, form, or body".to_string());
    }
    let method = if spec.method.trim().is_empty() {
        "GET".to_string()
    } else {
        spec.method.trim().to_ascii_uppercase()
    };
    reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|_| format!("invalid HTTP method `{method}`"))?;
    Ok(method)
}

pub fn check_redirect_target(policy: &WebPolicy, hops: usize, url: &str) -> Result<(), String> {
    if hops > MAX_REDIRECTS {
        return Err("too many redirects".to_string());
    }
    policy.check_url(url).map_err(|err| err.to_string())
}

fn redirect_policy(
    policy: WebPolicy,
    origin_host: String,
    guarded: bool,
) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        let hops = attempt.previous().len() + 1;
        if let Err(message) = check_redirect_target(&policy, hops, attempt.url().as_str()) {
            return attempt.error(message);
        }
        let target = attempt.url().as_str().to_string();
        if guarded && !same_host(&origin_host, &target) {
            let host = url_host(&target).unwrap_or_default();
            return attempt.error(format!(
                "refusing to follow a redirect to another host ({host}) with credentials attached"
            ));
        }
        attempt.follow()
    })
}

pub fn url_host(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    parsed.host_str().map(|host| host.to_ascii_lowercase())
}

pub fn same_host(left: &str, right: &str) -> bool {
    let left = left.trim().to_ascii_lowercase();
    let right = right.trim().to_ascii_lowercase();
    match (url_host(&left), url_host(&right)) {
        (Some(a), Some(b)) => a == b,
        _ => left == right,
    }
}

pub async fn send(spec: &HttpRequestSpec, config: &Config) -> Result<HttpResponse, String> {
    send_with_policy(spec, config, &WebPolicy::default()).await
}

pub async fn send_with_policy(
    spec: &HttpRequestSpec,
    config: &Config,
    policy: &WebPolicy,
) -> Result<HttpResponse, String> {
    let method = validate_spec(spec)?;
    let timeout = spec
        .timeout_secs
        .unwrap_or(DEFAULT_TIMEOUT_SECS)
        .clamp(1, MAX_TIMEOUT_SECS);
    let max_body = spec
        .max_body_bytes
        .unwrap_or(DEFAULT_MAX_BODY_BYTES)
        .clamp(256, MAX_MAX_BODY_BYTES);
    let follow = spec.follow_redirects.unwrap_or(false);
    let origin_host = url_host(spec.url.trim()).unwrap_or_default();
    let guarded = spec.auth.is_some();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout))
        .redirect(if follow {
            redirect_policy(policy.clone(), origin_host, guarded)
        } else {
            reqwest::redirect::Policy::none()
        })
        .build()
        .map_err(|err| format!("cannot build http client: {err}"))?;

    let mut headers = spec.headers.clone();
    let mut secrets = Vec::new();
    apply_auth(spec, config, &mut headers, &mut secrets)?;

    let mut request = client
        .request(
            reqwest::Method::from_bytes(method.as_bytes())
                .map_err(|_| format!("invalid HTTP method `{method}`"))?,
            spec.url.trim(),
        )
        .query(&spec.query);
    for (name, value) in &headers {
        request = request.header(name.as_str(), value.as_str());
    }
    if let Some(body) = &spec.json {
        request = request.json(body);
    } else if !spec.form.is_empty() {
        request = request.form(&spec.form);
    } else if let Some(body) = &spec.body {
        request = request.body(body.clone());
    }

    let response = request
        .send()
        .await
        .map_err(|err| format!("request failed: {err}"))?;
    let status = response.status().as_u16();
    let final_url = response.url().to_string();
    let mut response_headers = BTreeMap::new();
    let mut redacted_headers = Vec::new();
    for (name, value) in response.headers() {
        let key = name.as_str().to_string();
        let text = value.to_str().unwrap_or("").to_string();
        if is_sensitive_header(&key) {
            redacted_headers.push(key.clone());
            response_headers.insert(key, REDACTED.to_string());
        } else {
            response_headers.insert(key, redact_secrets(&text, &secrets));
        }
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|err| format!("cannot read response body: {err}"))?;
    let truncated = bytes.len() > max_body;
    let text = String::from_utf8_lossy(&bytes[..bytes.len().min(max_body)]).to_string();
    let body = redact_secrets(&text, &secrets);
    redacted_headers.sort();
    redacted_headers.dedup();
    Ok(HttpResponse {
        status,
        url: redact_secrets(&final_url, &secrets),
        headers: response_headers,
        body,
        truncated,
        redacted_headers,
    })
}

pub fn pretty_body(response: &HttpResponse) -> String {
    match serde_json::from_str::<Value>(&response.body) {
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| response.body.clone()),
        Err(_) => response.body.clone(),
    }
}

pub fn format_response(response: &HttpResponse) -> String {
    let mut out = format!("HTTP {}\nurl: {}\n", response.status, response.url);
    if !response.headers.is_empty() {
        out.push_str("headers:\n");
        for (name, value) in &response.headers {
            out.push_str(&format!("  {name}: {value}\n"));
        }
    }
    if response.truncated {
        out.push_str(&format!(
            "body (truncated to {} bytes):\n",
            response.body.len()
        ));
    } else {
        out.push_str("body:\n");
    }
    out.push_str(&pretty_body(response));
    out
}

pub fn response_json(response: &HttpResponse) -> Value {
    json!({
        "status": response.status,
        "url": response.url,
        "headers": response.headers,
        "body": response.body,
        "truncated": response.truncated,
        "redacted_headers": response.redacted_headers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    fn serve(body: &'static str, extra_headers: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    fn echo_request(marker: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 8192];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..read]).to_string();
                let first_line = request.lines().next().unwrap_or("").to_string();
                let has_auth = request.to_ascii_lowercase().contains(marker);
                let body = json!({"line": first_line, "authorized": has_auth}).to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[test]
    fn redirect_targets_are_checked_and_capped() {
        let policy = WebPolicy::default();
        assert!(check_redirect_target(&policy, 1, "https://example.com/next").is_ok());
        let err = check_redirect_target(&policy, 1, "http://127.0.0.1/admin").unwrap_err();
        assert!(!err.is_empty());
        assert!(check_redirect_target(&policy, MAX_REDIRECTS, "https://example.com/next").is_ok());
        let err = check_redirect_target(&policy, MAX_REDIRECTS + 1, "https://example.com/next")
            .unwrap_err();
        assert!(err.contains("too many redirects"), "{err}");
    }

    fn redirect_once_to_self() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for round in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    return;
                };
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                let response = if round == 0 {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    )
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nfinal"
                        .to_string()
                };
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[test]
    fn host_comparison_ignores_port_and_scheme_but_not_host() {
        assert!(same_host("http://127.0.0.1:8080/a", "https://127.0.0.1/b"));
        assert!(same_host(
            "https://Example.com/x",
            "https://example.com:443/y"
        ));
        assert!(!same_host(
            "http://127.0.0.1:8080/a",
            "http://localhost:8080/b"
        ));
        assert!(!same_host("https://example.com", "https://api.example.com"));
        assert_eq!(url_host("http://[::1]:9000/x").as_deref(), Some("[::1]"));
        assert_eq!(url_host("not a url"), None);
    }

    fn redirect_to_other_host(target: String) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                let response = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {target}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[tokio::test]
    async fn redirect_to_another_host_drops_credentials_or_refuses() {
        let target_port = serve("final", "");
        let policy = WebPolicy::new().allow_private(true);
        let config = Config::default();
        std::env::set_var("TIPPLETREE_REDIRECT_TOKEN", "redirect-secret-value");
        let port = redirect_to_other_host(format!("http://localhost:{target_port}/next"));
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/start"),
            follow_redirects: Some(true),
            auth: Some(HttpAuth {
                kind: "bearer".to_string(),
                secret: "env:TIPPLETREE_REDIRECT_TOKEN".to_string(),
                username: None,
                header: None,
            }),
            ..Default::default()
        };
        let error = send_with_policy(&spec, &config, &policy).await.unwrap_err();
        assert!(error.contains("another host"), "{error}");
        assert!(!error.contains("redirect-secret-value"), "{error}");

        let port = redirect_to_other_host(format!("http://localhost:{target_port}/next"));
        let anonymous = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/start"),
            follow_redirects: Some(true),
            ..Default::default()
        };
        let response = send_with_policy(&anonymous, &config, &policy)
            .await
            .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, "final");
    }

    #[tokio::test]
    async fn redirects_recheck_host_policy_on_each_hop() {
        let port = redirect_once_to_self();
        let config = Config::default();
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/start"),
            follow_redirects: Some(true),
            ..Default::default()
        };
        let blocked = send_with_policy(&spec, &config, &WebPolicy::default())
            .await
            .unwrap_err();
        assert!(!blocked.is_empty());

        let port = redirect_once_to_self();
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/start"),
            follow_redirects: Some(true),
            ..Default::default()
        };
        let allowed = send_with_policy(&spec, &config, &WebPolicy::new().allow_private(true))
            .await
            .unwrap();
        assert_eq!(allowed.status, 200);
        assert_eq!(allowed.body, "final");
    }

    #[tokio::test]
    async fn sends_json_body_and_formats_response() {
        let port = serve("{\"ok\":true}", "");
        let config = Config::default();
        let mut spec = HttpRequestSpec {
            method: "POST".to_string(),
            url: format!("http://127.0.0.1:{port}/items"),
            ..Default::default()
        };
        spec.query.insert("page".to_string(), "2".to_string());
        spec.json = Some(json!({"name": "demo"}));
        let response = send(&spec, &config).await.unwrap();
        assert_eq!(response.status, 200);
        assert!(!response.truncated);
        let text = format_response(&response);
        assert!(text.contains("HTTP 200"));
        assert!(text.contains("\"ok\": true"));
        assert!(text.contains("content-type: application/json"));
        assert_eq!(response_json(&response)["status"], 200);
    }

    #[tokio::test]
    async fn bearer_auth_uses_env_secret_and_redacts_it() {
        let port = echo_request("bearer test-token-value");
        std::env::set_var("TIPPLETREE_HTTP_TOKEN", "test-token-value");
        let config = Config::default();
        let spec = HttpRequestSpec {
            method: "GET".to_string(),
            url: format!("http://127.0.0.1:{port}/me"),
            auth: Some(HttpAuth {
                kind: "bearer".to_string(),
                secret: "env:TIPPLETREE_HTTP_TOKEN".to_string(),
                username: None,
                header: None,
            }),
            ..Default::default()
        };
        let response = send(&spec, &config).await.unwrap();
        assert!(response.body.contains("\"authorized\":true"));
        assert!(!response.body.contains("test-token-value"));
        assert!(format_response(&response).contains("GET /me"));
    }

    #[tokio::test]
    async fn header_auth_redacts_sensitive_response_headers() {
        let port = serve("ok-text", "Set-Cookie: session=abc123\r\n");
        std::env::set_var("TIPPLETREE_HTTP_KEY", "secret-key-value");
        let config = Config::default();
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/"),
            auth: Some(HttpAuth {
                kind: "header".to_string(),
                secret: "env:TIPPLETREE_HTTP_KEY".to_string(),
                username: None,
                header: Some("X-Api-Key".to_string()),
            }),
            ..Default::default()
        };
        let response = send(&spec, &config).await.unwrap();
        assert_eq!(response.headers.get("set-cookie").unwrap(), "***");
        assert_eq!(response.redacted_headers, vec!["set-cookie".to_string()]);
        assert!(!format_response(&response).contains("abc123"));
    }

    #[tokio::test]
    async fn truncates_long_bodies_at_the_cap() {
        let body: &'static str = Box::leak("0123456789".repeat(30).into_boxed_str());
        let port = serve(body, "");
        let config = Config::default();
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/"),
            max_body_bytes: Some(256),
            ..Default::default()
        };
        let response = send(&spec, &config).await.unwrap();
        assert!(response.truncated);
        assert_eq!(response.body.len(), 256);
        assert!(format_response(&response).contains("truncated to 256 bytes"));
    }

    #[test]
    fn rejects_invalid_specs_and_unknown_secrets() {
        let config = Config::default();
        let empty = HttpRequestSpec::default();
        assert_eq!(validate_spec(&empty).unwrap_err(), "missing url");
        let scheme = HttpRequestSpec {
            url: "ftp://example.com".to_string(),
            ..Default::default()
        };
        assert!(validate_spec(&scheme)
            .unwrap_err()
            .contains("unsupported url"));
        let two_bodies = HttpRequestSpec {
            url: "http://example.com".to_string(),
            json: Some(json!({})),
            body: Some("text".to_string()),
            ..Default::default()
        };
        assert!(validate_spec(&two_bodies)
            .unwrap_err()
            .contains("only one of json, form, or body"));
        assert_eq!(
            validate_spec(&HttpRequestSpec {
                url: "http://example.com".to_string(),
                ..Default::default()
            })
            .unwrap(),
            "GET"
        );
        let error = resolve_secret("missing-ref", &config).unwrap_err();
        assert!(error.contains("unknown secret reference"));
        assert!(resolve_secret("env:TIPPLETREE_MISSING_VAR", &config)
            .unwrap_err()
            .contains("not set"));
        assert!(resolve_secret("  ", &config).unwrap_err().contains("empty"));
    }

    #[test]
    fn resolves_config_refs_and_encodes_basic_auth() {
        std::env::set_var("TIPPLETREE_HTTP_USER", "ci-user");
        std::env::set_var("TIPPLETREE_HTTP_PASS", "ci-pass");
        let mut config = Config::default();
        config
            .secrets
            .refs
            .insert("api".to_string(), "env:TIPPLETREE_HTTP_USER".to_string());
        assert_eq!(
            resolve_secret("api", &config).unwrap(),
            "ci-user".to_string()
        );
        assert_eq!(basic_token("ci-user", "ci-pass"), "Y2ktdXNlcjpjaS1wYXNz");
        let mut headers = BTreeMap::new();
        let mut secrets = Vec::new();
        let spec = HttpRequestSpec {
            auth: Some(HttpAuth {
                kind: "basic".to_string(),
                secret: "env:TIPPLETREE_HTTP_PASS".to_string(),
                username: Some("ci-user".to_string()),
                header: None,
            }),
            ..Default::default()
        };
        apply_auth(&spec, &config, &mut headers, &mut secrets).unwrap();
        assert_eq!(
            headers.get("Authorization").unwrap(),
            "Basic Y2ktdXNlcjpjaS1wYXNz"
        );
        assert!(secrets.contains(&"ci-pass".to_string()));
        let redacted = redact_secrets("token ci-pass here", &secrets);
        assert_eq!(redacted, "token *** here");
    }

    #[test]
    fn redaction_skips_short_secrets() {
        let secrets = vec!["ab".to_string(), "long-secret".to_string()];
        assert_eq!(redact_secrets("ab and long-secret", &secrets), "ab and ***");
        assert!(is_sensitive_header("Authorization"));
        assert!(is_sensitive_header("SET-COOKIE"));
        assert!(!is_sensitive_header("content-type"));
    }
}
