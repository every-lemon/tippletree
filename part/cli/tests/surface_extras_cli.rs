use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-surface-extras-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLE_JOBS_DIR")
        .env_remove("TIPPLE_PREVIEWS_DIR")
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn free_port() -> u16 {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    listener.local_addr().unwrap().port()
}

fn sessions_dir(root: &Path) -> PathBuf {
    root.join("state").join("tippletree").join("sessions")
}

fn write_session(root: &Path, id: &str, lines: &[String]) {
    let dir = sessions_dir(root);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(format!("{id}.jsonl")), lines.join("\n")).unwrap();
}

fn session_header(id: &str, created_at: u64) -> String {
    format!(
        r#"{{"type":"meta","id":"{id}","created_at":{created_at},"cwd":"/work","model":"mock-model","parent_id":null,"title":null}}"#
    )
}

fn session_message(ts: u64, role: &str, content: Value) -> String {
    json!({
        "type": "message",
        "ts": ts,
        "message": {"role": role, "content": content},
    })
    .to_string()
}

fn text_block(text: &str) -> Value {
    json!({"type": "text", "text": text})
}

fn http_request(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .unwrap();
    let payload = body.unwrap_or("");
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if body.is_some() {
        request.push_str("Content-Type: application/json\r\n");
    }
    request.push_str(&format!(
        "Content-Length: {}\r\n\r\n{payload}",
        payload.len()
    ));
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = Vec::new();
    let _ = stream.read_to_end(&mut response);
    let text = String::from_utf8_lossy(&response).to_string();
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    (status, body.to_string())
}

struct SseReader {
    reader: BufReader<TcpStream>,
}

impl SseReader {
    fn connect(port: u16, token: &str) -> Self {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let request = format!(
            "GET /api/events?token={token} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        loop {
            line.clear();
            let read = reader.read_line(&mut line).unwrap_or(0);
            if read == 0 || line.trim().is_empty() {
                break;
            }
        }
        Self { reader }
    }

    fn next_event(&mut self) -> Value {
        let mut line = String::new();
        loop {
            line.clear();
            let read = self.reader.read_line(&mut line).expect("read sse line");
            assert!(read > 0, "sse stream closed");
            let trimmed = line.trim();
            if let Some(data) = trimmed.strip_prefix("data: ") {
                if let Ok(value) = serde_json::from_str::<Value>(data) {
                    return value;
                }
            }
        }
    }
}

