use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::Mutex;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};
use tipple_sandbox::PathMode;

const MAX_OUTPUT_CHARS: usize = 20_000;
const MAX_FRAME_BYTES: u64 = 64 * 1024 * 1024;
const MAX_MESSAGE_BYTES: usize = MAX_FRAME_BYTES as usize;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_TIMEOUT_MS: u64 = 15_000;
const MAX_TIMEOUT_MS: u64 = 120_000;
const DEFAULT_SCREENSHOT: &str = "screenshot.png";
const BROWSER_BINARIES: [&str; 7] = [
    "chromium",
    "chromium-browser",
    "google-chrome",
    "google-chrome-stable",
    "chrome",
    "microsoft-edge",
    "brave-browser",
];

static PROFILE_COUNTER: AtomicU64 = AtomicU64::new(0);

pub struct BrowserTool {
    session: Arc<Mutex<Option<BrowserSession>>>,
}

impl BrowserTool {
    pub fn new() -> Self {
        Self {
            session: Arc::new(Mutex::new(None)),
        }
    }
}

impl Default for BrowserTool {
    fn default() -> Self {
        Self::new()
    }
}

struct WsClient {
    stream: TcpStream,
    buffer: Vec<u8>,
}

struct BrowserSession {
    child: Option<tokio::process::Child>,
    ws: WsClient,
    profile: Option<PathBuf>,
    next_id: u64,
    call_timeout: Duration,
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let first = chunk[0] as u32;
        let second = chunk.get(1).copied().unwrap_or(0) as u32;
        let third = chunk.get(2).copied().unwrap_or(0) as u32;
        let combined = (first << 16) | (second << 8) | third;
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

fn base64_decode(text: &str) -> Result<Vec<u8>, String> {
    let mut values = Vec::new();
    for byte in text.bytes() {
        if byte.is_ascii_whitespace() || byte == b'=' {
            continue;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("invalid base64 data".to_string()),
        };
        values.push(value);
    }
    let mut out = Vec::with_capacity(values.len() / 4 * 3);
    for chunk in values.chunks(4) {
        if chunk.len() < 2 {
            break;
        }
        out.push((chunk[0] << 2) | (chunk[1] >> 4));
        if chunk.len() > 2 {
            out.push((chunk[1] << 4) | (chunk[2] >> 2));
        }
        if chunk.len() > 3 {
            out.push((chunk[2] << 6) | chunk[3]);
        }
    }
    Ok(out)
}

fn encode_masked_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(payload.len() + 14);
    frame.push(0x80 | (opcode & 0x0F));
    let length = payload.len();
    if length < 126 {
        frame.push(0x80 | length as u8);
    } else if length <= 0xFFFF {
        frame.push(0x80 | 126);
        frame.extend_from_slice(&(length as u16).to_be_bytes());
    } else {
        frame.push(0x80 | 127);
        frame.extend_from_slice(&(length as u64).to_be_bytes());
    }
    let mask = [0x37u8, 0xfa, 0x21, 0x3d];
    frame.extend_from_slice(&mask);
    for (index, byte) in payload.iter().enumerate() {
        frame.push(byte ^ mask[index % 4]);
    }
    frame
}

fn encode_text_frame(payload: &str) -> Vec<u8> {
    encode_masked_frame(0x1, payload.as_bytes())
}

impl WsClient {
    async fn connect(url: &str) -> Result<Self, String> {
        Self::connect_with_timeout(url, HANDSHAKE_TIMEOUT).await
    }

