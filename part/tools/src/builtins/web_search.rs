use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tipple_config::{Permission, WebSearchConfig};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::truncate_output;

const MAX_RESULTS_CAP: usize = 20;
const MAX_CACHE_ENTRIES: usize = 128;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const MAX_OUTPUT_CHARS: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    provider: String,
    base_url: String,
    query: String,
    limit: usize,
}

struct CacheEntry {
    results: Vec<WebSearchResult>,
    stored: Instant,
}

fn result_cache() -> &'static Mutex<HashMap<CacheKey, CacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<CacheKey, CacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_lookup(key: &CacheKey, ttl: Duration) -> Option<Vec<WebSearchResult>> {
    let mut cache = result_cache().lock().ok()?;
    match cache.get(key) {
        Some(entry) if entry.stored.elapsed() < ttl => Some(entry.results.clone()),
        Some(_) => {
            cache.remove(key);
            None
        }
        None => None,
    }
}

fn cache_store(key: CacheKey, results: Vec<WebSearchResult>, ttl: Duration) {
    let Ok(mut cache) = result_cache().lock() else {
        return;
    };
    cache.retain(|_, entry| entry.stored.elapsed() < ttl);
    if cache.len() >= MAX_CACHE_ENTRIES {
        if let Some(oldest) = cache
            .iter()
            .min_by_key(|(_, entry)| entry.stored)
            .map(|(key, _)| key.clone())
        {
            cache.remove(&oldest);
        }
    }
    cache.insert(
        key,
        CacheEntry {
            results,
            stored: Instant::now(),
        },
    );
}

fn search_output(
    provider: &str,
    query: &str,
    results: Vec<WebSearchResult>,
    cached: bool,
) -> ToolOutput {
    let count = results.len();
    let mut payload = json!({
        "query": query,
        "provider": provider,
        "results": results,
    });
    if cached {
        payload["cached"] = json!(true);
    }
    let content = truncate_output(
        &serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string()),
        MAX_OUTPUT_CHARS,
    );
    let preview = format!(
        "{count} result{} from {provider}{}",
        if count == 1 { "" } else { "s" },
        if cached { " (cached)" } else { "" }
    );
    let guarded = crate::injection::annotate_untrusted(&content, "web_search");
    ToolOutput::new(
        guarded,
        ToolDisplay::new(ToolKind::Other, "web search").with_preview(preview),
    )
}

pub struct WebSearchTool {
    config: WebSearchConfig,
}

impl WebSearchTool {
    pub fn new(config: WebSearchConfig) -> Self {
        Self { config }
    }

