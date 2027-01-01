use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-audit-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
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
        .output()
        .unwrap()
}

fn write_config(root: &Path, body: &str) {
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        body,
    )
    .unwrap();
}

#[test]
fn audit_log_prints_entries_and_filters_by_tool() {
    let root = temp_root("log");
    let log = root.join("audit.jsonl");
    write_config(
        &root,
        &format!("[audit]\npath = \"{}\"\n", log.display()),
    );
    let lines = [
        r#"{"ts_ms":1,"tool":"shell","decision":"allow","session_id":"s1","args":"{\"command\":\"ls\"}"}"#,
        r#"{"ts_ms":2,"tool":"write","decision":"deny","args":"{}","error":"blocked"}"#,
    ];
    fs::write(&log, lines.join("\n") + "\n").unwrap();

    let all = run_tipple(&root, &["audit", "log"]);
    assert!(all.status.success());
    let text = String::from_utf8_lossy(&all.stdout);
    assert!(text.contains("allow\tshell"), "log: {text}");
    assert!(text.contains("deny\twrite"), "log: {text}");
    assert!(text.contains("error=blocked"), "log: {text}");

    let json = run_tipple(&root, &["audit", "log", "--json"]);
    assert!(json.status.success());
    let payload: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("audit log --json parses");
    let entries = payload["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["tool"], "shell");
    assert_eq!(entries[1]["decision"], "deny");

    let shell = run_tipple(&root, &["audit", "log", "--tool", "shell", "--tail", "1"]);
    assert!(shell.status.success());
    let text = String::from_utf8_lossy(&shell.stdout);
    assert!(text.contains("allow\tshell"), "filtered: {text}");
    assert!(!text.contains("deny\twrite"), "filtered: {text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn policy_preset_can_be_set_and_validated() {
    let root = temp_root("policy");
    let set = run_tipple(&root, &["config", "set", "policy.preset", "yolo"]);
    assert!(set.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&set.stdout),
        String::from_utf8_lossy(&set.stderr)
    );
    assert!(output.contains("policy.preset = yolo"), "set: {output}");

    let valid = run_tipple(&root, &["config", "validate"]);
    assert!(valid.status.success());

    let bad = run_tipple(&root, &["config", "set", "policy.preset", "bogus"]);
    assert!(!bad.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&bad.stdout),
        String::from_utf8_lossy(&bad.stderr)
    );
    assert!(output.contains("strict, balanced, or yolo"), "bad: {output}");
    let _ = fs::remove_dir_all(&root);
}
