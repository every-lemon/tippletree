use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::{MockAction, Output};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MockRoute {
    pub method: String,
    pub path: String,
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    pub description: String,
}

impl Default for MockRoute {
    fn default() -> Self {
        Self {
            method: "*".to_string(),
            path: "/".to_string(),
            status: 200,
            headers: BTreeMap::new(),
            body: String::new(),
            description: String::new(),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct MockRoutesFile {
    routes: Vec<MockRoute>,
}

pub fn default_routes_path() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    cwd.join(".tippletree").join("mock-routes.toml")
}

pub fn load_routes(path: &Path) -> Result<Vec<MockRoute>, String> {
    let text =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let file: MockRoutesFile =
        toml::from_str(&text).map_err(|err| format!("cannot parse {}: {err}", path.display()))?;
    if file.routes.is_empty() {
        return Err(format!("{} defines no [[routes]] entries", path.display()));
    }
    for route in &file.routes {
        if route.path.trim().is_empty() || !route.path.starts_with('/') {
            return Err(format!(
                "route `{}` needs a path that starts with / (got `{}`)",
                route.label(),
                route.path
            ));
        }
        if route.method.trim().is_empty() {
            return Err(format!("route `{}` has an empty method", route.label()));
        }
        if !(100..=599).contains(&route.status) {
            return Err(format!(
                "route `{}` has status {} outside 100-599",
                route.label(),
                route.status
            ));
        }
    }
    Ok(file.routes)
}

impl MockRoute {
    pub fn label(&self) -> String {
        format!("{} {}", self.method, self.path)
    }

    pub fn matches(&self, method: &str, target: &str) -> bool {
        let method_ok = self.method.trim() == "*" || self.method.eq_ignore_ascii_case(method);
        let path = target.split('?').next().unwrap_or(target);
        method_ok && self.path == path
    }
}

pub fn match_route<'a>(
    routes: &'a [MockRoute],
    method: &str,
    target: &str,
) -> Option<&'a MockRoute> {
    routes.iter().find(|route| route.matches(method, target))
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "OK",
    }
}

pub fn render_response(status: u16, headers: &BTreeMap<String, String>, body: &str) -> Vec<u8> {
    let mut head = format!("HTTP/1.1 {status} {}\r\n", reason_phrase(status));
    let has_content_type = headers
        .keys()
        .any(|name| name.eq_ignore_ascii_case("content-type"));
    if !has_content_type {
        let value = if body.trim_start().starts_with('{') || body.trim_start().starts_with('[') {
            "application/json"
        } else {
            "text/plain; charset=utf-8"
        };
        head.push_str(&format!("Content-Type: {value}\r\n"));
    }
    for (name, value) in headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!("Content-Length: {}\r\n", body.len()));
    head.push_str("Connection: close\r\n\r\n");
    let mut bytes = head.into_bytes();
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

pub fn render_route(route: &MockRoute) -> Vec<u8> {
    render_response(route.status, &route.headers, &route.body)
}

pub fn render_not_found(routes: &[MockRoute], method: &str, target: &str) -> Vec<u8> {
    let available: Vec<String> = routes.iter().map(MockRoute::label).collect();
    let body = serde_json::json!({
        "error": "no mock route matched",
        "method": method,
        "path": target,
        "routes": available,
    });
    render_response(404, &BTreeMap::new(), &body.to_string())
}

fn parse_request_line(head: &str) -> Option<(String, String)> {
    let line = head.lines().next()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    Some((method, target))
}

async fn read_request(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..position]).to_string();
            let content_length = head
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    if name.trim().eq_ignore_ascii_case("content-length") {
                        value.trim().parse::<usize>().ok()
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            let body_have = buffer.len().saturating_sub(position + 4);
            let mut remaining = content_length.saturating_sub(body_have);
            while remaining > 0 {
                let read = stream.read(&mut chunk).await.unwrap_or(0);
                if read == 0 {
                    break;
                }
                remaining = remaining.saturating_sub(read);
            }
            return parse_request_line(&head);
        }
        if buffer.len() > 64 * 1024 {
            return None;
        }
    }
    parse_request_line(&String::from_utf8_lossy(&buffer))
}

