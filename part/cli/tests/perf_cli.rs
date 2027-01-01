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
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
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
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap()
}

#[test]
fn perf_run_saves_baseline_and_fails_past_the_threshold() {
    let root = temp_root("regression");

    let first = run_tipple(
        &root,
        &[
            "perf",
            "run",
            "--iterations",
            "5",
            "--save-baseline",
            "ci",
            "--json",
        ],
    );
    assert!(
        first.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    let saved_run: serde_json::Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(saved_run["passed"].as_bool(), Some(true));
    assert!(saved_run["comparison"].is_null());
    let saved_path = PathBuf::from(saved_run["saved"].as_str().unwrap());
    assert!(saved_path.is_file(), "missing {}", saved_path.display());

    let normal = run_tipple(
        &root,
        &[
            "perf",
            "run",
            "--iterations",
            "5",
            "--baseline",
            "ci",
            "--threshold",
            "100000",
        ],
    );
    assert!(
        normal.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&normal.stderr)
    );
    let stdout = String::from_utf8_lossy(&normal.stdout);
    assert!(stdout.contains("compare ci -> current"), "stdout: {stdout}");

    let mut baseline: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&saved_path).unwrap()).unwrap();
    for sample in baseline["samples"].as_array_mut().unwrap() {
        let faster = sample["ns_per_iter"].as_f64().unwrap() / 50.0;
        sample["ns_per_iter"] = serde_json::json!(faster.max(0.001));
    }
    fs::write(&saved_path, serde_json::to_string(&baseline).unwrap()).unwrap();

    let regressed = run_tipple(
        &root,
        &[
            "perf",
            "run",
            "--iterations",
            "5",
            "--baseline",
            "ci",
            "--threshold",
            "10",
        ],
    );
    assert_eq!(regressed.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&regressed.stderr);
    assert!(stderr.contains("regression"), "stderr: {stderr}");
    let stdout = String::from_utf8_lossy(&regressed.stdout);
    assert!(stdout.contains("regressed"), "stdout: {stdout}");

    let listed = run_tipple(&root, &["perf", "list", "--json"]);
    assert!(listed.status.success());
    let baselines: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(baselines[0]["label"].as_str(), Some("ci"));
    assert!(baselines[0]["workloads"].as_u64().unwrap() >= 5);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn perf_run_notes_a_missing_baseline_and_filters_workloads() {
    let root = temp_root("missing");
    let output = run_tipple(
        &root,
        &[
            "perf",
            "run",
            "--iterations",
            "3",
            "--filter",
            "line_diff",
            "--baseline",
            "absent",
        ],
    );
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("line_diff"), "stdout: {stdout}");
    assert!(
        stdout.contains("no stored baseline `absent`"),
        "stdout: {stdout}"
    );
    assert!(!stdout.contains("injection_scan"), "stdout: {stdout}");

    let unknown = run_tipple(
        &root,
        &["perf", "run", "--iterations", "3", "--filter", "nope"],
    );
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("no workload matches"));

    let bad_threshold = run_tipple(
        &root,
        &["perf", "run", "--iterations", "3", "--threshold", "-5"],
    );
    assert!(!bad_threshold.status.success());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn perf_sample_ranks_hot_functions_and_wraps_commands() {
    let root = temp_root("sample");
    let wrapped = run_tipple(
        &root,
        &["perf", "sample", "--iterations", "3", "--top", "3"],
    );
    assert!(wrapped.status.success());
    let stdout = String::from_utf8_lossy(&wrapped.stdout);
    assert!(stdout.contains("hottest functions"), "stdout: {stdout}");
    let lines: Vec<&str> = stdout
        .lines()
        .filter(|line| line.contains("ns/iter"))
        .collect();
    assert_eq!(lines.len(), 3, "stdout: {stdout}");

    let json = run_tipple(
        &root,
        &[
            "perf",
            "sample",
            "--iterations",
            "3",
            "--top",
            "2",
            "--json",
        ],
    );
    assert!(json.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed["mode"].as_str(), Some("timing-wrapper"));
    assert_eq!(parsed["hot"].as_array().unwrap().len(), 2);

    let command = run_tipple(
        &root,
        &[
            "perf",
            "sample",
            "--iterations",
            "3",
            "--top",
            "1",
            "--",
            "echo",
            "perf-cli-probe",
        ],
    );
    assert!(
        command.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&command.stderr)
    );
    let stdout = String::from_utf8_lossy(&command.stdout);
    assert!(stdout.contains("echo perf-cli-probe"), "stdout: {stdout}");
    let _ = fs::remove_dir_all(&root);
}
