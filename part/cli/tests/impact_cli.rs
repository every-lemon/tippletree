use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-impact-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("work/src")).unwrap();
    root
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .unwrap()
}

#[test]
fn impact_cli_lists_affected_tests_as_text_and_json() {
    let root = temp_root("basic");
    let work = root.join("work");
    fs::write(
        work.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        work.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
    )
    .unwrap();
    fs::write(
        work.join("src/lib_test.rs"),
        "#[test]\nfn adds() { assert_eq!(2, 2); }\n",
    )
    .unwrap();

    let text = run_tipple(&root, &["impact", "src/lib.rs"]);
    assert!(
        text.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&text.stderr)
    );
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("src/lib_test.rs"), "stdout: {stdout}");
    assert!(
        stdout.contains("named test for src/lib.rs"),
        "stdout: {stdout}"
    );

    let json = run_tipple(&root, &["impact", "src/lib.rs", "--json"]);
    assert!(json.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed["tests"][0].as_str().unwrap(), "src/lib_test.rs");
    assert_eq!(parsed["changed"][0]["path"].as_str().unwrap(), "src/lib.rs");

    let unmapped = run_tipple(&root, &["impact", "README.md"]);
    assert!(unmapped.status.success());
    assert!(String::from_utf8_lossy(&unmapped.stdout).contains("(no tests mapped)"));
    let _ = fs::remove_dir_all(&root);
}
