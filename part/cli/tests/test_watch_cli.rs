use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-test-watch-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    fs::create_dir_all(root.join("bin")).unwrap();
    root
}

fn fake_pytest(root: &Path) -> PathBuf {
    let log = root.join("pytest-calls.log");
    let flag = root.join("work").join("fixed.flag");
    let script = root.join("bin").join("pytest");
    fs::write(
        &script,
        format!(
            "#!/bin/sh\necho \"$@\" >> {}\nif [ -f {} ]; then\n  echo \"1 passed in 0.01s\"\n  exit 0\nfi\necho \"=================================== FAILURES ===================================\"\necho \"FAILED tests/test_math.py::test_add - AssertionError: assert 1 == 2\"\necho \"1 failed in 0.12s\"\nexit 1\n",
            log.display(),
            flag.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    log
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    let path = format!(
        "{}:{}",
        root.join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("PATH", path)
        .env("TIPPLETREE_KEYCHAIN", "off")
        .output()
        .unwrap()
}

#[test]
fn test_watch_reruns_only_the_failing_tests_after_a_change() {
    let root = temp_root("failing-set");
    fs::write(
        root.join("work").join("pyproject.toml"),
        "[project]\nname = \"demo\"\n",
    )
    .unwrap();
    let log = fake_pytest(&root);

    let trigger_root = root.clone();
    let trigger = std::thread::spawn(move || {
        let log_path = trigger_root.join("pytest-calls.log");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while std::time::Instant::now() < deadline {
            if fs::read_to_string(&log_path)
                .map(|text| !text.trim().is_empty())
                .unwrap_or(false)
            {
                fs::write(
                    trigger_root.join("work").join("src.py"),
                    "def add(a, b):\n    return a + b\n",
                )
                .unwrap();
                fs::write(trigger_root.join("work").join("fixed.flag"), "1").unwrap();
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    });

    let output = run_tipple(
        &root,
        &[
            "test",
            "watch",
            "--max-runs",
            "2",
            "--poll-ms",
            "10",
            "--debounce-ms",
            "10",
        ],
    );
    trigger.join().unwrap();
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    assert_eq!(output.status.code(), Some(0), "test watch: {text}");
    assert!(
        text.contains("test watch: run 1 fail"),
        "test watch: {text}"
    );
    assert!(
        text.contains("reruns 1 failing test(s): pytest -q -k \"test_add\""),
        "test watch: {text}"
    );
    assert!(
        text.contains("test watch: run 2 pass"),
        "test watch: {text}"
    );
    let calls: Vec<String> = fs::read_to_string(&log)
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect();
    assert_eq!(calls.len(), 2, "pytest calls: {calls:?}");
    assert_eq!(calls[0], "-q", "pytest calls: {calls:?}");
    assert_eq!(calls[1], "-q -k test_add", "pytest calls: {calls:?}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn test_watch_reports_a_missing_runner() {
    let root = temp_root("no-runner");
    let output = run_tipple(&root, &["test", "watch", "--max-runs", "1"]);
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8_lossy(&output.stderr).to_string();
    assert!(text.contains("no test runner detected"), "{text}");
    let _ = fs::remove_dir_all(&root);
}
