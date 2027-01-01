use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-failure-log-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("work/src")).unwrap();
    root
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Every Lemon")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Every Lemon")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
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

fn run_tipple_stdin(root: &Path, args: &[&str], bytes: &[u8]) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    child.wait_with_output().unwrap()
}

fn setup_repo(root: &Path) {
    let work = root.join("work");
    fs::write(
        work.join("src/lib.rs"),
        "pub fn parse(input: &str) -> usize {\n    let items: Vec<&str> = input.split(',').collect();\n    items[5].len()\n}\n",
    )
    .unwrap();
    git(&work, &["init", "-q"]);
    git(&work, &["config", "commit.gpgsign", "false"]);
    git(&work, &["add", "src/lib.rs"]);
    git(&work, &["commit", "-q", "-m", "Add items parser"]);
}

#[test]
fn failure_log_cli_maps_panic_to_source_and_last_commit() {
    let root = temp_root("panic");
    setup_repo(&root);
    let work = root.join("work");
    let log = "running 1 test\nthread 'main' panicked at src/lib.rs:3:5:\nindex out of bounds: the len is 2 but the index is 5\nstack backtrace:\n   0: demo::parse\n             at ./src/lib.rs:3:5\n";
    fs::write(work.join("panic.log"), log).unwrap();

    let text = run_tipple(&root, &["failure-log", "panic.log"]);
    assert!(
        text.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&text.stderr)
    );
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("rust-panic"), "stdout: {stdout}");
    assert!(stdout.contains("likely culprit(s)"), "stdout: {stdout}");
    assert!(stdout.contains("src/lib.rs:3"), "stdout: {stdout}");
    assert!(stdout.contains("panic location"), "stdout: {stdout}");
    assert!(stdout.contains("Add items parser"), "stdout: {stdout}");
    assert!(stdout.contains("items[5].len()"), "stdout: {stdout}");

    let json = run_tipple(&root, &["failure-log", "panic.log", "--json"]);
    assert!(json.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(
        parsed["culprits"][0]["file"].as_str().unwrap(),
        "src/lib.rs"
    );
    assert_eq!(parsed["culprits"][0]["line"].as_u64().unwrap(), 3);
    assert_eq!(
        parsed["culprits"][0]["last_commit"]["subject"]
            .as_str()
            .unwrap(),
        "Add items parser"
    );
    assert_eq!(
        parsed["failures"][0]["kind"].as_str().unwrap(),
        "rust-panic"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn failure_log_cli_reads_stdin_and_survives_garbage() {
    let root = temp_root("stdin");
    setup_repo(&root);
    let log = "test tests::breaks ... FAILED\n---- tests::breaks stdout ----\nthread 'tests::breaks' panicked at src/lib.rs:2:5:\nboom\n";
    let piped = run_tipple_stdin(&root, &["failure-log", "-"], log.as_bytes());
    assert!(
        piped.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&piped.stderr)
    );
    let stdout = String::from_utf8_lossy(&piped.stdout);
    assert!(stdout.contains("src/lib.rs:2"), "stdout: {stdout}");

    let garbage = b"\xff\xfe\x00not a log at all\n::::\n(@@@@@\n";
    let result = run_tipple_stdin(&root, &["failure-log", "--json"], garbage);
    assert!(
        result.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert!(parsed["failures"].as_array().unwrap().is_empty());
    assert!(parsed["culprits"].as_array().unwrap().is_empty());

    let missing = run_tipple(&root, &["failure-log", "does-not-exist.log"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("cannot read"));
    let _ = fs::remove_dir_all(&root);
}
