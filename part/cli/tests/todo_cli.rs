use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-todo-cli-{label}-{}-{}",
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
        .env_remove("TIPPLETREE_PROFILE")
        .output()
        .unwrap()
}

fn seed_session(root: &Path) -> String {
    let store =
        tipple_session::SessionStore::new(root.join("state").join("tippletree").join("sessions"));
    let session = store
        .create_with_id("todo-cli", "/work", "test-model")
        .expect("create session");
    session
        .set_todos(&[
            tipple_session::SessionTodo {
                id: "tests".to_string(),
                content: "write tests".to_string(),
                status: "pending".to_string(),
                depends_on: vec!["impl".to_string()],
            },
            tipple_session::SessionTodo {
                id: "impl".to_string(),
                content: "implement it".to_string(),
                status: "pending".to_string(),
                depends_on: Vec::new(),
            },
        ])
        .expect("save todos");
    "todo-cli".to_string()
}

#[test]
fn todo_prints_the_dependency_graph() {
    let root = temp_root("graph");
    let id = seed_session(&root);
    let output = run_tipple(&root, &["todo", "--session", &id]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("session todo-cli"), "{stdout}");
    let impl_pos = stdout.find("impl [pending] implement it").unwrap();
    let tests_pos = stdout.find("tests [pending] write tests").unwrap();
    assert!(impl_pos < tests_pos, "{stdout}");
    assert!(stdout.contains("Ready: impl"), "{stdout}");
    assert!(
        stdout.contains("Blocked: tests (waiting on impl)"),
        "{stdout}"
    );
    let json = run_tipple(&root, &["todo", "--session", &id, "--json"]);
    let stdout = String::from_utf8_lossy(&json.stdout).into_owned();
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["session"], "todo-cli");
    assert_eq!(value["order"], serde_json::json!(["impl", "tests"]));
    assert_eq!(value["ready"], serde_json::json!(["impl"]));
    assert_eq!(value["items"][0]["blocked_by"], serde_json::json!(["impl"]));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn todo_without_sessions_reports_an_error() {
    let root = temp_root("empty");
    let output = run_tipple(&root, &["todo"]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(!output.status.success(), "{stderr}");
    assert!(stderr.contains("no saved sessions"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}
