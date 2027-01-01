use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::{AttachArgs, Output};

type SharedWriter = Arc<Mutex<Box<dyn Write + Send>>>;

const RPC_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RPC_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_SSE_LINE_BYTES: usize = 16 * 1024 * 1024;

pub fn attach_command(args: AttachArgs) -> Output {
    let sessions = tipple_server::live::list();
    let Some(id) = args
        .id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Output::ok(crate::format_live_sessions(&sessions));
    };
    let entry = sessions
        .into_iter()
        .find(|session| session.session_id == id);
    let (url, token) = if let Some(url) = args.url.clone() {
        let token = args
            .token
            .clone()
            .or_else(|| entry.as_ref().and_then(|session| session.token.clone()));
        match token {
            Some(token) => (url, token),
            None => return Output::error(
                "tipple attach: a web token is required (pass --token or use the live registry)"
                    .to_string(),
            ),
        }
    } else {
        let Some(entry) = entry else {
            return Output::error(format!(
                "tipple attach: session {id} is not live (list live sessions with `tipple sessions list --live`)"
            ));
        };
        let host = tipple_server::live::hostname();
        if !entry.host.is_empty() && entry.host != host {
            return Output::error(format!(
                "tipple attach: remote attach over SSH is not supported yet (session lives on {})",
                entry.host
            ));
        }
        if entry.transport != "web" {
            return Output::error(format!(
                "tipple attach: session {id} is hosted by a {} server; attach works with `tipple serve --web` sessions",
                entry.transport
            ));
        }
        let Some(url) = entry.url.clone() else {
            return Output::error(format!(
                "tipple attach: session {id} has no attach URL; restart it with `tipple serve --web`"
            ));
        };
        let token = args.token.clone().or(entry.token.clone());
        match token {
            Some(token) => (url, token),
            None => {
                return Output::error(
                    "tipple attach: the live session has no stored token; pass --token".to_string(),
                )
            }
        }
    };
    let out: SharedWriter = Arc::new(Mutex::new(Box::new(std::io::stdout())));
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    match run_attach(&url, &token, id, &args.label, &mut input, out) {
        Ok(()) => Output::ok(String::new()),
        Err(error) => Output::error(format!("tipple attach: {error}")),
    }
}

fn split_addr(url: &str) -> Result<String, String> {
    let trimmed = url
        .trim()
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/');
    let host_port = trimmed.split('/').next().unwrap_or("").to_string();
    if host_port.is_empty() {
        return Err(format!("invalid server URL: {url}"));
    }
    Ok(host_port)
}

pub fn http_rpc(url: &str, token: &str, method: &str, params: Value) -> Result<Value, String> {
    http_rpc_with_timeout(url, token, method, params, RPC_TIMEOUT)
}

fn http_rpc_with_timeout(
    url: &str,
    token: &str,
    method: &str,
    params: Value,
    timeout: Duration,
) -> Result<Value, String> {
    let addr = split_addr(url)?;
    let mut stream = connect_stream(&addr, timeout)?;
    stream
        .set_read_timeout(Some(timeout))
        .map_err(|err| err.to_string())?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(|err| err.to_string())?;
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params
    })
    .to_string();
    let request = format!(
        "POST /api/rpc HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|err| err.to_string())?;
    let mut response = String::new();
    let mut limited = (&stream).take((MAX_RPC_RESPONSE_BYTES + 1) as u64);
    limited
        .read_to_string(&mut response)
        .map_err(|err| format!("read response: {err}"))?;
    if response.len() > MAX_RPC_RESPONSE_BYTES {
        return Err(format!("response exceeded {MAX_RPC_RESPONSE_BYTES} bytes"));
    }
    let (head, body) = response
        .split_once("\r\n\r\n")
        .ok_or_else(|| "invalid HTTP response".to_string())?;
    let status = head
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .nth(1)
        .unwrap_or("");
    let value: Value =
        serde_json::from_str(body).map_err(|err| format!("invalid JSON response: {err}"))?;
    if status != "200" {
        let message = value
            .get("error")
            .and_then(|error| {
                error
                    .as_str()
                    .or_else(|| error.get("message").and_then(Value::as_str))
            })
            .unwrap_or("request failed");
        return Err(message.to_string());
    }
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("rpc error");
        return Err(message.to_string());
    }
    Ok(value.get("result").cloned().unwrap_or(Value::Null))
}

