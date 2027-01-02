use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::dashboard::{self, DashboardOptions};
use tipple_config::workspace::{workspace_role, workspace_user, WorkspaceRole};
use tipple_config::Config;
use tipple_session::SessionStore;
use tipple_tools::health::{self, HealthOptions};

const PAGE: &str = include_str!("dashboard.html");
const MAX_REQUEST_BYTES: usize = 16 * 1024;
const REPORT_FILE: &str = "dashboard-report.html";

#[derive(Debug, Clone)]
pub struct DashboardServerState {
    pub cwd: PathBuf,
    pub token: String,
    pub days: u64,
    pub session_limit: usize,
    pub skip_issues: bool,
    pub started_at_ms: u64,
    pub config: Config,
}

impl DashboardServerState {
    pub fn new(
        cwd: PathBuf,
        token: String,
        days: u64,
        session_limit: usize,
        skip_issues: bool,
    ) -> Self {
        let started_at_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        Self {
            cwd,
            token,
            days: days.clamp(1, 365),
            session_limit: session_limit.clamp(1, 100),
            skip_issues,
            started_at_ms,
            config: Config::default(),
        }
    }

    pub fn with_config(mut self, config: Config) -> Self {
        self.config = config;
        self
    }

    pub fn url(&self, port: u16) -> String {
        format!("http://127.0.0.1:{port}/?token={}", self.token)
    }
}

fn request_role(state: &DashboardServerState) -> Result<WorkspaceRole, String> {
    let Some(root) = state
        .config
        .workspace
        .path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    else {
        return Ok(WorkspaceRole::Owner);
    };
    let Some(user) = workspace_user(&state.config) else {
        return Ok(WorkspaceRole::Owner);
    };
    match workspace_role(Path::new(root), &user)? {
        Some(role) => Ok(role),
        None => Ok(WorkspaceRole::Owner),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
}

impl HttpRequest {
    pub fn new(method: &str, target: &str, headers: &[(&str, &str)]) -> Self {
        Self {
            method: method.to_string(),
            target: target.to_string(),
            headers: headers
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect(),
        }
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or(&self.target)
    }

    pub fn query(&self) -> HashMap<String, String> {
        parse_query(self.target.split_once('?').map(|(_, q)| q).unwrap_or(""))
    }
}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub content_type: String,
    pub body: String,
    pub headers: Vec<(String, String)>,
}

impl HttpResponse {
    pub fn json(status: u16, value: Value) -> Self {
        Self {
            status,
            content_type: "application/json; charset=utf-8".to_string(),
            body: serde_json::to_string(&value).unwrap_or_else(|_| "{}".to_string()),
            headers: Vec::new(),
        }
    }

    pub fn html(body: &str) -> Self {
        Self {
            status: 200,
            content_type: "text/html; charset=utf-8".to_string(),
            body: body.to_string(),
            headers: Vec::new(),
        }
    }

    fn reason(&self) -> &'static str {
        match self.status {
            200 => "OK",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            500 => "Internal Server Error",
            _ => "OK",
        }
    }

    pub fn to_http(&self) -> String {
        let mut out = format!(
            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'\r\n",
            self.status,
            self.reason(),
            self.content_type,
            self.body.len()
        );
        for (name, value) in &self.headers {
            out.push_str(&format!("{name}: {value}\r\n"));
        }
        out.push_str("\r\n");
        out.push_str(&self.body);
        out
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => {
                out.push(b' ');
                index += 1;
            }
            b'%' if index + 2 < bytes.len() => {
                match (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                    (Some(high), Some(low)) => {
                        out.push(high * 16 + low);
                        index += 3;
                    }
                    _ => {
                        out.push(b'%');
                        index += 1;
                    }
                }
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query(query: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(percent_decode(key), percent_decode(value));
    }
    map
}

pub fn parse_request(raw: &str) -> Option<HttpRequest> {
    let mut lines = raw.lines();
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let mut headers = Vec::new();
    for line in lines {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    Some(HttpRequest {
        method,
        target,
        headers,
    })
}

fn host_allowed(host: &str, port: u16) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let candidates = [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ];
    if candidates.iter().any(|candidate| candidate == &host) {
        return true;
    }
    port == 80 && matches!(host.as_str(), "127.0.0.1" | "localhost" | "[::1]")
}

fn origin_allowed(origin: &str, port: u16) -> bool {
    let origin = origin.trim().to_ascii_lowercase();
    let candidates = [
        format!("http://127.0.0.1:{port}"),
        format!("http://localhost:{port}"),
        format!("http://[::1]:{port}"),
    ];
    candidates.iter().any(|candidate| candidate == &origin)
}

fn constant_time_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.bytes().zip(right.bytes()) {
        diff |= a ^ b;
    }
    diff == 0
}

fn cookie_token(request: &HttpRequest) -> Option<String> {
    let header = request.header("cookie")?;
    for part in header.split(';') {
        let trimmed = part.trim();
        if let Some(value) = trimmed.strip_prefix("tipple_dashboard=") {
            return Some(value.to_string());
        }
    }
    None
}

