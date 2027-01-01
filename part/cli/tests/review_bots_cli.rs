use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

struct MockProvider {
    port: u16,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    handle: Option<JoinHandle<()>>,
}

impl MockProvider {
    fn start(response_for: fn(&str) -> String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock provider");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let stop_thread = stop.clone();
        let requests_thread = requests.clone();
        let handle = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_connection(stream, response_for, &requests_thread);
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            port,
            stop,
            requests,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for MockProvider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    response_for: fn(&str) -> String,
    requests: &Arc<Mutex<Vec<String>>>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end;
    loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            header_end = position;
            break;
        }
    }
    let head = String::from_utf8_lossy(&buffer[..header_end]).to_string();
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
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
    }
    let body = String::from_utf8_lossy(&buffer[body_start..]).to_string();
    requests.lock().unwrap().push(body.clone());
    let sse = anthropic_text_sse(&response_for(&body));
    let response_head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-cache\r\n\r\n",
        sse.len()
    );
    stream.write_all(response_head.as_bytes())?;
    stream.write_all(sse.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn anthropic_text_sse(text: &str) -> String {
    let mut events = String::new();
    events.push_str("data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":20,\"output_tokens\":0}}}\n\n");
    events.push_str("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n");
    events.push_str(&format!(
        "data: {}\n\n",
        serde_json::json!({
            "type": "content_block_delta",
            "index": 0,
            "delta": {"type": "text_delta", "text": text}
        })
    ));
    events.push_str("data: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
    events.push_str("data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n");
    events.push_str("data: {\"type\":\"message_stop\"}\n\n");
    events
}

fn bot_reply(body: &str) -> String {
    if body.contains("security review bot") {
        "{\"summary\":\"security reviewed\",\"findings\":[{\"severity\":\"high\",\"file\":\"src/lib.rs\",\"line\":7,\"reason\":\"user input reaches a shell command\"}]}".to_string()
    } else if body.contains("correctness review bot") {
        "{\"summary\":\"correctness reviewed\",\"findings\":[{\"severity\":\"medium\",\"file\":\"src/lib.rs\",\"line\":7,\"reason\":\"User input reaches a shell command.\"}]}".to_string()
    } else {
        "{\"summary\":\"docs reviewed\",\"findings\":[]}".to_string()
    }
}

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-review-bots-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work").join("src")).unwrap();
    root
}

fn write_config(root: &Path, base_url: &str) {
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        format!(
            "[general]\ndefault_provider = \"anthropic\"\n\n[providers.anthropic]\napi_key = \"test-key\"\nbase_url = \"{base_url}\"\n"
        ),
    )
    .unwrap();
}

fn init_work_tree(root: &Path) {
    let work = root.join("work");
    let init = Command::new("git")
        .args(["init", "-q"])
        .current_dir(&work)
        .status()
        .unwrap();
    assert!(init.success());
    let email = Command::new("git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(&work)
        .status()
        .unwrap();
    assert!(email.success());
    let name = Command::new("git")
        .args(["config", "user.name", "Test"])
        .current_dir(&work)
        .status()
        .unwrap();
    assert!(name.success());
    fs::write(
        work.join("src").join("lib.rs"),
        "pub fn run(input: &str) {\n    println!(\"{input}\");\n}\n",
    )
    .unwrap();
    let add = Command::new("git")
        .args(["add", "-A"])
        .current_dir(&work)
        .status()
        .unwrap();
    assert!(add.success());
    let commit = Command::new("git")
        .args(["commit", "-q", "-m", "initial"])
        .current_dir(&work)
        .status()
        .unwrap();
    assert!(commit.success());
    fs::write(
        work.join("src").join("lib.rs"),
        "pub fn run(input: &str) {\n    std::process::Command::new(input).status().unwrap();\n}\n",
    )
    .unwrap();
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_DEMO")
        .env_remove("TIPPLETREE_OFFLINE")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn review_bots_merges_findings_from_parallel_bots() {
    let server = MockProvider::start(bot_reply);
    let root = temp_root("fanout");
    write_config(&root, &server.base_url());
    init_work_tree(&root);
    let output = run_tipple(
        &root,
        &[
            "review",
            "--bots",
            "--bot",
            "correctness",
            "--bot",
            "security",
            "--json",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let bots = value["bots"].as_array().unwrap();
    assert_eq!(bots.len(), 2);
    let names: Vec<&str> = bots
        .iter()
        .map(|bot| bot["bot"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"correctness"));
    assert!(names.contains(&"security"));
    let findings = value["findings"].as_array().unwrap();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0]["severity"], "high");
    assert_eq!(findings[0]["file"], "src/lib.rs");
    assert_eq!(findings[0]["line"], 7);
    let merged_bots: Vec<&str> = findings[0]["bots"]
        .as_array()
        .unwrap()
        .iter()
        .map(|bot| bot.as_str().unwrap())
        .collect();
    assert!(merged_bots.contains(&"correctness"));
    assert!(merged_bots.contains(&"security"));
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests
        .iter()
        .any(|body| body.contains("security review bot")));
    assert!(requests
        .iter()
        .any(|body| body.contains("correctness review bot")));
    assert!(requests.iter().all(|body| body.contains("src/lib.rs")));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn review_bots_text_report_and_unknown_bot_error() {
    let server = MockProvider::start(bot_reply);
    let root = temp_root("text");
    write_config(&root, &server.base_url());
    init_work_tree(&root);
    let output = run_tipple(&root, &["review", "--bots", "--bot", "docs"]);
    let out = stdout(&output);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(out.contains("review bots (1):"), "{out}");
    assert!(out.contains("- docs [docs]: docs reviewed"), "{out}");
    assert!(out.contains("no findings"), "{out}");

    let unknown = run_tipple(&root, &["review", "--bots", "--bot", "nope"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(
        stderr(&unknown).contains("no review bot matches nope"),
        "stderr: {}",
        stderr(&unknown)
    );
    let _ = fs::remove_dir_all(&root);
}
