use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-approvals-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn write_log(root: &Path) {
    let lines = [
        r#"{"timestamp_ms":1,"tool":"shell","pattern":"cargo *","decision":"allow_once","source":"tui"}"#,
        r#"{"timestamp_ms":2,"tool":"shell","pattern":"cargo *","decision":"always_allow","source":"tui"}"#,
        r#"{"timestamp_ms":3,"tool":"shell","pattern":"cargo *","decision":"allow_once","source":"server"}"#,
        r#"{"timestamp_ms":4,"tool":"shell","pattern":"rm *","decision":"deny","source":"tui"}"#,
    ];
    fs::write(
        root.join("state")
            .join("tippletree")
            .join("approvals.jsonl"),
        format!("{}\n", lines.join("\n")),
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
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

#[test]
fn approvals_report_suggests_rules_from_repeated_approvals() {
    let root = temp_root("report");
    write_log(&root);
    let output = run_tipple(&root, &["approvals", "--threshold", "3"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("approvals: 4 recorded"), "{stdout}");
    assert!(
        stdout.contains("shell `cargo *` approved 3 times"),
        "{stdout}"
    );
    assert!(stdout.contains("[tools.rules.shell]"), "{stdout}");
    assert!(stdout.contains("\"cargo *\" = \"allow\""), "{stdout}");
    assert!(!stdout.contains("rm *"), "{stdout}");
    let json = run_tipple(&root, &["approvals", "--json"]);
    let stdout = String::from_utf8_lossy(&json.stdout).into_owned();
    assert!(json.status.success(), "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["total"], 4);
    assert_eq!(value["denied"], 1);
    assert_eq!(value["suggestions"][0]["pattern"], "cargo *");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn approvals_apply_writes_rules_and_clear_removes_log() {
    let root = temp_root("apply");
    write_log(&root);
    let applied = run_tipple(&root, &["approvals", "--apply"]);
    let stdout = String::from_utf8_lossy(&applied.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&applied.stderr).into_owned();
    assert!(applied.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("applied 1 policy rule"), "{stdout}");
    let config_path = root.join("config").join("tippletree").join("config.toml");
    let saved = fs::read_to_string(&config_path).unwrap();
    assert!(saved.contains("[tools.rules.shell]"), "{saved}");
    assert!(saved.contains("\"cargo *\" = \"allow\""), "{saved}");
    let again = run_tipple(&root, &["approvals"]);
    let stdout = String::from_utf8_lossy(&again.stdout).into_owned();
    assert!(stdout.contains("no policy rules suggested"), "{stdout}");
    let cleared = run_tipple(&root, &["approvals", "--clear"]);
    assert!(cleared.status.success());
    assert!(!root
        .join("state")
        .join("tippletree")
        .join("approvals.jsonl")
        .exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn approvals_handles_a_missing_log_and_does_not_apply_without_suggestions() {
    let root = temp_root("empty");
    let report = run_tipple(&root, &["approvals"]);
    let stdout = String::from_utf8_lossy(&report.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&report.stderr).into_owned();
    assert!(report.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("approvals: 0 recorded"), "{stdout}");
    assert!(stdout.contains("no policy rules suggested"), "{stdout}");
    let applied = run_tipple(&root, &["approvals", "--apply"]);
    let stdout = String::from_utf8_lossy(&applied.stdout).into_owned();
    assert!(applied.status.success(), "{stdout}");
    assert!(stdout.contains("no policy rules suggested"), "{stdout}");
    let saved = fs::read_to_string(root.join("config").join("tippletree").join("config.toml"))
        .unwrap_or_default();
    assert!(!saved.contains("[tools.rules.shell]"), "{saved}");
    let cleared = run_tipple(&root, &["approvals", "--clear"]);
    let stdout = String::from_utf8_lossy(&cleared.stdout).into_owned();
    assert!(cleared.status.success(), "{stdout}");
    assert!(stdout.contains("no approval log to clear"), "{stdout}");
    let json = run_tipple(&root, &["approvals", "--json"]);
    let stdout = String::from_utf8_lossy(&json.stdout).into_owned();
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["total"], 0);
    assert!(value["suggestions"].as_array().unwrap().is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn approvals_threshold_above_the_observed_count_suggests_nothing() {
    let root = temp_root("threshold");
    write_log(&root);
    let output = run_tipple(&root, &["approvals", "--threshold", "9"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("approvals: 4 recorded"), "{stdout}");
    assert!(stdout.contains("no policy rules suggested"), "{stdout}");
    assert!(stdout.contains("need at least 9 approvals"), "{stdout}");
    let _ = fs::remove_dir_all(&root);
}
