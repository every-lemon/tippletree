use std::time::Duration;

use serde_json::{json, Value};
use tipple_sandbox::WebPolicy;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};

pub const DEFAULT_MAX_CHARS: usize = 12_000;
pub const MAX_MAX_CHARS: usize = 50_000;
const MAX_DOWNLOAD_BYTES: usize = 500_000;
const MAX_REDIRECTS: usize = 4;

pub struct WebFetchTool;

pub fn html_to_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut without_blocks = String::with_capacity(html.len());
    let mut cursor = 0usize;
    while cursor < html.len() {
        let rest = &lower[cursor..];
        let skip = if rest.starts_with("<script") {
            "</script>"
        } else if rest.starts_with("<style") {
            "</style>"
        } else {
            ""
        };
        if !skip.is_empty() {
            if let Some(end) = rest.find(skip) {
                cursor += end + skip.len();
                continue;
            }
            break;
        }
        if html[cursor..].starts_with('<') {
            if let Some(end) = rest.find('>') {
                cursor += end + 1;
                without_blocks.push(' ');
                continue;
            }
            break;
        }
        let next = html[cursor..]
            .find('<')
            .map(|offset| cursor + offset)
            .unwrap_or(html.len());
        without_blocks.push_str(&html[cursor..next]);
        cursor = next;
    }
    let decoded = without_blocks
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");
    let mut lines = Vec::new();
    for line in decoded.lines() {
        let collapsed = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            if !lines.is_empty() && lines.last().map(String::as_str) != Some("") {
                lines.push(String::new());
            }
        } else {
            lines.push(collapsed);
        }
    }
    let mut text = lines.join("\n");
    while text.ends_with("\n\n") {
        text.pop();
    }
    text.trim().to_string()
}

fn check_policy(ctx: &ToolContext, url: &str) -> Result<(), ToolError> {
    let result = match &ctx.sandbox {
        Some(sandbox) => sandbox.check_url(url),
        None => WebPolicy::default().check_url(url),
    };
    result.map_err(|err| ToolError::Denied(err.to_string()))
}

#[async_trait::async_trait]
impl Tool for WebFetchTool {
    fn name(&self) -> &str {
        "web_fetch"
    }

    fn description(&self) -> &str {
        "Fetch an HTTP(S) URL and return readable text with HTML stripped and output size capped"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "url": {"type": "string", "description": "HTTP or HTTPS URL"},
                "max_chars": {"type": "integer", "description": "Maximum characters to return"}
            },
            "required": ["url"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "web_fetch",
                "offline mode: network access is disabled",
            ));
        }
        let raw_url = input
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing url".to_string()))?;
        let max_chars = input
            .get("max_chars")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_MAX_CHARS)
            .min(MAX_MAX_CHARS);
        check_policy(ctx, raw_url)?;
        let mut current =
            reqwest::Url::parse(raw_url).map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|err| ToolError::Io(err.to_string()))?;

        let mut response = None;
        for _ in 0..=MAX_REDIRECTS {
            check_policy(ctx, current.as_str())?;
            let fetched = client
                .get(current.clone())
                .header("user-agent", "tipple/0.0.1")
                .send()
                .await
                .map_err(|err| ToolError::Io(err.to_string()))?;
            if fetched.status().is_redirection() {
                if let Some(location) = fetched
                    .headers()
                    .get("location")
                    .and_then(|value| value.to_str().ok())
                {
                    current = current
                        .join(location)
                        .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
                    continue;
                }
            }
            response = Some(fetched);
            break;
        }
        let mut response =
            response.ok_or_else(|| ToolError::Other("too many redirects".to_string()))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let message = format!("HTTP status {status} for {}", current.as_str());
            return Ok(ToolOutput::error(
                ToolKind::Other,
                current.as_str(),
                message,
            ));
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|err| ToolError::Io(err.to_string()))?
        {
            let remaining = MAX_DOWNLOAD_BYTES.saturating_sub(bytes.len());
            if chunk.len() >= remaining {
                bytes.extend_from_slice(&chunk[..remaining]);
                break;
            }
            bytes.extend_from_slice(&chunk);
        }
        let body = String::from_utf8_lossy(&bytes);
        let text = if content_type.contains("html") || body.contains('<') {
            html_to_text(&body)
        } else {
            body.to_string()
        };
        let content = truncate_output(&text, max_chars);
        let guarded = crate::injection::annotate_untrusted(&content, current.as_str());
        let display = ToolDisplay::new(ToolKind::Other, current.as_str())
            .with_preview(first_lines(&guarded, 12));
        Ok(ToolOutput::new(guarded, display))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn stops_reading_an_endless_response_at_the_download_cap() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\n\r\n")
                .await;
            let chunk = vec![b'a'; 64 * 1024];
            while socket.write_all(&chunk).await.is_ok() {}
        });
        let sandbox = std::sync::Arc::new(
            tipple_sandbox::Sandbox::new(".")
                .with_web_policy(tipple_sandbox::WebPolicy::new().allow_private(true)),
        );
        let ctx = ToolContext::new(".").with_sandbox(sandbox);
        let result = tokio::time::timeout(
            Duration::from_secs(10),
            WebFetchTool.execute(json!({"url": format!("http://{addr}/")}), &ctx),
        )
        .await
        .expect("web_fetch kept reading past its download cap")
        .unwrap();
        assert!(!result.is_error);
        assert!(result.content.chars().count() <= MAX_MAX_CHARS + 256);
        server.abort();
    }

    #[test]
    fn strips_html_to_readable_text() {
        let html = r#"<html><head><title>Hi</title><style>body{color:red}</style></head>
        <body><h1>Hello &amp; welcome</h1><script>alert(1)</script><p>Second   line</p></body></html>"#;
        let text = html_to_text(html);
        assert!(text.contains("Hello & welcome"));
        assert!(text.contains("Second line"));
        assert!(!text.contains("alert"));
        assert!(!text.contains("color:red"));
        assert!(!text.contains("<p>"));
    }

    #[tokio::test]
    async fn offline_mode_refuses_fetch() {
        let tool = WebFetchTool;
        let ctx = ToolContext::new(".").with_offline(true);
        let output = tool
            .execute(json!({"url": "https://example.com"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("offline mode"));
    }

    #[tokio::test]
    async fn blocks_local_and_private_hosts_by_default() {
        let tool = WebFetchTool;
        let ctx = ToolContext::new(".");
        for url in [
            "http://localhost:8080/test",
            "http://127.0.0.1/",
            "http://192.168.1.1/",
            "http://169.254.169.254/latest/meta-data",
            "http://10.0.0.5/",
            "file:///etc/passwd",
        ] {
            let result = tool.execute(json!({"url": url}), &ctx).await;
            assert!(result.is_err(), "url not blocked: {url}");
        }
        let err = tool
            .execute(json!({"url": "http://localhost/"}), &ctx)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("blocked"));
    }

    #[test]
    fn policy_allows_public_and_allowlisted_hosts() {
        let policy = WebPolicy::default();
        assert!(policy.check_url("https://example.com/page").is_ok());
        assert!(policy.check_url("http://127.0.0.1/").is_err());
        let restricted = WebPolicy::default().allow_hosts(vec!["example.com".to_string()]);
        assert!(restricted.check_url("https://example.com/a").is_ok());
        assert!(restricted.check_url("https://other.com/a").is_err());
        let deny = WebPolicy::default().deny_host("evil.com");
        assert!(deny.check_url("https://evil.com/").is_err());
        let private = WebPolicy::default().allow_private(true);
        assert!(private.check_url("http://127.0.0.1/").is_ok());
    }
}
