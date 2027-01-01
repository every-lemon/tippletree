use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-artifacts-cli-{}-{}",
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

fn setup_workspace(work: &Path) {
    git(work, &["init", "-q"]);
    git(work, &["config", "user.email", "test@example.com"]);
    git(work, &["config", "user.name", "Test"]);
    git(work, &["config", "commit.gpgsign", "false"]);
    fs::write(
        work.join("Cargo.toml"),
        "[workspace]\nmembers = [\n    \"part/alpha\",\n]\n",
    )
    .unwrap();
    fs::create_dir_all(work.join("part/alpha/src")).unwrap();
    fs::write(
        work.join("part/alpha/Cargo.toml"),
        "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        work.join("part/alpha/src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\n#[test]\nfn adds() {\n    assert_eq!(add(1, 2), 3);\n}\n",
    )
    .unwrap();
    git(work, &["add", "-A"]);
    git(work, &["commit", "-q", "-m", "Added for alpha crate"]);
    git(work, &["tag", "v0.1.0"]);
    fs::write(
        work.join("part/alpha/src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n\npub fn sub(a: i32, b: i32) -> i32 {\n    a - b\n}\n\n#[test]\nfn adds() {\n    assert_eq!(add(1, 2), 3);\n}\n",
    )
    .unwrap();
    git(work, &["add", "-A"]);
    git(work, &["commit", "-q", "-m", "Added for subtraction"]);
}

#[test]
fn artifacts_cli_writes_bundle_and_reports_json_and_text() {
    let root = temp_root();
    let work = root.join("work");
    setup_workspace(&work);

    let json_run = run_tipple(
        &root,
        &[
            "artifacts",
            "--out",
            "dist/bundle",
            "--version",
            "0.1.0",
            "--json",
        ],
    );
    assert!(json_run.status.success(), "{}", stderr(&json_run));
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout(&json_run)).expect("artifacts JSON");
    assert!(parsed["directory"]
        .as_str()
        .unwrap()
        .ends_with("dist/bundle"));
    let artifacts = parsed["artifacts"].as_array().unwrap();
    let names: Vec<&str> = artifacts
        .iter()
        .filter_map(|item| item["name"].as_str())
        .collect();
    for expected in [
        "architecture.svg",
        "architecture.md",
        "report.md",
        "changelog.md",
        "report.pdf",
        "changelog.pdf",
        "index.html",
    ] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }
    for item in artifacts {
        let path = work
            .join("dist/bundle")
            .join(item["name"].as_str().unwrap());
        assert!(path.is_file(), "missing file {}", path.display());
        assert!(
            fs::metadata(&path).unwrap().len() > 0,
            "empty file {}",
            path.display()
        );
    }
    let report = fs::read_to_string(work.join("dist/bundle/report.md")).unwrap();
    assert!(report.contains("alpha"), "{report}");
    let index = fs::read_to_string(work.join("dist/bundle/index.html")).unwrap();
    assert!(index.contains("TippleTree artifacts"), "{index}");
    let changelog = fs::read_to_string(work.join("dist/bundle/changelog.md")).unwrap();
    assert!(changelog.contains("0.1.0"), "{changelog}");

    let text_run = run_tipple(&root, &["artifacts", "--out", "dist/text"]);
    assert!(text_run.status.success(), "{}", stderr(&text_run));
    let text = stdout(&text_run);
    assert!(text.contains("artifacts in"), "{text}");
    assert!(text.contains("architecture.svg"), "{text}");
    assert!(work.join("dist/text/report.pdf").is_file());

    let blocker = work.join("blocker");
    fs::write(&blocker, "not a directory").unwrap();
    let blocked = run_tipple(&root, &["artifacts", "--out", "blocker"]);
    assert!(!blocked.status.success());
    assert!(
        stderr(&blocked).contains("tipple artifacts:"),
        "{}",
        stderr(&blocked)
    );

    let _ = fs::remove_dir_all(&root);
}
