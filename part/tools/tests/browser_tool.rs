use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::thread;

use serde_json::{json, Value};
use tipple_config::{Config, Permission};
use tipple_tools::{Execution, ToolContext, ToolOutput, ToolRegistry};

const PAGE: &str = r#"<!doctype html>
<html>
<head><title>Demo App</title></head>
<body>
<h1 id="heading">Counter</h1>
<input id="name" />
<button id="greet" onclick="document.getElementById('output').textContent = 'Hello ' + document.getElementById('name').value">Greet</button>
<div id="output"></div>
<ul id="items"><li>alpha</li><li>beta</li></ul>
</body>
</html>
"#;

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tipple-browser-e2e-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn registry_for(dir: &Path) -> ToolRegistry {
    let mut config = Config::default();
    config.tools.default = Permission::Allow;
    ToolRegistry::from_config_in(&config, dir)
}

fn completed(result: Execution) -> ToolOutput {
    match result {
        Execution::Completed(output) => output,
        Execution::PermissionRequired { tool, .. } => {
            panic!("unexpected permission request for {tool}")
        }
        Execution::Denied { tool, reason } => panic!("unexpected denial for {tool}: {reason}"),
    }
}

fn start_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    thread::spawn(move || {
        for _ in 0..80 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let Ok(read) = stream.read(&mut chunk) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let head = String::from_utf8_lossy(&buffer).to_string();
            let path = head
                .lines()
                .next()
                .unwrap_or("")
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .to_string();
            let (status, reason, content_type, body) = if path == "/" {
                (200, "OK", "text/html; charset=utf-8", PAGE)
            } else {
                (404, "Not Found", "text/plain", "not found")
            };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    format!("http://{address}")
}

async fn run_tool(registry: &ToolRegistry, dir: &Path, input: Value) -> ToolOutput {
    completed(
        registry
            .execute("browser", input, &ToolContext::new(dir.to_path_buf()))
            .await,
    )
}

#[tokio::test]
async fn browser_drives_a_local_page_and_reports_errors_end_to_end() {
    let dir = temp_dir("local-page");
    let registry = registry_for(&dir);
    let base = start_server();

    let navigated = run_tool(
        &registry,
        &dir,
        json!({"action": "navigate", "url": format!("{base}/")}),
    )
    .await;
    if navigated.is_error
        && navigated
            .content
            .contains("could not start a headless browser")
    {
        return;
    }
    assert!(!navigated.is_error, "{}", navigated.content);
    assert!(navigated.content.contains(&format!("navigated: {base}/")));
    assert!(navigated.content.contains("title: Demo App"));

    let heading = run_tool(
        &registry,
        &dir,
        json!({"action": "text", "selector": "#heading"}),
    )
    .await;
    assert!(!heading.is_error, "{}", heading.content);
    assert_eq!(heading.content.trim(), "Counter");

    let body = run_tool(&registry, &dir, json!({"action": "text"})).await;
    assert!(!body.is_error);
    assert!(body.content.contains("alpha"));

    let typed = run_tool(
        &registry,
        &dir,
        json!({"action": "type", "selector": "#name", "text": "Ada"}),
    )
    .await;
    assert!(!typed.is_error, "{}", typed.content);
    assert!(typed.content.contains("value: Ada"));

    let clicked = run_tool(
        &registry,
        &dir,
        json!({"action": "click", "selector": "#greet"}),
    )
    .await;
    assert!(!clicked.is_error, "{}", clicked.content);

    let output = run_tool(
        &registry,
        &dir,
        json!({"action": "text", "selector": "#output"}),
    )
    .await;
    assert!(!output.is_error);
    assert_eq!(output.content.trim(), "Hello Ada");

    let evaluated = run_tool(
        &registry,
        &dir,
        json!({"action": "evaluate", "script": "document.querySelectorAll('#items li').length"}),
    )
    .await;
    assert!(!evaluated.is_error, "{}", evaluated.content);
    assert_eq!(evaluated.content.trim(), "2");

    let waited = run_tool(
        &registry,
        &dir,
        json!({"action": "wait_for", "selector": "#output", "timeout_ms": 3000}),
    )
    .await;
    assert!(!waited.is_error, "{}", waited.content);
    assert!(waited.content.contains("found: #output"));

    let viewport = run_tool(
        &registry,
        &dir,
        json!({"action": "viewport", "width": 800, "height": 600}),
    )
    .await;
    assert!(!viewport.is_error, "{}", viewport.content);
    assert!(viewport.content.contains("viewport set to 800x600"));

    let shot = run_tool(
        &registry,
        &dir,
        json!({"action": "screenshot", "path": "shots/demo.png"}),
    )
    .await;
    assert!(!shot.is_error, "{}", shot.content);
    assert!(shot.content.contains("screenshot:"));
    let png = std::fs::read(dir.join("shots/demo.png")).unwrap();
    assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_eq!(shot.images.len(), 1);
    assert_eq!(shot.images[0].media_type, "image/png");

    let status = run_tool(&registry, &dir, json!({"action": "status"})).await;
    assert!(!status.is_error);
    assert!(status.content.contains(&format!("url: {base}/")));
    assert!(status.content.contains("title: Demo App"));

    let missing_click = run_tool(
        &registry,
        &dir,
        json!({"action": "click", "selector": "#nope"}),
    )
    .await;
    assert!(missing_click.is_error);
    assert!(missing_click.content.contains("element not found"));

    let missing_wait = run_tool(
        &registry,
        &dir,
        json!({"action": "wait_for", "selector": "#nope", "timeout_ms": 300}),
    )
    .await;
    assert!(missing_wait.is_error);
    assert!(missing_wait
        .content
        .contains("selector not found within 300 ms"));

    let script_error = run_tool(
        &registry,
        &dir,
        json!({"action": "evaluate", "script": "throw new Error('boom')"}),
    )
    .await;
    assert!(script_error.is_error);
    assert!(script_error.content.contains("page script error"));
    assert!(script_error.content.contains("boom"));

    let bad_url = run_tool(
        &registry,
        &dir,
        json!({"action": "navigate", "url": "ftp://example.com"}),
    )
    .await;
    assert!(bad_url.is_error);
    assert!(bad_url.content.contains("unsupported browser url"));

    let closed = run_tool(&registry, &dir, json!({"action": "close"})).await;
    assert!(!closed.is_error);
    assert!(closed.content.contains("browser closed"));
    let closed_again = run_tool(&registry, &dir, json!({"action": "close"})).await;
    assert!(closed_again.content.contains("no browser session"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn browser_reports_missing_selector_and_unknown_action_through_registry() {
    let dir = temp_dir("missing-selector");
    let registry = registry_for(&dir);
    let missing_selector = registry
        .execute(
            "browser",
            json!({"action": "click"}),
            &ToolContext::new(dir.clone()),
        )
        .await;
    let output = completed(missing_selector);
    assert!(output.is_error);
    assert!(output.content.contains("missing selector"));
    let unknown = completed(
        registry
            .execute(
                "browser",
                json!({"action": "scroll_to_bottom"}),
                &ToolContext::new(dir.clone()),
            )
            .await,
    );
    assert!(unknown.is_error);
    assert!(
        unknown
            .content
            .contains("invalid arguments for browser: action must be one of")
            && unknown.content.contains("\"scroll_to_bottom\""),
        "{}",
        unknown.content
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn browser_schema_lists_actions_and_close_is_idempotent() {
    let dir = temp_dir("schema");
    let registry = registry_for(&dir);
    let definition = registry
        .definitions()
        .into_iter()
        .find(|definition| definition.name == "browser")
        .unwrap();
    let actions = definition.input_schema["properties"]["action"]["enum"]
        .as_array()
        .unwrap();
    for action in [
        "navigate",
        "click",
        "type",
        "evaluate",
        "text",
        "wait_for",
        "screenshot",
        "viewport",
        "status",
        "close",
    ] {
        assert!(actions.contains(&json!(action)), "missing action {action}");
    }
    let closed = completed(
        registry
            .execute(
                "browser",
                json!({"action": "close"}),
                &ToolContext::new(dir.clone()),
            )
            .await,
    );
    assert!(closed.content.contains("no browser session"));
    let _ = std::fs::remove_dir_all(&dir);
}
