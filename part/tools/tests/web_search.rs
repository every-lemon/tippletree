use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use serde_json::{json, Value};
use tipple_config::{Permission, WebSearchConfig};
use tipple_tools::{Tool, ToolContext, WebSearchTool};

fn read_request(stream: &mut std::net::TcpStream) -> Option<(String, String)> {
    let mut buffer = Vec::new();
    let mut header_end = None;
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if header_end.is_none() {
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                header_end = Some(position + 4);
            }
        }
        if let Some(end) = header_end {
            let headers = String::from_utf8_lossy(&buffer[..end]).to_string();
            let first = headers.lines().next().unwrap_or("").to_string();
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    if name.eq_ignore_ascii_case("content-length") {
                        value.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            if buffer.len() >= end + length {
                let body = String::from_utf8_lossy(&buffer[end..end + length]).to_string();
                return Some((first, body));
            }
        }
    }
}

fn send_response(stream: &mut std::net::TcpStream, status: &str, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

fn start_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        for _ in 0..40 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let Some((request_line, body)) = read_request(&mut stream) else {
                continue;
            };
            let path = request_line.split_whitespace().nth(1).unwrap_or("/");
            if path.starts_with("/error") {
                send_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    "exploded",
                );
                continue;
            }
            if path.starts_with("/brave") {
                let payload = json!({"web":{"results":[{"title":"Brave Result","url":"https://example.com/brave","description":"brave snippet"}]}});
                send_response(
                    &mut stream,
                    "200 OK",
                    "application/json",
                    &payload.to_string(),
                );
            } else if path.starts_with("/tavily") {
                let payload = json!({"results":[{"title":"Tavily Result","url":"https://example.com/tavily","content":"tavily snippet"}]});
                assert!(body.contains("query"));
                send_response(
                    &mut stream,
                    "200 OK",
                    "application/json",
                    &payload.to_string(),
                );
            } else if path.starts_with("/searxng") {
                let payload = json!({"results":[{"title":"Searx Result","url":"https://example.com/searx","content":"searx snippet"}]});
                send_response(
                    &mut stream,
                    "200 OK",
                    "application/json",
                    &payload.to_string(),
                );
            } else if path.starts_with("/ddg") {
                let html = "<html><body><a class=\"result__a\" href=\"https://example.com/ddg\">DDG Result</a><a class=\"result__snippet\">ddg snippet</a></body></html>";
                send_response(&mut stream, "200 OK", "text/html", html);
            } else if path.starts_with("/empty") {
                send_response(
                    &mut stream,
                    "200 OK",
                    "application/json",
                    r#"{"web":{"results":[]}}"#,
                );
            } else {
                send_response(
                    &mut stream,
                    "200 OK",
                    "application/json",
                    &json!({"results": []}).to_string(),
                );
            }
        }
    });
    format!("http://{}", address)
}

fn tool(provider: &str, base: String, api_key: Option<&str>) -> WebSearchTool {
    WebSearchTool::new(WebSearchConfig {
        provider: provider.to_string(),
        api_key: api_key.map(str::to_string),
        base_url: Some(base),
        max_results: 3,
        timeout_ms: 2_000,
        cache_ttl_secs: 0,
    })
}

async fn search(tool: &WebSearchTool, query: &str) -> tipple_tools::ToolOutput {
    tool.execute(json!({"query": query}), &ToolContext::new("."))
        .await
        .unwrap()
}

#[tokio::test]
async fn parses_each_provider_shape() {
    let base = start_server();
    let cases = [
        (
            "brave",
            format!("{base}/brave"),
            Some("key"),
            "Brave Result",
            "brave snippet",
        ),
        (
            "tavily",
            format!("{base}/tavily"),
            Some("key"),
            "Tavily Result",
            "tavily snippet",
        ),
        (
            "searxng",
            format!("{base}/searxng"),
            None,
            "Searx Result",
            "searx snippet",
        ),
        (
            "duckduckgo",
            format!("{base}/ddg/"),
            None,
            "DDG Result",
            "ddg snippet",
        ),
    ];
    for (provider, url, key, title, snippet) in cases {
        let tool = tool(provider, url, key);
        assert_eq!(tool.default_permission(), Some(Permission::Ask));
        let output = search(&tool, "rust agent").await;
        assert!(!output.is_error, "{provider}: {}", output.content);
        let payload: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(payload["provider"], provider);
        assert_eq!(payload["results"][0]["title"], title);
        assert_eq!(payload["results"][0]["snippet"], snippet);
        assert!(payload["results"][0]["url"]
            .as_str()
            .unwrap()
            .starts_with("https://"));
        assert!(output.display.preview.unwrap().contains("result"));
    }
}

#[tokio::test]
async fn returns_clear_errors_for_bad_queries_and_http_failures() {
    let base = start_server();
    let brave = tool("brave", format!("{base}/error"), Some("key"));
    let empty_query = search(&brave, "   ").await;
    assert!(empty_query.is_error);
    assert!(empty_query.content.contains("empty"));
    let failed = search(&brave, "rust").await;
    assert!(failed.is_error);
    assert!(failed.content.contains("status 500"));
    let empty = tool("brave", format!("{base}/empty"), Some("key"));
    let none = search(&empty, "rust").await;
    assert!(none.is_error);
    assert!(none.content.contains("no results"));
    let unsupported = tool("nope", base, None);
    let error = search(&unsupported, "rust").await;
    assert!(error.is_error);
    assert!(error.content.contains("unsupported"));
    let missing_key = tool("brave", "http://127.0.0.1:1/brave".to_string(), None);
    let error = search(&missing_key, "rust").await;
    assert!(error.is_error);
    assert!(error.content.contains("api_key"));
}
