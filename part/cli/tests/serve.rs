use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-serve-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(root.join("config")).unwrap();
    std::fs::create_dir_all(root.join("state")).unwrap();
    std::fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn spawn_serve(root: &Path, extra: &[&str]) -> (Child, ChildStdin, Receiver<String>) {
    let mut args: Vec<&str> = vec!["serve"];
    args.extend_from_slice(extra);
    let mut child = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(&args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_DEMO", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn tipple serve");
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            match line {
                Ok(line) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    (child, stdin, rx)
}

fn send(stdin: &mut ChildStdin, message: &Value) {
    let line = serde_json::to_string(message).unwrap();
    stdin.write_all(line.as_bytes()).unwrap();
    stdin.write_all(b"\n").unwrap();
    stdin.flush().unwrap();
}

fn recv(rx: &Receiver<String>) -> Value {
    let line = rx
        .recv_timeout(Duration::from_secs(15))
        .unwrap_or_else(|_| panic!("timed out waiting for server output"));
    serde_json::from_str(&line).unwrap_or_else(|err| panic!("invalid JSON line {line:?}: {err}"))
}

fn wait_exit(child: &mut Child) -> std::process::ExitStatus {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("tipple serve did not exit after stdin closed");
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn serve_streams_demo_turn_and_exits_on_eof() {
    let root = temp_root("turn");
    let (mut child, mut stdin, rx) = spawn_serve(&root, &["--demo"]);

    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"clientInfo":{"name":"test"}}}),
    );
    let init = recv(&rx);
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["capabilities"]["permissions"], true);

    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd": root.join("work")}}),
    );
    let new_session = recv(&rx);
    assert_eq!(new_session["id"], 2);
    let session_id = new_session["result"]["sessionId"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(new_session["result"]["provider"], "demo");
    assert_eq!(new_session["result"]["agent"], "general");

    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId": session_id, "input": "run the demo"}}),
    );

    let mut notifications = Vec::new();
    let mut permission_tools = Vec::new();
    let final_response = loop {
        let message = recv(&rx);
        if message.get("method") == Some(&json!("permission/request")) {
            permission_tools.push(message["params"]["tool"].as_str().unwrap_or("").to_string());
            let request_id = message["id"].clone();
            send(
                &mut stdin,
                &json!({"jsonrpc":"2.0","id": request_id, "result": "allow_once"}),
            );
            continue;
        }
        if message.get("id") == Some(&json!(3)) {
            assert!(message.get("method").is_none());
            break message;
        }
        if let Some(method) = message.get("method").and_then(Value::as_str) {
            notifications.push(method.to_string());
        }
    };
    assert!(
        permission_tools.iter().any(|tool| tool == "write"),
        "expected server to ask for approval instead of auto-allowing, saw {permission_tools:?}"
    );
    assert!(notifications.iter().any(|method| method == "message/delta"));
    assert!(notifications.iter().any(|method| method == "tool/start"));
    assert_eq!(final_response["result"]["stopReason"], "end_turn");
    assert!(root.join("work").join("tipple-demo.md").exists());

    drop(stdin);
    let status = wait_exit(&mut child);
    assert!(status.success(), "expected clean exit, got {status:?}");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn serve_honours_agent_flag_for_new_sessions() {
    let root = temp_root("agent");
    let (mut child, mut stdin, rx) = spawn_serve(&root, &["--agent", "plan"]);

    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
    );
    let init = recv(&rx);
    assert_eq!(init["id"], 1);

    send(
        &mut stdin,
        &json!({"jsonrpc":"2.0","id":2,"method":"session/new","params":{}}),
    );
    let new_session = recv(&rx);
    assert_eq!(new_session["id"], 2);
    assert_eq!(new_session["result"]["agent"], "plan");

    drop(stdin);
    let status = wait_exit(&mut child);
    assert!(status.success(), "expected clean exit, got {status:?}");
    let _ = std::fs::remove_dir_all(&root);
}