async fn handle_connection(mut stream: TcpStream, routes: &[MockRoute], quiet: bool) {
    let Some((method, target)) = read_request(&mut stream).await else {
        return;
    };
    let response = match match_route(routes, &method, &target) {
        Some(route) => render_route(route),
        None => render_not_found(routes, &method, &target),
    };
    let _ = stream.write_all(&response).await;
    let _ = stream.flush().await;
    if !quiet {
        let status = match_route(routes, &method, &target)
            .map(|route| route.status)
            .unwrap_or(404);
        println!("{method} {target} -> {status}");
    }
}

pub async fn serve(
    routes: Vec<MockRoute>,
    host: &str,
    port: u16,
    quiet: bool,
) -> Result<(), String> {
    let listener = TcpListener::bind((host, port))
        .await
        .map_err(|err| format!("cannot bind {host}:{port}: {err}"))?;
    let address = listener
        .local_addr()
        .map_err(|err| format!("cannot read listener address: {err}"))?;
    println!("mock server listening on http://{address}");
    let routes = std::sync::Arc::new(routes);
    loop {
        let (stream, _) = match listener.accept().await {
            Ok(pair) => pair,
            Err(err) => return Err(format!("accept failed: {err}")),
        };
        let routes = routes.clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(
                Duration::from_secs(30),
                handle_connection(stream, &routes, quiet),
            )
            .await;
        });
    }
}

pub fn format_routes(routes: &[MockRoute]) -> String {
    let mut out = String::new();
    for route in routes {
        out.push_str(&format!(
            "{} {} -> {} ({})\n",
            route.method,
            route.path,
            route.status,
            if route.body.trim().is_empty() {
                "empty body".to_string()
            } else {
                format!("{} bytes", route.body.len())
            }
        ));
        if !route.description.trim().is_empty() {
            out.push_str(&format!("  {}\n", route.description.trim()));
        }
    }
    out
}

