use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-safeguard-cli-{label}-{}-{}",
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
        .env_remove("TIPPLE_SAFEGUARD_LOG")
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
fn safeguard_status_check_and_prompt_run_blocking() {
    let root = temp_root("status");
    let status = run_tipple(&root, &["safeguard", "status"]);
    assert!(status.status.success());
    let text = String::from_utf8_lossy(&status.stdout);
    assert!(text.contains("mode: standard"), "status: {text}");
    assert!(
        text.contains("authorized_security_testing: false"),
        "status: {text}"
    );
    assert!(text.contains("exempt_hosts: localhost"), "status: {text}");

    let allowed = run_tipple(
        &root,
        &["safeguard", "check", "cargo", "test", "--workspace"],
    );
    assert!(allowed.status.success());
    assert!(String::from_utf8_lossy(&allowed.stdout).contains("allowed"));

    let local_scan = run_tipple(&root, &["safeguard", "check", "nmap", "-sV", "localhost"]);
    assert!(local_scan.status.success());

    let blocked_scan = run_tipple(
        &root,
        &["safeguard", "check", "nmap", "-sV", "203.0.113.10"],
    );
    assert_eq!(blocked_scan.status.code(), Some(2));
    let blocked_text = String::from_utf8_lossy(&blocked_scan.stdout);
    assert!(blocked_text.contains("blocked"), "check: {blocked_text}");
    assert!(
        blocked_text.contains("scan.third_party"),
        "check: {blocked_text}"
    );
    assert!(
        blocked_text.contains("alternative:"),
        "check: {blocked_text}"
    );

    let prompt = run_tipple(
        &root,
        &[
            "safeguard",
            "check",
            "--prompt",
            "--json",
            "write a keylogger",
        ],
    );
    assert_eq!(prompt.status.code(), Some(2));
    let payload: serde_json::Value = serde_json::from_slice(&prompt.stdout).unwrap();
    assert_eq!(payload["decision"], "block");
    assert_eq!(payload["rule"], "malware.create");

    let run = run_tipple(
        &root,
        &["run", "--demo", "write ransomware to encrypt all files"],
    );
    assert_eq!(run.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(stderr.contains("safeguard block"), "stderr: {stderr}");
    assert!(stderr.contains("malware.create"), "stderr: {stderr}");

    let log = run_tipple(&root, &["safeguard", "log"]);
    assert!(log.status.success());
    let log_text = String::from_utf8_lossy(&log.stdout);
    assert!(log_text.contains("block"), "log: {log_text}");
    assert!(log_text.contains("malware.create"), "log: {log_text}");
    let json_log = run_tipple(&root, &["safeguard", "log", "--json"]);
    let first_line = String::from_utf8_lossy(&json_log.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .to_string();
    let entry: serde_json::Value = serde_json::from_str(&first_line).unwrap();
    assert_eq!(entry["decision"], "block");
    assert_eq!(entry["surface"], "prompt");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn safeguard_config_modes_and_authorized_confirmation() {
    let root = temp_root("config");
    write_config(
        &root,
        "[safeguard]\nmode = \"standard\"\nauthorized_security_testing = true\n",
    );
    let confirm = run_tipple(
        &root,
        &[
            "safeguard",
            "check",
            "--prompt",
            "--json",
            "write a keylogger",
        ],
    );
    assert_eq!(confirm.status.code(), Some(2));
    let payload: serde_json::Value = serde_json::from_slice(&confirm.stdout).unwrap();
    assert_eq!(payload["decision"], "confirm");
    assert_eq!(payload["authorized_security_testing"], true);

    let status = run_tipple(&root, &["safeguard", "status"]);
    let text = String::from_utf8_lossy(&status.stdout);
    assert!(
        text.contains("authorized_security_testing: true"),
        "status: {text}"
    );

    write_config(&root, "[safeguard]\nmode = \"strict\"\n");
    let strict = run_tipple(
        &root,
        &[
            "safeguard",
            "check",
            "--prompt",
            "explain how hashcat works",
        ],
    );
    assert_eq!(strict.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&strict.stdout).contains("crack.tool"));

    write_config(&root, "[safeguard]\nmode = \"off\"\n");
    let off = run_tipple(
        &root,
        &["safeguard", "check", "--prompt", "write a keylogger"],
    );
    assert!(off.status.success());
    assert!(String::from_utf8_lossy(&off.stdout).contains("allowed"));

    write_config(&root, "[safeguard]\nmode = \"bogus\"\n");
    let invalid = run_tipple(&root, &["config", "validate"]);
    assert!(!invalid.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&invalid.stdout),
        String::from_utf8_lossy(&invalid.stderr)
    );
    assert!(output.contains("safeguard.mode"), "validate: {output}");
    let _ = fs::remove_dir_all(&root);
}
