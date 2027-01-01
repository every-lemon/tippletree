use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Protocol {
    Anthropic,
    OpenAi,
}

struct MockServer {
    port: u16,
    stop: Arc<AtomicBool>,
    hits: Arc<AtomicUsize>,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start(protocol: Protocol) -> Self {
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
                        let _ = handle_connection(stream, protocol, index);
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

fn handle_connection(
    mut stream: TcpStream,
    protocol: Protocol,
    index: usize,
) -> std::io::Result<()> {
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
        if let Some(position) = find_header_end(&buffer) {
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
    let body = match protocol {
        Protocol::Anthropic => anthropic_sse(index),
        Protocol::OpenAi => openai_sse(index),
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-cache\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()?;
    Ok(())
}

fn find_header_end(buffer: &[u8]) -> Option<usize> {
    buffer.windows(4).position(|window| window == b"\r\n\r\n")
}

fn anthropic_sse(index: usize) -> String {
    let mut events = String::new();
    if index == 0 {
        let args = serde_json::json!({
            "path": "smoke.txt",
            "content": "written by the anthropic mock\n"
        })
        .to_string();
        events.push_str("data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":12,\"output_tokens\":0}}}\n\n");
        events.push_str("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n");
        events.push_str("data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"planning the edit\"}}\n\n");
        events.push_str("data: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
        events.push_str("data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_1\",\"name\":\"write\",\"input\":{}}}\n\n");
        events.push_str(&format!(
            "data: {}\n\n",
            serde_json::json!({
                "type": "content_block_delta",
                "index": 1,
                "delta": {"type": "input_json_delta", "partial_json": args}
            })
        ));
        events.push_str("data: {\"type\":\"content_block_stop\",\"index\":1}\n\n");
        events.push_str("data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":6}}\n\n");
        events.push_str("data: {\"type\":\"message_stop\"}\n\n");
    } else {
        events.push_str("data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":20,\"output_tokens\":0}}}\n\n");
        events.push_str("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n");
        events.push_str("data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"All done via mock.\"}}\n\n");
        events.push_str("data: {\"type\":\"content_block_stop\",\"index\":0}\n\n");
        events.push_str("data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":5}}\n\n");
        events.push_str("data: {\"type\":\"message_stop\"}\n\n");
    }
    events
}

fn openai_sse(index: usize) -> String {
    let mut events = String::new();
    if index == 0 {
        let args = serde_json::json!({
            "path": "smoke-openai.txt",
            "content": "written by the openai mock\n"
        })
        .to_string();
        events.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{\"reasoning_content\":\"thinking\"}}]}\n\n");
        events.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"type\":\"function\",\"function\":{\"name\":\"write\",\"arguments\":\"\"}}]}}]}\n\n");
        events.push_str(&format!(
            "data: {}\n\n",
            serde_json::json!({
                "choices": [{
                    "index": 0,
                    "delta": {
                        "tool_calls": [{
                            "index": 0,
                            "function": {"arguments": args}
                        }]
                    }
                }]
            })
        ));
        events.push_str(
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
        );
        events.push_str("data: [DONE]\n\n");
    } else {
        events.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"OpenAI mock complete\"}}]}\n\n");
        events.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":18,\"completion_tokens\":4}}\n\n");
        events.push_str("data: [DONE]\n\n");
    }
    events
}

struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "tipple-smoke-{label}-{}-{}",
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

    fn state_dir(&self) -> PathBuf {
        self.root.join("state")
    }

    fn work_dir(&self) -> PathBuf {
        self.root.join("work")
    }

    fn write_config(&self, contents: &str) {
        std::fs::write(self.config_dir().join("tippletree/config.toml"), contents).unwrap();
    }

    fn command(&self, args: &[&str]) -> std::process::Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_tipple"));
        command
            .args(args)
            .env("XDG_CONFIG_HOME", self.config_dir())
            .env("XDG_STATE_HOME", self.state_dir())
            .env("HOME", &self.root)
            .env_remove("ANTHROPIC_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("TIPPLETREE_DEMO");
        command.output().expect("run tipple binary")
    }

    fn sessions(&self) -> Vec<PathBuf> {
        let dir = self.state_dir().join("tippletree/sessions");
        match std::fs::read_dir(dir) {
            Ok(entries) => entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("jsonl"))
                .collect(),
            Err(_) => Vec::new(),
        }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

