use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-hotspots-cli-{label}-{}-{}",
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

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.email=test@example.com", "-c", "user.name=Test"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .status()
        .unwrap();
    assert!(status.success());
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
fn hotspots_cli_ranks_churned_files_as_text_and_json() {
    let root = temp_root("basic");
    let work = root.join("work");
    git(&work, &["init", "-q"]);
    fs::write(
        work.join("src/lib.rs"),
        "pub fn f(x: i32) -> i32 {\n    if x > 0 {\n        1\n    } else {\n        0\n    }\n}\n",
    )
    .unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "first"]);
    fs::write(
        work.join("src/lib.rs"),
        "pub fn f(x: i32) -> i32 {\n    if x > 0 {\n        if x > 10 {\n            2\n        } else {\n            1\n        }\n    } else {\n        0\n    }\n}\n",
    )
    .unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "second"]);

    let text = run_tipple(&root, &["hotspots"]);
    assert!(
        text.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&text.stderr)
    );
    let stdout = String::from_utf8_lossy(&text.stdout);
    assert!(stdout.contains("src/lib.rs"), "stdout: {stdout}");
    assert!(stdout.contains("hotspots"), "stdout: {stdout}");

    let json = run_tipple(
        &root,
        &["hotspots", "--days", "30", "--limit", "1", "--json"],
    );
    assert!(json.status.success());
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(
        parsed["hotspots"][0]["path"].as_str().unwrap(),
        "src/lib.rs"
    );
    assert_eq!(parsed["hotspots"][0]["commits"].as_u64().unwrap(), 2);
    assert!(parsed["hotspots"][0]["complexity"].as_u64().unwrap() >= 3);

    let plain = temp_root("nogit");
    let failed = run_tipple(&plain, &["hotspots"]);
    assert!(!failed.status.success());
    assert!(String::from_utf8_lossy(&failed.stderr).contains("tipple hotspots"));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&plain);
}