    async fn connect_with_timeout(url: &str, timeout: Duration) -> Result<Self, String> {
        let stripped = url
            .strip_prefix("ws://")
            .ok_or_else(|| format!("unsupported websocket url: {url}"))?;
        let (host_port, path) = match stripped.find('/') {
            Some(index) => (&stripped[..index], &stripped[index..]),
            None => (stripped, "/"),
        };
        let host = host_port.split(':').next().unwrap_or(host_port);
        let mut stream = tokio::time::timeout(timeout, TcpStream::connect(host_port))
            .await
            .map_err(|_| "browser connection failed: timed out".to_string())?
            .map_err(|err| format!("browser connection failed: {err}"))?;
        let key_seed = format!(
            "{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0),
            PROFILE_COUNTER.fetch_add(1, Ordering::SeqCst)
        );
        let key = base64_encode(key_seed.as_bytes());
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {host}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .await
            .map_err(|err| err.to_string())?;
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            if let Some(position) = find_header_end(&buffer) {
                let head = String::from_utf8_lossy(&buffer[..position]).to_string();
                if !head.contains(" 101 ") && !head.starts_with("HTTP/1.1 101") {
                    return Err(format!(
                        "websocket handshake failed: {}",
                        head.lines().next().unwrap_or("")
                    ));
                }
                buffer.drain(..position + 4);
                return Ok(Self { stream, buffer });
            }
            let read = tokio::time::timeout(timeout, stream.read(&mut chunk))
                .await
                .map_err(|_| "browser handshake timed out".to_string())?
                .map_err(|err| err.to_string())?;
            if read == 0 {
                return Err("browser closed the connection during handshake".to_string());
            }
            buffer.extend_from_slice(&chunk[..read]);
            if buffer.len() > 16 * 1024 {
                return Err("websocket handshake response too large".to_string());
            }
        }
    }

    async fn read_bytes(&mut self, count: usize) -> Result<Vec<u8>, String> {
        while self.buffer.len() < count {
            let mut chunk = [0u8; 8192];
            let read = self
                .stream
                .read(&mut chunk)
                .await
                .map_err(|err| err.to_string())?;
            if read == 0 {
                return Err("browser closed the connection".to_string());
            }
            self.buffer.extend_from_slice(&chunk[..read]);
        }
        Ok(self.buffer.drain(..count).collect())
    }

    async fn send_text(&mut self, text: &str) -> Result<(), String> {
        let frame = encode_text_frame(text);
        self.stream
            .write_all(&frame)
            .await
            .map_err(|err| err.to_string())
    }

    async fn read_message(&mut self) -> Result<String, String> {
        self.read_message_capped(MAX_MESSAGE_BYTES).await
    }

    async fn read_message_capped(&mut self, max_message: usize) -> Result<String, String> {
        let mut assembled = Vec::new();
        loop {
            let header = self.read_bytes(2).await?;
            let fin = header[0] & 0x80 != 0;
            let opcode = header[0] & 0x0F;
            let masked = header[1] & 0x80 != 0;
            let mut length = (header[1] & 0x7F) as u64;
            if length == 126 {
                let extended = self.read_bytes(2).await?;
                length = u16::from_be_bytes([extended[0], extended[1]]) as u64;
            } else if length == 127 {
                let extended = self.read_bytes(8).await?;
                length = u64::from_be_bytes([
                    extended[0],
                    extended[1],
                    extended[2],
                    extended[3],
                    extended[4],
                    extended[5],
                    extended[6],
                    extended[7],
                ]);
            }
            if length > MAX_FRAME_BYTES {
                return Err("browser frame exceeds size limit".to_string());
            }
            let mask = if masked {
                Some(self.read_bytes(4).await?)
            } else {
                None
            };
            let mut payload = self.read_bytes(length as usize).await?;
            if let Some(mask) = mask {
                for (index, byte) in payload.iter_mut().enumerate() {
                    *byte ^= mask[index % 4];
                }
            }
            match opcode {
                0x8 => return Err("browser closed the connection".to_string()),
                0x9 => {
                    let frame = encode_masked_frame(0xA, &payload);
                    self.stream
                        .write_all(&frame)
                        .await
                        .map_err(|err| err.to_string())?;
                }
                0xA => {}
                0x1 | 0x2 | 0x0 => {
                    if assembled.len() + payload.len() > max_message {
                        return Err("browser message exceeds size limit".to_string());
                    }
                    assembled.extend_from_slice(&payload);
                    if fin {
                        return String::from_utf8(assembled)
                            .map_err(|err| format!("invalid browser message: {err}"));
                    }
                }
                _ => {}
            }
        }
    }
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

fn value_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn content_size(metrics: &Value) -> Option<(f64, f64)> {
    let size = metrics
        .get("cssContentSize")
        .or_else(|| metrics.get("contentSize"))?;
    let width = size.get("width").and_then(Value::as_f64)?;
    let height = size.get("height").and_then(Value::as_f64)?;
    if width > 0.0 && height > 0.0 {
        Some((width, height))
    } else {
        None
    }
}

fn screenshot_params(full_page: bool, size: Option<(f64, f64)>) -> Value {
    if !full_page {
        return json!({"format": "png"});
    }
    match size {
        Some((width, height)) => json!({
            "format": "png",
            "captureBeyondViewport": true,
            "clip": {"x": 0.0, "y": 0.0, "width": width, "height": height, "scale": 1.0}
        }),
        None => json!({"format": "png", "captureBeyondViewport": true}),
    }
}

fn normalize_url(url: &str) -> &str {
    url.trim_end_matches('/')
}

fn context_switching(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("execution context was destroyed")
        || lower.contains("cannot find context")
        || lower.contains("cannot find default execution context")
}

fn write_screenshot(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("screenshot.png");
    let tmp = parent.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        PROFILE_COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    if let Err(err) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err.to_string());
    }
    std::fs::rename(&tmp, path).map_err(|err| {
        let _ = std::fs::remove_file(&tmp);
        err.to_string()
    })
}

fn js_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_string())
}

fn click_script(selector: &str) -> String {
    let quoted = js_string(selector);
    format!(
        "(() => {{ const el = document.querySelector({quoted}); if (!el) throw new Error('element not found: ' + {quoted}); const rect = el.getBoundingClientRect(); const style = window.getComputedStyle(el); if (style.display === 'none' || style.visibility === 'hidden' || (rect.width === 0 && rect.height === 0)) throw new Error('element is not visible: ' + {quoted}); if (el.disabled) throw new Error('element is disabled: ' + {quoted}); el.scrollIntoView({{block: 'center'}}); el.click(); return 'clicked'; }})()"
    )
}