    fn provider(&self) -> String {
        std::env::var("TIPPLE_WEB_SEARCH_PROVIDER")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| self.config.provider.clone())
            .trim()
            .to_ascii_lowercase()
    }

    fn api_key(&self, provider: &str) -> Option<String> {
        let env_name = match provider {
            "brave" => Some("BRAVE_API_KEY"),
            "tavily" => Some("TAVILY_API_KEY"),
            _ => None,
        };
        if let Some(name) = env_name {
            if let Ok(value) = std::env::var(name) {
                if !value.trim().is_empty() {
                    return Some(value.trim().to_string());
                }
            }
        }
        self.config
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    }

    fn base_url(&self, provider: &str) -> Option<String> {
        let env_name = match provider {
            "brave" => Some("BRAVE_SEARCH_BASE_URL"),
            "tavily" => Some("TAVILY_BASE_URL"),
            "searxng" => Some("SEARXNG_BASE_URL"),
            "duckduckgo" => Some("DUCKDUCKGO_BASE_URL"),
            _ => None,
        };
        if let Some(name) = env_name {
            if let Ok(value) = std::env::var(name) {
                if !value.trim().is_empty() {
                    return Some(value.trim().to_string());
                }
            }
        }
        self.config
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(|value| value.trim_end_matches('/').to_string())
    }

    fn cache_ttl(&self) -> Duration {
        let secs = std::env::var("TIPPLE_WEB_SEARCH_CACHE_TTL_SECS")
            .ok()
            .and_then(|value| value.trim().parse::<u64>().ok())
            .unwrap_or(self.config.cache_ttl_secs);
        Duration::from_secs(secs)
    }

    async fn search(
        &self,
        client: &reqwest::Client,
        query: &str,
        limit: usize,
    ) -> Result<Vec<WebSearchResult>, String> {
        let provider = self.provider();
        let timeout = Duration::from_millis(self.config.timeout_ms.max(1));
        let results = match provider.as_str() {
            "brave" => self.search_brave(client, query, limit, timeout).await?,
            "tavily" => self.search_tavily(client, query, limit, timeout).await?,
            "searxng" => self.search_searxng(client, query, limit, timeout).await?,
            "duckduckgo" => {
                self.search_duckduckgo(client, query, limit, timeout)
                    .await?
            }
            other => return Err(format!("unsupported web_search provider: {other}")),
        };
        Ok(results.into_iter().take(limit).collect())
    }

    fn policy_client(&self, ctx: &ToolContext) -> Result<reqwest::Client, String> {
        let policy = ctx
            .sandbox
            .as_ref()
            .map(|sandbox| sandbox.web_policy().clone())
            .unwrap_or_default();
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= 4 {
                    return attempt.error("too many redirects".to_string());
                }
                if let Err(err) = policy.check_url(attempt.url().as_str()) {
                    return attempt.error(err.to_string());
                }
                attempt.follow()
            }))
            .build()
            .map_err(|err| err.to_string())
    }

    async fn send_json(
        &self,
        builder: reqwest::RequestBuilder,
        timeout: Duration,
    ) -> Result<Value, String> {
        let (status, text) = match tokio::time::timeout(timeout, async {
            let response = builder
                .send()
                .await
                .map_err(|err| format!("web search request failed: {}", describe_error(err)))?;
            let status = response.status();
            let text = read_text_capped(response, MAX_RESPONSE_BYTES).await?;
            Ok::<(reqwest::StatusCode, String), String>((status, text))
        })
        .await
        {
            Ok(result) => result?,
            Err(_) => return Err("web search request timed out".to_string()),
        };
        if !status.is_success() {
            return Err(format!(
                "web search returned status {}: {}",
                status.as_u16(),
                truncate_output(&text, 200)
            ));
        }
        serde_json::from_str(&text).map_err(|err| format!("web search JSON error: {err}"))
    }

    async fn search_brave(
        &self,
        client: &reqwest::Client,
        query: &str,
        limit: usize,
        timeout: Duration,
    ) -> Result<Vec<WebSearchResult>, String> {
        let base = self
            .base_url("brave")
            .unwrap_or_else(|| "https://api.search.brave.com/res/v1/web/search".to_string());
        let key = self
            .api_key("brave")
            .ok_or_else(|| "brave web_search requires api_key or BRAVE_API_KEY".to_string())?;
        let url = format!("{base}?q={}&count={limit}", percent_encode(query));
        let value = self
            .send_json(
                client
                    .get(url)
                    .header("x-subscription-token", key)
                    .header("accept", "application/json"),
                timeout,
            )
            .await?;
        parse_results_array(
            value.pointer("/web/results"),
            &value,
            "description",
            "brave",
        )
    }

    async fn search_tavily(
        &self,
        client: &reqwest::Client,
        query: &str,
        limit: usize,
        timeout: Duration,
    ) -> Result<Vec<WebSearchResult>, String> {
        let base = self
            .base_url("tavily")
            .unwrap_or_else(|| "https://api.tavily.com/search".to_string());
        let key = self
            .api_key("tavily")
            .ok_or_else(|| "tavily web_search requires api_key or TAVILY_API_KEY".to_string())?;
        let body = json!({"api_key": key, "query": query, "max_results": limit});
        let value = self
            .send_json(
                client
                    .post(base)
                    .header("content-type", "application/json")
                    .json(&body),
                timeout,
            )
            .await?;
        parse_results_array(value.get("results"), &value, "content", "tavily")
    }

    async fn search_searxng(
        &self,
        client: &reqwest::Client,
        query: &str,
        limit: usize,
        timeout: Duration,
    ) -> Result<Vec<WebSearchResult>, String> {
        let base = self.base_url("searxng").ok_or_else(|| {
            "searxng web_search requires base_url or SEARXNG_BASE_URL".to_string()
        })?;
        let url = format!(
            "{base}/search?format=json&q={}&count={limit}",
            percent_encode(query)
        );
        let value = self
            .send_json(
                client.get(url).header("accept", "application/json"),
                timeout,
            )
            .await?;
        parse_results_array(value.get("results"), &value, "content", "searxng")
    }

    async fn search_duckduckgo(
        &self,
        client: &reqwest::Client,
        query: &str,
        limit: usize,
        timeout: Duration,
    ) -> Result<Vec<WebSearchResult>, String> {
        let base = self
            .base_url("duckduckgo")
            .unwrap_or_else(|| "https://html.duckduckgo.com/html/".to_string());
        let separator = if base.ends_with('/') { "?" } else { "/?" };
        let url = format!("{base}{separator}q={}", percent_encode(query));
        let (status, html) = match tokio::time::timeout(timeout, async {
            let response = client
                .get(url)
                .header("accept", "text/html")
                .header("user-agent", "tipple/0.0.1")
                .send()
                .await
                .map_err(|err| format!("web search request failed: {}", describe_error(err)))?;
            let status = response.status();
            let html = read_text_capped(response, MAX_RESPONSE_BYTES).await?;
            Ok::<(reqwest::StatusCode, String), String>((status, html))
        })
        .await
        {
            Ok(result) => result?,
            Err(_) => return Err("web search request timed out".to_string()),
        };
        if !status.is_success() {
            return Err(format!(
                "web search returned status {}: {}",
                status.as_u16(),
                truncate_output(&html, 200)
            ));
        }
        let results = parse_duckduckgo(&html);
        Ok(results.into_iter().take(limit).collect())
    }
}

