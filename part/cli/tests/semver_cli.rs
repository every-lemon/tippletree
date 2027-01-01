use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-semver-cli-{}-{}",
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

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn setup_repo(root: &Path) {
    let work = root.join("work");
    git(&work, &["init", "-q"]);
    git(&work, &["config", "user.email", "test@example.com"]);
    git(&work, &["config", "user.name", "Test"]);
    git(&work, &["config", "commit.gpgsign", "false"]);
    fs::write(
        work.join("Cargo.toml"),
        "[workspace]\nmembers = [\n    \"part/alpha\",\n]\n\n[workspace.package]\nversion = \"0.2.0\"\n",
    )
    .unwrap();
    fs::create_dir_all(work.join("part/alpha/src")).unwrap();
    fs::write(
        work.join("part/alpha/Cargo.toml"),
        "[package]\nname = \"alpha\"\nversion.workspace = true\n",
    )
    .unwrap();
    fs::write(
        work.join("part/alpha/src/lib.rs"),
        "pub fn parse(input: &str) -> usize {\n    input.len()\n}\n\npub struct Keep;\n\nfn private_helper() {}\n",
    )
    .unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "Added for alpha API"]);
    git(&work, &["tag", "v0.2.0"]);
    fs::write(
        work.join("part/alpha/src/lib.rs"),
        "pub fn parse(input: &str, strict: bool) -> usize {\n    input.len()\n}\n\npub struct Keep;\n\npub fn extra() -> bool {\n    true\n}\n\nfn private_helper() {}\n",
    )
    .unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "Changed for alpha API"]);
}

#[test]
fn semver_cli_reports_breaking_and_additive_changes_as_text_and_json() {
    let root = temp_root();
    setup_repo(&root);

    let json = run_tipple(
        &root,
        &["semver", "--base", "v0.2.0", "--head", "HEAD", "--json"],
    );
    assert!(json.status.success(), "{}", stderr(&json));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&json)).expect("semver JSON");
    assert_eq!(parsed["base"], "v0.2.0");
    assert_eq!(parsed["head"], "HEAD");
    assert_eq!(parsed["current_version"], "0.2.0");
    assert_eq!(parsed["bump"], "minor");
    assert_eq!(parsed["next_version"], "0.3.0");
    assert_eq!(parsed["breaking"][0]["name"], "parse");
    assert_eq!(parsed["additive"][0]["name"], "extra");

    let text = run_tipple(&root, &["semver"]);
    assert!(text.status.success(), "{}", stderr(&text));
    let report = stdout(&text);
    assert!(report.contains("### Breaking"), "{report}");
    assert!(report.contains("`alpha::parse`"), "{report}");
    assert!(report.contains("### Added"), "{report}");
    assert!(report.contains("`alpha::extra`"), "{report}");
    assert!(report.contains("0.3.0"), "{report}");

    let default_json = run_tipple(&root, &["semver", "--json"]);
    assert!(default_json.status.success(), "{}", stderr(&default_json));
    let default_parsed: serde_json::Value =
        serde_json::from_str(&stdout(&default_json)).expect("semver JSON");
    assert_eq!(default_parsed["base"], "v0.2.0");
    assert_eq!(default_parsed["head"], "HEAD");

    let bad = run_tipple(&root, &["semver", "--base", "not-a-ref"]);
    assert!(!bad.status.success());
    assert!(stderr(&bad).contains("tipple semver:"), "{}", stderr(&bad));

    let _ = fs::remove_dir_all(&root);
}
