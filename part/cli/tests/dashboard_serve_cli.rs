use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-dashboard-serve-cli-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state").join("tippletree").join("usage")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_tipple")
}

fn spawn_server(root: &Path, args: &[&str]) -> Child {
    Command::new(binary())
        .arg("dashboard")
        .arg("serve")
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn http_get(addr: &str, request: &str) -> String {
    let mut stream = TcpStream::connect(addr).expect("connect dashboard");
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    String::from_utf8_lossy(&response).into_owned()
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn print_url_outputs_loopback_url_and_exits() {
    let root = temp_root("print-url");
    let output = Command::new(binary())
        .args([
            "dashboard",
            "serve",
            "--port",
            "0",
            "--token",
            "fixed-token",
            "--print-url",
        ])
        .current_dir(root.join("work"))
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(
        stdout.starts_with("http://127.0.0.1:"),
        "url should be loopback: {stdout}"
    );
    assert!(stdout.contains("token=fixed-token"), "{stdout}");
    assert!(!stdout.trim().ends_with('/'), "{stdout}");
}

#[test]
fn serve_guards_requests_and_returns_dashboard_json_and_html() {
    let root = temp_root("serve");
    fs::write(
        root.join("work").join("Cargo.toml"),
        "[package]\nname = \"demo\"\n",
    )
    .unwrap();
    let mut child = ChildGuard(spawn_server(
        &root,
        &[
            "--port",
            "0",
            "--token",
            "test-token",
            "--days",
            "7",
            "--session-limit",
            "3",
            "--no-issues",
        ],
    ));
    let stdout = child.0.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    reader.read_line(&mut line).expect("read banner");
    let url = line
        .trim()
        .trim_start_matches("TippleTree dashboard: ")
        .to_string();
    assert!(url.starts_with("http://127.0.0.1:"), "{line}");
    assert!(url.contains("token=test-token"), "{line}");
    let rest = url.trim_start_matches("http://");
    let addr = rest.split('/').next().unwrap().to_string();
    assert!(addr.starts_with("127.0.0.1:"), "{addr}");

    let page = http_get(
        &addr,
        &format!("GET /?token=test-token HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
    );
    assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
    assert!(page.contains("TippleTree dashboard"));
    assert!(page.contains("Set-Cookie: tipple_dashboard=test-token"));

    let unauthorized = http_get(
        &addr,
        &format!("GET /api/dashboard HTTP/1.1\r\nHost: {addr}\r\n\r\n"),
    );
    assert!(unauthorized.starts_with("HTTP/1.1 401"), "{unauthorized}");

    let dashboard = http_get(
        &addr,
        &format!(
            "GET /api/dashboard HTTP/1.1\r\nHost: {addr}\r\nCookie: tipple_dashboard=test-token\r\n\r\n"
        ),
    );
    assert!(dashboard.starts_with("HTTP/1.1 200 OK"), "{dashboard}");
    let body = dashboard.split("\r\n\r\n").nth(1).unwrap_or("");
    let payload: serde_json::Value = serde_json::from_str(body).expect("dashboard json");
    assert_eq!(payload["window_days"], 7);
    assert!(payload["workspaces"].is_array());
    assert!(payload["sessions"].is_array());

    let stats = http_get(
        &addr,
        &format!(
            "GET /api/stats?days=7 HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer test-token\r\n\r\n"
        ),
    );
    assert!(stats.starts_with("HTTP/1.1 200 OK"), "{stats}");
    let body = stats.split("\r\n\r\n").nth(1).unwrap_or("");
    let payload: serde_json::Value = serde_json::from_str(body).expect("stats json");
    assert_eq!(payload["days"], 7);
    assert!(payload["total"].is_object());

    let tasks = http_get(
        &addr,
        &format!(
            "GET /api/tasks HTTP/1.1\r\nHost: {addr}\r\nX-Dashboard-Token: test-token\r\n\r\n"
        ),
    );
    assert!(tasks.starts_with("HTTP/1.1 200 OK"), "{tasks}");
    let body = tasks.split("\r\n\r\n").nth(1).unwrap_or("");
    let payload: serde_json::Value = serde_json::from_str(body).expect("tasks json");
    assert!(payload["tasks"].is_array());
    assert!(payload["live_sessions"].is_array());

    let bad_host = http_get(
        &addr,
        "GET /api/dashboard HTTP/1.1\r\nHost: evil.example\r\nAuthorization: Bearer test-token\r\n\r\n",
    );
    assert!(bad_host.starts_with("HTTP/1.1 403"), "{bad_host}");
}
