use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};
use tipple_config::{Config, McpServerConfig, Permission};
use tipple_tools::{load_mcp_servers, Execution, McpClient, McpError, ToolContext, ToolRegistry};

fn read_request(stream: &mut std::net::TcpStream) -> Option<Value> {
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
                let body = &buffer[end..end + length];
                return serde_json::from_slice(body).ok();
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

fn start_server() -> (String, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let handle = thread::spawn(move || {
        for _ in 0..40 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let Some(message) = read_request(&mut stream) else {
                continue;
            };
            let id = message.get("id").cloned();
            let method = message.get("method").and_then(Value::as_str).unwrap_or("");
            match method {
                "initialize" => {
                    let response = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2025-06-18",
                            "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
                            "serverInfo": {"name": "http-mock", "version": "0.1.0"}
                        }
                    });
                    send_response(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &response.to_string(),
                    );
                }
                "notifications/initialized" => {
                    send_response(&mut stream, "202 Accepted", "application/json", "");
                }
                "tools/list" => {
                    let response = json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"tools": [
                            {"name": "echo", "description": "Echo", "inputSchema": {"type": "object"}},
                            {"name": "fail", "description": "Fail", "inputSchema": {"type": "object"}},
                            {"name": "slow", "description": "Slow", "inputSchema": {"type": "object"}}
                        ]}
                    });
                    send_response(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &response.to_string(),
                    );
                }
                "tools/call" => {
                    let name = message
                        .pointer("/params/name")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let arguments = message
                        .pointer("/params/arguments")
                        .cloned()
                        .unwrap_or_else(|| json!({}));
                    match name {
                        "echo" => {
                            let text = arguments
                                .get("text")
                                .and_then(Value::as_str)
                                .unwrap_or_default();
                            let response = json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":format!("echo:{text}")}],"isError":false}});
                            send_response(
                                &mut stream,
                                "200 OK",
                                "application/json",
                                &response.to_string(),
                            );
                        }
                        "fail" => {
                            let response = json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"boom"}],"isError":true}});
                            send_response(
                                &mut stream,
                                "200 OK",
                                "application/json",
                                &response.to_string(),
                            );
                        }
                        "slow" => {
                            thread::sleep(Duration::from_millis(400));
                            let response = json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":"slow"}],"isError":false}});
                            send_response(
                                &mut stream,
                                "200 OK",
                                "application/json",
                                &response.to_string(),
                            );
                        }
                        other => {
                            let response = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":format!("unknown tool: {other}")}});
                            send_response(
                                &mut stream,
                                "200 OK",
                                "application/json",
                                &response.to_string(),
                            );
                        }
                    }
                }
                "resources/list" => {
                    let response = json!({"jsonrpc":"2.0","id":id,"result":{"resources":[{"uri":"file:///note","name":"note","description":"a note","mimeType":"text/plain"}]}});
                    send_response(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &response.to_string(),
                    );
                }
                "resources/read" => {
                    let response = json!({"jsonrpc":"2.0","id":id,"result":{"contents":[{"uri":"file:///note","mimeType":"text/plain","text":"resource body"}]}});
                    let sse = format!("event: message\ndata: {}\n\n", response);
                    send_response(&mut stream, "200 OK", "text/event-stream", &sse);
                }
                "prompts/list" => {
                    let response = json!({"jsonrpc":"2.0","id":id,"result":{"prompts":[{"name":"greet","description":"Greeting prompt","arguments":[{"name":"who","required":true}]}]}});
                    send_response(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &response.to_string(),
                    );
                }
                "prompts/get" => {
                    let who = message
                        .pointer("/params/arguments/who")
                        .and_then(Value::as_str)
                        .unwrap_or("world");
                    let response = json!({"jsonrpc":"2.0","id":id,"result":{"description":"Greeting","messages":[{"role":"user","content":{"type":"text","text":format!("hello {who}")}}]}});
                    send_response(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &response.to_string(),
                    );
                }
                _ => {
                    let response = json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":format!("method not found: {method}")}});
                    send_response(
                        &mut stream,
                        "200 OK",
                        "application/json",
                        &response.to_string(),
                    );
                }
            }
        }
    });
    (format!("http://{}", address), handle)
}

