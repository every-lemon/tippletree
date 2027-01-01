use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-testgen-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work").join("src")).unwrap();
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

fn write_fixture(root: &Path) {
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        "[tools.coverage]\ncommand = \"cat coverage.json\"\n",
    )
    .unwrap();
    fs::write(
        root.join("work").join("coverage.json"),
        r#"{"totals":{"percent_covered":50.0},"files":{"src/low.py":{"missing_lines":[3,4,9],"summary":{"percent_covered":20.0,"missing_lines":3,"covered_lines":1,"num_statements":4}},"src/high.py":{"missing_lines":[2],"summary":{"percent_covered":80.0,"missing_lines":1,"covered_lines":4,"num_statements":5}},"tests/low_test.py":{"missing_lines":[1,2,3,4,5],"summary":{"percent_covered":0.0,"missing_lines":5,"covered_lines":0,"num_statements":5}}}}"#,
    )
    .unwrap();
}

#[test]
fn testgen_dry_run_ranks_gaps_and_excludes_tests() {
    let root = temp_root("dry-run");
    write_fixture(&root);
    let output = run_tipple(&root, &["testgen", "--dry-run", "--target", "85"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(
        stdout.contains("coverage: 50.0% via pytest coverage"),
        "{stdout}"
    );
    assert!(stdout.contains("src/low.py"), "{stdout}");
    assert!(stdout.contains("uncovered: 3-4, 9"), "{stdout}");
    assert!(!stdout.contains("tests/low_test.py"), "{stdout}");
    assert!(stdout.contains("prompt:"), "{stdout}");
    assert!(stdout.contains("Target line coverage: 85.0%"), "{stdout}");
    let low = stdout.find("src/low.py").unwrap();
    let high = stdout.find("src/high.py").unwrap();
    assert!(low < high, "{stdout}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn testgen_dry_run_respects_top_and_path_filters() {
    let root = temp_root("filter");
    write_fixture(&root);
    let top = run_tipple(&root, &["testgen", "--dry-run", "--top", "1"]);
    let stdout = String::from_utf8_lossy(&top.stdout).into_owned();
    assert!(stdout.contains("src/low.py"), "{stdout}");
    assert!(!stdout.contains("src/high.py"), "{stdout}");
    let filtered = run_tipple(&root, &["testgen", "--dry-run", "high"]);
    let stdout = String::from_utf8_lossy(&filtered.stdout).into_owned();
    assert!(stdout.contains("src/high.py"), "{stdout}");
    assert!(!stdout.contains("src/low.py"), "{stdout}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn testgen_reports_unusable_coverage_output() {
    let root = temp_root("bad-coverage");
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        "[tools.coverage]\ncommand = \"echo not coverage\"\n",
    )
    .unwrap();
    let output = run_tipple(&root, &["testgen", "--dry-run"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(stderr.contains("unrecognised coverage output"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}
