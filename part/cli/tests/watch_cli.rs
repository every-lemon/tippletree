use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-watch-cli-{label}-{}-{}",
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

#[test]
fn watch_reruns_until_a_fix_command_makes_it_pass() {
    let root = temp_root("green");
    let output = run_tipple(
        &root,
        &[
            "watch",
            "--max-attempts",
            "3",
            "--timeout-secs",
            "30",
            "--fix",
            "touch fixed.txt",
            "test -f fixed.txt",
        ],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "watch: {text}");
    assert!(text.contains("watch: attempt 1/3"), "watch: {text}");
    assert!(text.contains("watch: fix: fix command"), "watch: {text}");
    assert!(
        text.contains("watch: green after 2 attempt(s)"),
        "watch: {text}"
    );
    assert!(root.join("work").join("fixed.txt").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn watch_prints_the_failure_output_of_each_attempt() {
    let root = temp_root("failure-output");
    let output = run_tipple(
        &root,
        &[
            "watch",
            "--no-agent",
            "--max-attempts",
            "1",
            "--timeout-secs",
            "30",
            "echo boom-marker; exit 3",
        ],
    );
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    assert_eq!(output.status.code(), Some(1), "watch: {text}");
    assert!(text.contains("watch: failed (exit 3)"), "watch: {text}");
    assert!(text.contains("boom-marker"), "watch: {text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn watch_prints_what_the_fix_command_printed() {
    let root = temp_root("fix-output");
    let output = run_tipple(
        &root,
        &[
            "watch",
            "--max-attempts",
            "2",
            "--timeout-secs",
            "30",
            "--fix",
            "echo reformatting the crate && touch fixed.txt",
            "test -f fixed.txt",
        ],
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "watch: {text}");
    assert!(
        text.contains(
            "watch: fix: fix command `echo reformatting the crate && touch fixed.txt` succeeded"
        ),
        "watch: {text}"
    );
    assert!(text.contains("reformatting the crate"), "watch: {text}");
    assert!(
        text.contains("watch: green after 2 attempt(s)"),
        "watch: {text}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn watch_notifies_once_when_the_fix_loop_finishes() {
    let root = temp_root("notify");
    let log = root.join("notify.log");
    let notify = format!(
        "printf '%s\\n' \"$TIPPLETREE_NOTIFY_BODY\" >> {}",
        log.display()
    );
    let output = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args([
            "watch",
            "--notify",
            "--max-attempts",
            "2",
            "--timeout-secs",
            "30",
            "--fix",
            "touch fixed.txt",
            "test -f fixed.txt",
        ])
        .current_dir(root.join("work"))
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_NOTIFY_COMMAND", notify)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "watch: {text}");
    let lines: Vec<String> = fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(|line| line.to_string())
        .collect();
    assert_eq!(lines.len(), 1, "expected one notification: {lines:?}");
    assert!(lines[0].contains("green after 2 attempt(s)"), "{lines:?}");
    assert!(lines[0].contains("test -f fixed.txt"), "{lines:?}");

    let quiet_log = root.join("quiet.log");
    let quiet_notify = format!(
        "printf '%s\\n' \"$TIPPLETREE_NOTIFY_BODY\" >> {}",
        quiet_log.display()
    );
    let quiet = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args([
            "watch",
            "--max-attempts",
            "2",
            "--timeout-secs",
            "30",
            "--fix",
            "true",
            "test -f never-there.txt",
        ])
        .current_dir(root.join("work"))
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_NOTIFY_COMMAND", quiet_notify)
        .output()
        .unwrap();
    assert!(!quiet.status.success());
    assert!(
        !quiet_log.exists(),
        "watch without --notify must not notify: {:?}",
        fs::read_to_string(&quiet_log)
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn watch_gives_up_when_output_does_not_change_or_attempts_run_out() {
    let root = temp_root("red");
    let stuck = run_tipple(
        &root,
        &[
            "watch",
            "--max-attempts",
            "5",
            "--timeout-secs",
            "30",
            "--fix",
            "true",
            "echo still broken && exit 3",
        ],
    );
    assert!(!stuck.status.success());
    let text = String::from_utf8_lossy(&stuck.stdout).to_string();
    assert!(text.contains("failed (exit 3)"), "stuck: {text}");
    assert!(
        text.contains("failure output unchanged after the last fix; stopping"),
        "stuck: {text}"
    );

    let capped = run_tipple(
        &root,
        &[
            "watch",
            "--max-attempts",
            "1",
            "--timeout-secs",
            "30",
            "--no-agent",
            "exit 1",
        ],
    );
    assert!(!capped.status.success());
    assert!(
        String::from_utf8_lossy(&capped.stdout).contains("watch: still failing after 1 attempt(s)")
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn watch_runs_the_agent_to_fix_and_turns_green() {
    let root = temp_root("agent");
    let output = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args([
            "watch",
            "--max-attempts",
            "2",
            "--timeout-secs",
            "60",
            "test -f tipple-demo.md",
        ])
        .current_dir(root.join("work"))
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_DEMO", "1")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "watch: {text}");
    assert!(text.contains("watch: attempt 1/2"), "watch: {text}");
    assert!(
        text.contains("watch: fix: agent fix run finished"),
        "watch: {text}"
    );
    assert!(
        text.contains("watch: green after 2 attempt(s)"),
        "watch: {text}"
    );
    assert!(root.join("work").join("tipple-demo.md").is_file());
    let _ = fs::remove_dir_all(&root);
}
