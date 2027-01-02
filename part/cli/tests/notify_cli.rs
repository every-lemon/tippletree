use std::process::Command;

fn run_notify(args: &[&str], notify_command: Option<&str>) -> std::process::Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_tipple"));
    command.arg("notify").args(args);
    match notify_command {
        Some(value) => command.env("TIPPLETREE_NOTIFY_COMMAND", value),
        None => command.env_remove("TIPPLETREE_NOTIFY_COMMAND"),
    };
    command.output().unwrap()
}

#[test]
fn notify_succeeds_without_a_configured_command() {
    let output = run_notify(&["--no-bell", "all done"], None);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("TippleTree: all done"), "{stdout}");
}

#[test]
fn notify_reports_a_failing_notify_command() {
    let output = run_notify(&["--no-bell", "hello"], Some("exit 3"));
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("tipple notify:"), "{stderr}");
    assert!(stderr.contains("exited with 3"), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("TippleTree: hello"), "{stdout}");
}

#[test]
fn notify_sends_with_an_empty_title_and_body() {
    let output = run_notify(&["--no-bell", "--title", ""], None);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("TippleTree: TippleTree"), "{stdout}");

    let blank = run_notify(&["--no-bell", "   "], None);
    assert!(blank.status.success());
    let stdout = String::from_utf8_lossy(&blank.stdout);
    assert!(stdout.contains("TippleTree: TippleTree"), "{stdout}");
}

#[test]
fn notify_passes_the_body_through_the_environment() {
    let dir = std::env::temp_dir().join(format!(
        "tipple-notify-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("body.log");
    let notify = format!(
        "printf '%s' \"$TIPPLETREE_NOTIFY_BODY\" > {}",
        log.display()
    );
    let body = "done; $(touch pwned) `id`";
    let output = run_notify(
        &["--no-bell", "--title", "$(touch pwned-title); rm -rf", body],
        Some(&notify),
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read_to_string(&log).unwrap(), body);
    assert!(!dir.join("pwned").exists());
    assert!(!dir.join("pwned-title").exists());
    let _ = std::fs::remove_dir_all(&dir);
}
