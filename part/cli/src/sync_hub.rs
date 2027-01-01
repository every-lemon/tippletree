use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub path: String,
    pub content: String,
    pub version: u64,
    pub updated_at: u64,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictEntry {
    pub path: String,
    pub at: u64,
    pub base_version: u64,
    pub hub_version: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    pub name: String,
    #[serde(default)]
    pub records: BTreeMap<String, Record>,
    #[serde(default)]
    pub conflicts: Vec<ConflictEntry>,
}

pub const MAX_CONFLICT_ENTRIES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PutOutcome {
    Stored(Record),
    Conflict(Record),
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn hash_text(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

pub const MAX_WORKSPACE_NAME_CHARS: usize = 64;

fn restrict_file(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

fn restrict_dir(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_WORKSPACE_NAME_CHARS
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
}

pub struct HubStore {
    root: PathBuf,
    lock: Mutex<()>,
}

impl HubStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            lock: Mutex::new(()),
        }
    }

    fn workspace_path(&self, workspace: &str) -> Result<PathBuf, String> {
        if !valid_name(workspace) {
            return Err(format!("invalid workspace name: {workspace}"));
        }
        Ok(self.root.join(format!("{workspace}.json")))
    }

    fn load(&self, workspace: &str) -> Result<Workspace, String> {
        let path = self.workspace_path(workspace)?;
        match fs::read_to_string(&path) {
            Ok(text) => {
                serde_json::from_str(&text).map_err(|err| format!("{}: {err}", path.display()))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Workspace {
                name: workspace.to_string(),
                records: BTreeMap::new(),
                conflicts: Vec::new(),
            }),
            Err(err) => Err(format!("{}: {err}", path.display())),
        }
    }

    fn save(&self, workspace: &Workspace) -> Result<(), String> {
        let path = self.workspace_path(&workspace.name)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
            restrict_dir(parent);
        }
        let text = serde_json::to_string_pretty(workspace).map_err(|err| err.to_string())?;
        let counter = TMP_COUNTER.fetch_add(1, Ordering::SeqCst);
        let tmp = self.root.join(format!(
            ".{}.{}.{}.tmp",
            workspace.name,
            std::process::id(),
            counter
        ));
        fs::write(&tmp, text).map_err(|err| format!("{}: {err}", tmp.display()))?;
        restrict_file(&tmp);
        let renamed = fs::rename(&tmp, &path);
        if renamed.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        renamed.map_err(|err| format!("{}: {err}", path.display()))
    }

    pub fn records(&self, workspace: &str) -> Result<Vec<Record>, String> {
        let _guard = self.lock.lock().unwrap_or_else(|err| err.into_inner());
        Ok(self.load(workspace)?.records.into_values().collect())
    }

    pub fn conflicts(&self, workspace: &str) -> Result<Vec<ConflictEntry>, String> {
        let _guard = self.lock.lock().unwrap_or_else(|err| err.into_inner());
        Ok(self.load(workspace)?.conflicts)
    }

    pub fn put(
        &self,
        workspace: &str,
        path: &str,
        content: &str,
        base_version: Option<u64>,
        updated_at: u64,
    ) -> Result<PutOutcome, String> {
        if path.trim().is_empty() {
            return Err("record path is empty".to_string());
        }
        let _guard = self.lock.lock().unwrap_or_else(|err| err.into_inner());
        let mut workspace_data = self.load(workspace)?;
        let current = workspace_data.records.get(path).cloned();
        let current_version = current.as_ref().map(|record| record.version).unwrap_or(0);
        if base_version.unwrap_or(0) != current_version {
            let conflict = current.unwrap_or_else(|| Record {
                path: path.to_string(),
                content: String::new(),
                version: 0,
                updated_at: 0,
                hash: String::new(),
            });
            workspace_data.conflicts.push(ConflictEntry {
                path: path.to_string(),
                at: updated_at,
                base_version: base_version.unwrap_or(0),
                hub_version: current_version,
            });
            if workspace_data.conflicts.len() > MAX_CONFLICT_ENTRIES {
                let excess = workspace_data.conflicts.len() - MAX_CONFLICT_ENTRIES;
                workspace_data.conflicts.drain(0..excess);
            }
            self.save(&workspace_data)?;
            return Ok(PutOutcome::Conflict(conflict));
        }
        let record = Record {
            path: path.to_string(),
            content: content.to_string(),
            version: current_version + 1,
            updated_at,
            hash: hash_text(content),
        };
        workspace_data
            .records
            .insert(path.to_string(), record.clone());
        self.save(&workspace_data)?;
        Ok(PutOutcome::Stored(record))
    }
}

