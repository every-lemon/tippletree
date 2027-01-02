use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-policy-check-{label}-{}-{}",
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

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

#[test]
fn policy_check_reports_deny_allow_and_no_rule() {
    let root = temp_root("check");
    write_config(
        &root,
        r#"
[[policy.rules]]
name = "no-private-keys"
action = "write"
pattern = "**/*.pem"
decision = "deny"
reason = "private keys must stay untouched"

[[policy.rules]]
action = "write"
pattern = "src/**"
decision = "allow"

[[policy.rules]]
action = "exec"
pattern = "git push*"
decision = "deny"
"#,
    );

    let output = run_tipple(&root, &["policy", "check", "write", "certs/server.pem"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("decision: deny"), "{text}");
    assert!(text.contains("no-private-keys"), "{text}");
    assert!(text.contains("private keys must stay untouched"), "{text}");

    let output = run_tipple(&root, &["policy", "check", "write", "src/lib.rs"]);
    let text = stdout(&output);
    assert!(text.contains("decision: allow"), "{text}");
    assert!(text.contains("write src/**"), "{text}");

    let output = run_tipple(&root, &["policy", "check", "read", "src/lib.rs"]);
    let text = stdout(&output);
    assert!(text.contains("decision: no rule matched"), "{text}");

    let output = run_tipple(
        &root,
        &["policy", "check", "exec", "git push origin main", "--json"],
    );
    let body: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(body["decision"], "deny");
    assert_eq!(body["pattern"], "git push*");
    assert_eq!(body["action"], "exec");
}

#[test]
fn policy_check_rejects_unknown_actions_and_bad_rules() {
    let root = temp_root("invalid");
    write_config(
        &root,
        r#"
[[policy.rules]]
action = "delete"
pattern = "src/**"
decision = "deny"
"#,
    );
    let output = run_tipple(&root, &["policy", "check", "write", "src/lib.rs"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("policy.rules[0]"),
        "{}",
        stderr(&output)
    );
    let output = run_tipple(&root, &["config", "validate"]);
    let combined = format!("{}{}", stdout(&output), stderr(&output));
    assert!(combined.contains("policy.rules[0]"), "{combined}");
}

#[test]
fn policy_explain_reports_matching_rule_and_allowlist_entries() {
    let root = temp_root("explain");
    write_config(
        &root,
        r#"
[[policy.rules]]
action = "exec"
pattern = "git push*"
decision = "deny"
reason = "pushes go through review"

[policy]
shell_allowlist_mode = true
shell_allowlist = ["cargo test"]
"#,
    );

    let output = run_tipple(&root, &["policy", "explain", "git push origin main"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("decision: deny"), "{text}");
    assert!(text.contains("git push*"), "{text}");
    assert!(text.contains("pushes go through review"), "{text}");

    let output = run_tipple(&root, &["policy", "explain", "cargo test --workspace"]);
    let text = stdout(&output);
    assert!(text.contains("decision: allow"), "{text}");
    assert!(text.contains("shell allowlist `cargo test`"), "{text}");

    let output = run_tipple(&root, &["policy", "explain", "rm -rf /tmp/x"]);
    let text = stdout(&output);
    assert!(text.contains("decision: ask"), "{text}");
    assert!(
        text.contains("no rule or allowlist entry matched"),
        "{text}"
    );

    let output = run_tipple(
        &root,
        &["policy", "explain", "cargo test --workspace", "--json"],
    );
    let body: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(body["decision"], "allow");
    assert_eq!(body["action"], "exec");
    assert_eq!(body["allowlist_mode"], true);
    assert_eq!(body["pattern"], "cargo test");
}

#[test]
fn policy_set_preset_writes_user_config_and_reports_changes() {
    let root = temp_root("set-preset");
    write_config(&root, "config_version = 1\n");

    let output = run_tipple(&root, &["policy", "set-preset", "strict"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("preset: balanced -> strict"), "{text}");
    assert!(
        text.contains("safeguard.mode: standard -> strict"),
        "{text}"
    );
    assert!(text.contains("subagents.enabled: true -> false"), "{text}");
    let written =
        fs::read_to_string(root.join("config").join("tippletree").join("config.toml")).unwrap();
    assert!(written.contains("preset = \"strict\""), "{written}");

    let output = run_tipple(&root, &["policy", "set-preset", "yolo", "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let body: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(body["preset"], "yolo");
    assert_eq!(body["layer"], "user");
    assert!(body["changes"].is_array(), "{body}");
}

#[test]
fn policy_set_preset_updates_project_policy_when_present() {
    let root = temp_root("set-preset-project");
    write_config(&root, "config_version = 1\n");
    let project_dir = root.join("work").join(".tippletree");
    fs::create_dir_all(&project_dir).unwrap();
    let policy_file = project_dir.join("policy.toml");
    fs::write(&policy_file, "[policy]\npreset = \"balanced\"\n").unwrap();

    let output = run_tipple(&root, &["policy", "set-preset", "strict", "--json"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let body: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(body["layer"], "project");
    assert_eq!(body["target"], policy_file.display().to_string());
    assert_eq!(body["preset"], "strict");
    let written = fs::read_to_string(&policy_file).unwrap();
    assert!(written.contains("preset = \"strict\""), "{written}");
}

#[test]
fn policy_set_preset_rejects_unknown_preset() {
    let root = temp_root("set-preset-unknown");
    write_config(&root, "config_version = 1\n");

    let output = run_tipple(&root, &["policy", "set-preset", "loose"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("unknown preset"),
        "{}",
        stderr(&output)
    );
}
