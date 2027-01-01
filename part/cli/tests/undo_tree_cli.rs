use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-undo-tree-cli-{label}-{}-{}",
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

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

#[test]
fn undo_tree_lists_diffs_and_restores_whole_tree_then_repeats() {
    let root = temp_root("restore");
    let work = root.join("work");
    fs::write(work.join("notes.md"), "first\n").unwrap();
    let output = run_tipple(&root, &["undo-tree", "--session", "s1", "capture", "one"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("captured turn 1"),
        "{}",
        stdout(&output)
    );

    fs::write(work.join("notes.md"), "second\n").unwrap();
    fs::write(work.join("extra.txt"), "extra\n").unwrap();
    let output = run_tipple(&root, &["undo-tree", "--session", "s1", "capture", "two"]);
    assert!(
        stdout(&output).contains("captured turn 2"),
        "{}",
        stdout(&output)
    );

    let output = run_tipple(&root, &["undo-tree", "--session", "s1", "list"]);
    assert_eq!(output.status.code(), Some(0));
    let listing = stdout(&output);
    assert!(listing.contains("one"), "{listing}");
    assert!(listing.contains("two"), "{listing}");

    let output = run_tipple(
        &root,
        &["undo-tree", "--session", "s1", "diff", "--turn", "2"],
    );
    let changes = stdout(&output);
    assert!(changes.contains("modified  notes.md"), "{changes}");
    assert!(changes.contains("added  extra.txt"), "{changes}");

    let output = run_tipple(
        &root,
        &[
            "undo-tree",
            "--session",
            "s1",
            "diff",
            "--turn",
            "2",
            "--path",
            "notes.md",
        ],
    );
    let diff = stdout(&output);
    assert!(diff.contains("-first"), "{diff}");
    assert!(diff.contains("+second"), "{diff}");

    let output = run_tipple(
        &root,
        &["undo-tree", "--session", "s1", "restore", "--turn", "1"],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let report = stdout(&output);
    assert!(report.contains("restored turn 1"), "{report}");
    assert_eq!(
        fs::read_to_string(work.join("notes.md")).unwrap(),
        "first\n"
    );
    assert!(!work.join("extra.txt").exists());

    let output = run_tipple(
        &root,
        &["undo-tree", "--session", "s1", "restore", "--turn", "1"],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        stdout(&output).contains("already matches turn 1"),
        "{}",
        stdout(&output)
    );
    let output = run_tipple(&root, &["undo-tree", "--session", "s1", "list", "--json"]);
    let turns: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(turns.as_array().unwrap().len(), 3);
}

#[test]
fn undo_tree_restore_reports_conflicts_and_force_overwrites() {
    let root = temp_root("conflict");
    let work = root.join("work");
    fs::write(work.join("notes.md"), "first\n").unwrap();
    run_tipple(&root, &["undo-tree", "--session", "s2", "capture", "one"]);
    fs::write(work.join("notes.md"), "second\n").unwrap();
    run_tipple(&root, &["undo-tree", "--session", "s2", "capture", "two"]);
    fs::write(work.join("notes.md"), "out of band\n").unwrap();

    let output = run_tipple(
        &root,
        &["undo-tree", "--session", "s2", "restore", "--turn", "1"],
    );
    assert_eq!(output.status.code(), Some(1), "{}", stdout(&output));
    let message = stderr(&output);
    assert!(message.contains("notes.md"), "{message}");
    assert!(message.contains("changed on disk"), "{message}");
    assert_eq!(
        fs::read_to_string(work.join("notes.md")).unwrap(),
        "out of band\n"
    );

    let output = run_tipple(
        &root,
        &[
            "undo-tree",
            "--session",
            "s2",
            "restore",
            "--turn",
            "1",
            "--force",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(work.join("notes.md")).unwrap(),
        "first\n"
    );
}

#[test]
fn undo_tree_restore_single_file_leaves_other_files_untouched() {
    let root = temp_root("single");
    let work = root.join("work");
    fs::write(work.join("notes.md"), "first\n").unwrap();
    fs::write(work.join("keep.txt"), "keep\n").unwrap();
    run_tipple(&root, &["undo-tree", "--session", "s3", "capture", "one"]);
    fs::write(work.join("notes.md"), "second\n").unwrap();
    run_tipple(&root, &["undo-tree", "--session", "s3", "capture", "two"]);
    fs::write(work.join("keep.txt"), "later\n").unwrap();

    let output = run_tipple(
        &root,
        &[
            "undo-tree",
            "--session",
            "s3",
            "restore",
            "--turn",
            "1",
            "--path",
            "notes.md",
        ],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(work.join("notes.md")).unwrap(),
        "first\n"
    );
    assert_eq!(
        fs::read_to_string(work.join("keep.txt")).unwrap(),
        "later\n"
    );
}

#[test]
fn undo_tree_cli_parses_and_reports_missing_turns() {
    let root = temp_root("missing");
    let output = run_tipple(
        &root,
        &["undo-tree", "--session", "s4", "restore", "--turn", "7"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("no turn 7"), "{}", stderr(&output));
    let output = run_tipple(&root, &["undo-tree", "--session", "s4", "list"]);
    assert!(
        stdout(&output).contains("no turns captured"),
        "{}",
        stdout(&output)
    );
}
