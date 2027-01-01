use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-policy-run-{label}-{}-{}",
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
fn yolo_preset_runs_tools_and_audits_every_decision() {
    let root = temp_root("yolo");
    let audit = root.join("audit.jsonl");
    write_config(
        &root,
        &format!(
            "[policy]\npreset = \"yolo\"\n\n[audit]\npath = \"{}\"\n",
            audit.display()
        ),
    );
    let output = run_tipple(
        &root,
        &[
            "run",
            "--demo",
            "--cwd",
            root.join("work").to_str().unwrap(),
            "make a demo file",
        ],
    );
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(root.join("work").join("tipple-demo.md").is_file());
    let entries = audit_lines(&audit);
    let tools: Vec<String> = entries
        .iter()
        .filter_map(|entry| entry["tool"].as_str().map(str::to_string))
        .collect();
    for expected in ["write", "read", "todo"] {
        assert!(
            tools.iter().any(|tool| tool == expected),
            "tools: {tools:?}"
        );
    }
    assert!(
        entries
            .iter()
            .all(|entry| entry["decision"].as_str() == Some("allow")),
        "entries: {entries:?}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn strict_preset_pauses_on_write_and_audits_the_ask() {
    let root = temp_root("strict");
    let audit = root.join("audit.jsonl");
    write_config(
        &root,
        &format!(
            "[policy]\npreset = \"strict\"\n\n[audit]\npath = \"{}\"\n",
            audit.display()
        ),
    );
    let _ = run_tipple(
        &root,
        &[
            "run",
            "--demo",
            "--cwd",
            root.join("work").to_str().unwrap(),
            "make a demo file",
        ],
    );
    let entries = audit_lines(&audit);
    let write_entry = entries
        .iter()
        .find(|entry| entry["tool"].as_str() == Some("write"))
        .unwrap_or_else(|| panic!("no write entry in {entries:?}"));
    assert_eq!(
        write_entry["decision"].as_str(),
        Some("ask"),
        "entry: {write_entry:?}"
    );
    assert!(
        !root.join("work").join("tipple-demo.md").exists(),
        "strict preset must not write without approval"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn balanced_preset_keeps_read_only_tools_free() {
    let root = temp_root("balanced");
    let audit = root.join("audit.jsonl");
    write_config(&root, &format!("[audit]\npath = \"{}\"\n", audit.display()));
    let output = run_tipple(
        &root,
        &[
            "run",
            "--demo",
            "--cwd",
            root.join("work").to_str().unwrap(),
            "make a demo file",
        ],
    );
    assert!(output.status.success());
    let entries = audit_lines(&audit);
    assert!(!entries.is_empty(), "audit log should have entries");
    let read_entry = entries
        .iter()
        .find(|entry| entry["tool"].as_str() == Some("read"));
    assert!(read_entry.is_some(), "expected a read entry in {entries:?}");
    let _ = fs::remove_dir_all(&root);
}
