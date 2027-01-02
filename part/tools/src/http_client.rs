use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tipple_config::Config;
use tipple_sandbox::WebPolicy;

pub const DEFAULT_TIMEOUT_SECS: u64 = 30;
pub const MAX_TIMEOUT_SECS: u64 = 300;
pub const DEFAULT_MAX_BODY_BYTES: usize = 16_384;
pub const MAX_MAX_BODY_BYTES: usize = 200_000;
pub const MAX_RESPONSE_HEADERS: usize = 64;
pub const MAX_RESPONSE_HEADER_BYTES: usize = 8_192;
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
    pub headers_truncated: bool,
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

fn set_header(headers: &mut BTreeMap<String, String>, name: &str, value: String) {
    headers.retain(|key, _| !key.eq_ignore_ascii_case(name));
    headers.insert(name.to_string(), value);
}

fn validate_headers(headers: &BTreeMap<String, String>) -> Result<(), String> {
    for (name, value) in headers {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err("header name is empty".to_string());
        }
        if !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
        {
            return Err(format!(
                "invalid header name `{name}` (use letters, digits, and the HTTP token characters)"
            ));
        }
        if let Some(bad) = value
            .bytes()
            .find(|byte| !(*byte == b'\t' || (0x20..=0x7e).contains(byte)))
        {
            return Err(format!(
                "header `{trimmed}` value contains a byte (0x{bad:02x}) that cannot be sent; control characters and non-ASCII text are not allowed"
            ));
        }
    }
    Ok(())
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
            set_header(headers, "Authorization", format!("Bearer {secret}"));
            secrets.push(secret);
        }
        "basic" => {
            let username = auth.username.clone().unwrap_or_default();
            let token = basic_token(&username, &secret);
            set_header(headers, "Authorization", format!("Basic {token}"));
            secrets.push(secret);
            secrets.push(token);
        }
        "header" => {
            let name = auth
                .header
                .clone()
                .filter(|name| !name.trim().is_empty())
                .ok_or_else(|| "auth kind `header` needs a header name".to_string())?;
            set_header(headers, name.trim(), secret.clone());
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
    if spec.timeout_secs == Some(0) {
        return Err("timeout_secs must be at least 1 second".to_string());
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
    origin_url: String,
    guarded: bool,
) -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(move |attempt| {
        let hops = attempt.previous().len() + 1;
        if let Err(message) = check_redirect_target(&policy, hops, attempt.url().as_str()) {
            return attempt.error(message);
        }
        let target = attempt.url().as_str().to_string();
        if guarded && !same_origin(&origin_url, &target) {
            let origin = origin_label(&target);
            return attempt.error(format!(
                "refusing to follow a redirect to another host ({origin}) with credentials attached"
            ));
        }
        attempt.follow()
    })
}

fn decode_body(bytes: &[u8], truncated: bool) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(err) => {
            if truncated && err.error_len().is_none() {
                return String::from_utf8_lossy(&bytes[..err.valid_up_to()]).to_string();
            }
            format!("[binary body: {} bytes; not valid UTF-8]", bytes.len())
        }
    }
}

fn describe_request_error(err: reqwest::Error) -> String {
    let mut message = format!("request failed: {err}");
    let mut source = std::error::Error::source(&err);
    while let Some(cause) = source {
        let text = cause.to_string();
        if !message.contains(&text) {
            message.push_str(&format!(": {text}"));
        }
        source = cause.source();
    }
    message
}

pub fn url_host(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    parsed.host_str().map(|host| host.to_ascii_lowercase())
}

