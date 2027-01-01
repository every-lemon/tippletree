use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-perf-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state").join("tippletree")).unwrap();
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
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

#[test]
fn perf_list_is_empty_without_baselines() {
    let root = temp_root("list-empty");
    let output = run_tipple(&root, &["perf", "list"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("no baselines in"), "{stdout}");
    let json = run_tipple(&root, &["perf", "list", "--json"]);
    let stdout = String::from_utf8_lossy(&json.stdout).into_owned();
    assert!(json.status.success(), "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value.as_array().map(|items| items.len()), Some(0));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn perf_run_saves_a_baseline_and_lists_it() {
    let root = temp_root("run-save");
    let output = run_tipple(
        &root,
        &[
            "perf",
            "run",
            "--iterations",
            "1",
            "--filter",
            "line_diff",
            "--save-baseline",
            "smoke",
            "--json",
        ],
    );
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["passed"], true);
    assert!(value["saved"].as_str().is_some(), "{value}");
    let samples = value["run"]["samples"].as_array().unwrap();
    assert!(!samples.is_empty(), "{value}");
    assert!(samples
        .iter()
        .all(|sample| sample["name"].as_str().unwrap_or("").contains("line_diff")));

    let list = run_tipple(&root, &["perf", "list", "--json"]);
    let stdout = String::from_utf8_lossy(&list.stdout).into_owned();
    assert!(list.status.success(), "{stdout}");
    let items: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let items = items.as_array().unwrap();
    assert_eq!(items.len(), 1, "{stdout}");
    assert_eq!(items[0]["label"], "smoke");
    assert_eq!(items[0]["workloads"], 1);

    let text = run_tipple(&root, &["perf", "list"]);
    let stdout = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(text.status.success(), "{stdout}");
    assert!(stdout.contains("1 baseline(s)"), "{stdout}");
    assert!(stdout.contains("smoke"), "{stdout}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn perf_run_compares_against_a_stored_baseline() {
    let root = temp_root("compare");
    let saved = run_tipple(
        &root,
        &[
            "perf",
            "run",
            "--iterations",
            "1",
            "--filter",
            "line_diff",
            "--save-baseline",
            "main",
        ],
    );
    assert!(
        saved.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&saved.stderr)
    );
    let compared = run_tipple(
        &root,
        &[
            "perf",
            "run",
            "--iterations",
            "1",
            "--filter",
            "line_diff",
            "--baseline",
            "main",
            "--threshold=1000000",
            "--json",
        ],
    );
    let stdout = String::from_utf8_lossy(&compared.stdout).into_owned();
    assert!(compared.status.success(), "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["baseline"], "main");
    assert_eq!(value["passed"], true);
    assert!(value["comparison"].is_object(), "{value}");
    assert_eq!(value["saved"], serde_json::Value::Null);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn perf_run_rejects_unknown_filters_and_negative_thresholds() {
    let root = temp_root("errors");
    let filtered = run_tipple(&root, &["perf", "run", "--filter", "no-such-workload-xyz"]);
    let stderr = String::from_utf8_lossy(&filtered.stderr).into_owned();
    assert_eq!(filtered.status.code(), Some(1));
    assert!(stderr.contains("no workload matches"), "{stderr}");
    assert!(stderr.contains("no-such-workload-xyz"), "{stderr}");

    let threshold = run_tipple(&root, &["perf", "run", "--threshold=-1"]);
    let stderr = String::from_utf8_lossy(&threshold.stderr).into_owned();
    assert_eq!(threshold.status.code(), Some(2));
    assert!(
        stderr.contains("--threshold must be a non-negative number"),
        "{stderr}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn perf_sample_falls_back_to_the_timing_wrapper_without_a_command() {
    let root = temp_root("sample");
    let output = run_tipple(&root, &["perf", "sample", "--iterations", "1", "--json"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["mode"], "timing-wrapper");
    assert!(value["command"].is_null(), "{value}");
    let hot = value["hot"].as_array().unwrap();
    assert!(!hot.is_empty(), "{value}");

    let text = run_tipple(&root, &["perf", "sample", "--iterations", "1"]);
    let stdout = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(text.status.success(), "{stdout}");
    assert!(stdout.contains("hottest functions"), "{stdout}");

    let missing = run_tipple(
        &root,
        &[
            "perf",
            "sample",
            "--iterations",
            "1",
            "--",
            "tipple-no-such-binary-xyz",
        ],
    );
    let stderr = String::from_utf8_lossy(&missing.stderr).into_owned();
    assert_eq!(missing.status.code(), Some(1));
    assert!(stderr.contains("tipple-no-such-binary-xyz"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}
