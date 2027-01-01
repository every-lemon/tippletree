use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-fix-last-cli-{label}-{}-{}",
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
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

#[test]
fn record_last_and_fix_last_dry_run_print_failure_and_prompt() {
    let root = temp_root("dry-run");
    let recorded = run_tipple(
        &root,
        &[
            "record-last",
            "--exit-code",
            "127",
            "--output",
            "bash: cargo: command not found",
            "--",
            "cargo",
            "biuld",
        ],
    );
    let stderr = String::from_utf8_lossy(&recorded.stderr).into_owned();
    assert!(recorded.status.success(), "stderr: {stderr}");
    let output = run_tipple(&root, &["fix-last", "--dry-run"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("command: cargo biuld"), "{stdout}");
    assert!(stdout.contains("exit code: 127"), "{stdout}");
    assert!(
        stdout.contains("bash: cargo: command not found"),
        "{stdout}"
    );
    assert!(stdout.contains("prompt:"), "{stdout}");
    assert!(stdout.contains("COMMAND: <corrected command>"), "{stdout}");
    let state_file = root
        .join("state")
        .join("tippletree")
        .join("last-error.json");
    assert!(state_file.is_file(), "{}", state_file.display());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn fix_last_without_recorded_error_explains_how_to_record() {
    let root = temp_root("empty");
    let output = run_tipple(&root, &["fix-last"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(stderr.contains("no recorded shell error"), "{stderr}");
    assert!(stderr.contains("shell-hook"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn shell_hook_prints_snippets_for_supported_shells() {
    let root = temp_root("hook");
    let bash = run_tipple(&root, &["shell-hook", "bash"]);
    let stdout = String::from_utf8_lossy(&bash.stdout).into_owned();
    assert!(bash.status.success(), "{stdout}");
    assert!(stdout.contains("PROMPT_COMMAND"), "{stdout}");
    assert!(stdout.contains("record-last"), "{stdout}");
    let fish = run_tipple(&root, &["shell-hook", "fish"]);
    let stdout = String::from_utf8_lossy(&fish.stdout).into_owned();
    assert!(fish.status.success(), "{stdout}");
    assert!(stdout.contains("fish_prompt"), "{stdout}");
    let bad = run_tipple(&root, &["shell-hook", "tcsh"]);
    assert!(!bad.status.success());
    let stderr = String::from_utf8_lossy(&bad.stderr).into_owned();
    assert!(stderr.contains("unsupported shell"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}
