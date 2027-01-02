use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use tipple_jobs::{JobError, JobRegistry, JobStatus};

fn temp_root(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "tipple-jobs-{label}-{}-{nanos}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn quick_job_records_exit_code_and_merged_output() {
    let root = temp_root("quick");
    let registry = JobRegistry::new(&root);
    let job = registry
        .start("echo hello; echo oops >&2; exit 3", &root)
        .unwrap();
    assert_eq!(job.status, JobStatus::Running);
    let done = registry.wait(&job.id, 5000).unwrap();
    assert_eq!(done.status, JobStatus::Exited);
    assert_eq!(done.exit_code, Some(3));
    assert!(done.ended_at_ms.is_some());
    let output = registry.tail(&job.id, 4096).unwrap();
    assert!(output.contains("hello"));
    assert!(output.contains("oops"));
    let listed = registry.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, job.id);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn long_running_job_survives_registry_restart_and_kill() {
    let root = temp_root("long");
    let registry = JobRegistry::new(&root);
    let job = registry.start("sleep 30", &root).unwrap();
    assert_eq!(job.status, JobStatus::Running);
    let reopened = JobRegistry::new(&root);
    let listed = reopened.list().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].status, JobStatus::Running);
    let waiting = reopened.wait(&job.id, 120).unwrap();
    assert_eq!(waiting.status, JobStatus::Running);
    let killed = reopened.kill(&job.id).unwrap();
    assert_eq!(killed.status, JobStatus::Killed);
    assert!(killed.ended_at_ms.is_some());
    let after = JobRegistry::new(&root).get(&job.id).unwrap().unwrap();
    assert_eq!(after.status, JobStatus::Killed);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn output_streams_into_log_and_is_readable_after_restart() {
    let root = temp_root("restart");
    let registry = JobRegistry::new(&root);
    let job = registry
        .start("echo first; sleep 0.4; echo survived", &root)
        .unwrap();
    let reopened = JobRegistry::new(&root);
    let early = reopened.wait(&job.id, 100).unwrap();
    assert_eq!(early.status, JobStatus::Running);
    let done = reopened.wait(&job.id, 5000).unwrap();
    assert_eq!(done.status, JobStatus::Exited);
    assert_eq!(done.exit_code, Some(0));
    let output = reopened.tail(&job.id, 4096).unwrap();
    assert!(output.contains("first"));
    assert!(output.contains("survived"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tail_bounds_bytes_for_large_logs() {
    let root = temp_root("tail");
    let registry = JobRegistry::new(&root);
    let job = registry
        .start(
            "head -c 200000 /dev/zero | tr '\\0' 'a'; printf 'END'",
            &root,
        )
        .unwrap();
    let done = registry.wait(&job.id, 5000).unwrap();
    assert_eq!(done.status, JobStatus::Exited);
    let output = registry.tail(&job.id, 64).unwrap();
    assert!(output.len() <= 64);
    assert!(output.ends_with("END"));
    assert!(!output.contains("first"));
    let (incremental, offset) = registry.tail_after(&job.id, 0, 32).unwrap();
    assert!(incremental.len() <= 32);
    assert!(offset >= 200000);
    let _ = std::fs::remove_dir_all(&root);
    let _ = root;
}

#[test]
fn unknown_and_invalid_ids_report_clean_errors() {
    let root = temp_root("errors");
    let registry = JobRegistry::new(&root);
    assert_eq!(registry.get("job-missing").unwrap(), None);
    assert_eq!(
        registry.kill("job-missing").unwrap_err(),
        JobError::NotFound("job-missing".to_string())
    );
    assert_eq!(
        registry.get("../escape").unwrap_err(),
        JobError::InvalidId("../escape".to_string())
    );
    assert_eq!(registry.list().unwrap().len(), 0);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn tail_rejects_ids_that_escape_the_jobs_directory() {
    let root = temp_root("escape");
    let registry = JobRegistry::new(root.join("jobs"));
    std::fs::write(root.join("victim.log"), "top secret\n").unwrap();
    assert_eq!(
        registry.tail("../victim", 1024).unwrap_err(),
        JobError::InvalidId("../victim".to_string())
    );
    assert_eq!(
        registry.tail_after("../victim", 0, 1024).unwrap_err(),
        JobError::InvalidId("../victim".to_string())
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn clear_finished_keeps_running_jobs() {
    let root = temp_root("clear");
    let registry = JobRegistry::new(&root);
    let quick = registry.start("echo done", &root).unwrap();
    registry.wait(&quick.id, 5000).unwrap();
    let long = registry.start("sleep 30", &root).unwrap();
    let removed = registry.clear_finished().unwrap();
    assert_eq!(removed, 1);
    let remaining = registry.list().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, long.id);
    registry.kill(&long.id).unwrap();
    let _ = std::fs::remove_dir_all(&root);
}
