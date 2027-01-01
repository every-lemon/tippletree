use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-knowledge-cli-{label}-{}-{}",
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
        .env_remove("TIPPLETREE_SECRETS_FILE")
        .env_remove("TIPPLETREE_KEYCHAIN_PROGRAM")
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
fn adds_searches_and_removes_project_knowledge() {
    let root = temp_root("actions");
    let added = run_tipple(
        &root,
        &[
            "knowledge",
            "add",
            "Deploys go through staging",
            "--tag",
            "deploy",
        ],
    );
    assert!(added.status.success());
    assert!(stdout(&added).contains("added to project knowledge"));
    let listed = run_tipple(&root, &["knowledge"]);
    assert!(stdout(&listed).contains("Deploys go through staging"));
    let searched = run_tipple(&root, &["knowledge", "search", "staging"]);
    assert!(stdout(&searched).contains("Deploys go through staging"));
    let json = run_tipple(&root, &["knowledge", "search", "staging", "--json"]);
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(parsed.as_array().map(|items| items.len()), Some(1));
    let removed = run_tipple(&root, &["knowledge", "remove", "staging"]);
    assert!(removed.status.success());
    let listed = run_tipple(&root, &["knowledge"]);
    assert!(stdout(&listed).contains("No knowledge entries"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn ingests_project_docs_and_reports_counts() {
    let root = temp_root("ingest");
    let docs = root.join("work").join("docs");
    fs::create_dir_all(&docs).unwrap();
    fs::write(
        docs.join("guide.md"),
        "# Guide\n\nThe release script publishes binaries to the update feed.\n",
    )
    .unwrap();
    let ingested = run_tipple(&root, &["knowledge", "ingest"]);
    assert!(ingested.status.success());
    let text = stdout(&ingested);
    assert!(text.contains("ingested"));
    let searched = run_tipple(&root, &["knowledge", "search", "update feed"]);
    let found = stdout(&searched);
    assert!(found.contains("docs/guide.md"));
    assert!(found.contains("release script"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn knowledge_cli_json_and_failure_paths() {
    let root = temp_root("json-errors");
    let added = run_tipple(
        &root,
        &[
            "knowledge",
            "add",
            "Flagged facts stay searchable",
            "--json",
        ],
    );
    assert!(added.status.success());
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&added)).unwrap();
    assert_eq!(parsed["scope"], "project");
    assert_eq!(parsed["text"], "Flagged facts stay searchable");
    assert!(parsed["id"].as_str().unwrap_or_default().starts_with('k'));

    let listed = run_tipple(&root, &["knowledge", "--json"]);
    assert!(listed.status.success());
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&listed)).unwrap();
    assert_eq!(parsed.as_array().map(|items| items.len()), Some(1));

    let empty_add = run_tipple(&root, &["knowledge", "add", "   "]);
    assert!(!empty_add.status.success());
    assert!(
        stderr(&empty_add).contains("empty"),
        "{}",
        stderr(&empty_add)
    );

    let missing = run_tipple(&root, &["knowledge", "remove", "no-such-entry"]);
    assert!(!missing.status.success());
    assert!(
        stderr(&missing).contains("no knowledge entry matches"),
        "{}",
        stderr(&missing)
    );

    let missing_search = run_tipple(&root, &["knowledge", "search", "unmatched"]);
    assert!(missing_search.status.success());
    assert!(stdout(&missing_search).contains("No matching"));

    let _ = fs::remove_dir_all(&root);
}
