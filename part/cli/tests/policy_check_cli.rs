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
fn policy_check_dry_runs_git_tool_calls() {
    let root = temp_root("tool");
    write_config(
        &root,
        r#"
[[policy.rules]]
action = "exec"
pattern = "git push*"
decision = "deny"

[[policy.rules]]
action = "write"
pattern = "secrets/**"
decision = "deny"
"#,
    );

    let push = run_tipple(
        &root,
        &[
            "policy",
            "check",
            "--tool",
            "git_sync",
            "--args",
            "{\"action\":\"push\"}",
        ],
    );
    assert_eq!(push.status.code(), Some(0), "{}", stderr(&push));
    let text = stdout(&push);
    assert!(text.contains("decision: deny"), "{text}");
    assert!(text.contains("target: git push"), "{text}");

    let stage = run_tipple(
        &root,
        &[
            "policy",
            "check",
            "--tool",
            "git_stage",
            "--args",
            "{\"paths\":[\"secrets/token.txt\"]}",
        ],
    );
    let text = stdout(&stage);
    assert!(text.contains("decision: deny"), "{text}");
    assert!(text.contains("secrets/token.txt"), "{text}");

    let json = run_tipple(
        &root,
        &[
            "policy",
            "check",
            "--tool",
            "git_reset",
            "--args",
            "{\"action\":\"hard\",\"target\":\"HEAD~1\"}",
            "--json",
        ],
    );
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed["target"].as_str(), Some("git reset --hard HEAD~1"));
    assert!(parsed["decision"].is_null());

    let unmapped = run_tipple(&root, &["policy", "check", "--tool", "todo"]);
    assert!(
        stdout(&unmapped).contains("not covered by policy rules"),
        "{}",
        stdout(&unmapped)
    );
    let _ = fs::remove_dir_all(&root);
}