const MAX_REQUEST_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_CLIENT_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const HUB_IO_TIMEOUT: Duration = Duration::from_secs(30);

enum ReadError {
    TooLarge,
    Other(String),
}

pub struct HubRequest {
    pub method: String,
    pub path: String,
    pub query: BTreeMap<String, String>,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

pub async fn serve(port: u16, token: String, storage: PathBuf) -> Result<(), String> {
    let listener = TcpListener::bind(("127.0.0.1", port))
        .await
        .map_err(|err| format!("cannot bind port {port}: {err}"))?;
    serve_on(listener, token, storage).await
}

pub async fn serve_on(
    listener: TcpListener,
    token: String,
    storage: PathBuf,
) -> Result<(), String> {
    let address = listener
        .local_addr()
        .map(|addr| addr.to_string())
        .unwrap_or_else(|_| "unknown port".to_string());
    eprintln!(
        "tipple sync hub listening on http://{address}, storage {}",
        storage.display()
    );
    let store = Arc::new(HubStore::new(storage));
    let token = Arc::new(token);
    loop {
        let (stream, _peer) = match listener.accept().await {
            Ok(pair) => pair,
            Err(err) => return Err(err.to_string()),
        };
        let store = store.clone();
        let token = token.clone();
        tokio::spawn(async move {
            let _ = handle_connection(stream, store, token).await;
        });
    }
}

async fn handle_connection(
    mut stream: TcpStream,
    store: Arc<HubStore>,
    token: Arc<String>,
) -> Result<(), String> {
    let request = match read_request(&mut stream).await {
        Ok(request) => request,
        Err(ReadError::TooLarge) => {
            write_response(&mut stream, 413, r#"{"error":"request body too large"}"#).await?;
            return Ok(());
        }
        Err(ReadError::Other(err)) => return Err(err),
    };
    let (status, body) = respond(&request, &store, &token);
    write_response(&mut stream, status, &body).await
}

async fn read_request(stream: &mut TcpStream) -> Result<HubRequest, ReadError> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|err| ReadError::Other(err.to_string()))?;
        if read == 0 {
            return Err(ReadError::Other("connection closed".to_string()));
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = find_subsequence(&buffer, b"\r\n\r\n") {
            break position;
        }
        if buffer.len() > 65_536 {
            return Err(ReadError::Other("request headers too large".to_string()));
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();
    let (path, query) = split_target(&target);
    let mut headers = BTreeMap::new();
    for line in lines {
        if let Some((key, value)) = line.split_once(':') {
            headers.insert(key.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let mut body = buffer[header_end + 4..].to_vec();
    let length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    if length > MAX_REQUEST_BODY_BYTES {
        return Err(ReadError::TooLarge);
    }
    while body.len() < length {
        let read = stream
            .read(&mut chunk)
            .await
            .map_err(|err| ReadError::Other(err.to_string()))?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    Ok(HubRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    (0..=haystack.len() - needle.len())
        .find(|&index| &haystack[index..index + needle.len()] == needle)
}

fn split_target(target: &str) -> (String, BTreeMap<String, String>) {
    let mut query = BTreeMap::new();
    let (path, raw) = match target.split_once('?') {
        Some((path, raw)) => (path.to_string(), raw),
        None => (target.to_string(), ""),
    };
    for pair in raw.split('&') {
        if let Some((key, value)) = pair.split_once('=') {
            query.insert(key.to_string(), decode_component(value));
        }
    }
    (path, query)
}

fn decode_component(value: &str) -> String {
    value.replace("%20", " ").replace('+', " ")
}

fn token_matches(provided: &str, expected: &str) -> bool {
    let left = provided.as_bytes();
    let right = expected.as_bytes();
    let mut diff = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        let left_byte = left.get(index).copied().unwrap_or(0);
        let right_byte = right.get(index).copied().unwrap_or(0);
        diff |= usize::from(left_byte ^ right_byte);
    }
    diff == 0
}

fn respond(request: &HubRequest, store: &HubStore, token: &str) -> (u16, String) {
    let expected = format!("Bearer {token}");
    let authorized = request
        .headers
        .get("authorization")
        .map(|value| token_matches(value, &expected))
        .unwrap_or(false);
    if !authorized {
        return (401, r#"{"status":"unauthorized"}"#.to_string());
    }
    if request.method == "GET" && request.path == "/v1/health" {
        return (
            200,
            r#"{"status":"ok","service":"tippletree-sync"}"#.to_string(),
        );
    }
    let workspace = request
        .query
        .get("workspace")
        .cloned()
        .unwrap_or_else(|| "default".to_string());
    if request.method == "GET" && request.path == "/v1/records" {
        return match store.records(&workspace) {
            Ok(records) => (
                200,
                serde_json::json!({ "workspace": workspace, "records": records }).to_string(),
            ),
            Err(err) => (400, serde_json::json!({ "error": err }).to_string()),
        };
    }
    if request.method == "GET" && request.path == "/v1/conflicts" {
        return match store.conflicts(&workspace) {
            Ok(conflicts) => (
                200,
                serde_json::json!({ "workspace": workspace, "conflicts": conflicts }).to_string(),
            ),
            Err(err) => (400, serde_json::json!({ "error": err }).to_string()),
        };
    }
    if request.method == "PUT" && request.path == "/v1/records" {
        let payload: serde_json::Value = match serde_json::from_slice(&request.body) {
            Ok(value) => value,
            Err(err) => {
                return (
                    400,
                    serde_json::json!({ "error": err.to_string() }).to_string(),
                )
            }
        };
        let path = payload
            .get("path")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_string();
        let content = payload
            .get("content")
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_string();
        let base_version = payload.get("base_version").and_then(|value| value.as_u64());
        let updated_at = payload
            .get("updated_at")
            .and_then(|value| value.as_u64())
            .unwrap_or_else(now_millis);
        return match store.put(&workspace, &path, &content, base_version, updated_at) {
            Ok(PutOutcome::Stored(record)) => (
                200,
                serde_json::json!({ "status": "stored", "record": record }).to_string(),
            ),
            Ok(PutOutcome::Conflict(record)) => (
                409,
                serde_json::json!({ "status": "conflict", "record": record }).to_string(),
            ),
            Err(err) => (400, serde_json::json!({ "error": err }).to_string()),
        };
    }
    (404, r#"{"error":"not found"}"#.to_string())
}

async fn write_response(stream: &mut TcpStream, status: u16, body: &str) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        _ => "OK",
    };
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .await
        .map_err(|err| err.to_string())?;
    stream.flush().await.map_err(|err| err.to_string())
}

#[derive(Debug, Clone)]
pub struct HubClient {
    host: String,
    port: u16,
    prefix: String,
    token: String,
    workspace: String,
    timeout: Duration,
}

impl HubClient {
    pub fn new(url: &str, token: &str, workspace: &str) -> Result<Self, String> {
        let trimmed = url.trim().trim_end_matches('/');
        let rest = trimmed
            .strip_prefix("http://")
            .ok_or_else(|| format!("unsupported hub url (expected http://host:port): {url}"))?;
        let (host_port, prefix) = match rest.split_once('/') {
            Some((host_port, path)) => (host_port, format!("/{}", path.trim_end_matches('/'))),
            None => (rest, String::new()),
        };
        let (host, port) = match host_port.rsplit_once(':') {
            Some((host, port)) => (
                host.to_string(),
                port.parse::<u16>()
                    .map_err(|_| format!("invalid hub port: {port}"))?,
            ),
            None => (host_port.to_string(), 80),
        };
        if host.is_empty() {
            return Err(format!("invalid hub url: {url}"));
        }
        Ok(Self {
            host,
            port,
            prefix,
            token: token.to_string(),
            workspace: workspace.to_string(),
            timeout: HUB_IO_TIMEOUT,
        })
    }

    pub async fn records(&self) -> Result<Vec<Record>, String> {
        let (status, body) = self
            .request(
                "GET",
                &format!("/v1/records?workspace={}", self.workspace),
                None,
            )
            .await?;
        if status != 200 {
            return Err(format!("hub returned {status}: {body}"));
        }
        let value: serde_json::Value =
            serde_json::from_str(&body).map_err(|err| err.to_string())?;
        let records: Vec<Record> = value
            .get("records")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|err| err.to_string())?
            .unwrap_or_default();
        Ok(records)
    }

    pub async fn conflicts(&self) -> Result<Vec<ConflictEntry>, String> {
        let (status, body) = self
            .request(
                "GET",
                &format!("/v1/conflicts?workspace={}", self.workspace),
                None,
            )
            .await?;
        if status != 200 {
            return Err(format!("hub returned {status}: {body}"));
        }
        let value: serde_json::Value =
            serde_json::from_str(&body).map_err(|err| err.to_string())?;
        let conflicts: Vec<ConflictEntry> = value
            .get("conflicts")
            .cloned()
            .map(serde_json::from_value)
            .transpose()
            .map_err(|err| err.to_string())?
            .unwrap_or_default();
        Ok(conflicts)
    }

    pub async fn put(
        &self,
        path: &str,
        content: &str,
        base_version: Option<u64>,
    ) -> Result<PutOutcome, String> {
        let payload = serde_json::json!({
            "path": path,
            "content": content,
            "base_version": base_version,
            "updated_at": now_millis(),
        });
        let (status, body) = self
            .request(
                "PUT",
                &format!("/v1/records?workspace={}", self.workspace),
                Some(payload.to_string()),
            )
            .await?;
        let value: serde_json::Value =
            serde_json::from_str(&body).map_err(|err| format!("hub returned {status}: {err}"))?;
        match status {
            200 | 409 => {
                let record: Record = value
                    .get("record")
                    .cloned()
                    .ok_or_else(|| "hub response is missing the record".to_string())
                    .and_then(|value| {
                        serde_json::from_value(value).map_err(|err| err.to_string())
                    })?;
                if status == 409 {
                    Ok(PutOutcome::Conflict(record))
                } else {
                    Ok(PutOutcome::Stored(record))
                }
            }
            _ => Err(format!("hub returned {status}: {body}")),
        }
    }

    async fn request(
        &self,
        method: &str,
        path: &str,
        body: Option<String>,
    ) -> Result<(u16, String), String> {
        let deadline = tokio::time::Instant::now() + self.timeout;
        let mut stream = match tokio::time::timeout(
            self.timeout,
            TcpStream::connect((self.host.as_str(), self.port)),
        )
        .await
        {
            Ok(Ok(stream)) => stream,
            Ok(Err(err)) => {
                return Err(format!(
                    "cannot reach hub {}:{}: {err}",
                    self.host, self.port
                ))
            }
            Err(_) => {
                return Err(format!(
                    "timed out reaching hub {}:{}",
                    self.host, self.port
                ))
            }
        };
        let payload = body.unwrap_or_default();
        let request = format!(
            "{method} {}{path} HTTP/1.1\r\nHost: {}:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            self.prefix,
            self.host,
            self.port,
            self.token,
            payload.len()
        );
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(format!("hub {}:{} request timed out", self.host, self.port));
        }
        match tokio::time::timeout(remaining, stream.write_all(request.as_bytes())).await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(err.to_string()),
            Err(_) => return Err(format!("hub {}:{} request timed out", self.host, self.port)),
        }
        let mut response = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "hub {}:{} response timed out",
                    self.host, self.port
                ));
            }
            match tokio::time::timeout(remaining, stream.read(&mut chunk)).await {
                Ok(Ok(0)) => break,
                Ok(Ok(read)) => {
                    if response.len() + read > MAX_CLIENT_RESPONSE_BYTES {
                        return Err(format!(
                            "hub response exceeded {MAX_CLIENT_RESPONSE_BYTES} bytes"
                        ));
                    }
                    response.extend_from_slice(&chunk[..read]);
                }
                Ok(Err(err)) => return Err(err.to_string()),
                Err(_) => {
                    return Err(format!(
                        "hub {}:{} response timed out",
                        self.host, self.port
                    ))
                }
            }
        }
        let text = String::from_utf8_lossy(&response).into_owned();
        let (head, body) = text
            .split_once("\r\n\r\n")
            .ok_or_else(|| "malformed hub response".to_string())?;
        let status = head
            .split_whitespace()
            .nth(1)
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or(0);
        Ok((status, body.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("tipple-hub-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn store_bumps_versions_and_detects_conflicts() {
        let root = temp_root("store");
        let store = HubStore::new(root.join("hub"));
        let stored = store
            .put("team", "settings/memory.md", "- a", None, 100)
            .unwrap();
        let version = match stored {
            PutOutcome::Stored(record) => {
                assert_eq!(record.version, 1);
                record.version
            }
            PutOutcome::Conflict(_) => panic!("unexpected conflict"),
        };
        let second = store
            .put("team", "settings/memory.md", "- b", Some(version), 200)
            .unwrap();
        match second {
            PutOutcome::Stored(record) => {
                assert_eq!(record.version, 2);
                assert_eq!(record.content, "- b");
            }
            PutOutcome::Conflict(_) => panic!("unexpected conflict"),
        }
        let stale = store
            .put("team", "settings/memory.md", "- c", Some(version), 300)
            .unwrap();
        match stale {
            PutOutcome::Conflict(record) => {
                assert_eq!(record.version, 2);
                assert_eq!(record.content, "- b");
            }
            PutOutcome::Stored(_) => panic!("expected conflict"),
        }
        let reloaded = HubStore::new(root.join("hub")).records("team").unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].content, "- b");
    }