fn origin_of(url: &str) -> Option<(String, u16)> {
    let parsed = reqwest::Url::parse(url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    Some((host, parsed.port_or_known_default().unwrap_or(0)))
}

fn origin_label(url: &str) -> String {
    match origin_of(url) {
        Some((host, port)) if port != 0 => format!("{host}:{port}"),
        Some((host, _)) => host,
        None => url.trim().to_string(),
    }
}

pub fn same_origin(left: &str, right: &str) -> bool {
    match (origin_of(left), origin_of(right)) {
        (Some((host_a, port_a)), Some((host_b, port_b))) => host_a == host_b && port_a == port_b,
        _ => left.trim().eq_ignore_ascii_case(right.trim()),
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
    let origin_url = spec.url.trim().to_string();
    let guarded = spec.auth.is_some() || spec.headers.keys().any(|name| is_sensitive_header(name));
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout))
        .redirect(if follow {
            redirect_policy(policy.clone(), origin_url, guarded)
        } else {
            reqwest::redirect::Policy::none()
        })
        .build()
        .map_err(|err| format!("cannot build http client: {err}"))?;

    let mut headers = spec.headers.clone();
    let mut secrets = Vec::new();
    apply_auth(spec, config, &mut headers, &mut secrets)?;
    for (name, value) in &headers {
        if is_sensitive_header(name) {
            secrets.push(value.clone());
        }
    }
    validate_headers(&headers)?;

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

    let mut response = request.send().await.map_err(describe_request_error)?;
    let status = response.status().as_u16();
    let final_url = response.url().to_string();
    let mut response_headers = BTreeMap::new();
    let mut redacted_headers = Vec::new();
    let mut headers_truncated = false;
    let mut header_bytes = 0usize;
    for (name, value) in response.headers() {
        if response_headers.len() >= MAX_RESPONSE_HEADERS {
            headers_truncated = true;
            break;
        }
        let key = name.as_str().to_string();
        let text = value.to_str().unwrap_or("").to_string();
        let shown = if is_sensitive_header(&key) {
            redacted_headers.push(key.clone());
            REDACTED.to_string()
        } else {
            redact_secrets(&text, &secrets)
        };
        let size = key.len() + shown.len();
        if !response_headers.is_empty() && header_bytes + size > MAX_RESPONSE_HEADER_BYTES {
            headers_truncated = true;
            break;
        }
        header_bytes += size;
        response_headers.insert(key, shown);
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut truncated = false;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| format!("cannot read response body: {err}"))?
    {
        if bytes.len() + chunk.len() > max_body {
            let take = max_body.saturating_sub(bytes.len());
            bytes.extend_from_slice(&chunk[..take]);
            truncated = true;
            break;
        }
        bytes.extend_from_slice(&chunk);
    }
    let text = decode_body(&bytes, truncated);
    let body = redact_secrets(&text, &secrets);
    redacted_headers.sort();
    redacted_headers.dedup();
    Ok(HttpResponse {
        status,
        url: redact_secrets(&final_url, &secrets),
        headers: response_headers,
        body,
        truncated,
        headers_truncated,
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
        if response.headers_truncated {
            out.push_str(&format!(
                "headers (first {} shown, the rest omitted):\n",
                response.headers.len()
            ));
        } else {
            out.push_str("headers:\n");
        }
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
        "headers_truncated": response.headers_truncated,
        "redacted_headers": response.redacted_headers,
    })
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedRequest {
    pub description: String,
    pub params: BTreeMap<String, String>,
    #[serde(flatten)]
    pub spec: HttpRequestSpec,
}

#[derive(Debug, Clone, Default)]
pub struct SavedRequestReport {
    pub requests: BTreeMap<String, SavedRequest>,
    pub warnings: Vec<String>,
}

impl SavedRequestReport {
    pub fn get(&self, name: &str) -> Option<&SavedRequest> {
        let name = name.trim();
        self.requests.get(name).or_else(|| {
            self.requests
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, request)| request)
        })
    }

    pub fn name_of(&self, name: &str) -> Option<String> {
        let name = name.trim();
        self.requests
            .keys()
            .find(|key| key.as_str() == name || key.eq_ignore_ascii_case(name))
            .cloned()
    }

    pub fn names(&self) -> Vec<&str> {
        self.requests.keys().map(String::as_str).collect()
    }
}

pub struct SavedRequestLoader {
    config_dir: PathBuf,
    cwd: PathBuf,
}

