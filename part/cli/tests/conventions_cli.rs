use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-conventions-cli-{label}-{}-{}",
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

fn git(work: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(work)
        .env("GIT_AUTHOR_NAME", "Tester")
        .env("GIT_AUTHOR_EMAIL", "tester@example.com")
        .env("GIT_COMMITTER_NAME", "Tester")
        .env("GIT_COMMITTER_EMAIL", "tester@example.com")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

#[test]
fn conventions_cli_discovers_json_and_writes_marked_block() {
    let root = temp_root("repo");
    let work = root.join("work");
    fs::write(
        work.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        work.join("package.json"),
        r#"{"scripts": {"test": "vitest", "lint": "eslint ."}}"#,
    )
    .unwrap();
    fs::write(work.join(".editorconfig"), "root = true\n").unwrap();
    fs::create_dir_all(work.join(".github").join("workflows")).unwrap();
    fs::write(
        work.join(".github").join("workflows").join("ci.yml"),
        "name: ci\n",
    )
    .unwrap();
    git(&work, &["init"]);
    git(&work, &["add", "."]);
    git(&work, &["commit", "-m", "Added for demo setup"]);
    let tipple_md = work.join("TIPPLE.md");

    let dry = run_tipple(&root, &["conventions", "--json"]);
    assert_eq!(dry.status.code(), Some(0), "stderr: {}", stderr(&dry));
    let discovered: Value = serde_json::from_str(&stdout(&dry)).unwrap();
    assert_eq!(discovered["languages"], serde_json::json!(["Rust", "Node"]));
    assert!(discovered["test"]
        .as_array()
        .unwrap()
        .iter()
        .any(|command| command == "cargo test"));
    assert!(discovered["test"]
        .as_array()
        .unwrap()
        .iter()
        .any(|command| command == "npm test"));
    assert_eq!(discovered["commit_subject"], "Added for <3-5 word thing>");
    assert!(discovered["config_files"]
        .as_array()
        .unwrap()
        .iter()
        .any(|file| file == ".editorconfig"));
    assert!(!tipple_md.exists(), "dry run wrote TIPPLE.md");

    let text = run_tipple(&root, &["conventions"]);
    assert_eq!(text.status.code(), Some(0), "stderr: {}", stderr(&text));
    assert!(
        stdout(&text).contains("run with --apply"),
        "{}",
        stdout(&text)
    );

    let applied = run_tipple(&root, &["conventions", "--apply"]);
    assert_eq!(
        applied.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&applied)
    );
    assert!(stdout(&applied).contains("wrote conventions to"));
    let markdown = fs::read_to_string(&tipple_md).unwrap();
    assert!(markdown.starts_with("# Project instructions"), "{markdown}");
    assert!(markdown.contains("## Repository conventions"), "{markdown}");
    assert!(markdown.contains("<!-- tippletree:conventions:start -->"));
    assert!(markdown.contains("`cargo test`"), "{markdown}");
    assert!(
        markdown.contains("commit subject: Added for <3-5 word thing>"),
        "{markdown}"
    );

    fs::write(&tipple_md, format!("{markdown}\n## Notes\n\nKeep me.\n")).unwrap();
    let again = run_tipple(&root, &["conventions", "--apply"]);
    assert_eq!(again.status.code(), Some(0), "stderr: {}", stderr(&again));
    let updated = fs::read_to_string(&tipple_md).unwrap();
    assert_eq!(
        updated
            .matches("<!-- tippletree:conventions:start -->")
            .count(),
        1
    );
    assert!(updated.contains("Keep me."), "{updated}");
    assert!(updated.contains("`cargo test`"), "{updated}");
    let _ = fs::remove_dir_all(&root);
}