fn type_script(selector: &str, text: &str) -> String {
    let quoted_selector = js_string(selector);
    let quoted_text = js_string(text);
    format!(
        "(() => {{ const el = document.querySelector({quoted_selector}); if (!el) throw new Error('element not found: ' + {quoted_selector}); if (el.focus) el.focus(); const wanted = {quoted_text}; const fire = () => {{ el.dispatchEvent(new Event('input', {{bubbles: true}})); el.dispatchEvent(new Event('change', {{bubbles: true}})); }}; if (el instanceof HTMLSelectElement) {{ const option = Array.from(el.options).find(o => o.value === wanted || (o.label || o.text).trim() === wanted); if (!option) throw new Error('no option matches: ' + wanted); el.value = option.value; fire(); return el.value; }} if (el.isContentEditable) {{ el.textContent = wanted; fire(); return el.textContent; }} if (!(el instanceof HTMLInputElement) && !(el instanceof HTMLTextAreaElement)) {{ throw new Error('element is not an input, textarea, select, or contenteditable: ' + {quoted_selector}); }} const proto = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype; const descriptor = Object.getOwnPropertyDescriptor(proto, 'value'); if (descriptor && descriptor.set) {{ descriptor.set.call(el, wanted); }} else {{ el.value = wanted; }} fire(); return el.value; }})()"
    )
}

fn validate_browser_url(url: &str) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed == "about:blank" {
        return Ok(());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(());
    }
    Err(format!(
        "unsupported browser url: {url} (use http://, https://, or about:blank)"
    ))
}

async fn wait_for_devtools(
    stderr: Option<tokio::process::ChildStderr>,
    timeout: Duration,
) -> Option<String> {
    let stderr = stderr?;
    let reader = tokio::io::BufReader::new(stderr);
    let mut lines = reader.lines();
    let future = async {
        while let Ok(Some(line)) = lines.next_line().await {
            if let Some(position) = line.find("DevTools listening on ") {
                return Some(
                    line[position + "DevTools listening on ".len()..]
                        .trim()
                        .to_string(),
                );
            }
        }
        None
    };
    tokio::time::timeout(timeout, future).await.ok().flatten()
}

fn http_endpoint(ws_url: &str) -> String {
    let stripped = ws_url
        .strip_prefix("ws://")
        .or_else(|| ws_url.strip_prefix("wss://"))
        .unwrap_or(ws_url);
    let host_port = stripped.split('/').next().unwrap_or(stripped);
    format!("http://{host_port}")
}

async fn resolve_page_ws(target: &str) -> Result<String, String> {
    let trimmed = target.trim();
    if trimmed.starts_with("ws://") {
        return Ok(trimmed.to_string());
    }
    let endpoint = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.trim_end_matches('/').to_string()
    } else {
        format!("http://{trimmed}")
    };
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|err| err.to_string())?;
    let list_url = format!("{endpoint}/json/list");
    if let Ok(response) = client.get(&list_url).send().await {
        if let Ok(items) = response.json::<Value>().await {
            if let Some(array) = items.as_array() {
                for item in array {
                    if item.get("type").and_then(Value::as_str) == Some("page") {
                        if let Some(url) = item.get("webSocketDebuggerUrl").and_then(Value::as_str)
                        {
                            return Ok(url.to_string());
                        }
                    }
                }
            }
        }
    }
    let new_url = format!("{endpoint}/json/new?about:blank");
    let response = client
        .put(&new_url)
        .send()
        .await
        .map_err(|err| format!("browser endpoint unreachable: {err}"))?;
    let item: Value = response
        .json()
        .await
        .map_err(|err| format!("invalid browser target response: {err}"))?;
    item.get("webSocketDebuggerUrl")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "no browser page target available".to_string())
}

