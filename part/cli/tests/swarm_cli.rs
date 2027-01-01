use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-swarm-cli-{label}-{}-{}",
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
        .env("TIPPLE_SWARM_DIR", root.join("state").join("swarm"))
        .output()
        .unwrap()
}

fn git(work: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(work)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn text(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn swarm_board_actions_and_json_output() {
    let root = temp_root("board");
    let added = run_tipple(&root, &["swarm", "add", "port parser", "--owner", "alice"]);
    assert!(added.status.success(), "add: {}", text(&added));
    let added_text = String::from_utf8_lossy(&added.stdout).to_string();
    assert!(
        added_text.contains("T-1 [claimed] port parser"),
        "{added_text}"
    );
    assert!(added_text.contains("owner: alice"), "{added_text}");

    let claimed = run_tipple(
        &root,
        &["swarm", "claim", "T-1", "--owner", "bob", "--force"],
    );
    assert!(claimed.status.success(), "claim: {}", text(&claimed));
    assert!(String::from_utf8_lossy(&claimed.stdout).contains("owner: bob"));

    let conflict = run_tipple(&root, &["swarm", "claim", "T-1", "--owner", "carol"]);
    assert!(!conflict.status.success());
    assert!(
        text(&conflict).contains("already claimed"),
        "{}",
        text(&conflict)
    );

    let done = run_tipple(&root, &["swarm", "done", "T-1", "--notes", "green"]);
    assert!(done.status.success(), "done: {}", text(&done));
    assert!(String::from_utf8_lossy(&done.stdout).contains("T-1 [done]"));

    let board = run_tipple(&root, &["swarm", "board", "--json"]);
    assert!(board.status.success());
    let payload: serde_json::Value =
        serde_json::from_slice(&board.stdout).expect("board json parses");
    let tasks = payload["tasks"].as_array().expect("tasks array");
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0]["id"], "T-1");
    assert_eq!(tasks[0]["status"], "done");
    assert_eq!(tasks[0]["notes"], "green");

    let next = run_tipple(&root, &["swarm", "next"]);
    assert!(next.status.success());
    assert!(String::from_utf8_lossy(&next.stdout).contains("no open board tasks"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn swarm_merge_lands_a_queued_branch_and_marks_it_merged() {
    let root = temp_root("merge");
    let work = root.join("work");
    git(&work, &["init", "-q", "-b", "main"]);
    git(&work, &["config", "user.email", "test@example.com"]);
    git(&work, &["config", "user.name", "Test"]);
    fs::write(work.join("base.txt"), "base\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "base"]);

    git(&work, &["checkout", "-q", "-b", "agent/a"]);
    fs::write(work.join("branch.txt"), "from branch\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "branch work"]);
    git(&work, &["checkout", "-q", "main"]);

    let pushed = run_tipple(
        &root,
        &[
            "swarm", "push", "agent/a", "--task", "T-1", "--owner", "alice",
        ],
    );
    assert!(pushed.status.success(), "push: {}", text(&pushed));
    assert!(String::from_utf8_lossy(&pushed.stdout).contains("Q-1 [queued] agent/a"));

    let queue = run_tipple(&root, &["swarm", "queue", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&queue.stdout).expect("queue json");
    assert_eq!(payload["items"][0]["status"], "queued");

    let merged = run_tipple(&root, &["swarm", "merge", "--once"]);
    assert!(merged.status.success(), "merge: {}", text(&merged));
    assert!(String::from_utf8_lossy(&merged.stdout).contains("Q-1 [merged]"));
    assert!(
        work.join("branch.txt").is_file(),
        "branch work merged into main"
    );

    let queue = run_tipple(&root, &["swarm", "queue", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&queue.stdout).expect("queue json");
    assert_eq!(payload["items"][0]["status"], "merged");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn swarm_merge_completes_the_linked_board_task() {
    let root = temp_root("linked-task");
    let work = root.join("work");
    git(&work, &["init", "-q", "-b", "main"]);
    git(&work, &["config", "user.email", "test@example.com"]);
    git(&work, &["config", "user.name", "Test"]);
    fs::write(work.join("base.txt"), "base\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "base"]);

    git(&work, &["checkout", "-q", "-b", "agent/a"]);
    fs::write(work.join("branch.txt"), "from branch\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "branch work"]);
    git(&work, &["checkout", "-q", "main"]);

    let added = run_tipple(
        &root,
        &[
            "swarm",
            "add",
            "port parser",
            "--owner",
            "alice",
            "--branch",
            "agent/a",
        ],
    );
    assert!(added.status.success(), "add: {}", text(&added));
    let pushed = run_tipple(
        &root,
        &[
            "swarm", "push", "agent/a", "--task", "T-1", "--owner", "alice",
        ],
    );
    assert!(pushed.status.success(), "push: {}", text(&pushed));

    let merged = run_tipple(&root, &["swarm", "merge", "--once"]);
    assert!(merged.status.success(), "merge: {}", text(&merged));
    assert!(
        String::from_utf8_lossy(&merged.stdout).contains("T-1 [done]"),
        "merge output should report the closed task: {}",
        text(&merged)
    );

    let board = run_tipple(&root, &["swarm", "board", "--json"]);
    assert!(board.status.success());
    let payload: serde_json::Value =
        serde_json::from_slice(&board.stdout).expect("board json parses");
    let task = &payload["tasks"][0];
    assert_eq!(task["id"], "T-1");
    assert_eq!(task["status"], "done");
    assert_eq!(task["notes"], "merged agent/a");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn swarm_merge_records_conflicts_as_failed() {
    let root = temp_root("conflict");
    let work = root.join("work");
    git(&work, &["init", "-q", "-b", "main"]);
    git(&work, &["config", "user.email", "test@example.com"]);
    git(&work, &["config", "user.name", "Test"]);
    fs::write(work.join("shared.txt"), "main\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "base"]);

    git(&work, &["checkout", "-q", "-b", "agent/conflict"]);
    fs::write(work.join("shared.txt"), "branch\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "branch edit"]);
    git(&work, &["checkout", "-q", "main"]);
    fs::write(work.join("shared.txt"), "main edit\n").unwrap();
    git(&work, &["add", "."]);
    git(&work, &["commit", "-q", "-m", "main edit"]);

    let pushed = run_tipple(&root, &["swarm", "push", "agent/conflict"]);
    assert!(pushed.status.success(), "push: {}", text(&pushed));

    let merged = run_tipple(&root, &["swarm", "merge", "--once"]);
    assert!(
        !merged.status.success(),
        "conflict should fail: {}",
        text(&merged)
    );
    let output = text(&merged);
    assert!(
        output.contains("Q-1 [failed] agent/conflict"),
        "merge: {output}"
    );
    assert!(output.contains("error:"), "merge: {output}");

    let queue = run_tipple(&root, &["swarm", "queue", "--json"]);
    let payload: serde_json::Value = serde_json::from_slice(&queue.stdout).expect("queue json");
    assert_eq!(payload["items"][0]["status"], "failed");
    let abort = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(&work)
        .output()
        .unwrap();
    assert!(
        String::from_utf8_lossy(&abort.stdout).trim().is_empty(),
        "merge should be aborted cleanly"
    );
    let _ = fs::remove_dir_all(&root);
}
