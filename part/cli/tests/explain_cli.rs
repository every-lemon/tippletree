use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-explain-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    let work = root.join("work");
    fs::create_dir_all(work.join("src")).unwrap();
    fs::create_dir_all(work.join("tests")).unwrap();
    fs::create_dir_all(work.join("docs")).unwrap();
    fs::create_dir_all(work.join(".github").join("workflows")).unwrap();
    fs::write(work.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    fs::write(work.join("README.md"), "# Demo\n\nA demo crate.\n").unwrap();
    fs::write(
        work.join("docs").join("architecture.md"),
        "# Architecture\n",
    )
    .unwrap();
    fs::write(
        work.join("src").join("main.rs"),
        "fn main() {\n    println!(\"hi\");\n}\n",
    )
    .unwrap();
    fs::write(
        work.join("src").join("lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 {\n    a + b\n}\n",
    )
    .unwrap();
    fs::write(
        work.join("tests").join("add_test.rs"),
        "#[test]\nfn adds() {\n    assert_eq!(2, 2);\n}\n",
    )
    .unwrap();
    fs::write(
        work.join(".github").join("workflows").join("ci.yml"),
        "name: ci\n",
    )
    .unwrap();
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
fn explain_prints_repository_onboarding_overview() {
    let root = temp_root("overview");
    let output = run_tipple(&root, &["explain"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(stdout.contains("Repository: work"), "{stdout}");
    assert!(stdout.contains("Languages:"), "{stdout}");
    assert!(stdout.contains("Rust"), "{stdout}");
    assert!(stdout.contains("Build and test:"), "{stdout}");
    assert!(stdout.contains("cargo test --workspace"), "{stdout}");
    assert!(stdout.contains("src/main.rs"), "{stdout}");
    assert!(stdout.contains("Tests: 1 test files"), "{stdout}");
    assert!(stdout.contains(".github/workflows/ci.yml"), "{stdout}");
    assert!(stdout.contains("README.md"), "{stdout}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn explain_json_emits_structured_overview() {
    let root = temp_root("json");
    let output = run_tipple(&root, &["explain", "--json"]);
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(output.status.success(), "{stdout}");
    let value: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(value["name"], "work");
    assert!(value["languages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|language| language["language"] == "Rust"));
    assert!(value["entry_points"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry == "src/main.rs"));
    assert_eq!(value["ci_workflows"][0], ".github/workflows/ci.yml");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn explain_rejects_missing_directory() {
    let root = temp_root("missing");
    let output = run_tipple(&root, &["explain", "nope"]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(stderr.contains("not a directory"), "{stderr}");
    let _ = fs::remove_dir_all(&root);
}
