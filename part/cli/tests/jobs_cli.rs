use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use tipple_jobs::{JobRegistry, JobStatus};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-jobs-cli-{label}-{}-{}",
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
        .env_remove("TIPPLE_JOBS_DIR")
        .output()
        .unwrap()
}

#[test]
fn jobs_cli_lists_shows_attaches_and_kills() {
    let root = temp_root("empty");
    let empty = run_tipple(&root, &["jobs", "list"]);
    assert!(empty.status.success());
    assert!(String::from_utf8_lossy(&empty.stdout).contains("no background jobs"));
    let missing = run_tipple(&root, &["jobs", "show", "job-missing"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no background job"));

    let work = root.join("work");
    let jobs_dir = root.join("state").join("tippletree").join("jobs");
    let registry = JobRegistry::new(&jobs_dir);
    let long = registry.start("echo started; sleep 30", &work).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if registry.tail(&long.id, 4096).unwrap().contains("started") {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }

    let listed = run_tipple(&root, &["jobs", "list"]);
    assert!(listed.status.success());
    let list_text = String::from_utf8_lossy(&listed.stdout);
    assert!(list_text.contains(&long.id), "list: {list_text}");
    assert!(list_text.contains("running"), "list: {list_text}");
    assert!(
        list_text.contains("echo started; sleep 30"),
        "list: {list_text}"
    );

    let shown = run_tipple(&root, &["jobs", "show", &long.id, "--tail", "5"]);
    assert!(shown.status.success());
    let show_text = String::from_utf8_lossy(&shown.stdout);
    assert!(show_text.contains(&long.id), "show: {show_text}");
    assert!(show_text.contains("status: running"), "show: {show_text}");
    assert!(show_text.contains("started"), "show: {show_text}");

    let killed = run_tipple(&root, &["jobs", "kill", &long.id]);
    assert!(killed.status.success());
    assert!(String::from_utf8_lossy(&killed.stdout).contains("killed"));
    let after = registry.get(&long.id).unwrap().unwrap();
    assert_eq!(after.status, JobStatus::Killed);

    let quick = registry
        .start("echo attach-line; sleep 0.2; echo attach-tail", &work)
        .unwrap();
    let attached = run_tipple(&root, &["jobs", "attach", &quick.id, "--lines", "1"]);
    assert!(attached.status.success());
    let attach_text = String::from_utf8_lossy(&attached.stdout);
    assert!(attach_text.contains("attach-line"), "attach: {attach_text}");
    assert!(attach_text.contains("attach-tail"), "attach: {attach_text}");
    assert!(attach_text.contains(&quick.id), "attach: {attach_text}");
    assert!(attach_text.contains("exited"), "attach: {attach_text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn jobs_cli_wait_reports_completion_and_timeout() {
    let root = temp_root("wait");
    let work = root.join("work");
    let jobs_dir = root.join("state").join("tippletree").join("jobs");
    let registry = JobRegistry::new(&jobs_dir);

    let quick = registry.start("echo wait-done", &work).unwrap();
    let waited = run_tipple(&root, &["jobs", "wait", &quick.id, "--timeout", "10"]);
    assert!(waited.status.success());
    let text = String::from_utf8_lossy(&waited.stdout);
    assert!(text.contains(&quick.id), "wait: {text}");
    assert!(text.contains("exited (code 0)"), "wait: {text}");

    let slow = registry.start("sleep 30", &work).unwrap();
    let timed_out = run_tipple(&root, &["jobs", "wait", &slow.id, "--timeout", "0"]);
    assert_eq!(timed_out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&timed_out.stdout);
    assert!(text.contains("still running"), "wait: {text}");
    assert!(String::from_utf8_lossy(&timed_out.stderr).contains("did not finish"));
    assert_eq!(
        registry.get(&slow.id).unwrap().unwrap().status,
        JobStatus::Running
    );

    let json = run_tipple(
        &root,
        &["jobs", "wait", &slow.id, "--timeout", "0", "--json"],
    );
    assert_eq!(json.status.code(), Some(1));
    let payload: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(payload["id"], slow.id);
    assert_eq!(payload["status"], "running");
    assert_eq!(payload["running"], true);

    registry.kill(&slow.id).unwrap();
    let failed = registry.start("exit 4", &work).unwrap();
    let waited_failed = run_tipple(&root, &["jobs", "wait", &failed.id, "--timeout", "10"]);
    assert_eq!(waited_failed.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&waited_failed.stdout).contains("exited (code 4)"));

    let missing = run_tipple(&root, &["jobs", "wait", "job-missing", "--timeout", "1"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no background job"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn jobs_cli_list_json_reports_empty_and_records() {
    let root = temp_root("list-json");
    let empty = run_tipple(&root, &["jobs", "list", "--json"]);
    assert!(empty.status.success());
    assert_eq!(String::from_utf8_lossy(&empty.stdout).trim(), "[]");

    let work = root.join("work");
    let jobs_dir = root.join("state").join("tippletree").join("jobs");
    let registry = JobRegistry::new(&jobs_dir);
    let record = registry.start("echo listed", &work).unwrap();
    let done = registry.wait(&record.id, 10_000).unwrap();
    assert_eq!(done.status, JobStatus::Exited);

    let listed = run_tipple(&root, &["jobs", "list", "--json"]);
    assert!(listed.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    let jobs = payload.as_array().unwrap();
    assert_eq!(jobs.len(), 1);
    let job = &jobs[0];
    assert_eq!(job["id"], record.id);
    assert_eq!(job["status"], "exited");
    assert_eq!(job["exitCode"], 0);
    assert_eq!(job["running"], false);
    assert_eq!(
        job["logPath"],
        registry.log_path(&record.id).to_string_lossy().to_string()
    );
    assert!(job["elapsedMs"].as_u64().is_some());
    assert!(job["startedAtMs"].as_u64().is_some());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn jobs_cli_show_json_tails_and_caps_the_log() {
    let root = temp_root("show-json");
    let work = root.join("work");
    let jobs_dir = root.join("state").join("tippletree").join("jobs");
    let registry = JobRegistry::new(&jobs_dir);
    let record = registry
        .start("echo first; echo second; echo third", &work)
        .unwrap();
    registry.wait(&record.id, 10_000).unwrap();

    let shown = run_tipple(
        &root,
        &["jobs", "show", &record.id, "--tail", "2", "--json"],
    );
    assert!(shown.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(payload["id"], record.id);
    assert_eq!(payload["status"], "exited");
    assert_eq!(payload["exitCode"], 0);
    let output = payload["output"].as_str().unwrap();
    assert_eq!(output.lines().count(), 2, "output: {output}");
    assert!(!output.contains("first"), "output: {output}");
    assert!(output.ends_with("third"), "output: {output}");

    let big = registry.start("sleep 0.1", &work).unwrap();
    registry.wait(&big.id, 10_000).unwrap();
    let mut log = String::new();
    for index in 0..50_000 {
        log.push_str(&format!("line {index}\n"));
    }
    fs::write(registry.log_path(&big.id), &log).unwrap();
    let capped = run_tipple(&root, &["jobs", "show", &big.id, "--tail", "1", "--json"]);
    assert!(capped.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&capped.stdout).unwrap();
    assert_eq!(payload["output"].as_str().unwrap(), "line 49999");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn jobs_cli_logs_follows_output_until_the_job_finishes() {
    let root = temp_root("logs");
    let work = root.join("work");
    let jobs_dir = root.join("state").join("tippletree").join("jobs");
    let registry = JobRegistry::new(&jobs_dir);
    let record = registry
        .start("echo logs-first; sleep 0.3; echo logs-second", &work)
        .unwrap();
    let output = run_tipple(&root, &["jobs", "logs", &record.id, "--lines", "5"]);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("logs-first"), "logs: {text}");
    assert!(text.contains("logs-second"), "logs: {text}");
    assert!(text.contains("exited (code 0)"), "logs: {text}");

    let missing = run_tipple(&root, &["jobs", "logs", "job-missing", "--lines", "5"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no background job"));
    let _ = fs::remove_dir_all(&root);
}