fn authorized(
    state: &DashboardServerState,
    request: &HttpRequest,
    query: &HashMap<String, String>,
) -> bool {
    if let Some(header) = request.header("authorization") {
        if let Some(token) = header.strip_prefix("Bearer ") {
            return constant_time_eq(token.trim(), &state.token);
        }
    }
    if let Some(header) = request.header("x-dashboard-token") {
        return constant_time_eq(header.trim(), &state.token);
    }
    if let Some(token) = cookie_token(request) {
        return constant_time_eq(token.trim(), &state.token);
    }
    if let Some(token) = query.get("token") {
        return constant_time_eq(token.trim(), &state.token);
    }
    false
}

fn whoami_value(state: &DashboardServerState, role: WorkspaceRole) -> Value {
    let workspace = state
        .config
        .workspace
        .path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_string);
    json!({
        "user": workspace_user(&state.config),
        "role": role.as_str(),
        "workspace": workspace,
        "can_act": role >= WorkspaceRole::Editor,
    })
}

async fn write_report_action(state: &DashboardServerState) -> HttpResponse {
    let options = DashboardOptions {
        days: state.days,
        limit: 5,
        skip_issues: state.skip_issues,
        session_limit: state.session_limit,
    };
    let value = dashboard::collect(&[state.cwd.clone()], &options).await;
    let reports: Vec<Value> = value
        .get("workspaces")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let html = dashboard::render_html(&value, &reports);
    let dir = state
        .config
        .workspace
        .path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| state.cwd.clone());
    let target = dir.join(REPORT_FILE);
    match std::fs::write(&target, html.as_bytes()) {
        Ok(()) => HttpResponse::json(
            200,
            json!({"path": target.display().to_string(), "bytes": html.len()}),
        ),
        Err(err) => HttpResponse::json(
            500,
            json!({"error": format!("cannot write {}: {err}", target.display())}),
        ),
    }
}

fn query_days(query: &HashMap<String, String>, default: u64) -> u64 {
    query
        .get("days")
        .and_then(|value| value.parse::<u64>().ok())
        .map(|days| days.clamp(1, 365))
        .unwrap_or(default.clamp(1, 365))
}

fn query_limit(query: &HashMap<String, String>, default: usize) -> usize {
    query
        .get("limit")
        .and_then(|value| value.parse::<usize>().ok())
        .map(|limit| limit.clamp(1, 100))
        .unwrap_or(default.clamp(1, 100))
}

fn tasks_value(state: &DashboardServerState, days: u64) -> Value {
    let (summaries, _, _) = dashboard::collect_sessions(state.session_limit, days);
    let store = SessionStore::default_store();
    let mut tasks = Vec::new();
    for summary in &summaries {
        let Ok(session) = store.load(&summary.id) else {
            continue;
        };
        for todo in &session.todos {
            if todo.status.eq_ignore_ascii_case("completed")
                || todo.status.eq_ignore_ascii_case("done")
            {
                continue;
            }
            tasks.push(json!({
                "session_id": summary.id,
                "session_title": summary.title,
                "cwd": summary.cwd,
                "id": todo.id,
                "content": todo.content,
                "status": todo.status,
            }));
        }
    }
    let live: Vec<Value> = tipple_server::live::list()
        .into_iter()
        .map(|session| {
            json!({
                "session_id": session.session_id,
                "pid": session.pid,
                "status": session.status,
                "provider": session.provider,
                "model": session.model,
                "cwd": session.cwd,
                "updated_at_ms": session.updated_at,
            })
        })
        .collect();
    json!({"tasks": tasks, "live_sessions": live})
}

fn activity_value(state: &DashboardServerState, days: u64) -> Value {
    let (_, _, rows) = dashboard::collect_sessions(state.session_limit, days);
    let recent_sessions: Vec<Value> = rows.into_iter().take(10).collect();
    let spend_by_day = tipple_tui::stats::load_default(days as usize)
        .map(|view| {
            tipple_tui::stats::stats_json(&view)
                .get("by_day")
                .cloned()
                .unwrap_or_else(|| json!([]))
        })
        .unwrap_or_else(|_| json!([]));
    json!({
        "window_days": days,
        "recent_sessions": recent_sessions,
        "spend_by_day": spend_by_day,
    })
}

