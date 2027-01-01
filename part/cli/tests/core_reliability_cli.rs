use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-core-cli-{label}-{}-{}",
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
        .env_remove("TIPPLETREE_OFFLINE")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn bisect_cli_reports_culprit_commit_in_git_repo() {
    let root = temp_root("bisect");
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    fs::write(repo.join("app.txt"), "one\n").unwrap();
    git(&repo, &["add", "app.txt"]);
    git(&repo, &["commit", "-q", "-m", "good start"]);
    fs::write(repo.join("app.txt"), "two\n").unwrap();
    git(&repo, &["add", "app.txt"]);
    git(&repo, &["commit", "-q", "-m", "still good"]);
    fs::write(repo.join("broken.txt"), "boom\n").unwrap();
    git(&repo, &["add", "broken.txt"]);
    git(&repo, &["commit", "-q", "-m", "break the build"]);

    let output = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(["bisect", "--test", "test ! -f broken.txt", "--json"])
        .current_dir(&repo)
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        stdout(&output),
        stderr(&output)
    );
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["found"].as_bool(), Some(true));
    assert_eq!(
        value["culprit"]["subject"].as_str(),
        Some("break the build")
    );
    assert!(value["steps"]
        .as_array()
        .map(|steps| !steps.is_empty())
        .unwrap_or(false));
    assert!(value["revert_hint"]
        .as_str()
        .unwrap_or("")
        .contains("git revert"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cost_guardrail_thresholds_round_trip_through_config_cli() {
    let root = temp_root("budget");
    let set = run_tipple(
        &root,
        &["config", "set", "budget.warn_at", "0.5, 0.8, 0.95"],
    );
    assert!(set.status.success(), "stderr: {}", stderr(&set));
    assert!(stdout(&set).contains("budget.warn_at = 0.5, 0.8, 0.95"));
    let show = run_tipple(&root, &["config", "show"]);
    assert!(show.status.success(), "stderr: {}", stderr(&show));
    assert!(stdout(&show).contains("warn_at"));
    let validate = run_tipple(&root, &["config", "validate"]);
    assert!(validate.status.success(), "stderr: {}", stderr(&validate));
    let bad = run_tipple(&root, &["config", "set", "budget.warn_at", "0.5, 1.2"]);
    assert!(!bad.status.success());
    assert!(stderr(&bad).contains("budget.warn_at"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn offline_mode_blocks_update_and_is_configurable_by_cli() {
    let root = temp_root("offline");
    let set = run_tipple(&root, &["config", "set", "general.offline", "true"]);
    assert!(set.status.success(), "stderr: {}", stderr(&set));
    let update = run_tipple(&root, &["update", "--check"]);
    assert!(!update.status.success());
    assert!(stderr(&update).contains("offline mode"));
    let validate = run_tipple(&root, &["config", "validate"]);
    assert!(validate.status.success(), "stderr: {}", stderr(&validate));
    let demo = run_tipple(&root, &["run", "--demo", "--offline", "offline demo"]);
    assert!(demo.status.success(), "stderr: {}", stderr(&demo));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn update_channel_accepts_config_and_rejects_unknown_channel() {
    let root = temp_root("channels");
    let set = run_tipple(&root, &["config", "set", "general.update_channel", "beta"]);
    assert!(set.status.success(), "stderr: {}", stderr(&set));
    assert!(stdout(&set).contains("general.update_channel = beta"));
    let show = run_tipple(&root, &["config", "show"]);
    assert!(stdout(&show).contains("update_channel = \"beta\""));
    let bad_config = run_tipple(
        &root,
        &["config", "set", "general.update_channel", "hourly"],
    );
    assert!(!bad_config.status.success());
    assert!(stderr(&bad_config).contains("general.update_channel"));
    let bad_flag = run_tipple(&root, &["update", "--channel", "hourly", "--check"]);
    assert!(!bad_flag.status.success());
    assert!(stderr(&bad_flag).contains("unknown channel"));
    let _ = fs::remove_dir_all(&root);
}