impl BrowserSession {
    async fn launch(ctx: &ToolContext) -> Result<Self, String> {
        let mut candidates: Vec<String> = Vec::new();
        if let Ok(configured) = std::env::var("TIPPLETREE_BROWSER") {
            let configured = configured.trim().to_string();
            if !configured.is_empty() {
                candidates.push(configured);
            }
        }
        candidates.extend(BROWSER_BINARIES.iter().map(|name| name.to_string()));
        let mut last_error = String::from("no browser binary found");
        for binary in candidates {
            let id = PROFILE_COUNTER.fetch_add(1, Ordering::SeqCst);
            let profile =
                std::env::temp_dir().join(format!("tipple-browser-{}-{id}", std::process::id()));
            if let Err(err) = std::fs::create_dir_all(&profile) {
                last_error = err.to_string();
                continue;
            }
            let mut command = tokio::process::Command::new(&binary);
            command
                .args([
                    "--headless=new",
                    "--disable-gpu",
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--disable-dev-shm-usage",
                    "--no-sandbox",
                    "--remote-debugging-port=0",
                    &format!("--user-data-dir={}", profile.to_string_lossy()),
                    "about:blank",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            if let Some(sandbox) = &ctx.sandbox {
                command.env_clear();
                for (key, value) in sandbox.scrubbed_env() {
                    command.env(key, value);
                }
            }
            let mut child = match command.spawn() {
                Ok(child) => child,
                Err(err) => {
                    let _ = std::fs::remove_dir_all(&profile);
                    last_error = format!("{binary}: {err}");
                    continue;
                }
            };
            let devtools = wait_for_devtools(child.stderr.take(), Duration::from_secs(15)).await;
            let Some(devtools_url) = devtools else {
                let _ = child.kill().await;
                let _ = std::fs::remove_dir_all(&profile);
                last_error = format!("{binary}: no DevTools endpoint became available");
                continue;
            };
            let endpoint = http_endpoint(&devtools_url);
            let page_url = match resolve_page_ws(&endpoint).await {
                Ok(url) => url,
                Err(err) => {
                    let _ = child.kill().await;
                    let _ = std::fs::remove_dir_all(&profile);
                    last_error = format!("{binary}: {err}");
                    continue;
                }
            };
            let ws = WsClient::connect(&page_url).await?;
            return Ok(Self {
                child: Some(child),
                ws,
                profile: Some(profile),
                next_id: 0,
                call_timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
            });
        }
        Err(format!(
            "could not start a headless browser ({last_error}); install Chromium/Chrome or set TIPPLETREE_BROWSER"
        ))
    }

    async fn connect_existing(target: &str) -> Result<Self, String> {
        let page_url = resolve_page_ws(target).await?;
        let ws = WsClient::connect(&page_url).await?;
        Ok(Self {
            child: None,
            ws,
            profile: None,
            next_id: 0,
            call_timeout: Duration::from_millis(DEFAULT_TIMEOUT_MS),
        })
    }

    fn set_call_timeout(&mut self, timeout_ms: u64) {
        self.call_timeout = Duration::from_millis(timeout_ms.clamp(1, MAX_TIMEOUT_MS));
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let message = json!({"id": id, "method": method, "params": params});
        self.ws.send_text(&message.to_string()).await?;
        let deadline = tokio::time::Instant::now() + self.call_timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "{method} timed out after {} ms",
                    self.call_timeout.as_millis()
                ));
            }
            let text = match tokio::time::timeout(remaining, self.ws.read_message()).await {
                Ok(result) => result?,
                Err(_) => {
                    return Err(format!(
                        "{method} timed out after {} ms",
                        self.call_timeout.as_millis()
                    ))
                }
            };
            let value: Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(_) => continue,
            };
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                if let Some(error) = value.get("error") {
                    let message = error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown error");
                    return Err(format!("{method} failed: {message}"));
                }
                return Ok(value.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }

    async fn evaluate(&mut self, expression: &str) -> Result<Value, String> {
        let result = self
            .call(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "awaitPromise": true,
                    "returnByValue": true,
                    "userGesture": true
                }),
            )
            .await?;
        if let Some(exception) = result.get("exceptionDetails") {
            let message = exception
                .get("exception")
                .and_then(|value| value.get("description"))
                .and_then(Value::as_str)
                .or_else(|| exception.get("text").and_then(Value::as_str))
                .unwrap_or("page script error");
            return Err(format!("page script error: {message}"));
        }
        Ok(result
            .get("result")
            .and_then(|value| value.get("value"))
            .cloned()
            .unwrap_or(Value::Null))
    }

    async fn wait_ready(
        &mut self,
        timeout_ms: u64,
        target: &str,
        previous: Option<&str>,
    ) -> Result<(), String> {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
        loop {
            let state = self.evaluate("document.readyState").await.ok();
            let href = self.evaluate("location.href").await.ok();
            let complete = state.as_ref().and_then(Value::as_str) == Some("complete");
            let arrived = match href.as_ref().and_then(Value::as_str) {
                Some(current) => match previous {
                    Some(before) if normalize_url(before) == normalize_url(target) => {
                        normalize_url(current) == normalize_url(target)
                    }
                    Some(before) => current != before,
                    None => true,
                },
                None => false,
            };
            if complete && arrived {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(format!(
                    "page did not finish loading within {timeout_ms} ms"
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn shutdown(mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
        }
        if let Some(profile) = self.profile.take() {
            let _ = std::fs::remove_dir_all(profile);
        }
    }
}

fn prevalidate(action: &str, input: &Value) -> Result<(), String> {
    match action {
        "navigate" => {
            let url = input
                .get("url")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing url".to_string())?;
            validate_browser_url(url)
        }
        "click" | "wait_for" => {
            input
                .get("selector")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing selector".to_string())?;
            Ok(())
        }
        "type" => {
            input
                .get("selector")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing selector".to_string())?;
            input
                .get("text")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing text".to_string())?;
            Ok(())
        }
        "evaluate" => {
            input
                .get("script")
                .and_then(Value::as_str)
                .ok_or_else(|| "missing script".to_string())?;
            Ok(())
        }
        "viewport" => {
            let width = input
                .get("width")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing width".to_string())?;
            let height = input
                .get("height")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing height".to_string())?;
            if width == 0 || height == 0 || width > 10_000 || height > 10_000 {
                return Err("viewport dimensions must be between 1 and 10000".to_string());
            }
            Ok(())
        }
        "status" | "screenshot" | "text" => Ok(()),
        other => Err(format!("unknown action: {other}")),
    }
}

fn browser_error(message: String, title: &str) -> ToolOutput {
    ToolOutput::error(ToolKind::Other, title.to_string(), message)
}

#[async_trait::async_trait]
impl Tool for BrowserTool {
    fn name(&self) -> &str {
        "browser"
    }

    fn description(&self) -> &str {
        "Drive a headless Chromium/Chrome browser over the DevTools protocol: navigate, click, type, evaluate scripts, read text, wait for selectors, set the viewport, and capture screenshots"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["navigate", "click", "type", "evaluate", "text", "wait_for", "screenshot", "viewport", "status", "close"],
                    "description": "Browser action to perform (default status)"
                },
                "url": {"type": "string", "description": "URL for action=navigate"},
                "selector": {"type": "string", "description": "CSS selector for click, type, text, and wait_for"},
                "text": {"type": "string", "description": "Text to type for action=type"},
                "script": {"type": "string", "description": "JavaScript expression for action=evaluate"},
                "path": {"type": "string", "description": "Screenshot file path for action=screenshot (default screenshot.png)"},
                "full_page": {"type": "boolean", "description": "Capture the full page for action=screenshot (default false)"},
                "width": {"type": "integer", "description": "Viewport width for action=viewport"},
                "height": {"type": "integer", "description": "Viewport height for action=viewport"},
                "connect": {"type": "string", "description": "Existing Chrome DevTools endpoint (ws:// page url, or http://host:port) instead of launching a browser"},
                "timeout_ms": {"type": "integer", "description": "Wait timeout in milliseconds (default 15000)"}
            }
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("status");
        let timeout_ms = input
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_TIMEOUT_MS)
            .min(MAX_TIMEOUT_MS);
        if action == "close" {
            let mut guard = self.session.lock().await;
            if let Some(session) = guard.take() {
                session.shutdown().await;
                return Ok(ToolOutput {
                    is_error: false,
                    display: ToolDisplay::new(ToolKind::Other, "browser close")
                        .with_preview("browser closed"),
                    content: "browser closed".to_string(),
                    images: Vec::new(),
                    usage: None,
                    cost_usd: None,
                });
            }
            return Ok(ToolOutput {
                is_error: false,
                display: ToolDisplay::new(ToolKind::Other, "browser close")
                    .with_preview("no browser session"),
                content: "no browser session to close".to_string(),
                images: Vec::new(),
                usage: None,
                cost_usd: None,
            });
        }
        if let Err(message) = prevalidate(action, &input) {
            return Ok(browser_error(message, &format!("browser {action}")));
        }
        let connect = input.get("connect").and_then(Value::as_str);
        let mut guard = self.session.lock().await;
        if guard.is_none() {
            let launched = match connect {
                Some(target) => BrowserSession::connect_existing(target).await,
                None => BrowserSession::launch(ctx).await,
            };
            match launched {
                Ok(session) => *guard = Some(session),
                Err(message) => return Ok(browser_error(message, "browser")),
            }
        }
        let Some(session) = guard.as_mut() else {
            return Ok(browser_error(
                "browser session unavailable".to_string(),
                "browser",
            ));
        };
        session.set_call_timeout(timeout_ms);
        let outcome: Result<
            (String, Vec<tipple_provider::ImageContent>, ToolKind, String),
            String,
        > = async {
            match action {
            "status" => {
                let url = session
                    .evaluate("location.href")
                    .await
                    .unwrap_or(Value::Null);
                let title = session
                    .evaluate("document.title")
                    .await
                    .unwrap_or(Value::Null);
                Ok((
                    format!("url: {}\ntitle: {}", value_text(&url), value_text(&title)),
                    Vec::new(),
                    ToolKind::Other,
                    "browser status".to_string(),
                ))
            }
            "navigate" => {
                let url = input
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing url".to_string())?;
                validate_browser_url(url)?;
                let previous = session
                    .evaluate("location.href")
                    .await
                    .ok()
                    .and_then(|value| value.as_str().map(str::to_string));
                session.call("Page.navigate", json!({"url": url})).await?;
                session
                    .wait_ready(timeout_ms, url, previous.as_deref())
                    .await?;
                let current = session
                    .evaluate("location.href")
                    .await
                    .unwrap_or(Value::Null);
                let title = session
                    .evaluate("document.title")
                    .await
                    .unwrap_or(Value::Null);
                Ok((
                    format!(
                        "navigated: {}\ntitle: {}",
                        value_text(&current),
                        value_text(&title)
                    ),
                    Vec::new(),
                    ToolKind::Read,
                    format!("browser navigate {url}"),
                ))
            }
            "click" => {
                let selector = input
                    .get("selector")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing selector".to_string())?;
                session.evaluate(&click_script(selector)).await?;
                Ok((
                    format!("clicked: {selector}"),
                    Vec::new(),
                    ToolKind::Other,
                    format!("browser click {selector}"),
                ))
            }
            "type" => {
                let selector = input
                    .get("selector")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing selector".to_string())?;
                let text = input
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing text".to_string())?;
                let value = session.evaluate(&type_script(selector, text)).await?;
                Ok((
                    format!("typed into: {selector}\nvalue: {}", value_text(&value)),
                    Vec::new(),
                    ToolKind::Other,
                    format!("browser type {selector}"),
                ))
            }
            "evaluate" => {
                let script = input
                    .get("script")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing script".to_string())?;
                let value = session.evaluate(script).await?;
                let rendered = match &value {
                    Value::String(text) => text.clone(),
                    other => serde_json::to_string_pretty(other).unwrap_or_default(),
                };
                Ok((
                    truncate_output(&rendered, MAX_OUTPUT_CHARS),
                    Vec::new(),
                    ToolKind::Other,
                    "browser evaluate".to_string(),
                ))
            }
            "text" => {
                let script = match input.get("selector").and_then(Value::as_str) {
                    Some(selector) => {
                        let quoted = js_string(selector);
                        format!(
                                "(() => {{ const el = document.querySelector({quoted}); if (!el) throw new Error('element not found: ' + {quoted}); return el.innerText ?? el.textContent ?? ''; }})()"
                            )
                    }
                    None => "document.body ? document.body.innerText : ''".to_string(),
                };
                let value = session.evaluate(&script).await?;
                let rendered = truncate_output(&value_text(&value), MAX_OUTPUT_CHARS);
                Ok((
                    rendered,
                    Vec::new(),
                    ToolKind::Read,
                    "browser text".to_string(),
                ))
            }
            "wait_for" => {
                let selector = input
                    .get("selector")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "missing selector".to_string())?;
                let quoted = js_string(selector);
                let script = format!("document.querySelector({quoted}) !== null");
                let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
                let mut navigating = false;
                loop {
                    match session.evaluate(&script).await {
                        Ok(Value::Bool(true)) => break,
                        Ok(_) => navigating = false,
                        Err(message) if context_switching(&message) => navigating = true,
                        Err(message) => return Err(message),
                    }
                    if tokio::time::Instant::now() >= deadline {
                        let suffix = if navigating {
                            " (the page kept navigating)"
                        } else {
                            ""
                        };
                        return Err(format!(
                            "selector not found within {timeout_ms} ms: {selector}{suffix}"
                        ));
                    }
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Ok((
                    format!("found: {selector}"),
                    Vec::new(),
                    ToolKind::Read,
                    format!("browser wait_for {selector}"),
                ))
            }
            "viewport" => {
                let width = input
                    .get("width")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "missing width".to_string())?;
                let height = input
                    .get("height")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "missing height".to_string())?;
                if width == 0 || height == 0 || width > 10_000 || height > 10_000 {
                    return Err("viewport dimensions must be between 1 and 10000".to_string());
                }
                session
                    .call(
                        "Emulation.setDeviceMetricsOverride",
                        json!({
                            "width": width,
                            "height": height,
                            "deviceScaleFactor": 1,
                            "mobile": false
                        }),
                    )
                    .await?;
                Ok((
                    format!("viewport set to {width}x{height}"),
                    Vec::new(),
                    ToolKind::Other,
                    format!("browser viewport {width}x{height}"),
                ))
            }
            "screenshot" => {
                let full_page = input
                    .get("full_page")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let params = if full_page {
                    let metrics = session
                        .call("Page.getLayoutMetrics", json!({}))
                        .await
                        .unwrap_or(Value::Null);
                    screenshot_params(full_page, content_size(&metrics))
                } else {
                    screenshot_params(false, None)
                };
                let result = session.call("Page.captureScreenshot", params).await?;
                let data = result
                    .get("data")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "screenshot response had no data".to_string())?;
                let bytes = base64_decode(data)?;
                let target = input
                    .get("path")
                    .and_then(Value::as_str)
                    .unwrap_or(DEFAULT_SCREENSHOT);
                let full_path = ctx
                        .check_path(target, PathMode::Write)
                        .map_err(|err| err.to_string())?;
                write_screenshot(&full_path, &bytes)?;
                let mut images = Vec::new();
                if let Ok(image) = tipple_provider::ImageContent::from_file(
                    full_path.to_string_lossy().to_string(),
                    &bytes,
                    tipple_provider::MAX_IMAGE_BYTES,
                ) {
                    images.push(image);
                }
                Ok((
                    format!(
                        "screenshot: {} ({} bytes)",
                        full_path.to_string_lossy(),
                        bytes.len()
                    ),
                    images,
                    ToolKind::Write,
                    format!("browser screenshot {target}"),
                ))
            }
            other => Err(format!("unknown action: {other}")),
            }
        }
        .await;
        match outcome {
            Ok((content, images, kind, title)) => Ok(ToolOutput {
                is_error: false,
                display: ToolDisplay::new(kind, title).with_preview(first_lines(&content, 8)),
                content,
                images,
                usage: None,
                cost_usd: None,
            }),
            Err(message) => Ok(browser_error(message, &format!("browser {action}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};
    use tokio::net::TcpListener;

    #[test]
    fn screenshot_write_is_atomic_and_leaves_no_partial_file() {
        let dir = temp_dir("shot");
        let target = dir.join("shot.png");
        write_screenshot(&target, b"png-bytes").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"png-bytes");
        let leftovers: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name != "shot.png")
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files left behind: {leftovers:?}"
        );

        let blocked = dir.join("blocked.png");
        std::fs::create_dir_all(&blocked).unwrap();
        assert!(write_screenshot(&blocked, b"partial").is_err());
        assert!(
            blocked.is_dir(),
            "a failed rename must not replace the existing directory"
        );
        let leftover_tmp: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(
            leftover_tmp.is_empty(),
            "failed capture left temp files: {leftover_tmp:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-browser-tool-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn base64_round_trips_screenshot_payloads() {
        let bytes = b"\x89PNG\r\n\x1a\nhello world";
        let encoded = base64_encode(bytes);
        assert_eq!(base64_decode(&encoded).unwrap(), bytes);
        assert_eq!(base64_decode("aGVsbG8=").unwrap(), b"hello");
        assert!(base64_decode("@@@").is_err());
    }

    #[test]
    fn encodes_masked_client_frames() {
        let frame = encode_text_frame("hi");
        assert_eq!(frame[0], 0x81);
        assert_eq!(frame[1], 0x82);
        assert_eq!(frame[6] ^ 0x37, b'h');
        assert_eq!(frame[7] ^ 0xfa, b'i');
        let large = encode_masked_frame(0x1, &vec![b'a'; 300]);
        assert_eq!(large[1], 0x80 | 126);
        assert_eq!(u16::from_be_bytes([large[2], large[3]]), 300);
    }

    #[test]
    fn click_script_rejects_hidden_and_disabled_elements() {
        let script = click_script("#submit\"now");
        assert!(script.contains("getBoundingClientRect()"), "{script}");
        assert!(script.contains("element is not visible: "), "{script}");
        assert!(script.contains("element is disabled: "), "{script}");
        assert!(script.contains("#submit\\\"now"), "{script}");
    }

    #[test]
    fn type_script_branches_on_element_kind() {
        let script = type_script("#choice", "two");
        assert!(script.contains("instanceof HTMLSelectElement"), "{script}");
        assert!(script.contains("no option matches: "), "{script}");
        assert!(script.contains("isContentEditable"), "{script}");
        assert!(
            script.contains("element is not an input, textarea, select, or contenteditable: "),
            "{script}"
        );
        assert!(script.contains("HTMLTextAreaElement.prototype"), "{script}");
    }

    #[test]
    fn navigation_context_errors_are_recognized_and_urls_normalized() {
        assert!(context_switching(
            "Runtime.evaluate failed: Execution context was destroyed."
        ));
        assert!(context_switching(
            "page script error: Cannot find context with specified id"
        ));
        assert!(context_switching(
            "Runtime.evaluate failed: Cannot find default execution context"
        ));
        assert!(!context_switching(
            "page script error: SyntaxError: Unexpected token"
        ));
        assert_eq!(
            normalize_url("http://127.0.0.1:8080/"),
            "http://127.0.0.1:8080"
        );
        assert_eq!(normalize_url("about:blank"), "about:blank");
    }

    #[test]
    fn full_page_screenshots_clip_to_the_content_size() {
        assert_eq!(
            screenshot_params(false, Some((800.0, 600.0))),
            json!({"format": "png"})
        );
        assert_eq!(screenshot_params(false, None), json!({"format": "png"}));
        let unscoped = screenshot_params(true, None);
        assert_eq!(unscoped["captureBeyondViewport"], json!(true));
        assert!(unscoped.get("clip").is_none());
        let clipped = screenshot_params(true, Some((1280.0, 4096.0)));
        assert_eq!(clipped["captureBeyondViewport"], json!(true));
        assert_eq!(clipped["clip"]["x"], json!(0.0));
        assert_eq!(clipped["clip"]["y"], json!(0.0));
        assert_eq!(clipped["clip"]["width"], json!(1280.0));
        assert_eq!(clipped["clip"]["height"], json!(4096.0));
        assert_eq!(clipped["clip"]["scale"], json!(1.0));
        let metrics = json!({
            "cssContentSize": {"width": 900.0, "height": 3000.0},
            "contentSize": {"width": 1.0, "height": 1.0}
        });
        assert_eq!(content_size(&metrics), Some((900.0, 3000.0)));
        let legacy = json!({"contentSize": {"width": 640.0, "height": 480.0}});
        assert_eq!(content_size(&legacy), Some((640.0, 480.0)));
        let empty = json!({"cssContentSize": {"width": 0.0, "height": 0.0}});
        assert_eq!(content_size(&empty), None);
        assert_eq!(content_size(&json!({})), None);
    }

    #[test]
    fn validates_urls_and_escapes_scripts() {
        assert!(validate_browser_url("http://127.0.0.1:3000").is_ok());
        assert!(validate_browser_url("https://example.com/app").is_ok());
        assert!(validate_browser_url("about:blank").is_ok());
        assert!(validate_browser_url("javascript:alert(1)").is_err());
        assert!(validate_browser_url("file:///etc/passwd").is_err());
        assert_eq!(js_string("a\"b"), "\"a\\\"b\"");
        assert_eq!(
            http_endpoint("ws://127.0.0.1:9222/devtools/browser/x"),
            "http://127.0.0.1:9222"
        );
    }

    async fn mock_cdp_connection() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let read = socket.read(&mut chunk).await.unwrap();
                if read == 0 {
                    return;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            socket
                .write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: test\r\n\r\n",
                )
                .await
                .unwrap();
            loop {
                let mut header = [0u8; 2];
                if socket.read_exact(&mut header).await.is_err() {
                    return;
                }
                let mut length = (header[1] & 0x7F) as usize;
                if length == 126 {
                    let mut extended = [0u8; 2];
                    socket.read_exact(&mut extended).await.unwrap();
                    length = u16::from_be_bytes(extended) as usize;
                } else if length == 127 {
                    let mut extended = [0u8; 8];
                    socket.read_exact(&mut extended).await.unwrap();
                    length = u64::from_be_bytes(extended) as usize;
                }
                let mut mask = [0u8; 4];
                socket.read_exact(&mut mask).await.unwrap();
                let mut payload = vec![0u8; length];
                socket.read_exact(&mut payload).await.unwrap();
                for (index, byte) in payload.iter_mut().enumerate() {
                    *byte ^= mask[index % 4];
                }
                let request: Value = serde_json::from_slice(&payload).unwrap();
                let id = request.get("id").cloned().unwrap_or(json!(0));
                let reply =
                    json!({"id": id, "result": {"result": {"type": "string", "value": "ok"}}});
                let body = reply.to_string();
                let mut frame = vec![0x81];
                if body.len() < 126 {
                    frame.push(body.len() as u8);
                } else {
                    frame.push(126);
                    frame.extend_from_slice(&(body.len() as u16).to_be_bytes());
                }
                frame.extend_from_slice(body.as_bytes());
                if socket.write_all(&frame).await.is_err() {
                    return;
                }
            }
        });
        (format!("ws://{addr}/devtools/page/1"), handle)
    }

    #[tokio::test]
    async fn evaluates_scripts_over_devtools_protocol() {
        let (url, server) = mock_cdp_connection().await;
        let mut session = BrowserSession::connect_existing(&url).await.unwrap();
        let value = session.evaluate("1 + 1").await.unwrap();
        assert_eq!(value, json!("ok"));
        server.abort();
    }

    #[tokio::test]
    async fn validates_actions_before_connecting_and_reports_missing_browser() {
        let root = temp_dir("click");
        let tool = BrowserTool::new();
        let ctx = ToolContext::new(&root);
        let missing_selector = tool
            .execute(json!({"action": "click"}), &ctx)
            .await
            .unwrap();
        assert!(missing_selector.is_error);
        assert!(missing_selector.content.contains("missing selector"));
        let unknown = tool
            .execute(json!({"action": "scroll"}), &ctx)
            .await
            .unwrap();
        assert!(unknown.is_error);
        assert!(unknown.content.contains("unknown action: scroll"));
        let unreachable = tool
            .execute(
                json!({"action": "status", "connect": "ws://127.0.0.1:1/devtools/page/1"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(unreachable.is_error);
        assert!(unreachable.content.contains("browser connection failed"));
        let closed = tool
            .execute(json!({"action": "close"}), &ctx)
            .await
            .unwrap();
        assert!(closed.content.contains("no browser session"));
    }

    async fn silent_cdp_connection() -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let read = socket.read(&mut chunk).await.unwrap();
                if read == 0 {
                    return;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            socket
                .write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: test\r\n\r\n",
                )
                .await
                .unwrap();
            let mut sink = [0u8; 512];
            while socket.read(&mut sink).await.unwrap_or(0) > 0 {}
        });
        (format!("ws://{addr}/devtools/page/1"), handle)
    }

    async fn fragmented_ws_server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let read = socket.read(&mut chunk).await.unwrap();
                if read == 0 {
                    return;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            socket
                .write_all(
                    b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: test\r\n\r\n",
                )
                .await
                .unwrap();
            socket.write_all(&[0x01, 0x05]).await.unwrap();
            socket.write_all(b"hello").await.unwrap();
            socket.write_all(&[0x80, 0x05]).await.unwrap();
            socket.write_all(b"world").await.unwrap();
            let mut sink = [0u8; 64];
            let _ = socket.read(&mut sink).await;
        });
        format!("ws://{addr}/devtools/page/1")
    }

    #[tokio::test]
    async fn call_times_out_when_devtools_stops_answering() {
        let (url, server) = silent_cdp_connection().await;
        let mut session = BrowserSession::connect_existing(&url).await.unwrap();
        session.set_call_timeout(150);
        let error = session.evaluate("1 + 1").await.unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        server.abort();
    }

    #[tokio::test]
    async fn fragmented_messages_are_capped_and_reassembled() {
        let url = fragmented_ws_server().await;
        let mut ws = WsClient::connect(&url).await.unwrap();
        let error = ws.read_message_capped(8).await.unwrap_err();
        assert!(error.contains("exceeds size limit"), "{error}");

        let url = fragmented_ws_server().await;
        let mut ws = WsClient::connect(&url).await.unwrap();
        let message = ws.read_message_capped(10).await.unwrap();
        assert_eq!(message, "helloworld");
    }

    #[tokio::test]
    async fn connect_times_out_on_a_silent_handshake() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = socket.read(&mut request).await;
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let started = tokio::time::Instant::now();
        let result = WsClient::connect_with_timeout(
            &format!("ws://{addr}/devtools/page/1"),
            Duration::from_millis(50),
        )
        .await;
        let error = match result {
            Ok(_) => panic!("handshake should have timed out"),
            Err(error) => error,
        };
        assert!(error.contains("handshake timed out"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(5));
        server.abort();
    }
}
