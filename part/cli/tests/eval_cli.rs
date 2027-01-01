use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

struct MockServer {
    port: u16,
    stop: Arc<AtomicBool>,
    hits: Arc<AtomicUsize>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let hits = Arc::new(AtomicUsize::new(0));
        let stop_thread = stop.clone();
        let hits_thread = hits.clone();
        let handle = std::thread::spawn(move || {
            while !stop_thread.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let index = hits_thread.fetch_add(1, Ordering::SeqCst);
                        let _ = handle_connection(stream, index);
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
            hits,
            handle: Some(handle),
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn handle_connection(mut stream: TcpStream, index: usize) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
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
    let body = anthropic_sse(index);
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-cache\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn anthropic_sse(index: usize) -> String {
    let mut events = String::new();
    if index % 2 == 0 {
        let args = serde_json::json!({
            "path": "result.txt",
            "content": "hello from the eval mock\n"
        })
        .to_string();
        events.push_str("data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":12,\"output_tokens\":0}}}\n\n");
        events.push_str("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"write\",\"input\":{}}}\n\n");
        events.push_str(&format!(
            "data: {}\n\n",
            serde_json::json!({
                "type": "content_block_delta",
                "index": 0,
                "delta": {"type": "input_json_delta", "partial_json": args}
            })
        ));
        events.push_str("data: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
        events.push_str("data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":6}}\n\n");
        events.push_str("data: {\"type\":\"message_stop\"}\n\n");
    } else {
        events.push_str("data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":20,\"output_tokens\":0}}}\n\n");
        events.push_str("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n");
        events.push_str("data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"All done via eval mock.\"}}\n\n");
        events.push_str("data: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
        events.push_str("data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n");
        events.push_str("data: {\"type\":\"message_stop\"}\n\n");
    }
    events
}

struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "tipple-eval-cli-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("config/tippletree")).unwrap();
        std::fs::create_dir_all(root.join("state")).unwrap();
        std::fs::create_dir_all(root.join("work")).unwrap();
        Self { root }
    }

    fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }

    fn work_dir(&self) -> PathBuf {
        self.root.join("work")
    }

    fn write_config(&self, contents: &str) {
        std::fs::write(self.config_dir().join("tippletree/config.toml"), contents).unwrap();
    }

    fn write_suite(&self, name: &str, contents: &str) -> PathBuf {
        let path = self.root.join(name);
        std::fs::write(&path, contents).unwrap();
        path
    }

    fn command(&self, args: &[&str]) -> std::process::Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tipple"));
        command
            .args(args)
            .current_dir(self.work_dir())
            .env("XDG_CONFIG_HOME", self.config_dir())
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("HOME", &self.root)
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("TIPPLETREE_DEMO");
        command.output().expect("run tipple binary")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn eval_lists_builtin_and_project_suites() {
    let workspace = Workspace::new("list");
    let project_suite = workspace.work_dir().join(".tippletree/evals");
    std::fs::create_dir_all(&project_suite).unwrap();
    std::fs::write(
        project_suite.join("team.toml"),
        "name = \"team\"\ndescription = \"Team checks\"\n[[cases]]\nname = \"one\"\nprompt = \"do it\"\n[[cases.checks]]\ntype = \"file_exists\"\npath = \"out.txt\"\n",
    )
    .unwrap();
    let output = workspace.command(&["eval", "suites"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let listing = stdout(&output);
    assert!(listing.contains("core"), "{listing}");
    assert!(listing.contains("prompts"), "{listing}");
    assert!(listing.contains("team"), "{listing}");
    assert!(listing.contains("Team checks"), "{listing}");
}

#[test]
fn eval_run_passes_grades_and_reports_failures() {
    let server = MockServer::start();
    let workspace = Workspace::new("run");
    workspace.write_config(&format!(
        "[providers.anthropic]\napi_key = \"test-key\"\nbase_url = \"{}\"\n\n[tools]\ndefault = \"allow\"\n",
        server.base_url()
    ));
    let suite = workspace.write_suite(
        "suite.toml",
        "name = \"mock\"\ndescription = \"Mock suite\"\n\n[[cases]]\nname = \"write-result\"\nprompt = \"create result.txt\"\nmax_turns = 4\n\n[[cases.checks]]\ntype = \"file_exists\"\npath = \"result.txt\"\n\n[[cases.checks]]\ntype = \"file_contains\"\npath = \"result.txt\"\ntext = \"eval mock\"\n\n[[cases.checks]]\ntype = \"output_contains\"\ntext = \"All done via eval mock\"\n\n[[cases.checks]]\ntype = \"command\"\ncommand = \"test -f result.txt\"\nexpect_exit = 0\n\n[[cases]]\nname = \"missing-file\"\nprompt = \"create result.txt\"\nmax_turns = 2\n\n[[cases.checks]]\ntype = \"file_exists\"\npath = \"missing.txt\"\n",
    );
    let passing = workspace.command(&[
        "eval",
        "run",
        suite.to_str().unwrap(),
        "--provider",
        "anthropic",
        "--model",
        "mock-sonnet",
        "--filter",
        "write-result",
        "--json",
    ]);
    assert_eq!(
        passing.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&passing)
    );
    let report: serde_json::Value = serde_json::from_str(&stdout(&passing)).unwrap();
    assert_eq!(report["cases"].as_array().unwrap().len(), 1);
    assert_eq!(report["cases"][0]["passed"], true);
    assert_eq!(report["cases"][0]["name"], "write-result");
    assert!(report["cases"][0]["input_tokens"].as_u64().unwrap() > 0);
    assert!(!workspace.work_dir().join("result.txt").exists());

    let failing = workspace.command(&[
        "eval",
        "run",
        suite.to_str().unwrap(),
        "--provider",
        "anthropic",
        "--model",
        "mock-sonnet",
    ]);
    assert_eq!(
        failing.status.code(),
        Some(1),
        "stdout: {}",
        stdout(&failing)
    );
    let text = stdout(&failing);
    assert!(text.contains("PASS write-result"), "{text}");
    assert!(text.contains("FAIL missing-file"), "{text}");
    assert!(text.contains("does not exist"), "{text}");
    assert!(text.contains("1 passed, 1 failed"), "{text}");
    assert!(server.hits() >= 3);
}

#[test]
fn eval_rejects_bad_suites_and_unknown_names() {
    let workspace = Workspace::new("invalid");
    let traversal = workspace.write_suite(
        "bad-path.toml",
        "[[cases]]\nname = \"escape\"\nprompt = \"x\"\n[cases.files]\n\"../outside.txt\" = \"x\"\n[[cases.checks]]\ntype = \"file_exists\"\npath = \"ok.txt\"\n",
    );
    let output = workspace.command(&["eval", "run", traversal.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains(".."), "{}", stderr(&output));

    let no_checks = workspace.write_suite(
        "no-checks.toml",
        "[[cases]]\nname = \"unchecked\"\nprompt = \"x\"\n",
    );
    let output = workspace.command(&["eval", "run", no_checks.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("at least one check"),
        "{}",
        stderr(&output)
    );

    let duplicate = workspace.write_suite(
        "dupe.toml",
        "[[cases]]\nname = \"same\"\nprompt = \"x\"\n[[cases.checks]]\ntype = \"file_exists\"\npath = \"a\"\n[[cases]]\nname = \"same\"\nprompt = \"y\"\n[[cases.checks]]\ntype = \"file_exists\"\npath = \"b\"\n",
    );
    let output = workspace.command(&["eval", "run", duplicate.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("duplicate eval case"),
        "{}",
        stderr(&output)
    );

    let output = workspace.command(&["eval", "run", "nope"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("unknown eval suite"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn eval_core_suite_passes_with_demo_provider() {
    let workspace = Workspace::new("core-demo");
    let output = workspace.command(&["eval", "run", "core", "--demo"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("PASS write-file"), "{text}");
    assert!(text.contains("PASS edit-existing"), "{text}");
    assert!(text.contains("PASS run-command"), "{text}");
    assert!(text.contains("3 passed, 0 failed"), "{text}");
}

#[test]
fn eval_runs_project_suite_by_name_with_demo_provider() {
    let workspace = Workspace::new("demo");
    let dir = workspace.work_dir().join(".tippletree/evals");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("smoke.toml"),
        "name = \"smoke\"\n[[cases]]\nname = \"demo-reply\"\nprompt = \"show me a demo\"\nmax_turns = 4\n[[cases.checks]]\ntype = \"output_contains\"\ntext = \"Demo mode\"\n",
    )
    .unwrap();
    let output = workspace.command(&["eval", "run", "smoke", "--demo"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("PASS demo-reply"), "{text}");
    assert!(text.contains("1 passed, 0 failed"), "{text}");
    assert!(Path::new(&workspace.work_dir()).is_dir());
}

#[test]
fn eval_golden_suite_passes_offline() {
    let workspace = Workspace::new("golden");
    let started = std::time::Instant::now();
    let output = workspace.command(&["eval", "run", "golden", "--demo", "--json"]);
    let elapsed = started.elapsed();
    assert_eq!(
        output.status.code(),
        Some(0),
        "stdout: {}\nstderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let cases = report["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 7);
    for case in cases {
        assert_eq!(case["passed"], true, "case: {case}");
    }
    eprintln!("golden eval suite runtime: {:.3}s", elapsed.as_secs_f64());
}
