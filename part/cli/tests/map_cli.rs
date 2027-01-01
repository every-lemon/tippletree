use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-map-cli-{label}-{}-{}",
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
fn map_cli_prints_ranked_text_and_json() {
    let root = temp_root("basic");
    let work = root.join("work");
    fs::write(
        work.join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        work.join("src/main.rs"),
        "mod util;\nuse crate::util::run;\n\nfn main() {\n    run();\n}\n",
    )
    .unwrap();
    fs::write(work.join("src/util.rs"), "pub fn run() {}\n").unwrap();

    let text = run_tipple(&root, &["map"]);
    assert!(
        text.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&text.stderr)
    );
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("src/util.rs"), "stdout: {stdout}");
    assert!(stdout.contains("fn run:1"), "stdout: {stdout}");
    assert!(stdout.contains("links"), "stdout: {stdout}");

    let json = run_tipple(&root, &["map", "--json", "--limit", "1"]);
    assert!(json.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed["files"].as_array().unwrap().len(), 2);
    assert!(parsed["files"][0]["rank"].as_f64().unwrap() > 0.0);

    let missing = run_tipple(&root, &["map", "no-such-dir"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("path not found"));
    let _ = fs::remove_dir_all(&root);
}
