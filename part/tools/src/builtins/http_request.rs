use std::time::Duration;

use serde_json::{json, Value};
use tipple_sandbox::WebPolicy;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};

pub const DEFAULT_MAX_CHARS: usize = 12_000;
pub const MAX_MAX_CHARS: usize = 50_000;
const MAX_RESPONSE_BYTES: usize = 500_000;
const DEFAULT_TIMEOUT_SECS: u64 = 15;
const MAX_TIMEOUT_SECS: u64 = 120;

const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
const SENSITIVE_HEADERS: &[&str] = &[
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
    "api-key",
    "x-auth-token",
];

pub struct HttpRequestTool;

pub fn is_sensitive_header(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    SENSITIVE_HEADERS.contains(&lower.as_str())
}

pub fn redact_header_value(name: &str, value: &str) -> String {
    if is_sensitive_header(name) && !value.is_empty() {
        "***".to_string()
    } else {
        value.to_string()
    }
}

pub fn redact_secrets(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        let secret = secret.trim();
        if secret.len() >= 4 {
            out = out.replace(secret, "***");
        }
    }
    out
}

pub fn resolve_env_value(raw: &str) -> Result<String, String> {
    match raw.strip_prefix("env:") {
        Some(name) => std::env::var(name.trim())
            .map_err(|_| format!("environment variable {} is not set", name.trim())),
        None => Ok(raw.to_string()),
    }
}

