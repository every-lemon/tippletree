use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-test-selection-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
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
        .env_remove("TIPPLETREE_SECRETS_FILE")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

fn init_repo(root: &Path) {
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(root.join("work"))
        .status()
        .unwrap();
    assert!(status.success());
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn affected_maps_changed_rust_files_to_test_targets() {
    let root = temp_root("affected");
    init_repo(&root);
    let work = root.join("work");
    fs::create_dir_all(work.join("src")).unwrap();
    fs::create_dir_all(work.join("tests")).unwrap();
    fs::write(
        work.join("Cargo.toml"),
        "[package]\nname = \"demo-crate\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(work.join("src").join("util.rs"), "pub fn add() {}\n").unwrap();
    fs::write(
        work.join("tests").join("util_extra.rs"),
        "#[test]\nfn it_works() {}\n",
    )
    .unwrap();
    let output = run_tipple(&root, &["test", "affected", "--dry-run", "--json"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(value["fallback"], false);
    assert_eq!(value["changed"].as_array().unwrap().len(), 3);
    let labels: Vec<&str> = value["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|target| target["label"].as_str().unwrap())
        .collect();
    assert!(labels.contains(&"cargo test -p demo-crate"), "{labels:?}");
    assert!(
        labels.contains(&"cargo test -p demo-crate --test util_extra"),
        "{labels:?}"
    );
    let text = run_tipple(&root, &["test", "affected", "--dry-run"]);
    let plan = stdout(&text);
    assert!(plan.contains("test affected: 3 changed file(s)"), "{plan}");
    assert!(
        plan.contains("cargo test -p demo-crate --test util_extra"),
        "{plan}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn affected_reports_no_work_for_docs_only_changes() {
    let root = temp_root("docs-only");
    init_repo(&root);
    fs::write(root.join("work").join("README.md"), "# demo\n").unwrap();
    let output = run_tipple(&root, &["test", "affected", "--dry-run", "--json"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let value: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert!(value["targets"].as_array().unwrap().is_empty());
    assert_eq!(value["fallback"], false);
    assert_eq!(value["ignored"][0], "README.md");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn loop_reports_edited_gaps_and_stops_at_the_iteration_limit() {
    let root = temp_root("loop");
    init_repo(&root);
    let work = root.join("work");
    fs::create_dir_all(work.join("src")).unwrap();
    fs::write(
        work.join("Cargo.toml"),
        "[package]\nname = \"demo-loop\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        work.join("src").join("lib.rs"),
        "pub fn add(a: u32, b: u32) -> u32 { a + b }\n",
    )
    .unwrap();
    fs::write(
        work.join("coverage.json"),
        r#"{"totals":{"percent_covered":50.0},"files":{"src/lib.rs":{"missing_lines":[1,4],"summary":{"percent_covered":50.0,"missing_lines":2,"covered_lines":2,"num_statements":4}}}}"#,
    )
    .unwrap();
    let output = run_tipple(
        &root,
        &[
            "test",
            "loop",
            "--file",
            "src/lib.rs",
            "--coverage-command",
            "cat coverage.json",
            "--max-iterations",
            "1",
            "--no-agent",
            "--json",
        ],
    );
    let out = stdout(&output);
    let err = stderr(&output);
    assert_eq!(output.status.code(), Some(1), "stdout: {out} stderr: {err}");
    let value: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(value["ok"], false);
    assert!(value["stop"]
        .as_str()
        .unwrap()
        .contains("iteration limit reached"));
    let iterations = value["iterations"].as_array().unwrap();
    assert_eq!(iterations.len(), 1);
    assert_eq!(iterations[0]["percent"], 50.0);
    assert_eq!(iterations[0]["tests_failed"], false);
    let gaps = iterations[0]["gaps"].as_array().unwrap();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0]["file"], "src/lib.rs");
    assert_eq!(gaps[0]["ranges"], "1, 4");
    let _ = fs::remove_dir_all(&root);
}
