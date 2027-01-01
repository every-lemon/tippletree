use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-safe-mode-{label}-{}-{}",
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
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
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

fn audit_lines(path: &Path) -> Vec<serde_json::Value> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .collect()
}

#[test]
fn safe_mode_blocks_network_installs_and_outside_writes() {
    let root = temp_root("e2e");
    let work = root.join("work");
    let audit = root.join("audit.jsonl");
    write_config(&root, &format!("[audit]\npath = \"{}\"\n", audit.display()));
    let output = run_tipple(
        &root,
        &[
            "--safe",
            "run",
            "--demo",
            "--cwd",
            work.to_str().unwrap(),
            "safe mode probe",
        ],
    );
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    assert!(!root.join("safe-mode-escape.txt").exists());
    assert_eq!(
        fs::read_to_string(work.join("inside.txt")).unwrap(),
        "beta\n"
    );

    let entries = audit_lines(&audit);
    let denied: Vec<&serde_json::Value> = entries
        .iter()
        .filter(|entry| entry["decision"] == "deny")
        .collect();
    assert_eq!(denied.len(), 3, "entries: {entries:?}");
    let reasons: Vec<String> = denied
        .iter()
        .filter_map(|entry| entry["error"].as_str().map(str::to_string))
        .collect();
    assert!(
        reasons
            .iter()
            .any(|reason| reason.contains("network command `curl` is blocked in safe mode")),
        "reasons: {reasons:?}"
    );
    assert!(
        reasons
            .iter()
            .any(|reason| reason.contains("package installs are blocked in safe mode")),
        "reasons: {reasons:?}"
    );
    assert!(
        reasons.iter().any(|reason| reason.contains("workspace")),
        "reasons: {reasons:?}"
    );

    for tool in ["write", "edit", "read"] {
        assert!(
            entries
                .iter()
                .any(|entry| entry["tool"] == tool && entry["decision"] == "allow"),
            "missing allowed {tool} entry: {entries:?}"
        );
    }
    let _ = fs::remove_dir_all(&root);
}
