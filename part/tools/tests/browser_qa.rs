use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::thread;

use serde_json::{json, Value};
use tipple_config::{Config, Permission};
use tipple_tools::{Execution, ToolContext, ToolOutput, ToolRegistry};

fn fixture_page() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("browser_qa.html");
    std::fs::read_to_string(&path).expect("read browser QA fixture")
}

fn capture_dir() -> PathBuf {
    let dir = std::env::var_os("TIPPLE_QA_CAPTURE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("tipple-browser-qa-{}", std::process::id()))
        });
    let _ = std::fs::create_dir_all(&dir);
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
    let page = fixture_page();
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
            let (status, reason, body) = if path == "/" {
                (200, "OK", page.clone())
            } else {
                (404, "Not Found", "not found".to_string())
            };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    format!("http://{address}")
}

async fn run_tool(registry: &ToolRegistry, dir: &Path, input: Value) -> ToolOutput {
    let input = match std::env::var("TIPPLE_QA_CONNECT") {
        Ok(connect) if !connect.is_empty() => {
            let mut object = input.as_object().cloned().unwrap_or_default();
            object.insert("connect".to_string(), Value::String(connect));
            Value::Object(object)
        }
        _ => input,
    };
    completed(
        registry
            .execute("browser", input, &ToolContext::new(dir.to_path_buf()))
            .await,
    )
}

fn png_magic(path: &Path) -> Vec<u8> {
    std::fs::read(path)
        .unwrap_or_else(|error| panic!("read screenshot {}: {error}", path.display()))
        .into_iter()
        .take(8)
        .collect()
}

#[tokio::test]
async fn browser_qa_loop_types_clicks_asserts_and_captures_screenshots() {
    let dir = capture_dir();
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
        assert!(
            std::env::var_os("TIPPLETREE_BROWSER").is_none(),
            "browser launch failed: {}",
            navigated.content
        );
        return;
    }
    assert!(!navigated.is_error, "{}", navigated.content);
    assert!(navigated.content.contains("TippleTree browser QA fixture"));

    let viewport = run_tool(
        &registry,
        &dir,
        json!({"action": "viewport", "width": 1024, "height": 720}),
    )
    .await;
    assert!(!viewport.is_error, "{}", viewport.content);

    let typed = run_tool(
        &registry,
        &dir,
        json!({"action": "type", "selector": "#name", "text": "Ada"}),
    )
    .await;
    assert!(!typed.is_error, "{}", typed.content);
    assert!(typed.content.contains("Ada"), "{}", typed.content);

    let clicked = run_tool(
        &registry,
        &dir,
        json!({"action": "click", "selector": "#greet"}),
    )
    .await;
    assert!(!clicked.is_error, "{}", clicked.content);

    let waited = run_tool(
        &registry,
        &dir,
        json!({"action": "wait_for", "selector": "#output.done"}),
    )
    .await;
    assert!(!waited.is_error, "{}", waited.content);

    let output = run_tool(
        &registry,
        &dir,
        json!({"action": "text", "selector": "#output"}),
    )
    .await;
    assert!(!output.is_error, "{}", output.content);
    assert_eq!(output.content.trim(), "Hello Ada");

    for _ in 0..2 {
        let added = run_tool(
            &registry,
            &dir,
            json!({"action": "click", "selector": "#add"}),
        )
        .await;
        assert!(!added.is_error, "{}", added.content);
    }
    let counted = run_tool(
        &registry,
        &dir,
        json!({"action": "evaluate", "script": "document.querySelectorAll('#items li').length"}),
    )
    .await;
    assert!(!counted.is_error, "{}", counted.content);
    assert_eq!(counted.content.trim(), "4");

    let first = run_tool(
        &registry,
        &dir,
        json!({"action": "screenshot", "path": "browser-qa-greeted.png"}),
    )
    .await;
    assert!(!first.is_error, "{}", first.content);
    let second = run_tool(
        &registry,
        &dir,
        json!({"action": "screenshot", "path": "browser-qa-added.png", "full_page": true}),
    )
    .await;
    assert!(!second.is_error, "{}", second.content);

    let status = run_tool(&registry, &dir, json!({"action": "status"})).await;
    assert!(!status.is_error, "{}", status.content);
    assert!(status.content.contains(&base), "{}", status.content);

    let closed = run_tool(&registry, &dir, json!({"action": "close"})).await;
    assert!(!closed.is_error, "{}", closed.content);

    for name in ["browser-qa-greeted.png", "browser-qa-added.png"] {
        let path = dir.join(name);
        assert!(path.exists(), "missing screenshot {}", path.display());
        assert_eq!(png_magic(&path), b"\x89PNG\r\n\x1a\n");
        let size = std::fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0);
        assert!(size > 2_048, "screenshot {name} is only {size} bytes");
    }
}