pub async fn handle_request(
    state: &DashboardServerState,
    request: &HttpRequest,
    port: u16,
) -> HttpResponse {
    let host = request.header("host").unwrap_or("");
    if !host_allowed(host, port) {
        return HttpResponse::json(403, json!({"error": "host not allowed"}));
    }
    if let Some(origin) = request.header("origin") {
        if !origin_allowed(origin, port) {
            return HttpResponse::json(403, json!({"error": "origin not allowed"}));
        }
    }
    let query = request.query();
    let path = request.path();
    if path == "/healthz" {
        return HttpResponse::json(200, json!({"ok": true, "service": "tipple-dashboard"}));
    }
    if !authorized(state, request, &query) {
        return HttpResponse::json(
            401,
            json!({
                "error": "missing or invalid token",
                "hint": "open the URL printed by `tipple dashboard serve`",
            }),
        );
    }
    let role = match request_role(state) {
        Ok(role) => role,
        Err(err) => return HttpResponse::json(403, json!({"error": err})),
    };
    if request.method != "GET" {
        if role < WorkspaceRole::Editor {
            let user = workspace_user(&state.config).unwrap_or_default();
            return HttpResponse::json(
                403,
                json!({
                    "error": format!(
                        "user `{user}` has role {} in this workspace; acting on the dashboard requires {}",
                        role.as_str(),
                        WorkspaceRole::Editor.as_str()
                    ),
                }),
            );
        }
        if request.method == "POST" && path == "/api/actions/report" {
            return write_report_action(state).await;
        }
        return HttpResponse::json(405, json!({"error": "method not allowed"}));
    }
    match path {
        "/" => {
            let mut response = HttpResponse::html(PAGE);
            let token_supplied = query.contains_key("token")
                || request.header("authorization").is_some()
                || request.header("x-dashboard-token").is_some();
            if token_supplied {
                response.headers.push((
                    "Set-Cookie".to_string(),
                    format!(
                        "tipple_dashboard={}; Path=/; HttpOnly; SameSite=Strict",
                        state.token
                    ),
                ));
            }
            response
        }
        "/api/dashboard" => {
            let days = query_days(&query, state.days);
            let session_limit = query_limit(&query, state.session_limit);
            let options = DashboardOptions {
                days,
                limit: 5,
                skip_issues: state.skip_issues,
                session_limit,
            };
            let value = dashboard::collect(&[state.cwd.clone()], &options).await;
            HttpResponse::json(200, value)
        }
        "/api/stats" => {
            let days = query_days(&query, state.days);
            match tipple_tui::stats::load_default(days as usize) {
                Ok(view) => HttpResponse::json(200, tipple_tui::stats::stats_json(&view)),
                Err(err) => HttpResponse::json(500, json!({"error": err})),
            }
        }
        "/api/health" => {
            let days = query_days(&query, state.days);
            let options = HealthOptions {
                days,
                limit: 10,
                skip_issues: state.skip_issues,
                ..HealthOptions::default()
            };
            let value = health::collect(&state.cwd, &options).await;
            HttpResponse::json(200, value)
        }
        "/api/sessions" => {
            let limit = query_limit(&query, state.session_limit);
            let days = query_days(&query, state.days);
            let (_, _, rows) = dashboard::collect_sessions(limit, days);
            HttpResponse::json(200, json!({"sessions": rows}))
        }
        "/api/tasks" => {
            let days = query_days(&query, state.days);
            HttpResponse::json(200, tasks_value(state, days))
        }
        "/api/activity" => {
            let days = query_days(&query, state.days);
            HttpResponse::json(200, activity_value(state, days))
        }
        "/api/whoami" => HttpResponse::json(200, whoami_value(state, role)),
        "/api/swarm/queue" => swarm_queue_value(),
        _ => HttpResponse::json(404, json!({"error": "not found"})),
    }
}

fn swarm_queue_value() -> HttpResponse {
    let queue = tipple_swarm::MergeQueue::from_env();
    match queue.list() {
        Ok(items) => {
            let depth = items.iter().filter(|item| item.status.is_queued()).count();
            let mut counts = serde_json::Map::new();
            for status in ["queued", "merged", "failed", "cancelled"] {
                let count = items
                    .iter()
                    .filter(|item| item.status.label() == status)
                    .count();
                counts.insert(status.to_string(), json!(count));
            }
            let items: Vec<Value> = items
                .iter()
                .map(|item| {
                    json!({
                        "id": item.id,
                        "branch": item.branch,
                        "task_id": item.task_id,
                        "owner": item.owner,
                        "status": item.status.label(),
                        "error": item.error,
                        "enqueued_at_ms": item.enqueued_at_ms,
                        "updated_at_ms": item.updated_at_ms,
                    })
                })
                .collect();
            HttpResponse::json(
                200,
                json!({
                    "depth": depth,
                    "total": items.len(),
                    "counts": counts,
                    "items": items,
                }),
            )
        }
        Err(err) => HttpResponse::json(500, json!({"error": err.to_string()})),
    }
}

