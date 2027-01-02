use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-session-formats-cli-{label}-{}-{}",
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
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn count_sessions(root: &Path) -> usize {
    let dir = root.join("state").join("tippletree").join("sessions");
    fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok())
                .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "jsonl"))
                .count()
        })
        .unwrap_or(0)
}

#[test]
fn session_formats_cli_exports_and_imports_openai_and_anthropic() {
    let root = temp_root("roundtrip");
    let work = root.join("work");
    let work_arg = work.to_str().unwrap();
    let run = run_tipple(&root, &["run", "--demo", "--cwd", work_arg, "demo formats"]);
    assert_eq!(run.status.code(), Some(0), "stderr: {}", stderr(&run));
    let listing = run_tipple(&root, &["sessions"]);
    assert_eq!(
        listing.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&listing)
    );
    let id = stdout(&listing)
        .lines()
        .next()
        .unwrap_or("")
        .split_whitespace()
        .find(|token| token.len() == 17 && token.chars().all(|c| c.is_ascii_hexdigit()))
        .unwrap_or("")
        .to_string();
    assert_eq!(
        id.len(),
        17,
        "session id missing from: {}",
        stdout(&listing)
    );

    let openai_path = root.join("openai.json");
    let openai_export = run_tipple(
        &root,
        &[
            "sessions",
            "export",
            &id,
            "--format",
            "openai",
            "-o",
            openai_path.to_str().unwrap(),
        ],
    );
    assert_eq!(
        openai_export.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&openai_export)
    );
    let openai: Value = serde_json::from_str(&fs::read_to_string(&openai_path).unwrap()).unwrap();
    let openai_messages = openai["messages"].as_array().unwrap();
    assert!(openai_messages
        .iter()
        .any(|message| message["role"] == "user"
            && message["content"]
                .as_str()
                .unwrap_or("")
                .contains("demo formats")));

    let anthropic_path = root.join("anthropic.json");
    let anthropic_export = run_tipple(
        &root,
        &[
            "sessions",
            "export",
            &id,
            "--format",
            "anthropic",
            "-o",
            anthropic_path.to_str().unwrap(),
        ],
    );
    assert_eq!(
        anthropic_export.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&anthropic_export)
    );
    let anthropic: Value =
        serde_json::from_str(&fs::read_to_string(&anthropic_path).unwrap()).unwrap();
    assert!(anthropic["max_tokens"].is_number());
    let anthropic_messages = anthropic["messages"].as_array().unwrap();
    assert!(!anthropic_messages.is_empty());
    assert!(anthropic_messages
        .iter()
        .any(|message| message["role"] == "user"
            && message["content"]
                .as_array()
                .is_some_and(|blocks| blocks.iter().any(|block| block["text"]
                    .as_str()
                    .unwrap_or("")
                    .contains("demo formats")))));

    let import_openai = run_tipple(
        &root,
        &["sessions", "import", openai_path.to_str().unwrap()],
    );
    assert_eq!(
        import_openai.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&import_openai)
    );
    assert!(stdout(&import_openai).starts_with("imported session "));
    let import_anthropic = run_tipple(
        &root,
        &[
            "sessions",
            "import",
            anthropic_path.to_str().unwrap(),
            "--format",
            "anthropic",
        ],
    );
    assert_eq!(
        import_anthropic.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&import_anthropic)
    );
    assert!(stdout(&import_anthropic).starts_with("imported session "));
    assert_eq!(count_sessions(&root), 3);

    let bad_format = run_tipple(
        &root,
        &[
            "sessions",
            "import",
            openai_path.to_str().unwrap(),
            "--format",
            "bogus",
        ],
    );
    assert_eq!(bad_format.status.code(), Some(2));
    assert!(
        stderr(&bad_format).contains("unknown format"),
        "{}",
        stderr(&bad_format)
    );
    let broken = root.join("broken.json");
    fs::write(&broken, "{not json").unwrap();
    let bad_file = run_tipple(&root, &["sessions", "import", broken.to_str().unwrap()]);
    assert_eq!(bad_file.status.code(), Some(1));
    assert!(
        stderr(&bad_file).contains("tipple sessions:"),
        "{}",
        stderr(&bad_file)
    );
    let _ = fs::remove_dir_all(&root);
}