impl SavedRequestLoader {
    pub fn new(home: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: home.into().join(".config").join("tippletree"),
            cwd: cwd.into(),
        }
    }

    pub fn from_env(cwd: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: tipple_config::paths().config_dir,
            cwd: cwd.into(),
        }
    }

    pub fn global_dir(&self) -> PathBuf {
        self.config_dir.join("http-requests")
    }

    pub fn project_dir(&self) -> PathBuf {
        for ancestor in self.cwd.ancestors() {
            let candidate = ancestor.join(".tippletree").join("http-requests");
            if candidate.is_dir() {
                return candidate;
            }
        }
        self.cwd.join(".tippletree").join("http-requests")
    }

    pub fn load(&self) -> SavedRequestReport {
        let mut report = SavedRequestReport::default();
        self.load_dir(&self.global_dir(), &mut report);
        self.load_dir(&self.project_dir(), &mut report);
        report
    }

    fn load_dir(&self, dir: &Path, report: &mut SavedRequestReport) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                report
                    .warnings
                    .push(format!("failed to read {}: {err}", dir.display()));
                return;
            }
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("toml"))
            .collect();
        paths.sort();
        for path in paths {
            let text = match fs::read_to_string(&path) {
                Ok(text) => text,
                Err(err) => {
                    report
                        .warnings
                        .push(format!("failed to read {}: {err}", path.display()));
                    continue;
                }
            };
            match toml::from_str::<BTreeMap<String, SavedRequest>>(&text) {
                Ok(requests) => {
                    for (name, request) in requests {
                        report.requests.insert(name, request);
                    }
                }
                Err(err) => report.warnings.push(format!(
                    "invalid saved request file {}: {err}",
                    path.display()
                )),
            }
        }
    }
}

fn substitute_params(
    text: &str,
    params: &BTreeMap<String, String>,
    missing: &mut BTreeSet<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        out.push_str(&rest[..start]);
        let name = after[..end].trim();
        if name.is_empty() {
            out.push_str("{{}}");
        } else if let Some(value) = params.get(name) {
            out.push_str(value);
        } else {
            missing.insert(name.to_string());
            out.push_str(&after[..end + 2]);
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

fn substitute_map(
    map: &BTreeMap<String, String>,
    params: &BTreeMap<String, String>,
    missing: &mut BTreeSet<String>,
) -> BTreeMap<String, String> {
    map.iter()
        .map(|(key, value)| (key.clone(), substitute_params(value, params, missing)))
        .collect()
}

fn substitute_json(
    value: &Value,
    params: &BTreeMap<String, String>,
    missing: &mut BTreeSet<String>,
) -> Value {
    match value {
        Value::String(text) => Value::String(substitute_params(text, params, missing)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| substitute_json(item, params, missing))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| {
                    (
                        substitute_params(key, params, missing),
                        substitute_json(item, params, missing),
                    )
                })
                .collect(),
        ),
        other => other.clone(),
    }
}

pub fn expand_spec(
    spec: &HttpRequestSpec,
    params: &BTreeMap<String, String>,
) -> Result<HttpRequestSpec, String> {
    let mut missing = BTreeSet::new();
    let expanded = HttpRequestSpec {
        method: spec.method.clone(),
        url: substitute_params(&spec.url, params, &mut missing),
        query: substitute_map(&spec.query, params, &mut missing),
        headers: substitute_map(&spec.headers, params, &mut missing),
        body: spec
            .body
            .as_deref()
            .map(|text| substitute_params(text, params, &mut missing)),
        json: spec
            .json
            .as_ref()
            .map(|value| substitute_json(value, params, &mut missing)),
        form: substitute_map(&spec.form, params, &mut missing),
        auth: spec.auth.clone(),
        timeout_secs: spec.timeout_secs,
        follow_redirects: spec.follow_redirects,
        max_body_bytes: spec.max_body_bytes,
    };
    if missing.is_empty() {
        return Ok(expanded);
    }
    let names: Vec<String> = missing.into_iter().collect();
    Err(format!(
        "missing parameter{}: {}",
        if names.len() == 1 { "" } else { "s" },
        names.join(", ")
    ))
}