pub async fn mock_command(action: MockAction) -> Output {
    match action {
        MockAction::Check { routes, json } => {
            let path = routes
                .map(PathBuf::from)
                .unwrap_or_else(default_routes_path);
            match load_routes(&path) {
                Ok(list) => {
                    if json {
                        let body =
                            serde_json::to_string_pretty(&list).unwrap_or_else(|_| "[]".into());
                        return Output::ok(format!("{body}\n"));
                    }
                    Output::ok(format!(
                        "{} defines {} routes\n{}",
                        path.display(),
                        list.len(),
                        format_routes(&list)
                    ))
                }
                Err(err) => Output::error(format!("tipple mock: {err}")),
            }
        }
        MockAction::Serve {
            routes,
            host,
            port,
            quiet,
        } => {
            let path = routes
                .map(PathBuf::from)
                .unwrap_or_else(default_routes_path);
            let list = match load_routes(&path) {
                Ok(list) => list,
                Err(err) => return Output::error(format!("tipple mock: {err}")),
            };
            match serve(list, &host, port, quiet).await {
                Ok(()) => Output::ok(String::new()),
                Err(err) => Output::error(format!("tipple mock: {err}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "tipple-mock-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn routes() -> Vec<MockRoute> {
        vec![
            MockRoute {
                method: "GET".to_string(),
                path: "/v1/health".to_string(),
                status: 200,
                headers: BTreeMap::new(),
                body: "{\"status\":\"ok\"}".to_string(),
                description: "health check".to_string(),
            },
            MockRoute {
                method: "POST".to_string(),
                path: "/v1/items".to_string(),
                status: 201,
                headers: BTreeMap::from([("X-Mock".to_string(), "yes".to_string())]),
                body: "{\"id\":1}".to_string(),
                description: String::new(),
            },
            MockRoute {
                method: "*".to_string(),
                path: "/any".to_string(),
                status: 204,
                headers: BTreeMap::new(),
                body: String::new(),
                description: String::new(),
            },
        ]
    }

    #[test]
    fn loads_and_validates_route_files() {
        let root = temp_root("load");
        let path = root.join("mock-routes.toml");
        fs::write(
            &path,
            "[[routes]]\nmethod = \"GET\"\npath = \"/v1/health\"\nstatus = 200\nbody = '{\"ok\":true}'\ndescription = \"health\"\n",
        )
        .unwrap();
        let loaded = load_routes(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].path, "/v1/health");
        assert_eq!(loaded[0].status, 200);
        assert!(format_routes(&loaded).contains("GET /v1/health -> 200"));

        fs::write(&path, "[[routes]]\npath = \"nope\"\n").unwrap();
        assert!(load_routes(&path).unwrap_err().contains("starts with /"));
        fs::write(&path, "[[routes]]\npath = \"/a\"\nstatus = 999\n").unwrap();
        assert!(load_routes(&path).unwrap_err().contains("outside 100-599"));
        fs::write(&path, "routes = []\n").unwrap();
        assert!(load_routes(&path).unwrap_err().contains("defines no"));
        assert!(load_routes(&root.join("missing.toml"))
            .unwrap_err()
            .contains("cannot read"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn matches_methods_paths_and_wildcards() {
        let list = routes();
        assert_eq!(
            match_route(&list, "GET", "/v1/health").map(|route| route.status),
            Some(200)
        );
        assert_eq!(
            match_route(&list, "get", "/v1/health?verbose=1").map(|route| route.status),
            Some(200)
        );
        assert_eq!(
            match_route(&list, "POST", "/v1/items").map(|route| route.status),
            Some(201)
        );
        assert!(match_route(&list, "GET", "/v1/items").is_none());
        assert_eq!(
            match_route(&list, "DELETE", "/any").map(|route| route.status),
            Some(204)
        );
        assert!(match_route(&list, "GET", "/missing").is_none());
    }

    #[test]
    fn renders_responses_and_not_found_bodies() {
        let list = routes();
        let created = render_route(&match_route(&list, "POST", "/v1/items").unwrap());
        let text = String::from_utf8(created).unwrap();
        assert!(text.starts_with("HTTP/1.1 201 Created\r\n"), "{text}");
        assert!(
            text.contains("Content-Type: application/json\r\n"),
            "{text}"
        );
        assert!(text.contains("X-Mock: yes\r\n"), "{text}");
        assert!(text.ends_with("{\"id\":1}"), "{text}");
        let plain = render_response(200, &BTreeMap::new(), "hello");
        assert!(String::from_utf8(plain)
            .unwrap()
            .contains("Content-Type: text/plain; charset=utf-8\r\n"));
        let missing = String::from_utf8(render_not_found(&list, "GET", "/missing")).unwrap();
        assert!(
            missing.starts_with("HTTP/1.1 404 Not Found\r\n"),
            "{missing}"
        );
        assert!(missing.contains("GET /v1/health"), "{missing}");
        assert!(missing.contains("\"POST /v1/items\""), "{missing}");
    }

    #[tokio::test]
    async fn serves_routes_over_http() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let list = routes();
        tokio::spawn(async move {
            let _ = serve(list, "127.0.0.1", address.port(), true).await;
        });
        let mut response = String::new();
        for _ in 0..40 {
            if let Ok(mut stream) = TcpStream::connect(address).await {
                stream
                    .write_all(b"GET /v1/health HTTP/1.1\r\nHost: localhost\r\n\r\n")
                    .await
                    .unwrap();
                let mut raw = Vec::new();
                stream.read_to_end(&mut raw).await.unwrap();
                response = String::from_utf8_lossy(&raw).to_string();
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"), "{response}");
        assert!(response.contains("{\"status\":\"ok\"}"), "{response}");
    }
}