async fn read_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|window| window == b"\r\n\r\n")
            || buffer.windows(2).any(|window| window == b"\n\n")
        {
            break;
        }
        if buffer.len() >= MAX_REQUEST_BYTES {
            break;
        }
    }
    if buffer.is_empty() {
        return None;
    }
    parse_request(&String::from_utf8_lossy(&buffer))
}

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const WS_TICK: std::time::Duration = std::time::Duration::from_millis(1000);
const MAX_WS_PAYLOAD: u64 = 64 * 1024;

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut state: [u32; 5] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0];
    let mut message = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in message.chunks(64) {
        let mut words = [0u32; 80];
        for (index, word) in words.iter_mut().take(16).enumerate() {
            *word = u32::from_be_bytes([
                chunk[index * 4],
                chunk[index * 4 + 1],
                chunk[index * 4 + 2],
                chunk[index * 4 + 3],
            ]);
        }
        for index in 16..80 {
            words[index] =
                (words[index - 3] ^ words[index - 8] ^ words[index - 14] ^ words[index - 16])
                    .rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = state;
        for (index, word) in words.iter().enumerate() {
            let (mixed, constant) = match index {
                0..=19 => ((b & c) | ((!b) & d), 0x5a827999u32),
                20..=39 => (b ^ c ^ d, 0x6ed9eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1bbcdc),
                _ => (b ^ c ^ d, 0xca62c1d6),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(mixed)
                .wrapping_add(e)
                .wrapping_add(constant)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
    }
    let mut digest = [0u8; 20];
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    digest
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let triple = ((chunk[0] as u32) << 16)
            | ((*chunk.get(1).unwrap_or(&0) as u32) << 8)
            | (*chunk.get(2).unwrap_or(&0) as u32);
        out.push(TABLE[((triple >> 18) & 63) as usize] as char);
        out.push(TABLE[((triple >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn websocket_accept(key: &str) -> String {
    let mut data = key.trim().as_bytes().to_vec();
    data.extend_from_slice(WS_GUID.as_bytes());
    base64_encode(&sha1(&data))
}

fn ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = vec![0x80 | (opcode & 0x0f)];
    let length = payload.len();
    if length < 126 {
        frame.push(length as u8);
    } else if length <= u16::MAX as usize {
        frame.push(126);
        frame.extend_from_slice(&(length as u16).to_be_bytes());
    } else {
        frame.push(127);
        frame.extend_from_slice(&(length as u64).to_be_bytes());
    }
    frame.extend_from_slice(payload);
    frame
}

async fn read_ws_frame(stream: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut head = [0u8; 2];
    if stream.read_exact(&mut head).await.is_err() {
        return None;
    }
    let opcode = head[0] & 0x0f;
    let masked = head[1] & 0x80 != 0;
    let mut length = (head[1] & 0x7f) as u64;
    if length == 126 {
        let mut extended = [0u8; 2];
        stream.read_exact(&mut extended).await.ok()?;
        length = u16::from_be_bytes(extended) as u64;
    } else if length == 127 {
        let mut extended = [0u8; 8];
        stream.read_exact(&mut extended).await.ok()?;
        length = u64::from_be_bytes(extended);
    }
    if length > MAX_WS_PAYLOAD {
        return None;
    }
    let mut mask = [0u8; 4];
    if masked {
        stream.read_exact(&mut mask).await.ok()?;
    }
    let mut payload = vec![0u8; length as usize];
    stream.read_exact(&mut payload).await.ok()?;
    if masked {
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[index % 4];
        }
    }
    Some((opcode, payload))
}

async fn write_ws_upgrade_error(stream: &mut TcpStream, response: HttpResponse) {
    let _ = stream.write_all(response.to_http().as_bytes()).await;
}

async fn handle_ws_tasks(
    mut stream: TcpStream,
    state: Arc<DashboardServerState>,
    request: &HttpRequest,
    port: u16,
    days: u64,
) -> io::Result<()> {
    let host = request.header("host").unwrap_or("");
    if !host_allowed(host, port) {
        write_ws_upgrade_error(
            &mut stream,
            HttpResponse::json(403, json!({"error": "host not allowed"})),
        )
        .await;
        return Ok(());
    }
    if let Some(origin) = request.header("origin") {
        if !origin_allowed(origin, port) {
            write_ws_upgrade_error(
                &mut stream,
                HttpResponse::json(403, json!({"error": "origin not allowed"})),
            )
            .await;
            return Ok(());
        }
    }
    let query = request.query();
    if !authorized(&state, request, &query) {
        write_ws_upgrade_error(
            &mut stream,
            HttpResponse::json(
                401,
                json!({
                    "error": "missing or invalid token",
                    "hint": "open the URL printed by `tipple dashboard serve`",
                }),
            ),
        )
        .await;
        return Ok(());
    }
    if let Err(err) = request_role(&state) {
        write_ws_upgrade_error(&mut stream, HttpResponse::json(403, json!({"error": err}))).await;
        return Ok(());
    }
    let Some(key) = request
        .header("sec-websocket-key")
        .map(str::trim)
        .filter(|key| !key.is_empty())
    else {
        write_ws_upgrade_error(
            &mut stream,
            HttpResponse::json(400, json!({"error": "missing Sec-WebSocket-Key"})),
        )
        .await;
        return Ok(());
    };
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
        websocket_accept(key)
    );
    stream.write_all(handshake.as_bytes()).await?;
    let mut last_payload = String::new();
    let mut ticker = tokio::time::interval(WS_TICK);
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let payload = tasks_value(&state, days).to_string();
                if payload != last_payload {
                    stream.write_all(&ws_frame(0x1, payload.as_bytes())).await?;
                    last_payload = payload;
                }
            }
            frame = read_ws_frame(&mut stream) => match frame {
                Some((0x8, _)) | None => break,
                Some((0x9, payload)) => stream.write_all(&ws_frame(0xa, &payload)).await?,
                Some(_) => {}
            },
        }
    }
    let _ = stream.shutdown().await;
    Ok(())
}

async fn handle_connection(
    mut stream: TcpStream,
    state: Arc<DashboardServerState>,
    port: u16,
) -> io::Result<()> {
    let request = match read_request(&mut stream).await {
        Some(request) => request,
        None => {
            let response = HttpResponse::json(400, json!({"error": "bad request"}));
            let _ = stream.write_all(response.to_http().as_bytes()).await;
            return Ok(());
        }
    };
    if request.path() == "/ws/tasks"
        && request
            .header("upgrade")
            .map(|value| value.eq_ignore_ascii_case("websocket"))
            .unwrap_or(false)
    {
        let days = query_days(&request.query(), state.days);
        return handle_ws_tasks(stream, state, &request, port, days).await;
    }
    let response = handle_request(&state, &request, port).await;
    stream.write_all(response.to_http().as_bytes()).await?;
    let _ = stream.shutdown().await;
    Ok(())
}

pub async fn serve_listener(
    listener: TcpListener,
    state: Arc<DashboardServerState>,
) -> io::Result<()> {
    let port = listener.local_addr()?.port();
    loop {
        let (stream, _peer) = listener.accept().await?;
        let state = state.clone();
        tokio::spawn(async move {
            let _ = handle_connection(stream, state, port).await;
        });
    }
}

pub async fn bind_dashboard(
    port: u16,
    state: DashboardServerState,
) -> io::Result<(SocketAddr, tokio::task::JoinHandle<io::Result<()>>)> {
    let listener = TcpListener::bind(("127.0.0.1", port)).await?;
    let addr = listener.local_addr()?;
    let state = Arc::new(state);
    let task = tokio::spawn(async move { serve_listener(listener, state).await });
    Ok((addr, task))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> DashboardServerState {
        DashboardServerState::new(PathBuf::from("."), "secret-token".to_string(), 30, 10, true)
    }

    fn request(target: &str, headers: &[(&str, &str)]) -> HttpRequest {
        HttpRequest::new("GET", target, headers)
    }

    #[test]
    fn parses_request_line_headers_and_query() {
        let raw = "GET /api/stats?days=7&token=abc HTTP/1.1\r\nHost: 127.0.0.1:8788\r\nAuthorization: Bearer abc\r\n\r\n";
        let parsed = parse_request(raw).expect("request");
        assert_eq!(parsed.method, "GET");
        assert_eq!(parsed.path(), "/api/stats");
        assert_eq!(parsed.header("host"), Some("127.0.0.1:8788"));
        assert_eq!(parsed.header("authorization"), Some("Bearer abc"));
        assert_eq!(parsed.query().get("days").map(String::as_str), Some("7"));
        assert_eq!(parsed.query().get("token").map(String::as_str), Some("abc"));
    }

    #[test]
    fn host_and_origin_checks_are_loopback_only() {
        assert!(host_allowed("127.0.0.1:8788", 8788));
        assert!(host_allowed("localhost:8788", 8788));
        assert!(host_allowed("[::1]:8788", 8788));
        assert!(!host_allowed("evil.example:8788", 8788));
        assert!(!host_allowed("127.0.0.1:9999", 8788));
        assert!(!host_allowed("", 8788));
        assert!(origin_allowed("http://127.0.0.1:8788", 8788));
        assert!(origin_allowed("http://localhost:8788", 8788));
        assert!(!origin_allowed("http://evil.example:8788", 8788));
        assert!(!origin_allowed("https://127.0.0.1:8788", 8788));
    }

    #[tokio::test]
    async fn routes_require_token_and_reject_bad_hosts() {
        let state = state();
        let port = 8788u16;
        let response = handle_request(
            &state,
            &request("/api/stats", &[("host", "127.0.0.1:8788")]),
            port,
        )
        .await;
        assert_eq!(response.status, 401);
        let response = handle_request(
            &state,
            &request(
                "/api/stats?days=7",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("authorization", "Bearer secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(response.status, 200);
        let payload: Value = serde_json::from_str(&response.body).expect("stats json");
        assert_eq!(payload["days"], 7);
        assert!(payload["total"].is_object());
        let response = handle_request(
            &state,
            &request(
                "/api/dashboard",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("x-dashboard-token", "secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(response.status, 200);
        let payload: Value = serde_json::from_str(&response.body).expect("dashboard json");
        assert!(payload["workspaces"].is_array());
        assert!(payload["sessions"].is_array());
        let response = handle_request(
            &state,
            &request("/api/tasks", &[("host", "127.0.0.1:8788")]),
            port,
        )
        .await;
        assert_eq!(response.status, 401);
        let response = handle_request(
            &state,
            &request(
                "/api/activity",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("cookie", "tipple_dashboard=secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(response.status, 200);
        let payload: Value = serde_json::from_str(&response.body).expect("activity json");
        assert!(payload["recent_sessions"].is_array());
        assert!(payload["spend_by_day"].is_array());
        let response = handle_request(
            &state,
            &request(
                "/api/dashboard",
                &[
                    ("host", "evil.example:8788"),
                    ("authorization", "Bearer secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(response.status, 403);
        let response = handle_request(
            &state,
            &request(
                "/api/dashboard",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("origin", "http://evil.example"),
                    ("authorization", "Bearer secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(response.status, 403);
        let post = HttpRequest::new(
            "POST",
            "/api/dashboard",
            &[
                ("host", "127.0.0.1:8788"),
                ("authorization", "Bearer secret-token"),
            ],
        );
        let response = handle_request(&state, &post, port).await;
        assert_eq!(response.status, 405);
        let response = handle_request(
            &state,
            &request("/healthz", &[("host", "127.0.0.1:8788")]),
            port,
        )
        .await;
        assert_eq!(response.status, 200);
        let response = handle_request(
            &state,
            &request(
                "/missing",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("authorization", "Bearer secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(response.status, 404);
        let response = handle_request(
            &state,
            &request(
                "/",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("authorization", "Bearer secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(response.status, 200);
        assert!(response.content_type.starts_with("text/html"));
        assert!(response
            .headers
            .iter()
            .any(|(name, value)| name == "Set-Cookie"
                && value.contains("tipple_dashboard=secret-token")));
        assert!(response.body.contains("Tipple dashboard"));
        let response = handle_request(
            &state,
            &request("/?token=secret-token", &[("host", "127.0.0.1:8788")]),
            port,
        )
        .await;
        assert_eq!(response.status, 200);
    }

    #[tokio::test]
    async fn stats_panel_follows_the_configured_window() {
        let state =
            DashboardServerState::new(PathBuf::from("."), "secret-token".to_string(), 90, 10, true);
        let port = 8788u16;
        let headers = [
            ("host", "127.0.0.1:8788"),
            ("authorization", "Bearer secret-token"),
        ];
        let response = handle_request(&state, &request("/api/stats", &headers), port).await;
        assert_eq!(response.status, 200);
        let payload: Value = serde_json::from_str(&response.body).expect("stats json");
        assert_eq!(
            payload["days"], 90,
            "the cost panel must use the window the server was started with"
        );
        let response = handle_request(&state, &request("/api/stats?days=7", &headers), port).await;
        let payload: Value = serde_json::from_str(&response.body).expect("stats json");
        assert_eq!(payload["days"], 7);
    }

    #[tokio::test]
    async fn health_panel_follows_the_configured_window() {
        let state =
            DashboardServerState::new(PathBuf::from("."), "secret-token".to_string(), 90, 10, true);
        let port = 8788u16;
        let headers = [
            ("host", "127.0.0.1:8788"),
            ("authorization", "Bearer secret-token"),
        ];
        let response = handle_request(&state, &request("/api/health", &headers), port).await;
        assert_eq!(response.status, 200);
        let payload: Value = serde_json::from_str(&response.body).expect("health json");
        assert_eq!(
            payload["window_days"], 90,
            "the health panel must use the window the server was started with"
        );
        let response = handle_request(&state, &request("/api/health?days=7", &headers), port).await;
        let payload: Value = serde_json::from_str(&response.body).expect("health json");
        assert_eq!(payload["window_days"], 7);
    }

    #[tokio::test]
    async fn swarm_queue_endpoint_reports_depth_and_item_state() {
        let dir =
            std::env::temp_dir().join(format!("tipple-dashboard-swarm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let previous = std::env::var("TIPPLE_SWARM_DIR").ok();
        std::env::set_var("TIPPLE_SWARM_DIR", &dir);
        let queue = tipple_swarm::MergeQueue::new(dir.clone());
        let first = queue
            .enqueue("swarm/one", Some("task-1"), Some("agent-3"))
            .unwrap();
        let second = queue.enqueue("swarm/two", None, Some("agent-4")).unwrap();
        queue.complete(&first.id).unwrap();
        let failed = queue.fail(&second.id, "merge conflict").unwrap();

        let state =
            DashboardServerState::new(PathBuf::from("."), "secret-token".to_string(), 30, 10, true);
        let port = 8788u16;
        let headers = [
            ("host", "127.0.0.1:8788"),
            ("authorization", "Bearer secret-token"),
        ];
        let response = handle_request(&state, &request("/api/swarm/queue", &headers), port).await;
        assert_eq!(response.status, 200);
        let payload: Value = serde_json::from_str(&response.body).expect("swarm queue json");
        assert_eq!(payload["total"], 2);
        assert_eq!(payload["depth"], 0);
        assert_eq!(payload["counts"]["merged"], 1);
        assert_eq!(payload["counts"]["failed"], 1);
        let items = payload["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], first.id);
        assert_eq!(items[0]["status"], "merged");
        assert_eq!(items[1]["id"], failed.id);
        assert_eq!(items[1]["error"], "merge conflict");
        assert_eq!(items[1]["branch"], "swarm/two");

        match previous {
            Some(value) => std::env::set_var("TIPPLE_SWARM_DIR", value),
            None => std::env::remove_var("TIPPLE_SWARM_DIR"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dashboard_page_is_self_contained_and_renders_sections() {
        assert!(PAGE.contains("Tipple dashboard"));
        assert!(PAGE.contains("/api/dashboard"));
        assert!(PAGE.contains("/api/stats"));
        assert!(PAGE.contains("/api/tasks"));
        assert!(PAGE.contains("/api/swarm/queue"));
        assert!(PAGE.contains("/api/activity"));
        assert!(PAGE.contains("Cost analytics"));
        assert!(PAGE.contains("Repo health"));
        assert!(PAGE.contains("Active tasks"));
        assert!(PAGE.contains("Recent activity"));
        assert!(PAGE.contains("Sessions"));
        assert!(PAGE.contains("id=\"spend-window\""));
        assert!(PAGE.contains("/api/stats?days="));
        assert!(!PAGE.contains("http://"));
        assert!(!PAGE.contains("https://"));
    }

    #[test]
    fn spend_bars_scale_against_the_shown_window() {
        let shown_at = PAGE
            .find("var shown = byDay.slice(-days);")
            .expect("the chart slices the selected window of days");
        let max_at = PAGE
            .find("if ((day.cost_usd || 0) > max) max = day.cost_usd;")
            .expect("the bar maximum comes from the rendered days");
        assert!(
            shown_at < max_at,
            "the bar maximum must be taken from the sliced days, not the whole window"
        );
        assert!(!PAGE.contains("byDay.forEach(function (day) { if ((day.cost_usd || 0) > max)"));
        assert!(PAGE.contains("id=\"spend-window\""));
    }

    fn workspace_state(members: &str, user: &str) -> (DashboardServerState, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tipple-dashboard-role-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("members.toml"), members).unwrap();
        let mut config = Config::default();
        config.workspace.path = Some(dir.display().to_string());
        config.workspace.user = Some(user.to_string());
        (state().with_config(config), dir)
    }

    #[tokio::test]
    async fn viewer_can_read_but_not_act_in_a_workspace() {
        let members = "[[members]]\nname = \"alice\"\nrole = \"owner\"\n[[members]]\nname = \"carol\"\nrole = \"viewer\"\n";
        let (server_state, dir) = workspace_state(members, "carol");
        let port = 8788u16;
        let response = handle_request(
            &server_state,
            &request(
                "/api/whoami",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("authorization", "Bearer secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(response.status, 200);
        let payload: Value = serde_json::from_str(&response.body).expect("whoami json");
        assert_eq!(payload["role"], "viewer");
        assert_eq!(payload["user"], "carol");
        assert_eq!(payload["can_act"], false);
        assert_eq!(payload["workspace"], dir.display().to_string());
        let read = handle_request(
            &server_state,
            &request(
                "/api/stats",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("authorization", "Bearer secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(read.status, 200);
        let post = HttpRequest::new(
            "POST",
            "/api/dashboard",
            &[
                ("host", "127.0.0.1:8788"),
                ("authorization", "Bearer secret-token"),
            ],
        );
        let response = handle_request(&server_state, &post, port).await;
        assert_eq!(response.status, 403);
        let payload: Value = serde_json::from_str(&response.body).expect("error json");
        let message = payload["error"].as_str().unwrap_or_default();
        assert!(
            message.contains("carol") && message.contains("requires editor"),
            "{message}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn editors_and_owners_can_act_but_unknown_actions_stay_405() {
        let members = "[[members]]\nname = \"alice\"\nrole = \"owner\"\n[[members]]\nname = \"ed\"\nrole = \"editor\"\n";
        let port = 8788u16;
        for user in ["ed", "alice"] {
            let (server_state, dir) = workspace_state(members, user);
            let whoami = handle_request(
                &server_state,
                &request(
                    "/api/whoami",
                    &[
                        ("host", "127.0.0.1:8788"),
                        ("authorization", "Bearer secret-token"),
                    ],
                ),
                port,
            )
            .await;
            assert_eq!(whoami.status, 200);
            let payload: Value = serde_json::from_str(&whoami.body).expect("whoami json");
            assert_eq!(
                payload["role"],
                if user == "alice" { "owner" } else { "editor" }
            );
            assert_eq!(payload["can_act"], true);
            let post = HttpRequest::new(
                "POST",
                "/api/dashboard",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("authorization", "Bearer secret-token"),
                ],
            );
            let response = handle_request(&server_state, &post, port).await;
            assert_eq!(
                response.status, 405,
                "editors and owners pass the role gate"
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn non_members_are_rejected_and_legacy_workspaces_stay_owner() {
        let members = "[[members]]\nname = \"alice\"\nrole = \"owner\"\n";
        let (server_state, dir) = workspace_state(members, "mallory");
        let port = 8788u16;
        let response = handle_request(
            &server_state,
            &request(
                "/api/stats",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("authorization", "Bearer secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(response.status, 403);
        let payload: Value = serde_json::from_str(&response.body).expect("error json");
        assert!(payload["error"]
            .as_str()
            .unwrap_or_default()
            .contains("not a member"));
        let _ = std::fs::remove_dir_all(&dir);

        let legacy = state();
        let whoami = handle_request(
            &legacy,
            &request(
                "/api/whoami",
                &[
                    ("host", "127.0.0.1:8788"),
                    ("authorization", "Bearer secret-token"),
                ],
            ),
            port,
        )
        .await;
        assert_eq!(whoami.status, 200);
        let payload: Value = serde_json::from_str(&whoami.body).expect("whoami json");
        assert_eq!(payload["role"], "owner");
        assert_eq!(payload["can_act"], true);
        assert!(payload["workspace"].is_null());
    }

    #[tokio::test]
    async fn report_action_writes_the_dashboard_html_for_editors_only() {
        let members = "[[members]]\nname = \"alice\"\nrole = \"owner\"\n[[members]]\nname = \"ed\"\nrole = \"editor\"\n[[members]]\nname = \"carol\"\nrole = \"viewer\"\n";
        let port = 8788u16;
        let post = HttpRequest::new(
            "POST",
            "/api/actions/report",
            &[
                ("host", "127.0.0.1:8788"),
                ("authorization", "Bearer secret-token"),
            ],
        );

        let (viewer_state, viewer_dir) = workspace_state(members, "carol");
        let response = handle_request(&viewer_state, &post, port).await;
        assert_eq!(response.status, 403);
        assert!(!viewer_dir.join("dashboard-report.html").exists());
        let _ = std::fs::remove_dir_all(&viewer_dir);

        let (editor_state, editor_dir) = workspace_state(members, "ed");
        let response = handle_request(&editor_state, &post, port).await;
        assert_eq!(response.status, 200, "{}", response.body);
        let payload: Value = serde_json::from_str(&response.body).expect("report json");
        let path = payload["path"].as_str().unwrap_or_default();
        assert_eq!(
            path,
            editor_dir
                .join("dashboard-report.html")
                .display()
                .to_string()
        );
        let written = std::fs::read_to_string(path).unwrap();
        assert!(written.contains("<!doctype html>"));
        assert!(written.contains("Recent sessions"));
        assert!(payload["bytes"].as_u64().unwrap_or(0) > 0);
        let _ = std::fs::remove_dir_all(&editor_dir);

        let (owner_state, owner_dir) = workspace_state(members, "alice");
        let response = handle_request(&owner_state, &post, port).await;
        assert_eq!(response.status, 200, "{}", response.body);
        let _ = std::fs::remove_dir_all(&owner_dir);
    }

    #[tokio::test]
    async fn serves_http_requests_over_loopback() {
        let state = state();
        state.url(8788);
        let port = 18788u16;
        let (addr, task) = bind_dashboard(port, state).await.expect("bind");
        assert_eq!(addr.ip().to_string(), "127.0.0.1");
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        let request =
            format!("GET /?token=secret-token HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        stream.write_all(request.as_bytes()).await.expect("write");
        let mut response = Vec::new();
        stream.read_to_end(&mut response).await.expect("read");
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 200 OK"), "{text}");
        assert!(text.contains("Tipple dashboard"));
        assert!(text.contains("Set-Cookie: tipple_dashboard=secret-token"));
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        let request = format!("GET /api/stats HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        stream.write_all(request.as_bytes()).await.expect("write");
        let mut unauthorized = Vec::new();
        stream.read_to_end(&mut unauthorized).await.expect("read");
        assert!(String::from_utf8_lossy(&unauthorized).starts_with("HTTP/1.1 401"));
        task.abort();
    }

    #[test]
    fn websocket_accept_matches_the_rfc_example() {
        assert_eq!(
            websocket_accept("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[tokio::test]
    async fn ws_tasks_requires_a_token_and_streams_the_task_snapshot() {
        let state = state();
        let port = 18789u16;
        let (addr, task) = bind_dashboard(port, state).await.expect("bind");
        let handshake = format!(
            "GET /ws/tasks HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        let mut refused = TcpStream::connect(addr).await.expect("connect");
        refused
            .write_all(handshake.as_bytes())
            .await
            .expect("write");
        let mut response = Vec::new();
        refused.read_to_end(&mut response).await.expect("read");
        assert!(String::from_utf8_lossy(&response).starts_with("HTTP/1.1 401"));

        let handshake = format!(
            "GET /ws/tasks HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nCookie: tipple_dashboard=secret-token\r\n\r\n"
        );
        let mut stream = TcpStream::connect(addr).await.expect("connect");
        stream.write_all(handshake.as_bytes()).await.expect("write");
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            let mut byte = [0u8; 1];
            stream.read_exact(&mut byte).await.expect("handshake");
            head.push(byte[0]);
        }
        let head = String::from_utf8_lossy(&head);
        assert!(head.starts_with("HTTP/1.1 101"), "{head}");
        assert!(
            head.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
            "{head}"
        );
        let mut frame_head = [0u8; 2];
        stream
            .read_exact(&mut frame_head)
            .await
            .expect("frame head");
        assert_eq!(frame_head[0], 0x81);
        let mut length = (frame_head[1] & 0x7f) as usize;
        if length == 126 {
            let mut extended = [0u8; 2];
            stream
                .read_exact(&mut extended)
                .await
                .expect("frame length");
            length = u16::from_be_bytes(extended) as usize;
        }
        let mut payload = vec![0u8; length];
        stream
            .read_exact(&mut payload)
            .await
            .expect("frame payload");
        let snapshot: Value = serde_json::from_slice(&payload).expect("tasks snapshot");
        assert!(snapshot["tasks"].is_array(), "{snapshot}");
        assert!(snapshot["live_sessions"].is_array(), "{snapshot}");
        task.abort();
    }
}