pub fn resolve_saved_request(
    report: &SavedRequestReport,
    name: &str,
    overrides: &BTreeMap<String, String>,
) -> Result<HttpRequestSpec, String> {
    let saved = report.get(name).ok_or_else(|| {
        if report.requests.is_empty() {
            format!(
                "no saved request named `{}` (add one under .tippletree/http-requests/)",
                name.trim()
            )
        } else {
            format!(
                "no saved request named `{}` (available: {})",
                name.trim(),
                report.names().join(", ")
            )
        }
    })?;
    let mut params = saved.params.clone();
    for (key, value) in overrides {
        params.insert(key.clone(), value.clone());
    }
    expand_spec(&saved.spec, &params)
}

pub fn parse_param_overrides(pairs: &[String]) -> Result<BTreeMap<String, String>, String> {
    let mut params = BTreeMap::new();
    for pair in pairs {
        let pair = pair.trim();
        if pair.is_empty() {
            continue;
        }
        let Some((key, value)) = pair.split_once('=') else {
            return Err(format!("parameter `{pair}` must be written as name=value"));
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(format!("parameter `{pair}` is missing its name before `=`"));
        }
        params.insert(key.to_string(), value.trim().to_string());
    }
    Ok(params)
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

    fn echo_head() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 8192];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let body = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[tokio::test]
    async fn auth_header_replaces_a_differently_cased_authorization_header() {
        let port = echo_head();
        std::env::set_var("TIPPLETREE_DUPLICATE_TOKEN", "fresh-token-value");
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/"),
            headers: BTreeMap::from([(
                "authorization".to_string(),
                "Bearer stale-token".to_string(),
            )]),
            auth: Some(HttpAuth {
                kind: "bearer".to_string(),
                secret: "env:TIPPLETREE_DUPLICATE_TOKEN".to_string(),
                username: None,
                header: None,
            }),
            ..Default::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(
            response.body.matches("authorization:").count(),
            1,
            "{}",
            response.body
        );
        assert!(response.body.contains("authorization: bearer ***"));
        assert!(!response.body.contains("stale-token"));
    }

    #[tokio::test]
    async fn custom_auth_header_replaces_a_differently_cased_header() {
        let port = echo_head();
        std::env::set_var("TIPPLETREE_CUSTOM_TOKEN", "custom-token-value");
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/"),
            headers: BTreeMap::from([("x-api-key".to_string(), "stale-key".to_string())]),
            auth: Some(HttpAuth {
                kind: "header".to_string(),
                secret: "env:TIPPLETREE_CUSTOM_TOKEN".to_string(),
                username: None,
                header: Some("X-API-Key".to_string()),
            }),
            ..Default::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(
            response.body.matches("x-api-key:").count(),
            1,
            "{}",
            response.body
        );
        assert!(response.body.contains("x-api-key: ***"));
        assert!(!response.body.contains("stale-key"));
    }

    #[test]
    fn validate_headers_rejects_unsendable_names_and_values() {
        let ok = BTreeMap::from([
            ("Accept".to_string(), "application/json".to_string()),
            ("X-Trace".to_string(), "a\tb".to_string()),
        ]);
        assert!(validate_headers(&ok).is_ok());

        let bad_name = BTreeMap::from([("Bad Header".to_string(), "1".to_string())]);
        let err = validate_headers(&bad_name).unwrap_err();
        assert!(err.contains("invalid header name `Bad Header`"), "{err}");

        let empty_name = BTreeMap::from([("  ".to_string(), "1".to_string())]);
        assert!(validate_headers(&empty_name)
            .unwrap_err()
            .contains("header name is empty"));

        let newline = BTreeMap::from([("X-Note".to_string(), "one\ntwo".to_string())]);
        let err = validate_headers(&newline).unwrap_err();
        assert!(
            err.contains("header `X-Note` value contains a byte"),
            "{err}"
        );

        let non_ascii = BTreeMap::from([("X-Note".to_string(), "caf\u{e9}".to_string())]);
        assert!(validate_headers(&non_ascii)
            .unwrap_err()
            .contains("header `X-Note`"));
    }

    #[tokio::test]
    async fn unsendable_header_values_fail_before_the_request_is_sent() {
        let spec = HttpRequestSpec {
            url: "http://127.0.0.1:1/never".to_string(),
            headers: BTreeMap::from([("X-Note".to_string(), "one\ntwo".to_string())]),
            ..Default::default()
        };
        let err = send(&spec, &Config::default()).await.unwrap_err();
        assert!(
            err.contains("header `X-Note` value contains a byte"),
            "{err}"
        );
        assert!(!err.contains("request failed"), "{err}");
    }

    fn echo_raw_head() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 8192];
                let read = stream.read(&mut buffer).unwrap_or(0);
                let body = String::from_utf8_lossy(&buffer[..read]).to_string();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[tokio::test]
    async fn sensitive_request_headers_are_redacted_in_the_response() {
        let port = echo_raw_head();
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/"),
            headers: BTreeMap::from([
                ("X-API-Key".to_string(), "header-api-key-value".to_string()),
                ("Accept".to_string(), "application/json".to_string()),
            ]),
            ..Default::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        let body = response.body.to_ascii_lowercase();
        assert!(!body.contains("header-api-key-value"), "{}", response.body);
        assert!(body.contains("x-api-key: ***"), "{}", response.body);
        assert!(
            body.contains("accept: application/json"),
            "{}",
            response.body
        );
        assert!(!format_response(&response).contains("header-api-key-value"));
    }

    fn serve_bytes(body: &'static [u8], content_type: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });
        port
    }

    #[tokio::test]
    async fn binary_response_body_is_summarised_instead_of_mangled() {
        let port = serve_bytes(
            &[0x89, b'P', b'N', b'G', 0xff, 0xfe, 0x00, 0x10],
            "image/png",
        );
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/image.png"),
            ..Default::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, "[binary body: 8 bytes; not valid UTF-8]");
        assert!(!response.body.contains('\u{fffd}'));
        assert!(format_response(&response).contains("[binary body: 8 bytes"));
    }

    #[tokio::test]
    async fn truncated_utf8_body_keeps_its_valid_prefix() {
        let mut bytes: Vec<u8> = vec![b'a'; 255];
        bytes.extend_from_slice("\u{e9}".as_bytes());
        let leaked: &'static [u8] = Box::leak(bytes.into_boxed_slice());
        let port = serve_bytes(leaked, "text/plain");
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/text"),
            max_body_bytes: Some(256),
            ..Default::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        assert!(response.truncated);
        assert_eq!(response.body.len(), 255);
        assert!(response.body.chars().all(|c| c == 'a'));
    }

    #[tokio::test]
    async fn zero_timeout_is_rejected_instead_of_becoming_one_second() {
        let spec = HttpRequestSpec {
            url: "http://127.0.0.1:1/never".to_string(),
            timeout_secs: Some(0),
            ..Default::default()
        };
        let err = send(&spec, &Config::default()).await.unwrap_err();
        assert_eq!(err, "timeout_secs must be at least 1 second");
    }

    #[test]
    fn timeout_bounds_accept_one_second_and_reject_zero() {
        let one_second = HttpRequestSpec {
            url: "http://127.0.0.1:1/never".to_string(),
            timeout_secs: Some(1),
            ..Default::default()
        };
        assert!(validate_spec(&one_second).is_ok());
        let zero = HttpRequestSpec {
            url: "http://127.0.0.1:1/never".to_string(),
            timeout_secs: Some(0),
            ..Default::default()
        };
        assert_eq!(
            validate_spec(&zero).unwrap_err(),
            "timeout_secs must be at least 1 second"
        );
    }

    fn serve_many_headers(extra: Vec<(&'static str, &'static str)>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                let mut response = String::from("HTTP/1.1 200 OK\r\n");
                for (name, value) in extra {
                    response.push_str(&format!("{name}: {value}\r\n"));
                }
                response.push_str("Content-Length: 2\r\nConnection: close\r\n\r\nok");
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        });
        port
    }

    #[tokio::test]
    async fn response_headers_are_capped_by_count() {
        let names: Vec<&'static str> = (0..80)
            .map(|index| Box::leak(format!("X-Extra-{index:03}").into_boxed_str()) as &'static str)
            .collect();
        let pairs: Vec<(&'static str, &'static str)> =
            names.into_iter().map(|name| (name, "value")).collect();
        let port = serve_many_headers(pairs);
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/many"),
            ..Default::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        assert_eq!(response.status, 200);
        assert!(response.headers_truncated);
        assert_eq!(response.headers.len(), MAX_RESPONSE_HEADERS);
        assert!(format_response(&response).contains("headers (first 64 shown"));
    }

    #[tokio::test]
    async fn response_headers_are_capped_by_size() {
        let big = "x".repeat(6_000);
        let leaked: &'static str = Box::leak(big.into_boxed_str());
        let port = serve_many_headers(vec![("X-One", leaked), ("X-Two", leaked)]);
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/big"),
            ..Default::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        assert!(response.headers_truncated);
        assert_eq!(response.headers.len(), 1);
        assert!(format_response(&response).contains("headers (first 1 shown"));
        assert_eq!(response_json(&response)["headers_truncated"], true);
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
    fn origin_comparison_checks_host_and_effective_port() {
        assert!(same_origin(
            "https://Example.com/x",
            "https://example.com:443/y"
        ));
        assert!(same_origin(
            "http://example.com/a",
            "http://example.com:80/b"
        ));
        assert!(!same_origin(
            "http://127.0.0.1:8080/a",
            "http://127.0.0.1:8081/b"
        ));
        assert!(!same_origin(
            "http://127.0.0.1:8080/a",
            "https://127.0.0.1/b"
        ));
        assert!(!same_origin("http://example.com", "https://example.com"));
        assert!(!same_origin(
            "http://127.0.0.1:8080/a",
            "http://localhost:8080/b"
        ));
        assert!(!same_origin(
            "https://example.com",
            "https://api.example.com"
        ));
        assert_eq!(url_host("http://[::1]:9000/x").as_deref(), Some("[::1]"));
        assert_eq!(url_host("not a url"), None);
    }

    #[tokio::test]
    async fn redirect_to_another_port_on_the_same_host_is_refused_with_credentials() {
        let target_port = serve("final", "");
        let policy = WebPolicy::new().allow_private(true);
        let config = Config::default();
        std::env::set_var("TIPPLETREE_ORIGIN_TOKEN", "origin-secret-value");
        let port = redirect_to_other_host(format!("http://127.0.0.1:{target_port}/next"));
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/start"),
            follow_redirects: Some(true),
            auth: Some(HttpAuth {
                kind: "bearer".to_string(),
                secret: "env:TIPPLETREE_ORIGIN_TOKEN".to_string(),
                username: None,
                header: None,
            }),
            ..Default::default()
        };
        let error = send_with_policy(&spec, &config, &policy).await.unwrap_err();
        assert!(error.contains("another host"), "{error}");
        assert!(
            error.contains(&format!("127.0.0.1:{target_port}")),
            "{error}"
        );
        assert!(!error.contains("origin-secret-value"), "{error}");
    }

    #[tokio::test]
    async fn redirect_to_another_host_is_refused_for_header_credentials() {
        let target_port = serve("final", "");
        let policy = WebPolicy::new().allow_private(true);
        let config = Config::default();
        let port = redirect_to_other_host(format!("http://localhost:{target_port}/next"));
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/start"),
            follow_redirects: Some(true),
            headers: BTreeMap::from([("X-API-Key".to_string(), "header-secret-value".to_string())]),
            ..Default::default()
        };
        let error = send_with_policy(&spec, &config, &policy).await.unwrap_err();
        assert!(error.contains("another host"), "{error}");
        assert!(!error.contains("header-secret-value"), "{error}");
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

    #[tokio::test]
    async fn body_cap_stops_reading_before_the_whole_response_arrives() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer);
                let head = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 1000000\r\n\r\n";
                if stream.write_all(head.as_bytes()).is_err() {
                    return;
                }
                let chunk = vec![b'x'; 4096];
                for _ in 0..64 {
                    if stream.write_all(&chunk).is_err() {
                        return;
                    }
                }
                std::thread::sleep(std::time::Duration::from_secs(3));
            }
        });
        let config = Config::default();
        let spec = HttpRequestSpec {
            url: format!("http://127.0.0.1:{port}/"),
            max_body_bytes: Some(1024),
            ..Default::default()
        };
        let started = std::time::Instant::now();
        let response = send(&spec, &config).await.unwrap();
        let elapsed = started.elapsed();
        assert!(response.truncated);
        assert_eq!(response.body.len(), 1024);
        assert!(
            elapsed < Duration::from_secs(2),
            "the cap waited for the full body: {elapsed:?}"
        );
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

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-http-requests-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn loads_saved_requests_with_project_override() {
        let home = temp_dir("home");
        let cwd = temp_dir("cwd");
        let global_dir = home
            .join(".config")
            .join("tippletree")
            .join("http-requests");
        let project_dir = cwd.join(".tippletree").join("http-requests");
        fs::create_dir_all(&global_dir).unwrap();
        fs::create_dir_all(&project_dir).unwrap();
        fs::write(
            global_dir.join("api.toml"),
            "[get_user]\ndescription = \"global\"\nurl = \"https://api.example.test/users/{{id}}\"\n",
        )
        .unwrap();
        fs::write(
            project_dir.join("api.toml"),
            "[get_user]\ndescription = \"project\"\nurl = \"https://api.example.test/users/{{id}}\"\n\n[health]\nurl = \"https://api.example.test/health\"\n",
        )
        .unwrap();
        let report = SavedRequestLoader::new(&home, &cwd).load();
        assert!(report.warnings.is_empty());
        assert_eq!(report.names(), vec!["get_user", "health"]);
        assert_eq!(report.get("get_user").unwrap().description, "project");
        assert!(report.get("GET_USER").is_some());
        assert_eq!(report.name_of("health").as_deref(), Some("health"));

        let err = resolve_saved_request(&report, "get_user", &BTreeMap::new()).unwrap_err();
        assert_eq!(err, "missing parameter: id");
        let overrides = BTreeMap::from([("id".to_string(), "9".to_string())]);
        let spec = resolve_saved_request(&report, "get_user", &overrides).unwrap();
        assert_eq!(spec.url, "https://api.example.test/users/9");
    }

    #[test]
    fn loader_finds_project_requests_from_a_subdirectory() {
        let home = temp_dir("nested-home");
        let cwd = temp_dir("nested-cwd");
        let project_dir = cwd.join(".tippletree").join("http-requests");
        fs::create_dir_all(&project_dir).unwrap();
        fs::write(
            project_dir.join("api.toml"),
            "[health]\nurl = \"https://api.example.test/health\"\n",
        )
        .unwrap();
        let nested = cwd.join("src").join("deep");
        fs::create_dir_all(&nested).unwrap();
        let report = SavedRequestLoader::new(&home, &nested).load();
        assert!(report.warnings.is_empty());
        assert_eq!(report.names(), vec!["health"]);
    }

    #[test]
    fn loader_warns_on_invalid_request_file() {
        let home = temp_dir("bad-home");
        let cwd = temp_dir("bad-cwd");
        let project_dir = cwd.join(".tippletree").join("http-requests");
        fs::create_dir_all(&project_dir).unwrap();
        fs::write(project_dir.join("broken.toml"), "not = [valid").unwrap();
        let report = SavedRequestLoader::new(&home, &cwd).load();
        assert!(report.requests.is_empty());
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("broken.toml"));
    }

    #[test]
    fn expands_params_in_url_headers_and_json() {
        let spec = HttpRequestSpec {
            method: "POST".to_string(),
            url: "https://api.example.test/users/{{ id }}".to_string(),
            headers: BTreeMap::from([("X-Tenant".to_string(), "{{tenant}}".to_string())]),
            body: Some("{\"name\":\"{{name}}\"}".to_string()),
            json: None,
            ..HttpRequestSpec::default()
        };
        let params = BTreeMap::from([
            ("id".to_string(), "42".to_string()),
            ("tenant".to_string(), "acme".to_string()),
            ("name".to_string(), "Ada".to_string()),
            ("unused".to_string(), "ignored".to_string()),
        ]);
        let expanded = expand_spec(&spec, &params).unwrap();
        assert_eq!(expanded.url, "https://api.example.test/users/42");
        assert_eq!(expanded.headers.get("X-Tenant").unwrap(), "acme");
        assert_eq!(expanded.body.as_deref(), Some("{\"name\":\"Ada\"}"));

        let json_spec = HttpRequestSpec {
            url: "https://api.example.test".to_string(),
            json: Some(serde_json::json!({"text": "{{name}}", "{{field}}": "value"})),
            ..HttpRequestSpec::default()
        };
        let params = BTreeMap::from([
            ("name".to_string(), "Ada".to_string()),
            ("field".to_string(), "email".to_string()),
        ]);
        let expanded = expand_spec(&json_spec, &params).unwrap();
        assert_eq!(
            expanded.json,
            Some(serde_json::json!({"text": "Ada", "email": "value"}))
        );

        let missing_key = HttpRequestSpec {
            url: "https://api.example.test".to_string(),
            json: Some(serde_json::json!({"{{field}}": "value"})),
            ..HttpRequestSpec::default()
        };
        assert_eq!(
            expand_spec(&missing_key, &BTreeMap::new()).unwrap_err(),
            "missing parameter: field"
        );
    }

    #[test]
    fn expand_spec_reports_missing_params() {
        let spec = HttpRequestSpec {
            url: "https://api.example.test/{{id}}/{{extra}}".to_string(),
            ..HttpRequestSpec::default()
        };
        let params = BTreeMap::from([("id".to_string(), "1".to_string())]);
        let err = expand_spec(&spec, &params).unwrap_err();
        assert_eq!(err, "missing parameter: extra");
    }

    #[test]
    fn resolve_saved_request_applies_defaults_then_overrides() {
        let mut report = SavedRequestReport::default();
        report.requests.insert(
            "fetch".to_string(),
            SavedRequest {
                description: "fetch a user".to_string(),
                params: BTreeMap::from([
                    ("id".to_string(), "1".to_string()),
                    ("tenant".to_string(), "acme".to_string()),
                ]),
                spec: HttpRequestSpec {
                    method: "GET".to_string(),
                    url: "https://api.example.test/{{tenant}}/users/{{id}}".to_string(),
                    ..HttpRequestSpec::default()
                },
            },
        );
        let spec = resolve_saved_request(&report, "fetch", &BTreeMap::new()).unwrap();
        assert_eq!(spec.url, "https://api.example.test/acme/users/1");
        let overrides = BTreeMap::from([("id".to_string(), "7".to_string())]);
        let spec = resolve_saved_request(&report, "FETCH", &overrides).unwrap();
        assert_eq!(spec.url, "https://api.example.test/acme/users/7");
        let err = resolve_saved_request(&report, "missing", &BTreeMap::new()).unwrap_err();
        assert_eq!(err, "no saved request named `missing` (available: fetch)");
    }

    #[test]
    fn parse_param_overrides_reads_pairs() {
        let pairs = vec!["id=42".to_string(), " token = abc ".to_string()];
        let parsed = parse_param_overrides(&pairs).unwrap();
        assert_eq!(parsed.get("id").unwrap(), "42");
        assert_eq!(parsed.get("token").unwrap(), "abc");
        assert!(parse_param_overrides(&["novalue".to_string()]).is_err());
        assert!(parse_param_overrides(&["=value".to_string()]).is_err());
        assert!(parse_param_overrides(&[]).unwrap().is_empty());
    }
}