#[test]
fn anthropic_stream_writes_file_and_persists_session() {
    let server = MockServer::start(Protocol::Anthropic);
    let workspace = Workspace::new("anthropic");
    workspace.write_config(&format!(
        "[providers.anthropic]\napi_key = \"test-key\"\nbase_url = \"{}\"\n\n[tools]\ndefault = \"allow\"\n",
        server.base_url()
    ));
    let output = workspace.command(&[
        "run",
        "--provider",
        "anthropic",
        "--model",
        "mock-sonnet",
        "--cwd",
        workspace.work_dir().to_str().unwrap(),
        "write the smoke file",
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("→ write"), "stdout: {out}");
    assert!(out.contains("✓ write"), "stdout: {out}");
    assert!(out.contains("All done via mock."), "stdout: {out}");
    assert!(out.contains("tokens"), "stdout: {out}");
    assert_eq!(server.hits(), 2, "expected two provider requests");
    let written = std::fs::read_to_string(workspace.work_dir().join("smoke.txt")).unwrap();
    assert_eq!(written, "written by the anthropic mock\n");
    let sessions = workspace.sessions();
    assert_eq!(
        sessions.len(),
        1,
        "expected a session file in the state dir"
    );
    let contents = std::fs::read_to_string(&sessions[0]).unwrap();
    assert!(contents.contains("write the smoke file"));
}

#[test]
fn openai_compatible_stream_writes_file_and_finishes() {
    let server = MockServer::start(Protocol::OpenAi);
    let workspace = Workspace::new("openai");
    workspace.write_config(&format!(
        "[providers.openai]\napi_key = \"test-key\"\nbase_url = \"{}/v1\"\n\n[tools]\ndefault = \"allow\"\n",
        server.base_url()
    ));
    let output = workspace.command(&[
        "run",
        "--provider",
        "openai",
        "--model",
        "mock-gpt",
        "--cwd",
        workspace.work_dir().to_str().unwrap(),
        "write the openai smoke file",
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("→ write"), "stdout: {out}");
    assert!(out.contains("OpenAI mock complete"), "stdout: {out}");
    assert_eq!(server.hits(), 2, "expected two provider requests");
    let written = std::fs::read_to_string(workspace.work_dir().join("smoke-openai.txt")).unwrap();
    assert_eq!(written, "written by the openai mock\n");
    assert_eq!(workspace.sessions().len(), 1);
}

#[test]
fn json_mode_emits_event_stream_lines() {
    let server = MockServer::start(Protocol::Anthropic);
    let workspace = Workspace::new("json");
    workspace.write_config(&format!(
        "[providers.anthropic]\napi_key = \"test-key\"\nbase_url = \"{}\"\n\n[tools]\ndefault = \"allow\"\n",
        server.base_url()
    ));
    let output = workspace.command(&[
        "run",
        "--json",
        "--provider",
        "anthropic",
        "--model",
        "mock-sonnet",
        "--cwd",
        workspace.work_dir().to_str().unwrap(),
        "emit json events",
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    let mut kinds: Vec<String> = Vec::new();
    for line in out.lines().filter(|line| !line.trim().is_empty()) {
        let value: serde_json::Value = serde_json::from_str(line)
            .unwrap_or_else(|err| panic!("bad event line: {line} ({err})"));
        if let Some(map) = value.as_object() {
            if let Some((key, _)) = map.iter().next() {
                kinds.push(key.clone());
            }
        }
    }
    assert!(kinds.contains(&"TextDelta".to_string()), "kinds: {kinds:?}");
    assert!(kinds.contains(&"ToolStart".to_string()), "kinds: {kinds:?}");
    assert!(
        kinds.contains(&"ToolOutput".to_string()),
        "kinds: {kinds:?}"
    );
    assert!(kinds.contains(&"Done".to_string()), "kinds: {kinds:?}");
    assert!(workspace.work_dir().join("smoke.txt").is_file());
}

#[test]
fn demo_mode_runs_offline_without_api_keys() {
    let workspace = Workspace::new("demo");
    let output = workspace.command(&[
        "run",
        "--demo",
        "--cwd",
        workspace.work_dir().to_str().unwrap(),
        "show me a demo",
    ]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("→ write"), "stdout: {out}");
    assert!(out.contains("→ read"), "stdout: {out}");
    assert!(out.contains("## Demo complete"), "stdout: {out}");
    let demo_file = std::fs::read_to_string(workspace.work_dir().join("tipple-demo.md")).unwrap();
    assert!(demo_file.contains("TippleTree demo"));

    let mut command = Command::new(env!("CARGO_BIN_EXE_tipple"));
    let env_output = command
        .args([
            "run",
            "--json",
            "--cwd",
            workspace.work_dir().to_str().unwrap(),
            "demo via env",
        ])
        .env("XDG_CONFIG_HOME", workspace.config_dir())
        .env("XDG_STATE_HOME", workspace.state_dir())
        .env("HOME", &workspace.root)
        .env("TIPPLETREE_DEMO", "1")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .expect("run tipple binary");
    assert_eq!(env_output.status.code(), Some(0));
    let env_stdout = stdout(&env_output);
    assert!(env_stdout.contains("\"TextDelta\""));
    assert!(env_stdout.contains("ReasoningDelta"));
}

#[test]
fn undo_lists_and_reverts_the_latest_checkpoint() {
    let workspace = Workspace::new("undo");
    let demo = workspace.command(&[
        "run",
        "--demo",
        "--cwd",
        workspace.work_dir().to_str().unwrap(),
        "demo undo",
    ]);
    assert_eq!(demo.status.code(), Some(0), "stderr: {}", stderr(&demo));
    let demo_file = workspace.work_dir().join("tipple-demo.md");
    assert!(demo_file.is_file());

    let listed = workspace.command(&["undo", "--list"]);
    assert_eq!(listed.status.code(), Some(0), "stderr: {}", stderr(&listed));
    let listing = stdout(&listed);
    assert!(listing.contains("write"), "listing: {listing}");
    assert!(listing.contains("tipple-demo.md"), "listing: {listing}");

    let undo = workspace.command(&["undo"]);
    assert_eq!(undo.status.code(), Some(0), "stderr: {}", stderr(&undo));
    assert!(stdout(&undo).contains("removed"), "undo: {}", stdout(&undo));
    assert!(!demo_file.exists());

    let after = workspace.command(&["undo", "--list"]);
    assert!(stdout(&after).contains("no checkpoints"));
}

#[test]
fn skills_list_and_show_work_from_project_and_user_dirs() {
    let workspace = Workspace::new("skills");
    let user_skill = workspace.config_dir().join("tippletree/skills/deploy");
    std::fs::create_dir_all(&user_skill).unwrap();
    std::fs::write(
        user_skill.join("SKILL.md"),
        "---\nname: deploy\ndescription: Ship a release\n---\nRun the release checklist.\n",
    )
    .unwrap();
    let project_skill = workspace.work_dir().join(".tippletree/skills/reviewer");
    std::fs::create_dir_all(&project_skill).unwrap();
    std::fs::write(
        project_skill.join("SKILL.md"),
        "---\nname: reviewer\ndescription: Review a diff\n---\nRead the diff carefully.\n",
    )
    .unwrap();

    let mut list = Command::new(env!("CARGO_BIN_EXE_tipple"));
    let listed = list
        .args(["skills"])
        .current_dir(workspace.work_dir())
        .env("XDG_CONFIG_HOME", workspace.config_dir())
        .env("XDG_STATE_HOME", workspace.state_dir())
        .env("HOME", &workspace.root)
        .output()
        .expect("run tipple skills");
    assert_eq!(listed.status.code(), Some(0), "stderr: {}", stderr(&listed));
    let listing = stdout(&listed);
    assert!(
        listing.contains("reviewer  Review a diff"),
        "listing: {listing}"
    );
    assert!(listing.contains("[project]"), "listing: {listing}");
    assert!(
        listing.contains("deploy  Ship a release"),
        "listing: {listing}"
    );
    assert!(listing.contains("[user]"), "listing: {listing}");

    let mut show = Command::new(env!("CARGO_BIN_EXE_tipple"));
    let shown = show
        .args(["skills", "show", "reviewer"])
        .current_dir(workspace.work_dir())
        .env("XDG_CONFIG_HOME", workspace.config_dir())
        .env("XDG_STATE_HOME", workspace.state_dir())
        .env("HOME", &workspace.root)
        .output()
        .expect("run tipple skills show");
    assert_eq!(shown.status.code(), Some(0), "stderr: {}", stderr(&shown));
    let instructions = stdout(&shown);
    assert!(instructions.contains("# Skill: reviewer"));
    assert!(instructions.contains("Read the diff carefully."));

    let mut missing = Command::new(env!("CARGO_BIN_EXE_tipple"));
    let unknown = missing
        .args(["skills", "show", "nope"])
        .current_dir(workspace.work_dir())
        .env("XDG_CONFIG_HOME", workspace.config_dir())
        .env("XDG_STATE_HOME", workspace.state_dir())
        .env("HOME", &workspace.root)
        .output()
        .expect("run tipple skills show unknown");
    assert_eq!(unknown.status.code(), Some(1));
    assert!(stderr(&unknown).contains("unknown skill: nope"));
}

#[test]
fn sessions_search_export_import_and_prune() {
    let workspace = Workspace::new("sessions");
    let demo = workspace.command(&[
        "run",
        "--demo",
        "--cwd",
        workspace.work_dir().to_str().unwrap(),
        "demo sessions",
    ]);
    assert_eq!(demo.status.code(), Some(0), "stderr: {}", stderr(&demo));

    let listing = workspace.command(&["sessions"]);
    let first_line = stdout(&listing);
    let id = first_line
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .find(|token| token.len() == 17 && token.chars().all(|ch| ch.is_ascii_hexdigit()))
        .unwrap_or("")
        .to_string();
    assert_eq!(id.len(), 17, "unexpected session id in: {first_line}");

    let search = workspace.command(&["sessions", "--search", "Demo complete"]);
    assert_eq!(search.status.code(), Some(0), "stderr: {}", stderr(&search));
    let found = stdout(&search);
    assert!(found.contains(&id), "search: {found}");
    assert!(found.contains("Demo complete"), "search: {found}");

    let export_md = workspace.command(&["sessions", "export", &id, "--format", "md"]);
    assert_eq!(export_md.status.code(), Some(0));
    assert!(stdout(&export_md).contains("Demo complete"));

    let dump = workspace.root.join("dump.json");
    let export_json = workspace.command(&[
        "sessions",
        "export",
        &id,
        "--format",
        "json",
        "-o",
        dump.to_str().unwrap(),
    ]);
    assert_eq!(
        export_json.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&export_json)
    );
    let imported = workspace.command(&["sessions", "import", dump.to_str().unwrap()]);
    assert_eq!(
        imported.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&imported)
    );
    assert!(stdout(&imported).starts_with("imported session "));

    let after_import = stdout(&workspace.command(&["sessions"]));
    assert!(
        after_import.lines().count() >= 2,
        "sessions: {after_import}"
    );

    let pruned = workspace.command(&["sessions", "prune", "--older-than", "0"]);
    assert_eq!(pruned.status.code(), Some(0), "stderr: {}", stderr(&pruned));
    assert!(stdout(&pruned).contains("pruned"));
    let empty = stdout(&workspace.command(&["sessions"]));
    assert!(empty.contains("no saved sessions"));
}

#[allow(dead_code)]
fn assert_exists(path: &Path) {
    assert!(path.exists(), "expected {} to exist", path.display());
}
