use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-semantic-cli-{label}-{}-{}",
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
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write_config(root: &Path, text: &str) {
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        text,
    )
    .unwrap();
}

fn git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {:?}: {}",
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

fn seed_repo(dir: &Path) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/config.rs"),
        "pub fn parse_config_file(path: &str) -> Config {\n    let raw = read_file(path);\n    decode_toml(raw)\n}\n\npub fn save_config_file(config: &Config) {\n    encode_toml(config);\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("src/render.rs"),
        "pub fn render_widget(label: &str) -> String {\n    format!(\"<{label}>\")\n}\n",
    )
    .unwrap();
    fs::write(dir.join(".gitignore"), "ignored.rs\n").unwrap();
    fs::write(dir.join("ignored.rs"), "pub fn parse_config_secret() {}\n").unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["config", "user.name", "Test"]);
    git(dir, &["config", "user.email", "test@example.invalid"]);
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "initial"]);
}

#[test]
fn semantic_search_cli_ranks_and_reports_progress() {
    let root = temp_root("rank");
    write_config(&root, "[semantic_search]\nbackend = \"fallback\"\n");
    let repo = root.join("work");
    seed_repo(&repo);
    let output = run_tipple(&root, &["search", "--semantic", "parse", "config"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("ranking: fallback"), "{text}");
    assert!(text.contains("src/config.rs:1-4"), "{text}");
    assert!(text.contains("parse_config_file"), "{text}");
    assert!(text.contains("why: matched:"), "{text}");
    assert!(!text.contains("ignored.rs"), "{text}");
    let progress = stderr(&output);
    assert!(progress.contains("semantic index"), "{progress}");
    assert!(progress.contains("ready"), "{progress}");
    let index_dir = root.join("state").join("tippletree").join("semantic");
    assert!(index_dir.is_dir());

    let second = run_tipple(&root, &["search", "--semantic", "parse", "--json"]);
    assert!(second.status.success(), "{}", stderr(&second));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&second)).unwrap();
    assert_eq!(parsed["ranking"], "fallback");
    assert!(
        parsed["stats"]["files_reused"].as_u64().unwrap_or(0) >= 2,
        "{parsed}"
    );
    let hits = parsed["hits"].as_array().cloned().unwrap_or_default();
    assert!(!hits.is_empty(), "{parsed}");
    assert_eq!(hits[0]["path"], "src/config.rs");
    assert!(
        hits[0]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("matched"),
        "{parsed}"
    );

    let rebuilt = run_tipple(&root, &["search", "--semantic", "--rebuild", "widget"]);
    assert!(rebuilt.status.success(), "{}", stderr(&rebuilt));
    assert!(
        stdout(&rebuilt).contains("src/render.rs"),
        "{}",
        stdout(&rebuilt)
    );
}

#[test]
fn semantic_search_incremental_refresh_tracks_edits() {
    let root = temp_root("incremental");
    write_config(&root, "[semantic_search]\nbackend = \"fallback\"\n");
    let repo = root.join("work");
    seed_repo(&repo);
    let first = run_tipple(&root, &["search", "--semantic", "render", "--json"]);
    assert!(first.status.success(), "{}", stderr(&first));
    let first_json: serde_json::Value = serde_json::from_str(&stdout(&first)).unwrap();
    assert_eq!(first_json["stats"]["files_updated"], 3);
    assert_eq!(first_json["stats"]["files_reused"], 0);

    std::thread::sleep(std::time::Duration::from_millis(10));
    fs::write(
        repo.join("src/extra.rs"),
        "pub fn render_preview() {\n    draw_preview();\n}\n",
    )
    .unwrap();
    let second = run_tipple(&root, &["search", "--semantic", "render", "--json"]);
    let second_json: serde_json::Value = serde_json::from_str(&stdout(&second)).unwrap();
    assert_eq!(second_json["stats"]["files_updated"], 1);
    assert_eq!(second_json["stats"]["files_reused"], 3);
}

#[test]
fn semantic_search_falls_back_when_embedding_backend_is_unreachable() {
    let root = temp_root("embed-fallback");
    write_config(
        &root,
        "[semantic_search]\nbackend = \"ollama\"\nbase_url = \"http://127.0.0.1:9\"\nmodel = \"nope\"\ntimeout_ms = 200\n",
    );
    let repo = root.join("work");
    seed_repo(&repo);
    let output = run_tipple(&root, &["search", "--semantic", "parse", "config"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let text = stdout(&output);
    assert!(text.contains("ranking: fallback"), "{text}");
    assert!(text.contains("warning: embedding"), "{text}");
    assert!(text.contains("src/config.rs"), "{text}");
}

#[test]
fn semantic_search_defaults_to_semantic_and_requires_query() {
    let root = temp_root("flags");
    write_config(&root, "[semantic_search]\nbackend = \"fallback\"\n");
    seed_repo(&root.join("work"));
    let plain = run_tipple(&root, &["search", "parse"]);
    assert!(plain.status.success(), "{}", stderr(&plain));
    assert!(
        stdout(&plain).contains("src/config.rs"),
        "{}",
        stdout(&plain)
    );
    let empty = run_tipple(&root, &["search"]);
    assert!(!empty.status.success());
    assert!(
        stderr(&empty).contains("must not be empty"),
        "{}",
        stderr(&empty)
    );
}