pub fn build_headers(
    headers: Option<&Value>,
    auth: Option<&Value>,
) -> Result<(Vec<(String, String)>, Vec<String>), String> {
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(headers) = headers {
        let map = headers
            .as_object()
            .ok_or_else(|| "`headers` must be an object of string values".to_string())?;
        for (name, value) in map {
            let value = value
                .as_str()
                .ok_or_else(|| format!("header `{name}` must be a string"))?;
            out.push((name.clone(), resolve_env_value(value)?));
        }
    }
    let mut secrets: Vec<String> = Vec::new();
    if let Some(auth) = auth {
        let map = auth
            .as_object()
            .ok_or_else(|| "`auth` must be an object".to_string())?;
        let kind = map
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("bearer")
            .to_ascii_lowercase();
        let field = |name: &str| -> Result<String, String> {
            let value = map
                .get(name)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("`auth.{name}` is required for auth type `{kind}`"))?;
            resolve_env_value(value)
        };
        match kind.as_str() {
            "bearer" => {
                let token = field("token")?;
                secrets.push(token.clone());
                out.push(("Authorization".to_string(), format!("Bearer {token}")));
            }
            "basic" => {
                let username = field("username")?;
                let password = field("password")?;
                let encoded = base64_encode(format!("{username}:{password}").as_bytes());
                secrets.push(password.clone());
                if !username.is_empty() {
                    secrets.push(username.clone());
                }
                secrets.push(encoded.clone());
                out.push(("Authorization".to_string(), format!("Basic {encoded}")));
            }
            "header" => {
                let name = map
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "`auth.name` is required for auth type `header`".to_string())?;
                let value = field("value")?;
                secrets.push(value.clone());
                out.push((name.to_string(), value));
            }
            other => {
                return Err(format!(
                    "unknown auth type `{other}`: use bearer, basic, or header"
                ))
            }
        }
    }
    Ok((out, secrets))
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let combined = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((combined >> 18) & 63) as usize] as char);
        out.push(TABLE[((combined >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((combined >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(combined & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn build_url(base: &str, query: Option<&Value>) -> Result<reqwest::Url, String> {
    let mut url = reqwest::Url::parse(base.trim()).map_err(|err| format!("invalid url: {err}"))?;
    match url.scheme() {
        "http" | "https" => {}
        other => {
            return Err(format!(
                "unsupported url scheme `{other}`: http and https only"
            ))
        }
    }
    if let Some(query) = query {
        let map = query
            .as_object()
            .ok_or_else(|| "`query` must be an object of string values".to_string())?;
        for (name, value) in map {
            let value = match value {
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                Value::Bool(flag) => flag.to_string(),
                Value::Null => continue,
                other => {
                    return Err(format!(
                        "query parameter `{name}` must be a scalar, got {other}"
                    ))
                }
            };
            url.query_pairs_mut().append_pair(name, &value);
        }
    }
    Ok(url)
}

pub fn build_body(
    body: Option<&str>,
    json_body: Option<&Value>,
    form: Option<&Value>,
) -> Result<(Option<Vec<u8>>, Option<String>), String> {
    let chosen = [body.is_some(), json_body.is_some(), form.is_some()]
        .into_iter()
        .filter(|present| *present)
        .count();
    if chosen > 1 {
        return Err("pass only one of `body`, `json`, or `form`".to_string());
    }
    if let Some(json_body) = json_body {
        let text = serde_json::to_string(json_body)
            .map_err(|err| format!("cannot encode json body: {err}"))?;
        return Ok((
            Some(text.into_bytes()),
            Some("application/json".to_string()),
        ));
    }
    if let Some(form) = form {
        let map = form
            .as_object()
            .ok_or_else(|| "`form` must be an object of string values".to_string())?;
        let mut parts: Vec<(String, String)> = Vec::new();
        for (name, value) in map {
            let value = match value {
                Value::String(text) => text.clone(),
                Value::Number(number) => number.to_string(),
                Value::Bool(flag) => flag.to_string(),
                Value::Null => continue,
                other => return Err(format!("form field `{name}` must be a scalar, got {other}")),
            };
            parts.push((name.clone(), value));
        }
        let encoded = form_encode(&parts);
        return Ok((
            Some(encoded.into_bytes()),
            Some("application/x-www-form-urlencoded".to_string()),
        ));
    }
    match body {
        Some(body) => Ok((Some(body.as_bytes().to_vec()), None)),
        None => Ok((None, None)),
    }
}

fn form_encode(pairs: &[(String, String)]) -> String {
    let mut out = String::new();
    for (name, value) in pairs {
        if !out.is_empty() {
            out.push('&');
        }
        out.push_str(&percent_encode(name));
        out.push('=');
        out.push_str(&percent_encode(value));
    }
    out
}

fn percent_encode(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        let ch = byte as char;
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '~') {
            out.push(ch);
        } else if ch == ' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn format_request_line(
    method: &str,
    url: &reqwest::Url,
    headers: &[(String, String)],
) -> String {
    let mut out = format!("{method} {url}\n");
    for (name, value) in headers {
        out.push_str(&format!("{name}: {}\n", redact_header_value(name, value)));
    }
    out
}

pub fn format_response(
    status: u16,
    reason: &str,
    headers: &[(String, String)],
    body: &str,
    truncated: bool,
    max_chars: usize,
) -> String {
    let mut out = format!("HTTP {status} {reason}\n");
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-length")
            || name.eq_ignore_ascii_case("content-type")
            || name.eq_ignore_ascii_case("location")
        {
            out.push_str(&format!("{name}: {value}\n"));
        }
    }
    out.push('\n');
    let rendered = if body.trim_start().starts_with('{') || body.trim_start().starts_with('[') {
        match serde_json::from_str::<Value>(body) {
            Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| body.to_string()),
            Err(_) => body.to_string(),
        }
    } else {
        body.to_string()
    };
    out.push_str(&truncate_output(&rendered, max_chars));
    if truncated {
        out.push_str(&format!(
            "\n[response truncated at {MAX_RESPONSE_BYTES} bytes]"
        ));
    }
    out
}

fn check_policy(ctx: &ToolContext, url: &str) -> Result<(), ToolError> {
    let result = match &ctx.sandbox {
        Some(sandbox) => sandbox.check_url(url),
        None => WebPolicy::default().check_url(url),
    };
    result.map_err(|err| ToolError::Denied(err.to_string()))
}

#[async_trait::async_trait]
impl Tool for HttpRequestTool {
    fn name(&self) -> &str {
        "http_request"
    }

    fn description(&self) -> &str {
        "Send an HTTP request (method, query, headers, auth, JSON/form/text body) and return the status, key headers, and formatted body with secrets redacted"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {"type": "string", "description": "HTTP or HTTPS URL"},
                "method": {
                    "type": "string",
                    "enum": METHODS,
                    "description": "HTTP method (default GET)"
                },
                "query": {
                    "type": "object",
                    "description": "Query parameters appended to the URL"
                },
                "headers": {
                    "type": "object",
                    "description": "Request headers; values may be env:NAME to read an environment variable"
                },
                "auth": {
                    "type": "object",
                    "description": "Auth: {type: bearer, token}, {type: basic, username, password}, or {type: header, name, value}",
                    "properties": {
                        "type": {"type": "string", "enum": ["bearer", "basic", "header"]},
                        "token": {"type": "string"},
                        "username": {"type": "string"},
                        "password": {"type": "string"},
                        "name": {"type": "string"},
                        "value": {"type": "string"}
                    }
                },
                "json": {"description": "JSON body; sets content-type application/json"},
                "form": {"type": "object", "description": "Form fields sent as application/x-www-form-urlencoded"},
                "body": {"type": "string", "description": "Raw request body"},
                "timeout_secs": {"type": "integer", "description": "Request timeout in seconds (default 15)"},
                "max_chars": {"type": "integer", "description": "Maximum response characters to return"},
                "follow_redirects": {"type": "boolean", "description": "Follow up to 4 redirects (default false)"}
            },
            "required": ["url"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "http_request",
                "offline mode: network access is disabled",
            ));
        }
        let raw_url = input
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing url".to_string()))?;
        let method = input
            .get("method")
            .and_then(Value::as_str)
            .unwrap_or("GET")
            .trim()
            .to_ascii_uppercase();
        if !METHODS.contains(&method.as_str()) {
            return Err(ToolError::InvalidArgs(format!(
                "unsupported method `{method}`: use {}",
                METHODS.join(", ")
            )));
        }
        let method = reqwest::Method::from_bytes(method.as_bytes())
            .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
        let url = build_url(raw_url, input.get("query")).map_err(ToolError::InvalidArgs)?;
        check_policy(ctx, url.as_str())?;
        let max_chars = input
            .get("max_chars")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_MAX_CHARS)
            .min(MAX_MAX_CHARS);
        let timeout = input
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_SECS)
            .clamp(1, MAX_TIMEOUT_SECS);
        let follow_redirects = input
            .get("follow_redirects")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let (mut headers, secrets) = build_headers(input.get("headers"), input.get("auth"))
            .map_err(ToolError::InvalidArgs)?;
        let (body, content_type) = build_body(
            input.get("body").and_then(Value::as_str),
            input.get("json"),
            input.get("form"),
        )
        .map_err(ToolError::InvalidArgs)?;
        if let Some(content_type) = content_type {
            if !headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
            {
                headers.push(("Content-Type".to_string(), content_type));
            }
        }
        let redirect_policy = if follow_redirects {
            reqwest::redirect::Policy::limited(4)
        } else {
            reqwest::redirect::Policy::none()
        };
        let client = reqwest::Client::builder()
            .redirect(redirect_policy)
            .timeout(Duration::from_secs(timeout))
            .build()
            .map_err(|err| ToolError::Io(err.to_string()))?;
        let mut request = client
            .request(method.clone(), url.clone())
            .header("user-agent", "tipple/0.0.1");
        for (name, value) in &headers {
            request = request.header(name.as_str(), value.as_str());
        }
        if let Some(body) = body {
            request = request.body(body);
        }
        let summary = format_request_line(method.as_str(), &url, &headers);
        let response = request
            .send()
            .await
            .map_err(|err| ToolError::Io(redact_secrets(&err.to_string(), &secrets)))?;
        let status = response.status();
        let response_headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_str().unwrap_or("").to_string()))
            .collect();
        let (bytes, truncated) = read_body_capped(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(|err| ToolError::Io(redact_secrets(&err.to_string(), &secrets)))?;
        let body_text = redact_secrets(&String::from_utf8_lossy(&bytes), &secrets);
        let formatted = format_response(
            status.as_u16(),
            status.canonical_reason().unwrap_or(""),
            &response_headers,
            &body_text,
            truncated,
            max_chars,
        );
        let content = format!("{summary}\n{formatted}");
        let guarded = crate::injection::annotate_untrusted(&content, url.as_str());
        let display =
            ToolDisplay::new(ToolKind::Other, url.as_str()).with_preview(first_lines(&guarded, 12));
        let mut output = ToolOutput::new(guarded, display);
        if status.is_client_error() || status.is_server_error() {
            output.is_error = true;
        }
        Ok(output)
    }
}