fn wait_for_health(port: u16, token: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) {
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let request = format!(
                "GET /api/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
            );
            if stream.write_all(request.as_bytes()).is_ok() {
                let mut text = String::new();
                if stream.read_to_string(&mut text).is_ok() && text.starts_with("HTTP/1.1 200") {
                    return;
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "web server did not become healthy on port {port}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn stop_child(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn sessions_diff_reads_temp_session_files_as_text_and_json() {
    let root = temp_root("diff");
    let user_line = session_message(1100, "user", json!([text_block("fix the test")]));
    let left_line = session_message(
        1200,
        "assistant",
        json!([
            text_block("left answer"),
            {"type": "tool_use", "id": "c1", "name": "shell", "input": {"command": "cargo test"}}
        ]),
    );
    let right_line = session_message(
        1200,
        "assistant",
        json!([
            text_block("right answer"),
            {"type": "tool_use", "id": "c9", "name": "shell", "input": {"command": "cargo test --lib"}}
        ]),
    );
    write_session(
        &root,
        "left0001",
        &[
            session_header("left0001", 1000),
            user_line.clone(),
            left_line.clone(),
        ],
    );
    write_session(
        &root,
        "right001",
        &[session_header("right001", 1000), user_line, right_line],
    );

    let json_run = run_tipple(
        &root,
        &["sessions", "diff", "left0001", "right001", "--json"],
    );
    assert_eq!(
        json_run.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&json_run)
    );
    let report: Value = serde_json::from_str(&stdout(&json_run)).unwrap();
    assert_eq!(report["left"]["id"], "left0001");
    assert_eq!(report["right"]["id"], "right001");
    assert_eq!(report["left"]["turns"], 1);
    assert_eq!(report["same"], 1);
    assert_eq!(report["changed"], 2);
    assert_eq!(report["removed"], 0);
    assert_eq!(report["added"], 0);
    let entries = report["entries"].as_array().unwrap();
    assert!(entries.iter().any(|entry| entry["op"] == "changed"
        && entry["kind"] == "text"
        && entry["left"] == "left answer"
        && entry["right"] == "right answer"));
    assert!(entries
        .iter()
        .any(|entry| entry["op"] == "changed" && entry["kind"] == "tool_call"));

    let text_run = run_tipple(
        &root,
        &["sessions", "diff", "left0001", "right001", "--only-changes"],
    );
    assert_eq!(
        text_run.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&text_run)
    );
    let text = stdout(&text_run);
    assert!(text.contains("- assistant text: left answer"), "{text}");
    assert!(text.contains("+ assistant text: right answer"), "{text}");
    assert!(
        text.contains("1 identical, 2 changed, 0 removed, 0 added"),
        "{text}"
    );
    assert!(!text.contains("  user text: fix the test"), "{text}");

    let out_path = root.join("diff.txt");
    let file_run = run_tipple(
        &root,
        &[
            "sessions",
            "diff",
            "left0001",
            "left0001",
            "-o",
            out_path.to_str().unwrap(),
        ],
    );
    assert_eq!(file_run.status.code(), Some(0));
    assert!(stdout(&file_run).contains("wrote diff to"));
    let identical = fs::read_to_string(&out_path).unwrap();
    assert!(
        identical.contains("transcripts are identical"),
        "{identical}"
    );

    let missing = run_tipple(&root, &["sessions", "diff", "left0001", "missing1"]);
    assert_ne!(missing.status.code(), Some(0));
    assert!(
        stderr(&missing).contains("not found"),
        "{}",
        stderr(&missing)
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn sessions_export_writes_asciinema_v2_cast() {
    let root = temp_root("cast");
    let lines = vec![
        session_header("cast0001", 1000),
        session_message(1100, "user", json!([text_block("fix the test")])),
        session_message(
            1500,
            "assistant",
            json!([
                text_block("Checking the suite."),
                {"type": "tool_use", "id": "c1", "name": "shell", "input": {"command": "cargo test"}}
            ]),
        ),
        session_message(
            2300,
            "tool",
            json!([{"type": "tool_result", "tool_use_id": "c1", "content": "test result: ok", "is_error": false}]),
        ),
        json!({
            "type": "usage",
            "ts": 2400,
            "usage": {"input_tokens": 12, "output_tokens": 4, "cache_creation_input_tokens": 0, "cache_read_input_tokens": 0},
            "cost_usd": 0.002,
        })
        .to_string(),
    ];
    write_session(&root, "cast0001", &lines);

    let out_path = root.join("session.cast");
    let run = run_tipple(
        &root,
        &[
            "sessions",
            "export",
            "cast0001",
            "--format",
            "cast",
            "-o",
            out_path.to_str().unwrap(),
        ],
    );
    assert_eq!(run.status.code(), Some(0), "stderr: {}", stderr(&run));
    assert!(stdout(&run).contains("exported session cast0001"));

    let cast = fs::read_to_string(&out_path).unwrap();
    let mut cast_lines = cast.lines();
    let header: Value = serde_json::from_str(cast_lines.next().unwrap()).unwrap();
    assert_eq!(header["version"], 2);
    assert_eq!(header["width"], 100);
    assert_eq!(header["height"], 32);
    assert_eq!(header["timestamp"], 1);
    assert_eq!(header["env"]["TIPPLETREE_SESSION"], "cast0001");
    let mut previous = -1.0f64;
    let mut output_text = String::new();
    for line in cast_lines {
        let event: Value = serde_json::from_str(line).unwrap();
        let time = event[0].as_f64().unwrap();
        assert!(time >= previous, "cast timestamps must be monotonic");
        previous = time;
        assert_eq!(event[1], "o");
        output_text.push_str(event[2].as_str().unwrap());
    }
    assert!(output_text.contains("fix the test"));
    assert!(output_text.contains("Checking the suite."));
    assert!(output_text.contains("cargo test"));
    assert!(output_text.contains("test result: ok"));
    assert!(output_text.contains("replay complete"));
    assert!(output_text.contains("12 tokens in / 4 out"));

    let alias = run_tipple(
        &root,
        &["sessions", "export", "cast0001", "--format", "asciinema"],
    );
    assert_eq!(alias.status.code(), Some(0), "stderr: {}", stderr(&alias));
    let alias_text = stdout(&alias);
    let alias_header: Value = serde_json::from_str(alias_text.lines().next().unwrap()).unwrap();
    assert_eq!(alias_header["version"], 2);

    let unknown = run_tipple(
        &root,
        &["sessions", "export", "cast0001", "--format", "bogus"],
    );
    assert_ne!(unknown.status.code(), Some(0));
    let unknown_stderr = stderr(&unknown);
    assert!(
        unknown_stderr.contains("unknown format: bogus"),
        "{unknown_stderr}"
    );
    assert!(
        unknown_stderr.contains("cast") && unknown_stderr.contains("md"),
        "{unknown_stderr}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn preview_cli_starts_lists_outputs_and_stops_a_dev_server() {
    let root = temp_root("preview");
    let work = root.join("work");
    fs::write(work.join("index.html"), "<h1>preview-ok</h1>").unwrap();
    let port = free_port();
    let command = format!("python3 -m http.server {port} --bind 127.0.0.1");
    let start = run_tipple(
        &root,
        &[
            "preview",
            "start",
            &command,
            "--port",
            &port.to_string(),
            "--name",
            "docs",
            "--timeout",
            "15",
        ],
    );
    assert_eq!(start.status.code(), Some(0), "stderr: {}", stderr(&start));
    let start_text = stdout(&start);
    assert!(
        start_text.contains(&format!("Preview: http://127.0.0.1:{port}")),
        "{start_text}"
    );
    assert!(start_text.contains("name: docs"), "{start_text}");
    assert!(start_text.contains("status: running"), "{start_text}");
    let id = start_text
        .lines()
        .find_map(|line| line.strip_prefix("id: "))
        .unwrap()
        .trim()
        .to_string();
    assert!(id.starts_with("preview-"), "{id}");

    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .write_all(
            format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.contains("preview-ok"), "{response}");

    let listed = run_tipple(&root, &["preview", "list"]);
    assert_eq!(listed.status.code(), Some(0), "stderr: {}", stderr(&listed));
    let list_text = stdout(&listed);
    assert!(list_text.contains(&id), "{list_text}");
    assert!(
        list_text.contains(&format!("http://127.0.0.1:{port}")),
        "{list_text}"
    );
    assert!(list_text.contains("running"), "{list_text}");

    let output = run_tipple(&root, &["preview", "output", &id, "--lines", "5"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("output:"));

    let stop = run_tipple(&root, &["preview", "stop", &id]);
    assert_eq!(stop.status.code(), Some(0), "stderr: {}", stderr(&stop));
    assert!(stdout(&stop).contains("stopped preview"));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "preview server still listening after stop"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    let listed_after = run_tipple(&root, &["preview", "list"]);
    assert!(
        stdout(&listed_after).contains("stopped"),
        "{}",
        stdout(&listed_after)
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn web_approval_flow_pushes_answers_from_phone_and_diffs_sessions() {
    let root = temp_root("web-approval");
    let work = root.join("work");
    let web_port = free_port();
    let hook_port = free_port();
    let config_dir = root.join("config").join("tippletree");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(
        config_dir.join("config.toml"),
        format!(
            "[approval_push]\nenabled = true\nprovider = \"json\"\nurl = \"http://127.0.0.1:{hook_port}/hook\"\npublic_url = \"http://127.0.0.1:{web_port}\"\ntimeout_secs = 60\n"
        ),
    )
    .unwrap();

    let (hook_tx, hook_rx): (mpsc::Sender<String>, Receiver<String>) = mpsc::channel();
    let hook_listener = TcpListener::bind(("127.0.0.1", hook_port)).unwrap();
    std::thread::spawn(move || {
        if let Ok((mut stream, _)) = hook_listener.accept() {
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(count) => {
                        buffer.extend_from_slice(&chunk[..count]);
                        let text = String::from_utf8_lossy(&buffer);
                        if let Some((headers, body)) = text.split_once("\r\n\r\n") {
                            let length = headers
                                .lines()
                                .find_map(|line| {
                                    let lower = line.to_ascii_lowercase();
                                    lower
                                        .strip_prefix("content-length:")
                                        .map(|value| value.trim().parse::<usize>().unwrap_or(0))
                                })
                                .unwrap_or(0);
                            if body.len() >= length {
                                break;
                            }
                        }
                    }
                }
            }
            let text = String::from_utf8_lossy(&buffer).to_string();
            let body = text
                .split_once("\r\n\r\n")
                .map(|(_, body)| body.to_string())
                .unwrap_or_default();
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            let _ = hook_tx.send(body);
        }
    });

    let child = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args([
            "serve",
            "--web",
            "--demo",
            "--port",
            &web_port.to_string(),
            "--token",
            "test-token",
        ])
        .current_dir(&work)
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn tipple serve --web");
    wait_for_health(web_port, "test-token");

    let create_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "session/new",
        "params": {"cwd": work.to_string_lossy()}
    })
    .to_string();
    let (status, body) = http_request(
        web_port,
        "POST",
        "/api/rpc",
        Some("test-token"),
        Some(&create_body),
    );
    assert_eq!(status, 200, "{body}");
    let created: Value = serde_json::from_str(&body).unwrap();
    let session_id = created["result"]["sessionId"].as_str().unwrap().to_string();

    let mut sse = SseReader::connect(web_port, "test-token");
    let prompt_body = json!({"sessionId": session_id, "input": "run the demo"}).to_string();
    let (prompt_tx, prompt_rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = http_request(
            web_port,
            "POST",
            "/api/prompt",
            Some("test-token"),
            Some(&prompt_body),
        );
        let _ = prompt_tx.send(result);
    });

    let mut approval: Option<Value> = None;
    let mut saw_permission = false;
    while approval.is_none() || !saw_permission {
        let event = sse.next_event();
        match event.get("method").and_then(Value::as_str) {
            Some("approval/pending") => approval = Some(event["params"].clone()),
            Some("permission/request") => saw_permission = true,
            _ => {}
        }
    }
    let approval = approval.unwrap();
    let approval_id = approval["approvalId"].as_str().unwrap().to_string();
    let approval_url = approval["url"].as_str().unwrap().to_string();
    assert_eq!(approval["tool"], "write");
    assert!(
        approval_url.starts_with(&format!(
            "http://127.0.0.1:{web_port}/approve?id={approval_id}&token=test-token"
        )),
        "{approval_url}"
    );

    let push_body = hook_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("approval push webhook");
    let push: Value = serde_json::from_str(&push_body).unwrap();
    assert_eq!(push["type"], "tipple.approval");
    assert_eq!(push["approvalId"], approval_id);
    assert_eq!(push["tool"], "write");
    assert_eq!(push["url"], approval_url);
    assert!(push["input"].is_object());

    let (status, body) = http_request(
        web_port,
        "GET",
        &format!("/api/approval?id={approval_id}"),
        Some("test-token"),
        None,
    );
    assert_eq!(status, 200, "{body}");
    let pending: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(pending["approval"]["status"], "pending");

    let decision_body = json!({"id": approval_id, "decision": "allow_once"}).to_string();
    let (status, body) = http_request(
        web_port,
        "POST",
        "/api/approval",
        Some("test-token"),
        Some(&decision_body),
    );
    assert_eq!(status, 200, "{body}");
    let answered: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(answered["ok"], true);
    assert_eq!(answered["approval"]["status"], "approved");
    assert_eq!(answered["approval"]["decision"], "allow_once");

    let mut resolved = false;
    let deadline = Instant::now() + Duration::from_secs(20);
    while !resolved {
        let event = sse.next_event();
        if event.get("method").and_then(Value::as_str) == Some("approval/resolved") {
            assert_eq!(event["params"]["source"], "phone");
            assert_eq!(event["params"]["decision"], "allow_once");
            assert_eq!(event["params"]["approvalId"], approval_id);
            resolved = true;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for approval/resolved"
        );
    }

    let (status, body) = prompt_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("prompt response");
    assert_eq!(status, 200, "{body}");
    let turn: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(turn["result"]["stopReason"], "end_turn");
    assert!(work.join("tipple-demo.md").exists());

    let second_body = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "session/new",
        "params": {"cwd": work.to_string_lossy()}
    })
    .to_string();
    let (status, body) = http_request(
        web_port,
        "POST",
        "/api/rpc",
        Some("test-token"),
        Some(&second_body),
    );
    assert_eq!(status, 200, "{body}");
    let second: Value = serde_json::from_str(&body).unwrap();
    let second_id = second["result"]["sessionId"].as_str().unwrap().to_string();

    let diff_body = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "session/diff",
        "params": {"left": session_id, "right": second_id, "onlyChanges": false}
    })
    .to_string();
    let (status, body) = http_request(
        web_port,
        "POST",
        "/api/rpc",
        Some("test-token"),
        Some(&diff_body),
    );
    assert_eq!(status, 200, "{body}");
    let diff: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(diff["result"]["left"]["id"], session_id);
    assert_eq!(diff["result"]["right"]["id"], second_id);
    assert_eq!(diff["result"]["summary"]["identical"], false);
    let added = diff["result"]["summary"]["added"].as_u64().unwrap();
    let changed = diff["result"]["summary"]["changed"].as_u64().unwrap();
    let removed = diff["result"]["summary"]["removed"].as_u64().unwrap();
    assert!(added + changed + removed > 0);
    assert!(!diff["result"]["entries"].as_array().unwrap().is_empty());

    stop_child(child);
    let _ = fs::remove_dir_all(&root);
}