fn connect_stream(addr: &str, timeout: Duration) -> Result<TcpStream, String> {
    let target = addr
        .to_socket_addrs()
        .map_err(|err| format!("resolve {addr}: {err}"))?
        .next()
        .ok_or_else(|| format!("cannot resolve {addr}"))?;
    TcpStream::connect_timeout(&target, timeout).map_err(|err| format!("connect {addr}: {err}"))
}

fn read_sse_line<R: BufRead>(reader: &mut R, max: usize) -> Result<Option<Vec<u8>>, String> {
    let mut line = Vec::new();
    loop {
        let (consumed, newline) = {
            let available = match reader.fill_buf() {
                Ok([]) => {
                    return if line.is_empty() {
                        Ok(None)
                    } else {
                        Ok(Some(line))
                    };
                }
                Ok(buffer) => buffer,
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(format!("read SSE stream: {err}")),
            };
            let newline = available.iter().position(|byte| *byte == b'\n');
            let take = newline.unwrap_or(available.len());
            if line.len() + take > max {
                return Err(format!("SSE line exceeded {max} bytes"));
            }
            line.extend_from_slice(&available[..take]);
            (
                newline.map_or(available.len(), |pos| pos + 1),
                newline.is_some(),
            )
        };
        reader.consume(consumed);
        if newline {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(Some(line));
        }
    }
}

fn spawn_sse(url: String, token: String, out: SharedWriter) -> Option<std::thread::JoinHandle<()>> {
    let addr = split_addr(&url).ok()?;
    let mut stream = connect_stream(&addr, RPC_TIMEOUT).ok()?;
    let _ = stream.set_read_timeout(Some(RPC_TIMEOUT));
    let _ = stream.set_write_timeout(Some(RPC_TIMEOUT));
    let request = format!(
        "GET /api/events?token={token} HTTP/1.1\r\nHost: {addr}\r\nAccept: text/event-stream\r\nConnection: keep-alive\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).ok()?;
    Some(std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        loop {
            let line = match read_sse_line(&mut reader, MAX_SSE_LINE_BYTES) {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(error) => {
                    if let Ok(mut writer) = out.lock() {
                        let _ = writeln!(writer, "\nerror: {error}");
                        let _ = writer.flush();
                    }
                    break;
                }
            };
            let line = String::from_utf8_lossy(&line);
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            let Ok(value) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            if let Some(text) = format_event(&value) {
                if let Ok(mut writer) = out.lock() {
                    let _ = writer.write_all(text.as_bytes());
                    let _ = writer.flush();
                }
            }
        }
    }))
}

fn format_event(value: &Value) -> Option<String> {
    let method = value.get("method")?.as_str()?;
    let params = value.get("params").cloned().unwrap_or(Value::Null);
    match method {
        "message/delta" => params
            .get("text")
            .and_then(Value::as_str)
            .map(str::to_string),
        "reasoning/delta" => None,
        "tool/start" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("tool");
            Some(format!("\n→ {name}\n"))
        }
        "tool/end" => Some(String::new()),
        "turn/complete" => Some("\nturn complete\n".to_string()),
        "turn/error" => Some(format!(
            "\nerror: {}\n",
            params
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("turn failed")
        )),
        "session/attached" => Some(format!(
            "\n[attach] client {} attached\n",
            client_label(&params)
        )),
        "session/detached" => Some(format!(
            "\n[attach] client {} detached\n",
            client_label(&params)
        )),
        "session/writer" => Some(format!(
            "\n[attach] writer changed {} -> {}\n",
            params
                .get("previous")
                .and_then(Value::as_str)
                .unwrap_or("?"),
            params.get("writer").and_then(Value::as_str).unwrap_or("?")
        )),
        "second_opinion/report" => {
            let report = params.get("report")?;
            let summary = report.get("summary").and_then(Value::as_str).unwrap_or("");
            Some(format!("\n[second opinion] {summary}\n"))
        }
        _ => None,
    }
}

fn client_label(params: &Value) -> String {
    params
        .get("client")
        .and_then(|client| {
            client
                .get("label")
                .or_else(|| client.get("id"))
                .and_then(Value::as_str)
                .or_else(|| client.as_str())
        })
        .unwrap_or("client")
        .to_string()
}

