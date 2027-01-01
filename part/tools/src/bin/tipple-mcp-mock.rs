use std::io::{self, BufRead, Write};
use std::thread;
use std::time::Duration;

use serde_json::{json, Value};

fn send(value: &Value) {
    let line = match serde_json::to_string(value) {
        Ok(line) => line,
        Err(_) => return,
    };
    let mut stdout = io::stdout();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

fn main() {
    let malformed = std::env::args().any(|arg| arg == "--malformed");
    let mut flood = std::env::args().any(|arg| arg == "--flood");
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let message: Value = match serde_json::from_str(trimmed) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        match method {
            "initialize" => {
                if malformed {
                    let mut stdout = io::stdout();
                    let _ = writeln!(stdout, "this is not json-rpc");
                    let _ = stdout.flush();
                    continue;
                }
                if flood {
                    flood = false;
                    let mut stdout = io::stdout();
                    let chunk = vec![b'x'; 1024 * 1024];
                    for _ in 0..17 {
                        let _ = stdout.write_all(&chunk);
                    }
                    let _ = writeln!(stdout);
                    let _ = stdout.flush();
                }
                let requested = message
                    .pointer("/params/protocolVersion")
                    .and_then(Value::as_str)
                    .unwrap_or("2024-11-05");
                if let Some(id) = id {
                    send(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": requested,
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "mock-mcp", "version": "0.1.0"}
                        }
                    }));
                }
            }
            "notifications/initialized" => {}
            "tools/list" => {
                if let Some(id) = id {
                    send(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "tools": [
                                {
                                    "name": "echo",
                                    "description": "Echo text",
                                    "inputSchema": {
                                        "type": "object",
                                        "properties": {"text": {"type": "string"}},
                                        "required": ["text"]
                                    }
                                },
                                {
                                    "name": "fail",
                                    "description": "Always fails",
                                    "inputSchema": {"type": "object"}
                                },
                                {
                                    "name": "slow",
                                    "description": "Sleeps before replying",
                                    "inputSchema": {"type": "object"}
                                }
                            ]
                        }
                    }));
                }
            }
            "tools/call" => {
                let tool_name = message
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let arguments = message
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                match tool_name {
                    "echo" => {
                        send(&json!({
                            "jsonrpc": "2.0",
                            "method": "notifications/message",
                            "params": {"level": "info", "data": "echoing"}
                        }));
                        let text = arguments
                            .get("text")
                            .and_then(Value::as_str)
                            .unwrap_or_default();
                        if let Some(id) = id {
                            send(&json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{"type": "text", "text": format!("echo:{text}")}],
                                    "isError": false
                                }
                            }));
                        }
                    }
                    "fail" => {
                        if let Some(id) = id {
                            send(&json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {
                                    "content": [{"type": "text", "text": "boom"}],
                                    "isError": true
                                }
                            }));
                        }
                    }
                    "slow" => {
                        thread::sleep(Duration::from_secs(2));
                        if let Some(id) = id {
                            send(&json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {"content": [{"type": "text", "text": "slow"}], "isError": false}
                            }));
                        }
                    }
                    other => {
                        if let Some(id) = id {
                            send(&json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": {"code": -32602, "message": format!("unknown tool: {other}")}
                            }));
                        }
                    }
                }
            }
            "exit" => break,
            _ => {
                if let Some(id) = id {
                    send(&json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "error": {"code": -32601, "message": format!("method not found: {method}")}
                    }));
                }
            }
        }
    }
}
