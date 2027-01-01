use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-checklist-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    let work = root.join("work");
    fs::create_dir_all(work.join(".tipple")).unwrap();
    fs::write(
        work.join(".tipple").join("review.md"),
        "# Review checklist\n\n- [ ] No unwrap in production code\n- [ ] Tests cover new paths\n1. Changelog updated\n",
    )
    .unwrap();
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
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

#[test]
fn checklist_lists_items_from_repo_file() {
    let root = temp_root("list");
    let output = run_tipple(&root, &["checklist"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("review checklist (3 items)"), "{stdout}");
    assert!(
        stdout.contains("- [R1] No unwrap in production code"),
        "{stdout}"
    );
    assert!(stdout.contains("- [R2] Tests cover new paths"), "{stdout}");
    assert!(stdout.contains("- [R3] Changelog updated"), "{stdout}");
    let json = run_tipple(&root, &["checklist", "--json"]);
    let stdout = String::from_utf8_lossy(&json.stdout).into_owned();
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["items"][0]["id"], "R1");
    assert_eq!(value["items"].as_array().unwrap().len(), 3);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn checklist_reports_missing_file() {
    let root = temp_root("missing");
    fs::remove_file(root.join("work").join(".tipple").join("review.md")).unwrap();
    let output = run_tipple(&root, &["checklist"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(stderr.contains("no review checklist"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn checklist_reads_an_explicit_directory_and_rejects_a_file() {
    let root = temp_root("path");
    let elsewhere = root.join("elsewhere");
    fs::create_dir_all(elsewhere.join(".tipple")).unwrap();
    fs::write(
        elsewhere.join(".tipple").join("review.md"),
        "- [ ] Deploy notes updated\n",
    )
    .unwrap();
    let output = run_tipple(&root, &["checklist", elsewhere.to_str().unwrap()]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("review checklist (1 items)"), "{stdout}");
    assert!(stdout.contains("- [R1] Deploy notes updated"), "{stdout}");
    let file = elsewhere.join(".tipple").join("review.md");
    let rejected = run_tipple(&root, &["checklist", file.to_str().unwrap()]);
    assert!(!rejected.status.success());
    let stderr = String::from_utf8_lossy(&rejected.stderr).into_owned();
    assert!(stderr.contains("not a directory"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn checklist_reports_an_empty_file() {
    let root = temp_root("empty");
    fs::write(
        root.join("work").join(".tipple").join("review.md"),
        "No checklist items yet\n",
    )
    .unwrap();
    let output = run_tipple(&root, &["checklist"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("review checklist is empty"), "{stdout}");
    let json = run_tipple(&root, &["checklist", "--json"]);
    let stdout = String::from_utf8_lossy(&json.stdout).into_owned();
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert!(value["items"].as_array().unwrap().is_empty());
    let _ = fs::remove_dir_all(&root);
}