fn http_config(url: &str) -> McpServerConfig {
    McpServerConfig {
        transport: "http".to_string(),
        url: url.to_string(),
        headers: BTreeMap::from([("x-test".to_string(), "1".to_string())]),
        bearer_token: Some("secret-token".to_string()),
        ..McpServerConfig::default()
    }
}

#[tokio::test]
async fn http_mcp_covers_initialize_tools_errors_timeout_resources_prompts() {
    let (url, _server) = start_server();
    let config = http_config(&url);
    let client = McpClient::connect("http", &config, Duration::from_secs(3))
        .await
        .unwrap();
    let tools = client.list_tools().await.unwrap();
    assert_eq!(tools.len(), 3);
    let echo = client
        .call_tool("echo", json!({"text": "hi"}), Duration::from_secs(1))
        .await
        .unwrap();
    assert_eq!(echo.content, "echo:hi");
    assert!(!echo.is_error);
    let failed = client
        .call_tool("fail", json!({}), Duration::from_secs(1))
        .await
        .unwrap();
    assert!(failed.is_error);
    assert_eq!(failed.content, "boom");
    let slow = client
        .call_tool("slow", json!({}), Duration::from_millis(80))
        .await;
    assert_eq!(slow.unwrap_err(), McpError::Timeout);
    let unknown = client
        .call_tool("missing", json!({}), Duration::from_secs(1))
        .await;
    assert!(matches!(unknown.unwrap_err(), McpError::Rpc { .. }));
    let resources = client.list_resources().await.unwrap();
    assert_eq!(resources[0].uri, "file:///note");
    let content = client.read_resource("file:///note").await.unwrap();
    assert_eq!(content.text, "resource body");
    let prompts = client.list_prompts().await.unwrap();
    assert_eq!(prompts[0].name, "greet");
    let prompt = client
        .get_prompt("greet", json!({"who": "world"}))
        .await
        .unwrap();
    assert!(prompt.messages.contains("hello world"));
}

#[tokio::test]
async fn http_loader_registers_resource_tool_and_prompt_command() {
    let (url, _server) = start_server();
    let mut config = Config::default();
    config
        .mcp
        .servers
        .insert("http".to_string(), http_config(&url));
    let registry = Arc::new(ToolRegistry::new());
    let report = load_mcp_servers(&registry, &config, Duration::from_secs(3)).await;
    assert!(report.errors.is_empty());
    assert!(registry.contains("mcp__http__read_resource"));
    assert!(report
        .prompt_commands
        .iter()
        .any(|command| command.command_name == "mcp__http__prompt_greet"));
    assert_eq!(report.resources.len(), 1);
    let ctx = ToolContext::new(".");
    let execution = registry
        .execute(
            "mcp__http__read_resource",
            json!({"uri": "file:///note"}),
            &ctx,
        )
        .await;
    assert!(matches!(execution, Execution::PermissionRequired { .. }));
    let mut registry = ToolRegistry::new();
    registry.set_permission("mcp__http__read_resource", Permission::Allow);
    let registry = Arc::new(registry);
    let report = load_mcp_servers(&registry, &config, Duration::from_secs(3)).await;
    assert!(report.errors.is_empty());
    let execution = registry
        .execute(
            "mcp__http__read_resource",
            json!({"uri": "file:///note"}),
            &ctx,
        )
        .await;
    match execution {
        Execution::Completed(output) => {
            assert!(!output.is_error);
            assert_eq!(output.content, "resource body");
        }
        other => panic!("unexpected execution: {other:?}"),
    }
}
