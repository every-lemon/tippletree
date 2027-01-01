use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-dashboards-cli-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state").join("tippletree").join("usage")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn run_tipple(root: &Path, args: &[&str], extra_path: Option<&Path>) -> Output {
    let base_path = std::env::var("PATH").unwrap_or_default();
    let path = match extra_path {
        Some(dir) => format!("{}:{base_path}", dir.display()),
        None => base_path,
    };
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env("PATH", path)
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_OFFLINE")
        .output()
        .unwrap()
}

fn write_executable(dir: &Path, name: &str, body: &str) {
    fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, body).unwrap();
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&path, permissions).unwrap();
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Dashboards Test")
        .env("GIT_AUTHOR_EMAIL", "dashboards@example.com")
        .env("GIT_COMMITTER_NAME", "Dashboards Test")
        .env("GIT_COMMITTER_EMAIL", "dashboards@example.com")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn write_sample_repo(dir: &Path) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join("coverage")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\n[dependencies]\nserde = \"1\"\ntokio = \"1\"\n",
    )
    .unwrap();
    fs::write(dir.join("Cargo.lock"), "").unwrap();
    fs::write(
        dir.join("src/lib.rs"),
        "#[test]\nfn adds() {}\n#[test]\nfn subtracts() {}\n",
    )
    .unwrap();
    fs::write(
        dir.join("coverage").join("coverage-summary.json"),
        r#"{"total":{"lines":{"pct":87.5}},"src/lib.rs":{"lines":{"pct":87.5,"covered":7,"total":8}}}"#,
    )
    .unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

