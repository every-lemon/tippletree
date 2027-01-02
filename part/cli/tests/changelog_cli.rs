use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-changelog-cli-{}-{}",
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

fn git(work: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(work)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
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

fn setup_repo(root: &Path) {
    let work = root.join("work");
    git(&work, &["init", "-q"]);
    git(&work, &["config", "user.email", "test@example.com"]);
    git(&work, &["config", "user.name", "Test"]);
    git(&work, &["config", "commit.gpgsign", "false"]);
    fs::write(work.join("CHANGELOG.md"), "# Changelog\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "Added for initial release"]);
    git(&work, &["tag", "v0.0.1"]);
    fs::write(work.join("a.txt"), "a\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "Fixed for flaky parser"]);
}

#[test]
fn changelog_date_requires_a_version_heading() {
    let root = temp_root();
    setup_repo(&root);

    let output = run_tipple(&root, &["changelog", "--date", "2027-03-04"]);
    assert!(
        !output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(stderr.contains("--date needs --version"), "{stderr}");

    let plain = run_tipple(&root, &["changelog"]);
    assert!(plain.status.success());
    let stdout = String::from_utf8_lossy(&plain.stdout).into_owned();
    assert!(stdout.starts_with("## Unreleased\n"), "{stdout}");
    assert!(stdout.contains("- Flaky parser"), "{stdout}");

    let versioned = run_tipple(
        &root,
        &["changelog", "--version", "0.1.0", "--date", "2027-03-04"],
    );
    assert!(versioned.status.success());
    let stdout = String::from_utf8_lossy(&versioned.stdout).into_owned();
    assert!(stdout.starts_with("## 0.1.0 (2027-03-04)\n"), "{stdout}");
}
