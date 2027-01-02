use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-crash-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    root
}

fn crash_files(logs: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(logs)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .map(|name| name.starts_with("crash-") && name.ends_with(".log"))
                        .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

#[test]
fn crash_worker() {
    if std::env::var_os("TIPPLETREE_CRASH_WORKER").is_none() {
        return;
    }
    tipple_cli::logging::install_panic_hook();
    if let Ok(delay) = std::env::var("TIPPLETREE_CRASH_DELAY_MS") {
        if let Ok(ms) = delay.parse::<u64>() {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }
    panic!("simulated crash for diagnostics");
}

#[test]
fn panic_hook_writes_report_and_prints_note() {
    let root = temp_root("hook");
    let logs = root.join("state").join("tippletree").join("logs");
    fs::create_dir_all(&logs).unwrap();
    fs::write(
        logs.join("tippletree.log"),
        "2027-01-01T00:00:00.000Z INFO  cli: recent log line before crash\n",
    )
    .unwrap();
    let exe = std::env::current_exe().unwrap();
    let output = Command::new(exe)
        .args(["--exact", "crash_worker", "--nocapture"])
        .env("TIPPLETREE_CRASH_WORKER", "1")
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .expect("run crash worker");
    assert!(!output.status.success(), "worker should exit non-zero");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let crashes = crash_files(&logs);
    assert_eq!(crashes.len(), 1, "stderr: {stderr}");
    let crash_path = &crashes[0];
    assert!(
        stderr.contains(&crash_path.display().to_string()),
        "stderr should point at the crash report: {stderr}"
    );
    assert!(stderr.contains("crash report written to"));
    let report = fs::read_to_string(crash_path).unwrap();
    assert!(report.contains("TippleTree crash report"));
    assert!(report.contains("version: tippletree"));
    assert!(report.contains("platform:"));
    assert!(report.contains("location:"));
    assert!(report.contains("message: simulated crash for diagnostics"));
    assert!(report.contains("recent log line before crash"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn crash_worker_leaks() {
    if std::env::var_os("TIPPLETREE_CRASH_LEAK_WORKER").is_none() {
        return;
    }
    tipple_cli::logging::install_panic_hook();
    let token = std::env::var("CRASH_TEST_TOKEN").unwrap_or_default();
    panic!("leaked token {token} at /home/someone/.ssh/id_rsa with OPENAI_API_KEY=shhhsecret123");
}

#[test]
fn panic_report_redacts_tokens_env_and_outside_paths() {
    let root = temp_root("redact");
    let logs = root.join("state").join("tippletree").join("logs");
    fs::create_dir_all(&logs).unwrap();
    let exe = std::env::current_exe().unwrap();
    let output = Command::new(exe)
        .args(["--exact", "crash_worker_leaks", "--nocapture"])
        .env("TIPPLETREE_CRASH_LEAK_WORKER", "1")
        .env("CRASH_TEST_TOKEN", "ghp_abcdef1234567890abcdef")
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .expect("run crash worker");
    assert!(!output.status.success(), "worker should exit non-zero");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let crashes = crash_files(&logs);
    assert_eq!(crashes.len(), 1, "stderr: {stderr}");
    let report = fs::read_to_string(&crashes[0]).unwrap();
    assert!(!report.contains("ghp_abcdef1234567890abcdef"), "{report}");
    assert!(!report.contains("/home/someone"), "{report}");
    assert!(!report.contains("shhhsecret123"), "{report}");
    assert!(report.contains("backtrace:"));
    assert!(!stderr.contains("ghp_abcdef1234567890abcdef"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn log_level_flag_writes_scrubbed_log_file() {
    let root = temp_root("flag");
    let secret = "sk-test-secret-should-not-leak";
    let output = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(["--log-level", "debug", "themes", "list"])
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("OPENAI_API_KEY", secret)
        .output()
        .expect("run tipple");
    assert_eq!(output.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("DEBUG"), "logs must not go to stdout");
    let log_path = root
        .join("state")
        .join("tippletree")
        .join("logs")
        .join("tippletree.log");
    let text = fs::read_to_string(&log_path).expect("log file written");
    assert!(text.contains("INFO"));
    assert!(text.contains("DEBUG"));
    assert!(text.contains("cli:"));
    assert!(!text.contains(secret));
    let doctor = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(["doctor"])
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .expect("run doctor");
    let doctor_out = String::from_utf8_lossy(&doctor.stdout);
    assert!(doctor_out.contains("log dir:"));
    assert!(doctor_out.contains("last crash: none"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn crash_report_command_shows_and_lists_reports() {
    let root = temp_root("command");
    let logs = root.join("state").join("tippletree").join("logs");
    fs::create_dir_all(&logs).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_tipple"))
            .args(args)
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_STATE_HOME", root.join("state"))
            .output()
            .expect("run tipple")
    };

    let empty = run(&["crash-report"]);
    assert_eq!(empty.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&empty.stderr).contains("no crash report found"));

    fs::write(
        logs.join("crash-1000.log"),
        "TippleTree crash report\nmessage: first crash\n",
    )
    .unwrap();
    fs::write(
        logs.join("crash-2000.log"),
        "TippleTree crash report\nmessage: second crash\n",
    )
    .unwrap();

    let show = run(&["crash-report"]);
    assert_eq!(show.status.code(), Some(0));
    let stdout = String::from_utf8_lossy(&show.stdout);
    assert!(stdout.contains("message: second crash"), "{stdout}");
    assert!(!stdout.contains("message: first crash"));

    let path = run(&["crash-report", "--path"]);
    assert_eq!(path.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&path.stdout)
        .trim()
        .ends_with("crash-2000.log"));

    let list = run(&["crash-report", "--list"]);
    assert_eq!(list.status.code(), Some(0));
    let listed: Vec<String> = String::from_utf8_lossy(&list.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(listed.len(), 2);
    assert!(listed[0].ends_with("crash-2000.log"));
    assert!(listed[1].ends_with("crash-1000.log"));

    let json = run(&["crash-report", "--json"]);
    assert_eq!(json.status.code(), Some(0));
    let parsed: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&json.stdout)).unwrap();
    assert!(parsed["path"]
        .as_str()
        .unwrap_or_default()
        .ends_with("crash-2000.log"));
    assert!(parsed["report"]
        .as_str()
        .unwrap_or_default()
        .contains("message: second crash"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn panic_hook_does_not_abort_when_stderr_is_closed() {
    let root = temp_root("closed-stderr");
    let logs = root.join("state").join("tippletree").join("logs");
    fs::create_dir_all(&logs).unwrap();
    let exe = std::env::current_exe().unwrap();
    let mut child = Command::new(exe)
        .args(["--exact", "crash_worker", "--nocapture"])
        .env("TIPPLETREE_CRASH_WORKER", "1")
        .env("TIPPLETREE_CRASH_DELAY_MS", "300")
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn crash worker");
    drop(child.stderr.take());
    let output = child.wait_with_output().expect("wait for worker");
    assert_eq!(
        output.status.code(),
        Some(101),
        "the hook must not turn a panic into an abort when stderr is closed"
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("crash_worker"), "stdout: {stdout}");
    assert!(stdout.contains("test result: FAILED"), "stdout: {stdout}");
    assert_eq!(crash_files(&logs).len(), 1);
    let _ = fs::remove_dir_all(&root);
}
