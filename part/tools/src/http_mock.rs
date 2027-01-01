use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const DEFAULT_STATUS: u16 = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MockRoute {
    pub method: String,
    pub path: String,
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

impl Default for MockRoute {
    fn default() -> Self {
        Self {
            method: "GET".to_string(),
            path: "/".to_string(),
            status: DEFAULT_STATUS,
            headers: BTreeMap::new(),
            body: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MockRouteTable {
    pub route: Vec<MockRoute>,
}

pub fn validate_routes(routes: &[MockRoute]) -> Result<(), String> {
    for route in routes {
        let path = route.path.trim();
        if path.is_empty() {
            return Err("mock route has an empty path".to_string());
        }
        if !path.starts_with('/') {
            return Err(format!("mock route path `{path}` must start with `/`"));
        }
        if path.contains('?') {
            return Err(format!(
                "mock route path `{path}` must not contain a query string (queries are ignored when matching)"
            ));
        }
        if let Err(err) = glob::Pattern::new(path) {
            return Err(format!(
                "mock route path `{path}` is not a valid pattern: {err}"
            ));
        }
    }
    Ok(())
}

impl MockRouteTable {
    pub fn parse(text: &str) -> Result<Vec<MockRoute>, String> {
        let table: MockRouteTable =
            toml::from_str(text).map_err(|err| format!("invalid mock route file: {err}"))?;
        if table.route.is_empty() {
            return Err("mock route file has no [[route]] entries".to_string());
        }
        validate_routes(&table.route)?;
        Ok(table.route)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MockRequestRecord {
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

pub struct MockServer {
    addr: SocketAddr,
    base_url: String,
    shutdown: Arc<AtomicBool>,
    records: Arc<Mutex<Vec<MockRequestRecord>>>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    pub fn start(routes: Vec<MockRoute>) -> Result<Self, String> {
        Self::start_on("127.0.0.1:0", routes)
    }

    pub fn start_on(addr: &str, routes: Vec<MockRoute>) -> Result<Self, String> {
        validate_routes(&routes)?;
        let listener = TcpListener::bind(addr)
            .map_err(|err| format!("cannot bind mock server on {addr}: {err}"))?;
        let local = listener
            .local_addr()
            .map_err(|err| format!("cannot read mock server address: {err}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|err| format!("cannot configure mock server listener: {err}"))?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let records = Arc::new(Mutex::new(Vec::new()));
        let thread_shutdown = shutdown.clone();
        let thread_records = records.clone();
        let handle = thread::spawn(move || {
            while !thread_shutdown.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_connection(stream, &routes, &thread_records);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self {
            addr: local,
            base_url: format!("http://{local}"),
            shutdown,
            records,
            handle: Some(handle),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.base_url, path)
    }

    pub fn records(&self) -> Vec<MockRequestRecord> {
        self.records
            .lock()
            .map(|records| records.clone())
            .unwrap_or_default()
    }

    pub fn stop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

fn method_matches(route: &MockRoute, method: &str) -> bool {
    let route_method = route.method.trim();
    route_method.is_empty()
        || route_method == "*"
        || route_method.eq_ignore_ascii_case(method)
        || route_method.eq_ignore_ascii_case("ANY")
}

fn path_matches(pattern: &str, path: &str) -> bool {
    let pattern = pattern.trim();
    if pattern.is_empty() {
        return false;
    }
    if pattern == path {
        return true;
    }
    match glob::Pattern::new(pattern) {
        Ok(pattern) => pattern.matches(path),
        Err(_) => false,
    }
}

fn match_route<'a>(routes: &'a [MockRoute], method: &str, path: &str) -> Option<&'a MockRoute> {
    routes
        .iter()
        .find(|route| method_matches(route, method) && path_matches(&route.path, path))
}

fn handle_connection(
    stream: TcpStream,
    routes: &[MockRoute],
    records: &Arc<Mutex<Vec<MockRequestRecord>>>,
) -> std::io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_ascii_uppercase();
    let target = parts.next().unwrap_or("/").to_string();

    let mut headers = BTreeMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    let length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body_bytes = vec![0u8; length.min(1_048_576)];
    if !body_bytes.is_empty() {
        reader.read_exact(&mut body_bytes)?;
    }
    let body = String::from_utf8_lossy(&body_bytes).to_string();

    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path.to_string(), Some(query.to_string())),
        None => (target.clone(), None),
    };
    if let Ok(mut records) = records.lock() {
        records.push(MockRequestRecord {
            method: method.clone(),
            path: path.clone(),
            query,
            headers: headers.clone(),
            body: body.clone(),
        });
    }

    let (status, response_headers, response_body) = match match_route(routes, &method, &path) {
        Some(route) => (
            if route.status == 0 {
                DEFAULT_STATUS
            } else {
                route.status
            },
            route.headers.clone(),
            route.body.clone(),
        ),
        None => (
            404,
            BTreeMap::new(),
            format!("no mock route for {method} {path}"),
        ),
    };

    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason_phrase(status));
    let mut has_content_type = false;
    for (name, value) in &response_headers {
        if name.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    if !has_content_type && !response_body.is_empty() {
        head.push_str("Content-Type: application/json\r\n");
    }
    head.push_str(&format!("Content-Length: {}\r\n", response_body.len()));
    head.push_str("Connection: close\r\n\r\n");
    writer.write_all(head.as_bytes())?;
    writer.write_all(response_body.as_bytes())?;
    writer.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_client::{resolve_saved_request, send, HttpRequestSpec};
    use tipple_config::Config;

    fn json_route(method: &str, path: &str, body: &str) -> MockRoute {
        MockRoute {
            method: method.to_string(),
            path: path.to_string(),
            status: 200,
            headers: BTreeMap::from([("Content-Type".to_string(), "application/json".to_string())]),
            body: body.to_string(),
        }
    }

    #[test]
    fn route_table_rejects_paths_that_can_never_match() {
        let missing_slash = MockRouteTable::parse("[[route]]\npath = \"users\"\n").unwrap_err();
        assert!(
            missing_slash.contains("must start with `/`"),
            "{missing_slash}"
        );
        let with_query =
            MockRouteTable::parse("[[route]]\npath = \"/users?page=1\"\n").unwrap_err();
        assert!(with_query.contains("query string"), "{with_query}");
        let bad_pattern = MockRouteTable::parse("[[route]]\npath = \"/users/[\"\n").unwrap_err();
        assert!(bad_pattern.contains("not a valid pattern"), "{bad_pattern}");
        let empty = MockRouteTable::parse("[[route]]\npath = \"\"\n").unwrap_err();
        assert!(empty.contains("empty path"), "{empty}");
    }

    #[test]
    fn server_start_rejects_invalid_routes() {
        let err = match MockServer::start(vec![MockRoute {
            path: "users".to_string(),
            ..MockRoute::default()
        }]) {
            Ok(_) => panic!("an invalid route should not start a server"),
            Err(err) => err,
        };
        assert!(err.contains("must start with `/`"), "{err}");
    }

    #[test]
    fn route_table_parses_toml() {
        let routes = MockRouteTable::parse(
            "[[route]]\nmethod = \"GET\"\npath = \"/health\"\nstatus = 200\nbody = \"{\\\"ok\\\": true}\"\n",
        )
        .unwrap();
        assert_eq!(routes.len(), 1);
        assert_eq!(routes[0].path, "/health");
        assert!(MockRouteTable::parse("").is_err());
        assert!(MockRouteTable::parse("not = [valid").is_err());
    }

    #[tokio::test]
    async fn serves_canned_route_and_records_requests() {
        let server =
            MockServer::start(vec![json_route("GET", "/users/42", r#"{"id":42}"#)]).unwrap();
        let spec = HttpRequestSpec {
            method: "GET".to_string(),
            url: server.url("/users/42"),
            query: BTreeMap::from([("fields".to_string(), "name".to_string())]),
            ..HttpRequestSpec::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, r#"{"id":42}"#);
        assert_eq!(
            response.headers.get("content-type").map(String::as_str),
            Some("application/json")
        );
        let records = server.records();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].method, "GET");
        assert_eq!(records[0].path, "/users/42");
        assert_eq!(records[0].query.as_deref(), Some("fields=name"));
    }

    #[tokio::test]
    async fn unknown_route_returns_404() {
        let server = MockServer::start(vec![json_route("GET", "/health", "{}")]).unwrap();
        let spec = HttpRequestSpec {
            url: server.url("/missing"),
            ..HttpRequestSpec::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        assert_eq!(response.status, 404);
        assert!(response.body.contains("no mock route for GET /missing"));
    }

    #[tokio::test]
    async fn wildcard_method_and_path_match() {
        let routes = vec![MockRoute {
            method: "*".to_string(),
            path: "/api/*".to_string(),
            status: 201,
            body: "created".to_string(),
            ..MockRoute::default()
        }];
        let server = MockServer::start(routes).unwrap();
        let spec = HttpRequestSpec {
            method: "POST".to_string(),
            url: server.url("/api/items"),
            body: Some("name=one".to_string()),
            ..HttpRequestSpec::default()
        };
        let response = send(&spec, &Config::default()).await.unwrap();
        assert_eq!(response.status, 201);
        assert_eq!(response.body, "created");
        let records = server.records();
        assert_eq!(records[0].method, "POST");
        assert_eq!(records[0].body, "name=one");
    }

    #[tokio::test]
    async fn saved_request_end_to_end_against_mock_server() {
        let server = MockServer::start(vec![json_route(
            "GET",
            "/users/7",
            r#"{"id":7,"name":"Ada"}"#,
        )])
        .unwrap();
        let mut report = crate::http_client::SavedRequestReport::default();
        report.requests.insert(
            "get_user".to_string(),
            crate::http_client::SavedRequest {
                description: "fetch a user".to_string(),
                params: BTreeMap::from([("base".to_string(), server.base_url().to_string())]),
                spec: HttpRequestSpec {
                    method: "GET".to_string(),
                    url: "{{base}}/users/{{id}}".to_string(),
                    headers: BTreeMap::from([(
                        "Accept".to_string(),
                        "application/json".to_string(),
                    )]),
                    ..HttpRequestSpec::default()
                },
            },
        );
        let overrides = BTreeMap::from([("id".to_string(), "7".to_string())]);
        let spec = resolve_saved_request(&report, "get_user", &overrides).unwrap();
        let response = send(&spec, &Config::default()).await.unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, r#"{"id":7,"name":"Ada"}"#);
        let records = server.records();
        assert_eq!(records[0].path, "/users/7");
        assert_eq!(
            records[0].headers.get("accept").map(String::as_str),
            Some("application/json")
        );
    }
}