    #[test]
    fn conflicts_are_recorded_in_the_hub_history() {
        let root = temp_root("history");
        let store = HubStore::new(root.join("hub"));
        store
            .put("team", "settings/memory.md", "- a", None, 100)
            .unwrap();
        store
            .put("team", "settings/memory.md", "- b", Some(1), 200)
            .unwrap();
        store
            .put("team", "settings/memory.md", "- stale", Some(1), 300)
            .unwrap();
        let history = store.conflicts("team").unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].path, "settings/memory.md");
        assert_eq!(history[0].base_version, 1);
        assert_eq!(history[0].hub_version, 2);
        assert_eq!(history[0].at, 300);
    }

    #[test]
    fn rejects_invalid_workspace_names() {
        let store = HubStore::new(temp_root("names"));
        assert!(store.records("../escape").is_err());
        assert!(store.records("").is_err());
        assert!(store.records("a/b").is_err());
        assert!(store.records("..").is_err());
        let longest = "a".repeat(MAX_WORKSPACE_NAME_CHARS);
        assert!(store.records(&longest).is_ok());
        let too_long = "a".repeat(MAX_WORKSPACE_NAME_CHARS + 1);
        assert!(store.records(&too_long).is_err());
    }

    #[test]
    fn concurrent_writers_never_both_win() {
        let root = temp_root("concurrent");
        let store = Arc::new(HubStore::new(root.join("hub")));
        let first = store.clone();
        let second = store.clone();
        let handle = std::thread::spawn(move || {
            first
                .put("team", "settings/memory.md", "- from thread", None, 100)
                .unwrap()
        });
        let other = second
            .put("team", "settings/memory.md", "- from main", None, 100)
            .unwrap();
        let spawned = handle.join().unwrap();
        let outcomes = [other, spawned];
        let stored = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, PutOutcome::Stored(_)))
            .count();
        let conflicted = outcomes
            .iter()
            .filter(|outcome| matches!(outcome, PutOutcome::Conflict(_)))
            .count();
        assert_eq!(stored, 1);
        assert_eq!(conflicted, 1);
        assert_eq!(store.records("team").unwrap()[0].version, 1);
    }

    #[test]
    fn records_survive_a_store_restart() {
        let root = temp_root("restart");
        let hub = root.join("hub");
        HubStore::new(&hub)
            .put("team", "sessions/abc.jsonl", "{}\n", None, 10)
            .unwrap();
        let reloaded = HubStore::new(&hub).records("team").unwrap();
        assert_eq!(reloaded.len(), 1);
        assert_eq!(reloaded[0].path, "sessions/abc.jsonl");
        assert_eq!(reloaded[0].content, "{}\n");
        assert_eq!(reloaded[0].version, 1);
    }

    #[cfg(unix)]
    #[test]
    fn stored_workspaces_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let root = temp_root("perms");
        let hub = root.join("hub");
        let store = HubStore::new(&hub);
        store
            .put("team", "settings/memory.md", "- a", None, 10)
            .unwrap();
        let mode = fs::metadata(hub.join("team.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(&hub).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
    }

    #[tokio::test]
    async fn round_trip_two_clients_against_a_live_hub() {
        let root = temp_root("live");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let token = "secret-token".to_string();
        let storage = root.join("hub");
        tokio::spawn(async move {
            let _ = serve_on(listener, token, storage).await;
        });
        let url = format!("http://127.0.0.1:{port}");
        let client_a = HubClient::new(&url, "secret-token", "team").unwrap();
        let client_b = HubClient::new(&url, "secret-token", "team").unwrap();

        let mut reachable = false;
        for _ in 0..100 {
            if client_a.records().await.is_ok() {
                reachable = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            reachable,
            "hub never answered on 127.0.0.1:{port} after 100 attempts"
        );

        match client_a
            .put("settings/memory.md", "- from a", None)
            .await
            .unwrap()
        {
            PutOutcome::Stored(record) => assert_eq!(record.version, 1),
            PutOutcome::Conflict(_) => panic!("unexpected conflict"),
        }
        let from_b = client_b.records().await.unwrap();
        assert_eq!(from_b.len(), 1);
        assert_eq!(from_b[0].content, "- from a");

        client_b
            .put("settings/memory.md", "- from b", Some(1))
            .await
            .unwrap();
        let from_a = client_a.records().await.unwrap();
        assert_eq!(from_a[0].content, "- from b");
        assert_eq!(from_a[0].version, 2);
    }

    #[tokio::test]
    async fn serve_reports_bind_failure_instead_of_claiming_to_listen() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let root = temp_root("bind-failure");
        let error = serve(port, "tok".to_string(), root.join("hub"))
            .await
            .unwrap_err();
        assert!(error.contains("cannot bind port"), "{error}");
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn client_rejects_endless_hub_responses() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                let chunk = vec![b'a'; 8192];
                while stream.write_all(&chunk).await.is_ok() {}
            }
        });
        let client = HubClient::new(&format!("http://127.0.0.1:{port}"), "tok", "team").unwrap();
        let error = client.records().await.unwrap_err();
        assert!(error.contains("exceeded"), "{error}");
    }

    #[tokio::test]
    async fn client_times_out_on_a_stalled_hub() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            if let Ok((mut stream, _)) = listener.accept().await {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                tokio::time::sleep(Duration::from_secs(3)).await;
                let _ = stream.shutdown().await;
            }
        });
        let mut client =
            HubClient::new(&format!("http://127.0.0.1:{port}"), "tok", "team").unwrap();
        client.timeout = Duration::from_millis(200);
        let error = client.records().await.unwrap_err();
        assert!(error.contains("timed out"), "{error}");
    }

    #[tokio::test]
    async fn hub_rejects_oversized_request_bodies() {
        let root = temp_root("body-limit");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let storage = root.join("hub");
        tokio::spawn(async move {
            let _ = serve_on(listener, "tok".to_string(), storage).await;
        });
        let request = format!(
            "PUT /v1/records?workspace=team HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer tok\r\nContent-Length: {}\r\n\r\n",
            MAX_REQUEST_BODY_BYTES + 1
        );
        let mut response = Vec::new();
        for attempt in 0..50 {
            match TcpStream::connect(("127.0.0.1", port)).await {
                Ok(mut stream) => {
                    stream.write_all(request.as_bytes()).await.unwrap();
                    stream.read_to_end(&mut response).await.unwrap();
                    break;
                }
                Err(_) => {
                    assert!(attempt < 49, "hub did not start");
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            }
        }
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 413"), "{text}");
    }

    #[tokio::test]
    async fn hub_rejects_wrong_tokens() {
        let root = temp_root("auth");
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let storage = root.join("hub");
        tokio::spawn(async move {
            let _ = serve_on(listener, "right".to_string(), storage).await;
        });
        let url = format!("http://127.0.0.1:{port}");
        let wrong = HubClient::new(&url, "wrong", "team").unwrap();
        let mut failure = String::new();
        for _ in 0..50 {
            match wrong.records().await {
                Ok(_) => {
                    failure = "authorized with a wrong token".to_string();
                    break;
                }
                Err(err) if err.contains("401") => {
                    failure.clear();
                    break;
                }
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
            }
        }
        assert!(failure.is_empty(), "{failure}");
    }

    fn route_request(method: &str, path: &str, token: Option<&str>) -> HubRequest {
        let mut headers = BTreeMap::new();
        if let Some(token) = token {
            headers.insert("authorization".to_string(), format!("Bearer {token}"));
        }
        HubRequest {
            method: method.to_string(),
            path: path.to_string(),
            query: BTreeMap::new(),
            headers,
            body: Vec::new(),
        }
    }

    #[test]
    fn record_listing_route_returns_the_workspace_records() {
        let store = HubStore::new(temp_root("route-records").join("hub"));
        let mut put = route_request("PUT", "/v1/records", Some("right"));
        put.body = br#"{"path":"settings/memory.md","content":"- a","updated_at":100}"#.to_vec();
        let (status, body) = respond(&put, &store, "right");
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"status\":\"stored\""), "{body}");

        let mut list = route_request("GET", "/v1/records", Some("right"));
        list.query
            .insert("workspace".to_string(), "team".to_string());
        let mut put_team = route_request("PUT", "/v1/records", Some("right"));
        put_team
            .query
            .insert("workspace".to_string(), "team".to_string());
        put_team.body =
            br#"{"path":"settings/memory.md","content":"- team","updated_at":200}"#.to_vec();
        assert_eq!(respond(&put_team, &store, "right").0, 200);

        let (status, body) = respond(&list, &store, "right");
        assert_eq!(status, 200, "{body}");
        let payload: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(payload["workspace"], "team");
        assert_eq!(payload["records"].as_array().unwrap().len(), 1);
        assert_eq!(payload["records"][0]["path"], "settings/memory.md");
        assert_eq!(payload["records"][0]["content"], "- team");
        assert_eq!(payload["records"][0]["version"], 1);

        let (status, body) = respond(
            &route_request("GET", "/v1/records", Some("right")),
            &store,
            "right",
        );
        assert_eq!(status, 200, "{body}");
        let payload: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(payload["workspace"], "default");
        assert_eq!(payload["records"][0]["content"], "- a");
    }

    #[test]
    fn conflict_listing_route_returns_the_lost_updates() {
        let store = HubStore::new(temp_root("route-conflicts").join("hub"));
        store
            .put("default", "settings/memory.md", "- a", None, 100)
            .unwrap();
        store
            .put("default", "settings/memory.md", "- b", Some(1), 200)
            .unwrap();
        let mut stale = route_request("PUT", "/v1/records", Some("right"));
        stale.body =
            br#"{"path":"settings/memory.md","content":"- c","base_version":1,"updated_at":300}"#
                .to_vec();
        let (status, body) = respond(&stale, &store, "right");
        assert_eq!(status, 409, "{body}");
        assert!(body.contains("\"status\":\"conflict\""), "{body}");

        let (status, body) = respond(
            &route_request("GET", "/v1/conflicts", Some("right")),
            &store,
            "right",
        );
        assert_eq!(status, 200, "{body}");
        let payload: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(payload["workspace"], "default");
        assert_eq!(payload["conflicts"][0]["path"], "settings/memory.md");
        assert_eq!(payload["conflicts"][0]["base_version"], 1);
        assert_eq!(payload["conflicts"][0]["hub_version"], 2);
    }

    #[test]
    fn routes_reject_missing_and_wrong_tokens() {
        let store = HubStore::new(temp_root("route-auth").join("hub"));
        for (method, path) in [
            ("GET", "/v1/health"),
            ("GET", "/v1/records"),
            ("GET", "/v1/conflicts"),
            ("PUT", "/v1/records"),
        ] {
            let (status, body) = respond(&route_request(method, path, None), &store, "right");
            assert_eq!(status, 401, "{method} {path}: {body}");
            assert!(body.contains("unauthorized"), "{body}");
            let (status, body) =
                respond(&route_request(method, path, Some("wrong")), &store, "right");
            assert_eq!(status, 401, "{method} {path}: {body}");
            let (status, body) =
                respond(&route_request(method, path, Some("righ")), &store, "right");
            assert_eq!(status, 401, "{method} {path}: {body}");
        }
    }

    #[test]
    fn put_route_rejects_malformed_bodies() {
        let store = HubStore::new(temp_root("route-body").join("hub"));
        let mut broken = route_request("PUT", "/v1/records", Some("right"));
        broken.body = b"{not json".to_vec();
        let (status, body) = respond(&broken, &store, "right");
        assert_eq!(status, 400, "{body}");
        assert!(body.contains("\"error\""), "{body}");

        let mut pathless = route_request("PUT", "/v1/records", Some("right"));
        pathless.body = br#"{"content":"- a"}"#.to_vec();
        let (status, body) = respond(&pathless, &store, "right");
        assert_eq!(status, 400, "{body}");
        assert!(body.contains("record path is empty"), "{body}");
        assert!(store.records("default").unwrap().is_empty());
    }

    #[test]
    fn routes_reject_bad_workspace_names_and_unknown_paths() {
        let store = HubStore::new(temp_root("route-paths").join("hub"));
        let mut escape = route_request("GET", "/v1/records", Some("right"));
        escape
            .query
            .insert("workspace".to_string(), "../escape".to_string());
        let (status, body) = respond(&escape, &store, "right");
        assert_eq!(status, 400, "{body}");

        let (status, body) = respond(
            &route_request("GET", "/v1/unknown", Some("right")),
            &store,
            "right",
        );
        assert_eq!(status, 404, "{body}");
    }

    #[test]
    fn token_matches_only_an_exact_bearer_header() {
        assert!(token_matches("Bearer right", "Bearer right"));
        assert!(!token_matches("Bearer wrong", "Bearer right"));
        assert!(!token_matches("Bearer righ", "Bearer right"));
        assert!(!token_matches("Bearer rightt", "Bearer right"));
        assert!(!token_matches("", "Bearer right"));
        assert!(!token_matches("bearer right", "Bearer right"));
    }
}
