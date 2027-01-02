use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-replay-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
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
        .stdin(Stdio::null())
        .output()
        .expect("run tipple")
}

fn command_available(root: &Path, args: &[&str]) -> bool {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn replay_cli_runs_committed_fixture_offline_and_deterministically() {
    let root = temp_root();
    if !command_available(&root, &["replay", "--help"]) {
        eprintln!("skipping replay CLI test: `tipple replay` is not on main yet");
        return;
    }
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("loop")
        .join("tests")
        .join("fixtures")
        .join("replay")
        .join("session.json");
    if !fixture.is_file() {
        eprintln!("skipping replay CLI test: committed fixture is missing");
        return;
    }
    let fixture_arg = fixture.to_string_lossy().to_string();

    let first = run_tipple(&root, &["replay", &fixture_arg]);
    assert!(first.status.success(), "{}", stderr(&first));
    let text = stdout(&first);
    assert!(text.contains("recorded reply"), "{text}");

    let json_one = run_tipple(&root, &["replay", &fixture_arg, "--json"]);
    assert!(json_one.status.success(), "{}", stderr(&json_one));
    let parsed_one: serde_json::Value =
        serde_json::from_str(&stdout(&json_one)).expect("replay JSON");
    assert!(parsed_one.get("text").and_then(|v| v.as_str()).is_some());
    assert!(parsed_one
        .get("transcript")
        .and_then(|v| v.as_str())
        .map(|value| value.contains("recorded reply"))
        .unwrap_or(false));
    assert!(parsed_one
        .get("events")
        .and_then(|v| v.as_array())
        .map(|events| !events.is_empty())
        .unwrap_or(false));

    let json_two = run_tipple(&root, &["replay", &fixture_arg, "--json"]);
    assert!(json_two.status.success(), "{}", stderr(&json_two));
    let parsed_two: serde_json::Value =
        serde_json::from_str(&stdout(&json_two)).expect("replay JSON");
    assert_eq!(parsed_one, parsed_two);

    let missing = run_tipple(&root, &["replay", "does-not-exist.json"]);
    assert!(!missing.status.success());
    assert!(
        stderr(&missing).contains("failed to read fixture"),
        "{}",
        stderr(&missing)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn replay_cli_exits_nonzero_when_a_fixture_runs_out_of_responses() {
    let root = temp_root();
    if !command_available(&root, &["replay", "--help"]) {
        eprintln!("skipping replay CLI test: `tipple replay` is not on main yet");
        return;
    }
    let fixture = root.join("work").join("exhausted.json");
    fs::write(
        &fixture,
        r#"{"version":1,"provider":"replay","model":"replay-model","prompt":"say something","responses":[],"tools":[]}"#,
    )
    .unwrap();
    let fixture_arg = fixture.to_string_lossy().to_string();

    let output = run_tipple(&root, &["replay", &fixture_arg]);
    assert!(!output.status.success(), "stdout: {}", stdout(&output));
    assert!(
        stderr(&output).contains("replay stopped with an error"),
        "{}",
        stderr(&output)
    );
    assert!(stderr(&output).contains("exhausted"), "{}", stderr(&output));

    let json_output = run_tipple(&root, &["replay", &fixture_arg, "--json"]);
    assert!(
        !json_output.status.success(),
        "stdout: {}",
        stdout(&json_output)
    );
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout(&json_output)).expect("replay JSON");
    assert!(parsed
        .get("events")
        .and_then(|value| value.as_array())
        .map(|events| !events.is_empty())
        .unwrap_or(false));

    let _ = fs::remove_dir_all(&root);
}
