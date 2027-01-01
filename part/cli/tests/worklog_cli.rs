use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-worklog-cli-{label}-{}-{}",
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
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn worklog_cli_timer_manual_entries_list_and_summary() {
    let root = temp_root("tracking");
    let status = run_tipple(&root, &["worklog", "status"]);
    assert_eq!(status.status.code(), Some(0), "stderr: {}", stderr(&status));
    assert!(stdout(&status).contains("no timer running"));

    let missing = run_tipple(&root, &["worklog", "stop"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(stderr(&missing).contains("no timer is running"));

    let started = run_tipple(
        &root,
        &["worklog", "start", "fix parser", "--session", "sess-abc"],
    );
    assert_eq!(
        started.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&started)
    );
    assert!(stdout(&started).contains("started timer for fix parser"));
    let duplicate = run_tipple(&root, &["worklog", "start", "other task"]);
    assert_eq!(duplicate.status.code(), Some(1));
    assert!(stderr(&duplicate).contains("already running"));

    let running = run_tipple(&root, &["worklog"]);
    assert_eq!(
        running.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&running)
    );
    assert!(stdout(&running).contains("running: fix parser"));
    assert!(stdout(&running).contains("session=sess-abc"));

    let stopped = run_tipple(&root, &["worklog", "stop"]);
    assert_eq!(
        stopped.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&stopped)
    );
    assert!(stdout(&stopped).contains("fix parser"));
    assert!(stdout(&stopped).contains("session=sess-abc"));

    let added = run_tipple(
        &root,
        &[
            "worklog",
            "add",
            "write docs",
            "--minutes",
            "30",
            "--note",
            "guide",
            "--session",
            "sess-abc",
        ],
    );
    assert_eq!(added.status.code(), Some(0), "stderr: {}", stderr(&added));
    assert!(stdout(&added).contains("write docs"));
    assert!(stdout(&added).contains("(guide)"));

    let invalid = run_tipple(&root, &["worklog", "add", "bad entry", "--minutes", "0"]);
    assert_eq!(invalid.status.code(), Some(2));
    assert!(stderr(&invalid).contains("minutes must be positive"));

    let listed = run_tipple(&root, &["worklog", "list", "--json"]);
    assert_eq!(listed.status.code(), Some(0), "stderr: {}", stderr(&listed));
    let entries: Value = serde_json::from_str(&stdout(&listed)).unwrap();
    let entries = entries.as_array().unwrap();
    assert_eq!(entries.len(), 2);
    let docs = entries
        .iter()
        .find(|entry| entry["task"] == "write docs")
        .unwrap();
    assert_eq!(docs["session_id"], "sess-abc");
    assert_eq!(docs["duration_ms"], 1_800_000);
    assert_eq!(docs["note"], "guide");
    let timer = entries
        .iter()
        .find(|entry| entry["task"] == "fix parser")
        .unwrap();
    assert_eq!(timer["session_id"], "sess-abc");

    let filtered = run_tipple(&root, &["worklog", "list", "--task", "docs"]);
    assert_eq!(
        filtered.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&filtered)
    );
    let filtered_text = stdout(&filtered);
    assert!(filtered_text.contains("write docs"), "{filtered_text}");
    assert!(!filtered_text.contains("fix parser"), "{filtered_text}");

    let summary = run_tipple(&root, &["worklog", "summary", "--json"]);
    assert_eq!(
        summary.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&summary)
    );
    let summary: Value = serde_json::from_str(&stdout(&summary)).unwrap();
    assert!(summary["total_ms"].as_u64().unwrap() >= 1_800_000);
    assert_eq!(summary["entries"], 2);
    assert!(summary["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .any(|total| total["key"] == "write docs" && total["total_ms"] == 1_800_000));
    assert!(summary["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .any(|total| total["key"] == "sess-abc"));

    let text_summary = run_tipple(&root, &["worklog", "summary"]);
    assert_eq!(
        text_summary.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&text_summary)
    );
    let text = stdout(&text_summary);
    assert!(text.contains("by task:"), "{text}");
    assert!(text.contains("sess-abc"), "{text}");

    let entries_file = root
        .join("state")
        .join("tippletree")
        .join("worklog")
        .join("entries.jsonl");
    let stored = fs::read_to_string(&entries_file).unwrap();
    assert_eq!(stored.lines().count(), 2);
    let _ = fs::remove_dir_all(&root);
}