#[test]
fn audit_cli_reports_json_text_and_fix_from_detected_tool() {
    let root = temp_root("audit");
    let work = root.join("work");
    fs::write(work.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    fs::write(work.join("Cargo.lock"), "").unwrap();
    let fake_bin = root.join("fakebin");
    write_executable(
        &fake_bin,
        "cargo",
        "#!/bin/sh\nif [ \"$1\" = \"audit\" ] && [ \"$2\" = \"--json\" ]; then\n  printf '%s\\n' '{\"vulnerabilities\":{\"found\":true,\"count\":1,\"list\":[{\"advisory\":{\"id\":\"RUSTSEC-2024-0001\",\"package\":\"foo\",\"title\":\"Buffer overflow\",\"severity\":\"high\",\"url\":\"https://rustsec.org/advisories/RUSTSEC-2024-0001\"},\"versions\":{\"patched\":[\"1.2.4\"]},\"package\":{\"name\":\"foo\",\"version\":\"1.2.3\"}}]}}'\n  exit 1\nfi\nif [ \"$1\" = \"audit\" ] && [ \"$2\" = \"fix\" ]; then\n  echo \"fixed foo\"\n  exit 0\nfi\nexit 0\n",
    );

    let output = run_tipple(&root, &["audit", "--json"], Some(&fake_bin));
    assert!(
        !output.status.success(),
        "findings should exit non-zero: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let payload: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("audit --json parses");
    assert_eq!(payload["ok"], false);
    assert_eq!(payload["tool"], "cargo audit");
    assert_eq!(payload["ecosystem"], "cargo");
    assert_eq!(payload["count"], 1);
    assert_eq!(payload["severity_counts"]["high"], 1);
    assert_eq!(payload["findings"][0]["id"], "RUSTSEC-2024-0001");
    assert_eq!(payload["findings"][0]["package"], "foo");
    assert_eq!(payload["findings"][0]["version"], "1.2.3");
    assert_eq!(payload["findings"][0]["fixed"], "1.2.4");

    let text = run_tipple(&root, &["audit"], Some(&fake_bin));
    let stdout = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(stdout.contains("Dependency audit (cargo audit): 1 vulnerability"));
    assert!(stdout.contains("RUSTSEC-2024-0001"));
    assert!(stdout.contains("foo 1.2.3 Buffer overflow"));

    let fixed = run_tipple(&root, &["audit", "--fix"], Some(&fake_bin));
    let stdout = String::from_utf8_lossy(&fixed.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&fixed.stderr).into_owned();
    assert!(fixed.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("cargo audit fix: completed"), "{stdout}");
    assert!(stdout.contains("fixed foo"), "{stdout}");
}

#[test]
fn stats_cli_reads_ledger_window_as_text_and_json() {
    let root = temp_root("stats");
    let ledger = root
        .join("state")
        .join("tippletree")
        .join("usage")
        .join("ledger.jsonl");
    let now = now_ms();
    let records = [
        format!(
            r#"{{"timestamp":{},"session":"s1","provider":"anthropic","model":"claude","input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":10,"cache_read_input_tokens":20,"cost_usd":1.0}}"#,
            now.saturating_sub(1000)
        ),
        format!(
            r#"{{"timestamp":{},"session":"s2","provider":"openai","model":"gpt","input_tokens":200,"output_tokens":100,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"cost_usd":0.5}}"#,
            now.saturating_sub(86_400_000)
        ),
        format!(
            r#"{{"timestamp":{},"session":"s3","provider":"openai","model":"gpt","input_tokens":999,"output_tokens":999,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"cost_usd":9.0}}"#,
            now.saturating_sub(40 * 86_400_000)
        ),
    ];
    fs::write(&ledger, records.join("\n") + "\n").unwrap();

    let output = run_tipple(&root, &["stats", "--days", "7", "--json"], None);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    let payload: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("stats --json parses");
    assert_eq!(payload["days"], 7);
    assert_eq!(payload["total"]["requests"], 2);
    assert_eq!(payload["total"]["sessions"], 2);
    assert_eq!(payload["total"]["cost_micros"], 1_500_000);
    assert_eq!(payload["total"]["tokens"], 450);
    assert_eq!(payload["total"]["input_tokens"], 300);
    assert_eq!(payload["total"]["output_tokens"], 150);
    assert_eq!(
        payload["by_day"].as_array().map(|items| items.len()),
        Some(7)
    );
    assert_eq!(
        payload["by_model"].as_array().map(|items| items.len()),
        Some(2)
    );
    assert_eq!(payload["by_model"][0]["model"], "claude");
    assert_eq!(payload["by_model"][1]["model"], "gpt");
    assert_eq!(payload["by_provider"][0]["provider"], "anthropic");
    assert!(payload["peak_day"]["day"].is_string());
    let average = payload["average"]["cost_per_request_usd"]
        .as_f64()
        .unwrap_or(0.0);
    assert!((average - 0.75).abs() < 0.0001, "average: {average}");

    let text = run_tipple(&root, &["stats", "--days", "7"], None);
    let stdout = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(text.status.success());
    assert!(stdout.contains("Cost analytics (last 7 days)"), "{stdout}");
    assert!(
        stdout.contains("Spend      $1.5000  2 requests  2 sessions"),
        "{stdout}"
    );
    assert!(stdout.contains("claude"), "{stdout}");
    assert!(stdout.contains("Spend over time"), "{stdout}");
}

#[test]
fn usage_and_stats_cap_huge_day_windows() {
    let root = temp_root("days-cap");
    let stats = run_tipple(&root, &["stats", "--days", "1048576", "--json"], None);
    assert!(
        stats.status.success(),
        "{}",
        String::from_utf8_lossy(&stats.stderr)
    );
    let payload: serde_json::Value =
        serde_json::from_slice(&stats.stdout).expect("stats json parses");
    assert_eq!(payload["days"], 3650);
    assert_eq!(
        payload["by_day"].as_array().map(|items| items.len()),
        Some(3650)
    );
    let usage = run_tipple(&root, &["usage", "--days", "99999999999"], None);
    let stdout = String::from_utf8_lossy(&usage.stdout).into_owned();
    assert!(usage.status.success(), "{stdout}");
    assert!(stdout.contains("Usage (last 3650 days)"), "{stdout}");
}

#[test]
fn health_cli_reports_json_arrays_and_html() {
    let root = temp_root("health");
    let work = root.join("work");
    let other = root.join("other");
    write_sample_repo(&work);
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("Cargo.toml"), "[package]\nname = \"other\"\n").unwrap();

    let output = run_tipple(&root, &["health", "--json", "--no-issues"], None);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    let payload: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("health --json parses");
    assert_eq!(payload["repo"], "work");
    assert_eq!(payload["tests"]["files"], 1);
    assert_eq!(payload["tests"]["cases"], 2);
    assert_eq!(payload["coverage"]["percent"], 87.5);
    assert_eq!(
        payload["coverage"]["artifact"],
        "coverage/coverage-summary.json"
    );
    assert_eq!(payload["dependencies"]["count"], 2);
    assert_eq!(payload["dependencies"]["lockfile"]["path"], "Cargo.lock");
    assert_eq!(payload["issues"]["skipped"], true);
    assert_eq!(payload["hotspots"]["available"], true);
    let hotspots = payload["hotspots"]["files"]
        .as_array()
        .expect("hotspot files");
    assert!(!hotspots.is_empty());
    assert!(hotspots.iter().any(|file| file["file"] == "src/lib.rs"));

    let html = run_tipple(&root, &["health", "--html", "--no-issues"], None);
    let stdout = String::from_utf8_lossy(&html.stdout).into_owned();
    assert!(html.status.success());
    assert!(stdout.starts_with("<!doctype html>"), "{stdout}");
    assert!(stdout.contains("87.5%"));
    assert!(stdout.contains("src/lib.rs"));

    let work_arg = work.to_string_lossy().into_owned();
    let other_arg = other.to_string_lossy().into_owned();
    let multi = run_tipple(
        &root,
        &["health", &work_arg, &other_arg, "--json", "--no-issues"],
        None,
    );
    let stderr = String::from_utf8_lossy(&multi.stderr).into_owned();
    assert!(multi.status.success(), "stderr: {stderr}");
    let payload: serde_json::Value =
        serde_json::from_slice(&multi.stdout).expect("health multi json parses");
    let workspaces = payload.as_array().expect("array for multiple paths");
    assert_eq!(workspaces.len(), 2);
    assert_eq!(workspaces[0]["repo"], "work");
    assert_eq!(workspaces[1]["repo"], "other");
}

#[test]
fn dashboard_cli_combines_workspaces_as_text_json_and_html() {
    let root = temp_root("dashboard");
    let work = root.join("work");
    let other = root.join("other");
    write_sample_repo(&work);
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("Cargo.toml"), "[package]\nname = \"other\"\n").unwrap();
    let ledger = root
        .join("state")
        .join("tippletree")
        .join("usage")
        .join("ledger.jsonl");
    fs::write(
        &ledger,
        format!(
            r#"{{"timestamp":{},"session":"s1","provider":"anthropic","model":"claude","input_tokens":100,"output_tokens":50,"cache_creation_input_tokens":0,"cache_read_input_tokens":0,"cost_usd":0.25}}"#,
            now_ms()
        ) + "\n",
    )
    .unwrap();

    let work_arg = work.to_string_lossy().into_owned();
    let other_arg = other.to_string_lossy().into_owned();
    let json = run_tipple(
        &root,
        &[
            "dashboard",
            &work_arg,
            &other_arg,
            "--json",
            "--days",
            "30",
            "--no-issues",
        ],
        None,
    );
    let stderr = String::from_utf8_lossy(&json.stderr).into_owned();
    assert!(json.status.success(), "stderr: {stderr}");
    let payload: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("dashboard --json parses");
    assert_eq!(payload["window_days"], 30);
    let workspaces = payload["workspaces"].as_array().expect("workspaces array");
    assert_eq!(workspaces.len(), 2);
    assert_eq!(workspaces[0]["repo"], "work");
    assert_eq!(workspaces[1]["repo"], "other");
    assert_eq!(workspaces[0]["coverage"]["percent"], 87.5);
    assert!(workspaces[0]["activity"].is_object());
    assert!(workspaces[0]["workspace_sessions"].is_array());
    assert!(payload["sessions"].is_array());

    let html = run_tipple(
        &root,
        &["dashboard", &work_arg, &other_arg, "--html", "--no-issues"],
        None,
    );
    let stdout = String::from_utf8_lossy(&html.stdout).into_owned();
    assert!(html.status.success());
    assert!(stdout.starts_with("<!doctype html>"), "{stdout}");
    assert!(stdout.contains("Recent sessions"), "{stdout}");
    assert!(stdout.contains("work"), "{stdout}");
    assert!(stdout.contains("other"), "{stdout}");

    let text = run_tipple(
        &root,
        &["dashboard", &work_arg, &other_arg, "--no-issues"],
        None,
    );
    let stdout = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(text.status.success());
    assert!(
        stdout.contains("Workspace dashboard (2 workspaces"),
        "{stdout}"
    );
    assert!(stdout.contains("== work ("), "{stdout}");
    assert!(stdout.contains("== other ("), "{stdout}");
    assert!(stdout.contains("coverage 87.5%"), "{stdout}");
}
