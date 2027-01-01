use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-conflicts-cli-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(&root).unwrap();
    root
}

fn git(dir: &Path, args: &[&str]) -> Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Conflicts Test")
        .env("GIT_AUTHOR_EMAIL", "conflicts@example.com")
        .env("GIT_COMMITTER_NAME", "Conflicts Test")
        .env("GIT_COMMITTER_EMAIL", "conflicts@example.com")
        .output()
        .unwrap()
}

fn run_tipple(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(dir)
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_OFFLINE")
        .output()
        .unwrap()
}

fn conflicted_repo() -> PathBuf {
    let root = temp_root("repo");
    assert!(git(&root, &["init", "-q"]).status.success());
    assert!(git(&root, &["checkout", "-q", "-B", "main"])
        .status
        .success());
    fs::write(root.join("a.txt"), "base\n").unwrap();
    assert!(git(&root, &["add", "a.txt"]).status.success());
    assert!(git(&root, &["commit", "-q", "-m", "base"]).status.success());
    assert!(git(&root, &["checkout", "-q", "-b", "side"])
        .status
        .success());
    fs::write(root.join("a.txt"), "theirs\n").unwrap();
    assert!(git(&root, &["commit", "-q", "-am", "theirs"])
        .status
        .success());
    assert!(git(&root, &["checkout", "-q", "main"]).status.success());
    fs::write(root.join("a.txt"), "ours\n").unwrap();
    assert!(git(&root, &["commit", "-q", "-am", "ours"])
        .status
        .success());
    let merge = git(&root, &["merge", "-q", "side"]);
    assert!(!merge.status.success(), "merge should conflict");
    let text = fs::read_to_string(root.join("a.txt")).unwrap();
    assert!(text.contains("<<<<<<<"), "no conflict markers: {text}");
    root
}

#[test]
fn conflicts_command_lists_and_shows_conflicts() {
    let root = conflicted_repo();
    let listed = run_tipple(&root, &["conflicts", "list", "--json"]);
    let stderr = String::from_utf8_lossy(&listed.stderr).into_owned();
    assert!(listed.status.success(), "stderr: {stderr}");
    let payload: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let files = payload.as_array().expect("conflict list");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["path"], "a.txt");
    let hunks = files[0]["hunks"].as_array().expect("hunks");
    assert_eq!(hunks.len(), 1);
    assert_eq!(hunks[0]["ours"][0], "ours");
    assert_eq!(hunks[0]["theirs"][0], "theirs");

    let text = run_tipple(&root, &["conflicts", "list"]);
    let stdout = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(text.status.success());
    assert!(stdout.contains("a.txt (1 conflict(s))"), "{stdout}");

    let showed = run_tipple(&root, &["conflicts", "show", "a.txt", "--json"]);
    assert!(showed.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&showed.stdout).unwrap();
    assert_eq!(payload.as_array().map(|items| items.len()), Some(1));
    assert_eq!(payload[0]["path"], "a.txt");

    let rendered = run_tipple(&root, &["conflicts", "show", "a.txt"]);
    let stdout = String::from_utf8_lossy(&rendered.stdout).into_owned();
    assert!(rendered.status.success());
    assert!(stdout.contains("a.txt"), "{stdout}");
    assert!(stdout.contains("ours"), "{stdout}");
    assert!(stdout.contains("theirs"), "{stdout}");

    let missing = run_tipple(&root, &["conflicts", "show", "missing.txt"]);
    let stdout = String::from_utf8_lossy(&missing.stdout).into_owned();
    assert!(missing.status.success());
    assert!(stdout.contains("no conflicted files"), "{stdout}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn conflicts_command_resolves_dry_run_and_reports_errors() {
    let root = conflicted_repo();
    let dry = run_tipple(
        &root,
        &[
            "conflicts",
            "resolve",
            "a.txt",
            "--choose",
            "ours",
            "--dry-run",
        ],
    );
    let stdout = String::from_utf8_lossy(&dry.stdout).into_owned();
    assert!(dry.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("dry run: file not modified"), "{stdout}");
    let unchanged = fs::read_to_string(root.join("a.txt")).unwrap();
    assert!(unchanged.contains("<<<<<<<"), "dry run wrote the file");

    let bogus = run_tipple(
        &root,
        &["conflicts", "resolve", "a.txt", "--choose", "bogus"],
    );
    let stderr = String::from_utf8_lossy(&bogus.stderr).into_owned();
    assert!(!bogus.status.success());
    assert!(stderr.contains("unknown resolution"), "{stderr}");

    let resolved = run_tipple(
        &root,
        &["conflicts", "resolve", "a.txt", "--choose", "theirs"],
    );
    let stdout = String::from_utf8_lossy(&resolved.stdout).into_owned();
    assert!(resolved.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("wrote a.txt"), "{stdout}");
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "theirs\n");

    let again = run_tipple(
        &root,
        &["conflicts", "resolve", "a.txt", "--choose", "union"],
    );
    let stderr = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(!again.status.success());
    assert!(stderr.contains("no conflict markers"), "{stderr}");

    let missing = run_tipple(
        &root,
        &["conflicts", "resolve", "nope.txt", "--choose", "ours"],
    );
    let stderr = String::from_utf8_lossy(&missing.stderr).into_owned();
    assert!(!missing.status.success());
    assert!(stderr.contains("failed to read nope.txt"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn conflicts_command_reports_clean_repos() {
    let root = temp_root("clean");
    assert!(git(&root, &["init", "-q"]).status.success());
    fs::write(root.join("a.txt"), "clean\n").unwrap();
    assert!(git(&root, &["add", "a.txt"]).status.success());
    assert!(git(&root, &["commit", "-q", "-m", "init"]).status.success());
    let listed = run_tipple(&root, &["conflicts", "list"]);
    let stdout = String::from_utf8_lossy(&listed.stdout).into_owned();
    assert!(listed.status.success(), "stdout: {stdout}");
    assert!(stdout.contains("no conflicted files"), "{stdout}");
    let json = run_tipple(&root, &["conflicts", "list", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(payload.as_array().map(|items| items.len()), Some(0));
    let _ = fs::remove_dir_all(&root);
}