fn describe_error(err: reqwest::Error) -> String {
    let mut message = err.to_string();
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

async fn read_text_capped(response: reqwest::Response, cap: usize) -> Result<String, String> {
    let mut response = response;
    let mut body: Vec<u8> = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| format!("web search response failed: {err}"))?
    {
        if body.len() + chunk.len() > cap {
            return Err("web search response too large".to_string());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&body).to_string())
}

fn provider_error(payload: &Value) -> Option<String> {
    payload
        .get("error")
        .map(|error| match error {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .or_else(|| {
            payload
                .get("detail")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

fn parse_results_array(
    results: Option<&Value>,
    payload: &Value,
    snippet_key: &str,
    provider: &str,
) -> Result<Vec<WebSearchResult>, String> {
    let Some(results) = results else {
        if let Some(detail) = provider_error(payload) {
            return Err(format!("{provider} web search error: {detail}"));
        }
        return Err(format!(
            "{provider} web search response did not include a results list"
        ));
    };
    let Some(items) = results.as_array() else {
        return Err(format!(
            "{provider} web search response results field is not a list"
        ));
    };
    Ok(items
        .iter()
        .filter_map(|item| {
            let title = item.get("title").and_then(Value::as_str)?.trim();
            let url = item.get("url").and_then(Value::as_str)?.trim();
            if title.is_empty() || url.is_empty() {
                return None;
            }
            let snippet = item
                .get(snippet_key)
                .or_else(|| item.get("description"))
                .or_else(|| item.get("snippet"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim();
            Some(WebSearchResult {
                title: title.to_string(),
                url: url.to_string(),
                snippet: snippet.to_string(),
            })
        })
        .collect())
}

fn parse_duckduckgo(html: &str) -> Vec<WebSearchResult> {
    let anchor_re =
        Regex::new(r#"(?s)<a[^>]*class="[^"]*result__a[^"]*"[^>]*href="([^"]+)"[^>]*>(.*?)</a>"#)
            .expect("anchor regex");
    let snippet_re = Regex::new(r#"(?s)<a[^>]*class="[^"]*result__snippet[^"]*"[^>]*>(.*?)</a>"#)
        .expect("snippet regex");
    let mut snippets = Vec::new();
    for capture in snippet_re.captures_iter(html) {
        let text = capture.get(1).map(|m| m.as_str()).unwrap_or_default();
        snippets.push(clean_html(text));
    }
    let mut results = Vec::new();
    for (index, capture) in anchor_re.captures_iter(html).enumerate() {
        let href = capture.get(1).map(|m| m.as_str()).unwrap_or_default();
        let title = clean_html(capture.get(2).map(|m| m.as_str()).unwrap_or_default());
        let url = decode_ddg_url(href);
        if title.is_empty() || url.is_empty() {
            continue;
        }
        let snippet = snippets.get(index).cloned().unwrap_or_default();
        results.push(WebSearchResult {
            title,
            url,
            snippet,
        });
    }
    results
}

fn decode_ddg_url(href: &str) -> String {
    let href = decode_entities(href.trim());
    if let Some(rest) = href.split("uddg=").nth(1) {
        let encoded = rest.split('&').next().unwrap_or(rest);
        return percent_decode(encoded);
    }
    href
}

fn clean_html(input: &str) -> String {
    let tag_re = Regex::new(r"(?s)<[^>]*>").expect("tag regex");
    let text = tag_re.replace_all(input, " ");
    let decoded = decode_entities(&text);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_entities(input: &str) -> String {
    input
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(byte as char);
        } else if byte == b' ' {
            encoded.push('+');
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_digit(bytes[index + 1]), hex_digit(bytes[index + 2]))
            {
                decoded.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        if bytes[index] == b'+' {
            decoded.push(b' ');
        } else {
            decoded.push(bytes[index]);
        }
        index += 1;
    }
    String::from_utf8_lossy(&decoded).to_string()
}

#[async_trait::async_trait]
impl Tool for WebSearchTool {
    fn name(&self) -> &str {
        "web_search"
    }

    fn description(&self) -> &str {
        "Search the public web and return structured results (title, url, snippet). Use web_fetch to read a result."
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Search query"},
                "max_results": {"type": "integer", "description": "Maximum number of results"},
                "fresh": {"type": "boolean", "description": "Skip cached results and search again"}
            },
            "required": ["query"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "web_search",
                "offline mode: network access is disabled",
            ));
        }
        let query = input
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if query.is_empty() {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "web_search",
                "query must not be empty",
            ));
        }
        if query.chars().count() > 500 {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "web_search",
                "query is too long (max 500 characters)",
            ));
        }
        let limit = input
            .get("max_results")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(self.config.max_results.max(1))
            .clamp(1, MAX_RESULTS_CAP);
        let provider = self.provider();
        let ttl = self.cache_ttl();
        let fresh = input.get("fresh").and_then(Value::as_bool).unwrap_or(false);
        let cache_key = CacheKey {
            provider: provider.clone(),
            base_url: self.base_url(&provider).unwrap_or_default(),
            query: query.to_string(),
            limit,
        };
        if !fresh && !ttl.is_zero() {
            if let Some(results) = cache_lookup(&cache_key, ttl) {
                return Ok(search_output(&provider, query, results, true));
            }
        }
        let client = match self.policy_client(ctx) {
            Ok(client) => client,
            Err(message) => return Ok(ToolOutput::error(ToolKind::Other, "web_search", message)),
        };
        match self.search(&client, query, limit).await {
            Ok(results) => {
                if results.is_empty() {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "web_search",
                        format!("no results for query using {provider}"),
                    ));
                }
                if !ttl.is_zero() {
                    cache_store(cache_key, results.clone(), ttl);
                }
                Ok(search_output(&provider, query, results, false))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "web_search", message)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn percent_decode_handles_multibyte_and_malformed_escapes() {
        assert_eq!(percent_decode("rust%20lang+1"), "rust lang 1");
        assert_eq!(percent_decode("caf%C3%A9"), "café");
        assert_eq!(percent_decode("%"), "%");
        assert_eq!(percent_decode("%2"), "%2");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("%€"), "%€");
    }

    #[test]
    fn parse_results_array_reports_shape_and_provider_errors() {
        let payload = json!({
            "results": [
                {"title": " A ", "url": " https://a.example ", "content": " snippet "},
                {"title": "", "url": "https://skip.example"}
            ]
        });
        let results =
            parse_results_array(payload.get("results"), &payload, "content", "tavily").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].title, "A");
        assert_eq!(results[0].url, "https://a.example");
        assert_eq!(results[0].snippet, "snippet");

        let empty = json!({"results": []});
        assert!(
            parse_results_array(empty.get("results"), &empty, "content", "tavily")
                .unwrap()
                .is_empty()
        );

        let malformed = json!({"web": {"results": {"title": "not a list"}}});
        let err = parse_results_array(
            malformed.pointer("/web/results"),
            &malformed,
            "description",
            "brave",
        )
        .unwrap_err();
        assert!(err.contains("not a list"), "{err}");

        let missing = json!({"answer": "no result key"});
        let err =
            parse_results_array(missing.get("results"), &missing, "content", "tavily").unwrap_err();
        assert!(err.contains("did not include a results list"), "{err}");

        let error = json!({"error": {"code": 401, "message": "invalid api key"}});
        let err =
            parse_results_array(error.get("results"), &error, "content", "brave").unwrap_err();
        assert!(err.contains("invalid api key"), "{err}");
    }

    #[test]
    fn cache_entries_expire_when_the_ttl_passes() {
        let key = CacheKey {
            provider: "searxng".to_string(),
            base_url: "http://ttl.example".to_string(),
            query: "expiry probe".to_string(),
            limit: 1,
        };
        let results = vec![WebSearchResult {
            title: "T".to_string(),
            url: "https://example.com/t".to_string(),
            snippet: "s".to_string(),
        }];
        cache_store(key.clone(), results.clone(), Duration::from_secs(60));
        assert_eq!(cache_lookup(&key, Duration::from_secs(60)), Some(results));
        assert_eq!(cache_lookup(&key, Duration::from_millis(0)), None);
        assert_eq!(cache_lookup(&key, Duration::from_secs(60)), None);
    }

    #[tokio::test]
    async fn repeats_come_from_the_cache_and_fresh_bypasses_it() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let server_hits = hits.clone();
        let server = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                server_hits.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                let body = r#"{"results":[{"title":"Cached Result","url":"https://example.com/cached","content":"cached snippet"}]}"#;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.flush().await;
            }
        });
        let tool = WebSearchTool::new(WebSearchConfig {
            provider: "searxng".to_string(),
            base_url: Some(format!("http://{address}")),
            cache_ttl_secs: 60,
            ..WebSearchConfig::default()
        });
        let ctx = ToolContext::new(".");
        let probe = json!({"query": "cache probe"});

        let first = tool.execute(probe.clone(), &ctx).await.unwrap();
        assert!(!first.is_error, "{}", first.content);
        assert!(!first.content.contains("\"cached\""), "{}", first.content);
        let second = tool.execute(probe.clone(), &ctx).await.unwrap();
        assert!(!second.is_error, "{}", second.content);
        assert!(
            second.content.contains("\"cached\": true"),
            "{}",
            second.content
        );
        assert!(
            second.content.contains("https://example.com/cached"),
            "{}",
            second.content
        );
        assert!(
            second.content.contains("cached snippet"),
            "{}",
            second.content
        );
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1);

        let fresh = tool
            .execute(json!({"query": "cache probe", "fresh": true}), &ctx)
            .await
            .unwrap();
        assert!(!fresh.is_error, "{}", fresh.content);
        assert!(!fresh.content.contains("\"cached\""), "{}", fresh.content);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);

        let uncached = WebSearchTool::new(WebSearchConfig {
            provider: "searxng".to_string(),
            base_url: Some(format!("http://{address}")),
            cache_ttl_secs: 0,
            ..WebSearchConfig::default()
        });
        let zero = json!({"query": "no cache probe"});
        assert!(!uncached.execute(zero.clone(), &ctx).await.unwrap().is_error);
        let second_zero = uncached.execute(zero, &ctx).await.unwrap();
        assert!(!second_zero.content.contains("\"cached\""));
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 4);
        server.abort();
    }

    async fn serve_body(head: &[u8], body: Vec<u8>) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let head = head.to_vec();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                let _ = stream.write_all(&head).await;
                let _ = stream.write_all(&body).await;
                let _ = stream.flush().await;
            }
        });
        format!("http://{address}/")
    }

    #[tokio::test]
    async fn capped_reader_returns_small_bodies() {
        let url = serve_body(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\n",
            b"hello".to_vec(),
        )
        .await;
        let response = reqwest::Client::new().get(url).send().await.unwrap();
        let text = read_text_capped(response, 1024).await.unwrap();
        assert_eq!(text, "hello");
    }

    #[tokio::test]
    async fn oversized_search_response_is_rejected_while_streaming() {
        let url = serve_body(
            b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n",
            vec![b'a'; 200_000],
        )
        .await;
        let response = reqwest::Client::new().get(url).send().await.unwrap();
        let error = read_text_capped(response, 1024).await.unwrap_err();
        assert!(error.contains("too large"), "{error}");
    }

    #[tokio::test]
    async fn stalled_response_body_times_out() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                let _ = stream
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n")
                    .await;
                let _ = stream.flush().await;
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
        let config = WebSearchConfig {
            provider: "searxng".to_string(),
            base_url: Some(format!("http://{address}")),
            timeout_ms: 200,
            ..WebSearchConfig::default()
        };
        let tool = WebSearchTool::new(config);
        let ctx = ToolContext::new(".");
        let output = tool.execute(json!({"query": "rust"}), &ctx).await.unwrap();
        assert!(output.is_error, "{}", output.content);
        assert!(output.content.contains("timed out"), "{}", output.content);
        server.abort();
    }

    #[tokio::test]
    async fn redirect_to_host_outside_the_policy_is_refused() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                let response = "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/secret\r\nContent-Length: 0\r\n\r\n";
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.flush().await;
            }
        });
        let config = WebSearchConfig {
            provider: "searxng".to_string(),
            base_url: Some(format!("http://localhost:{}", address.port())),
            timeout_ms: 2000,
            ..WebSearchConfig::default()
        };
        let tool = WebSearchTool::new(config);
        let sandbox = std::sync::Arc::new(
            tipple_sandbox::Sandbox::new(".").with_web_policy(
                tipple_sandbox::WebPolicy::default()
                    .allow_private(true)
                    .allow_hosts(vec!["localhost".to_string()]),
            ),
        );
        let ctx = ToolContext::new(".").with_sandbox(sandbox);
        let output = tool.execute(json!({"query": "rust"}), &ctx).await.unwrap();
        assert!(output.is_error, "{}", output.content);
        assert!(
            output.content.contains("not in the allowlist"),
            "{}",
            output.content
        );
        server.abort();
    }

    #[tokio::test]
    async fn offline_mode_refuses_search() {
        let tool = WebSearchTool::new(Default::default());
        let ctx = ToolContext::new(".").with_offline(true);
        let output = tool.execute(json!({"query": "rust"}), &ctx).await.unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("offline mode"));
    }
}