fn format_message(value: &Value) -> String {
    let role = value
        .get("role")
        .and_then(Value::as_str)
        .unwrap_or("message");
    let text = value
        .get("content")
        .and_then(Value::as_array)
        .map(|blocks| {
            blocks
                .iter()
                .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    if text.trim().is_empty() {
        return String::new();
    }
    format!("[{role}]\n{text}\n")
}

pub fn run_attach<R: BufRead>(
    url: &str,
    token: &str,
    session_id: &str,
    label: &str,
    input: &mut R,
    out: SharedWriter,
) -> Result<(), String> {
    let _ = http_rpc(
        url,
        token,
        "initialize",
        serde_json::json!({
            "clientInfo": { "name": "tipple-attach", "pid": std::process::id() }
        }),
    )?;
    let client = serde_json::json!({
        "label": label,
        "pid": std::process::id(),
        "host": tipple_server::live::hostname()
    });
    let attached = http_rpc(
        url,
        token,
        "session/attach",
        serde_json::json!({ "sessionId": session_id, "client": client }),
    )?;
    let owner = attached.get("owner").cloned().unwrap_or(Value::Null);
    let owner_pid = owner.get("pid").and_then(Value::as_u64).unwrap_or(0);
    let owner_host = owner
        .get("host")
        .and_then(Value::as_str)
        .unwrap_or("localhost");
    let provider = attached
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("?");
    let model = attached.get("model").and_then(Value::as_str).unwrap_or("?");
    {
        let mut writer = out.lock().map_err(|_| "output lock poisoned".to_string())?;
        let _ = writeln!(
            writer,
            "Attached to session {session_id} ({provider}/{model}) hosted by {owner_host} pid {owner_pid}."
        );
        let _ = writeln!(
            writer,
            "Another client owns this session; prompts are last-writer-wins and noted in the transcript."
        );
        let _ = writeln!(
            writer,
            "Type a prompt to send it, or /detach to leave the session running."
        );
        if let Some(messages) = attached.get("messages").and_then(Value::as_array) {
            for message in messages {
                let line = format_message(message);
                if !line.is_empty() {
                    let _ = write!(writer, "{line}");
                }
            }
        }
        let _ = writer.flush();
    }
    let _sse = spawn_sse(url.to_string(), token.to_string(), out.clone());
    let mut line = String::new();
    loop {
        {
            let mut writer = out.lock().map_err(|_| "output lock poisoned".to_string())?;
            let _ = write!(writer, "attach› ");
            let _ = writer.flush();
        }
        line.clear();
        let read = input.read_line(&mut line).map_err(|err| err.to_string())?;
        if read == 0 {
            break;
        }
        let text = line.trim();
        if text.is_empty() {
            continue;
        }
        if matches!(text, "/detach" | "/quit" | "/exit") {
            break;
        }
        match http_rpc(
            url,
            token,
            "session/prompt",
            serde_json::json!({ "sessionId": session_id, "input": text, "client": client }),
        ) {
            Ok(_) => {}
            Err(error) => {
                let mut writer = out.lock().map_err(|_| "output lock poisoned".to_string())?;
                let _ = writeln!(writer, "\nerror: {error}");
                let _ = writer.flush();
            }
        }
    }
    let _ = http_rpc(
        url,
        token,
        "session/detach",
        serde_json::json!({ "sessionId": session_id, "client": client }),
    );
    if let Ok(mut writer) = out.lock() {
        let _ = writeln!(writer, "\ndetached; session left running");
        let _ = writer.flush();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex as StdMutex;
    use std::time::Duration;

    struct SharedBuffer(Arc<StdMutex<Vec<u8>>>);

    impl Write for SharedBuffer {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn start_fake_server() -> (String, Arc<StdMutex<Vec<String>>>, Arc<AtomicBool>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let calls = Arc::new(StdMutex::new(Vec::new()));
        let calls_thread = calls.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = stop.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_thread.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                let calls = calls_thread.clone();
                std::thread::spawn(move || handle(stream, calls));
            }
        });
        (format!("http://127.0.0.1:{port}"), calls, stop)
    }

    fn handle(mut stream: TcpStream, calls: Arc<StdMutex<Vec<String>>>) {
        use std::io::Read;
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let Ok(read) = stream.read(&mut chunk) else {
                return;
            };
            if read == 0 {
                return;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                break position;
            }
        };
        let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
        let request_line = head.lines().next().unwrap_or("").to_string();
        if request_line.contains("/api/events") {
            let body = "event: message\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"message/delta\",\"params\":{\"sessionId\":\"s1\",\"text\":\"hello from live\"}}\n\n";
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
            return;
        }
        let mut content_length = 0usize;
        for line in head.lines() {
            if let Some((name, value)) = line.split_once(':') {
                if name.trim().eq_ignore_ascii_case("content-length") {
                    content_length = value.trim().parse().unwrap_or(0);
                }
            }
        }
        let body_start = header_end + 4;
        while buffer.len() < body_start + content_length {
            let Ok(read) = stream.read(&mut chunk) else {
                return;
            };
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
        }
        let body = String::from_utf8_lossy(&buffer[body_start..body_start + content_length]);
        let value: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let method = value.get("method").and_then(Value::as_str).unwrap_or("");
        calls.lock().unwrap().push(format!("{method}:{body}"));
        let result = match method {
            "initialize" => serde_json::json!({}),
            "session/attach" => serde_json::json!({
                "sessionId": "s1",
                "provider": "mock",
                "model": "m1",
                "owner": { "pid": 42, "host": "testhost" },
                "messages": [
                    { "role": "user", "content": [{ "type": "text", "text": "old prompt" }] }
                ]
            }),
            "session/prompt" => serde_json::json!({ "stopReason": "end_turn" }),
            "session/detach" => serde_json::json!({ "detached": true }),
            _ => serde_json::json!({}),
        };
        let response_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": result
        })
        .to_string();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            response_body.len(),
            response_body
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.flush();
    }

    #[test]
    fn sse_line_reader_caps_oversized_lines_and_splits_complete_lines() {
        let mut oversized = BufReader::new(Cursor::new(vec![b'a'; 64]));
        let error = read_sse_line(&mut oversized, 32).unwrap_err();
        assert!(error.contains("exceeded"), "{error}");
        let mut reader = BufReader::new(Cursor::new(b"data: one\r\ndata: two\n".to_vec()));
        assert_eq!(
            read_sse_line(&mut reader, 64).unwrap().unwrap(),
            b"data: one"
        );
        assert_eq!(
            read_sse_line(&mut reader, 64).unwrap().unwrap(),
            b"data: two"
        );
        assert!(read_sse_line(&mut reader, 64).unwrap().is_none());
    }

    #[test]
    fn spawn_sse_returns_none_when_connect_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let buffer = Arc::new(StdMutex::new(Vec::new()));
        let out: SharedWriter = Arc::new(Mutex::new(Box::new(SharedBuffer(buffer))));
        assert!(spawn_sse(format!("http://{addr}"), "token".to_string(), out).is_none());
    }

    #[test]
    fn attach_streams_events_and_sends_prompt_then_detaches() {
        let (url, calls, stop) = start_fake_server();
        let buffer = Arc::new(StdMutex::new(Vec::new()));
        let out: SharedWriter = Arc::new(Mutex::new(Box::new(SharedBuffer(buffer.clone()))));
        let mut input = Cursor::new(b"hi there\n/detach\n".to_vec());
        run_attach(&url, "test-token", "s1", "attach", &mut input, out).unwrap();
        std::thread::sleep(Duration::from_millis(250));
        stop.store(true, Ordering::Relaxed);
        let text = String::from_utf8_lossy(&buffer.lock().unwrap()).to_string();
        assert!(text.contains("Attached to session s1"));
        assert!(text.contains("held by") || text.contains("hosted by"));
        assert!(text.contains("old prompt"));
        assert!(text.contains("hello from live"));
        assert!(text.contains("detached; session left running"));
        let calls = calls.lock().unwrap().clone();
        assert!(calls.iter().any(|call| call.starts_with("session/attach:")));
        let prompt_call = calls
            .iter()
            .find(|call| call.starts_with("session/prompt:"))
            .expect("prompt was sent");
        assert!(prompt_call.contains("hi there"));
        assert!(prompt_call.contains("\"label\":\"attach\""));
        assert!(calls.iter().any(|call| call.starts_with("session/detach:")));
    }
}

#[cfg(test)]
mod rpc_tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn http_rpc_rejects_endless_responses() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request);
                let chunk = vec![b'a'; 8192];
                while stream.write_all(&chunk).is_ok() {}
            }
        });
        let error = http_rpc(
            &format!("http://{addr}"),
            "tok",
            "session/list",
            Value::Null,
        )
        .unwrap_err();
        assert!(error.contains("exceeded"), "{error}");
    }

    #[test]
    fn http_rpc_times_out_on_a_stalled_server() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request);
                std::thread::sleep(Duration::from_secs(3));
            }
        });
        let error = http_rpc_with_timeout(
            &format!("http://{addr}"),
            "tok",
            "session/list",
            Value::Null,
            Duration::from_millis(200),
        )
        .unwrap_err();
        assert!(
            error.contains("timed out")
                || error.contains("unavailable")
                || error.contains("WouldBlock"),
            "{error}"
        );
    }
}