async fn read_body_capped(
    mut response: reqwest::Response,
    cap: usize,
) -> Result<(Vec<u8>, bool), reqwest::Error> {
    let mut body: Vec<u8> = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = response.chunk().await? {
        let remaining = cap.saturating_sub(body.len());
        if chunk.len() > remaining {
            body.extend_from_slice(&chunk[..remaining]);
            truncated = true;
            break;
        }
        body.extend_from_slice(&chunk);
    }
    Ok((body, truncated))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_sandbox::Sandbox;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn local_ctx(dir: &str) -> ToolContext {
        let sandbox = Sandbox::new(dir).with_web_policy(WebPolicy::default().allow_private(true));
        ToolContext::new(dir).with_sandbox(std::sync::Arc::new(sandbox))
    }

    async fn serve_once(response: Vec<u8>) -> (String, std::sync::Arc<tokio::sync::Mutex<String>>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen = std::sync::Arc::new(tokio::sync::Mutex::new(String::new()));
        let seen_clone = seen.clone();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut buffer = vec![0u8; 4096];
                let read = stream.read(&mut buffer).await.unwrap_or(0);
                *seen_clone.lock().await = String::from_utf8_lossy(&buffer[..read]).to_string();
                let _ = stream.write_all(&response).await;
                let _ = stream.flush().await;
            }
        });
        (format!("http://{address}"), seen)
    }

    fn json_response(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    #[tokio::test]
    async fn posts_json_with_auth_and_formats_the_response() {
        let (base, seen) = serve_once(json_response("201 Created", "{\"id\":7}")).await;
        let tool = HttpRequestTool;
        let ctx = local_ctx(".");
        let output = tool
            .execute(
                json!({
                    "url": format!("{base}/items"),
                    "method": "post",
                    "query": {"page": "2", "flag": true},
                    "headers": {"X-Trace": "abc"},
                    "auth": {"type": "bearer", "token": "super-secret-token"},
                    "json": {"name": "widget"}
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert!(output.content.starts_with("POST "), "{}", output.content);
        assert!(output.content.contains("page=2"), "{}", output.content);
        assert!(
            output.content.contains("HTTP 201 Created"),
            "{}",
            output.content
        );
        assert!(output.content.contains("\"id\": 7"), "{}", output.content);
        assert!(
            !output.content.contains("super-secret-token"),
            "token leaked: {}",
            output.content
        );
        let request = seen.lock().await.clone();
        assert!(
            request.starts_with("POST /items?page=2&flag=true"),
            "{request}"
        );
        assert!(
            request.contains("authorization: Bearer super-secret-token"),
            "{request}"
        );
        assert!(
            request.contains("content-type: application/json"),
            "{request}"
        );
        assert!(request.contains("x-trace: abc"), "{request}");
        assert!(request.contains("\"name\":\"widget\""), "{request}");
    }

    #[tokio::test]
    async fn sends_form_bodies_and_reports_error_statuses() {
        let (base, seen) = serve_once(json_response(
            "422 Unprocessable Entity",
            "{\"error\":\"bad\"}",
        ))
        .await;
        let tool = HttpRequestTool;
        let ctx = local_ctx(".");
        let output = tool
            .execute(
                json!({
                    "url": format!("{base}/submit"),
                    "method": "PUT",
                    "form": {"name": "a b", "count": 3}
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("HTTP 422 Unprocessable Entity"),
            "{}",
            output.content
        );
        let request = seen.lock().await.clone();
        assert!(request.contains("name=a+b&count=3"), "{request}");
        assert!(
            request.contains("application/x-www-form-urlencoded"),
            "{request}"
        );
    }

    #[tokio::test]
    async fn redacts_secrets_echoed_back_in_the_body() {
        let (base, _seen) =
            serve_once(json_response("200 OK", "{\"token\":\"raw-secret-value\"}")).await;
        let tool = HttpRequestTool;
        let ctx = local_ctx(".");
        let output = tool
            .execute(
                json!({
                    "url": format!("{base}/echo"),
                    "auth": {"type": "header", "name": "X-Api-Key", "value": "raw-secret-value"}
                }),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            !output.content.contains("raw-secret-value"),
            "{}",
            output.content
        );
        assert!(
            output.content.contains("X-Api-Key: ***"),
            "{}",
            output.content
        );
    }

    #[tokio::test]
    async fn refuses_offline_bad_methods_and_private_hosts() {
        let tool = HttpRequestTool;
        let offline = ToolContext::new(".").with_offline(true);
        let output = tool
            .execute(json!({"url": "https://example.com"}), &offline)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("offline mode"));

        let ctx = ToolContext::new(".");
        let bad_method = tool
            .execute(
                json!({"url": "https://example.com", "method": "TRACE"}),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(bad_method.to_string().contains("unsupported method"));
        let blocked = tool
            .execute(json!({"url": "http://127.0.0.1:9/secret"}), &ctx)
            .await
            .unwrap_err();
        assert!(blocked.to_string().contains("blocked"));
        let scheme = tool
            .execute(json!({"url": "file:///etc/passwd"}), &ctx)
            .await
            .unwrap_err();
        assert!(scheme.to_string().contains("unsupported url scheme"));
    }

    #[test]
    fn builds_urls_headers_bodies_and_redacts() {
        let url = build_url(
            "https://api.example.test/v1/items",
            Some(&json!({"q": "a b", "n": 2})),
        )
        .unwrap();
        assert_eq!(url.as_str(), "https://api.example.test/v1/items?q=a+b&n=2");
        assert!(build_url("ftp://example.test", None).is_err());
        assert!(build_url("https://example.test", Some(&json!({"a": {"b": 1}}))).is_err());

        let (headers, secrets) = build_headers(
            Some(&json!({"Accept": "application/json"})),
            Some(&json!({"type": "basic", "username": "user", "password": "pass"})),
        )
        .unwrap();
        assert_eq!(
            headers[0],
            ("Accept".to_string(), "application/json".to_string())
        );
        assert_eq!(
            headers[1].1,
            format!("Basic {}", base64_encode(b"user:pass"))
        );
        assert!(secrets.contains(&"pass".to_string()));
        assert!(build_headers(None, Some(&json!({"type": "magic"}))).is_err());
        assert!(build_headers(None, Some(&json!({"type": "bearer"}))).is_err());

        let (body, content_type) = build_body(None, Some(&json!({"a": 1})), None).unwrap();
        assert_eq!(String::from_utf8(body.unwrap()).unwrap(), "{\"a\":1}");
        assert_eq!(content_type.as_deref(), Some("application/json"));
        assert!(build_body(Some("x"), Some(&json!(1)), None).is_err());

        assert_eq!(redact_header_value("Authorization", "Bearer abc"), "***");
        assert_eq!(redact_header_value("Accept", "text/plain"), "text/plain");
        assert_eq!(
            redact_secrets("token=abcdef here", &["abcdef".to_string()]),
            "token=*** here"
        );
        assert_eq!(base64_encode(b"user:pass"), "dXNlcjpwYXNz");
        assert_eq!(percent_encode("a b/c"), "a+b%2Fc");
        assert_eq!(resolve_env_value("plain").unwrap(), "plain");
        assert!(resolve_env_value("env:TIPPLE_TEST_UNSET_VAR_XYZ").is_err());
    }

    #[test]
    fn formats_responses_and_truncates() {
        let text = format_response(
            200,
            "OK",
            &[
                ("content-type".to_string(), "application/json".to_string()),
                ("x-hidden".to_string(), "value".to_string()),
            ],
            "{\"a\":1}",
            false,
            100,
        );
        assert!(
            text.starts_with("HTTP 200 OK\ncontent-type: application/json\n"),
            "{text}"
        );
        assert!(!text.contains("x-hidden"), "{text}");
        assert!(text.contains("\"a\": 1"), "{text}");
        let capped = format_response(200, "OK", &[], "abcdef", false, 3);
        assert!(capped.contains("trun"), "{capped}");
        let truncated = format_response(200, "OK", &[], "short", true, 100);
        assert!(truncated.contains("response truncated"), "{truncated}");
    }
}
