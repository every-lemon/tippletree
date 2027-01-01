use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-migrate-cli-{label}-{}-{}",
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

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
fn migrate_cli_dry_run_apply_and_idempotent_rerun() {
    let root = temp_root("project");
    let work = root.join("work");
    write(&work.join("CLAUDE.md"), "Use pnpm and run tests first.");
    write(&work.join("AGENTS.md"), "Never edit generated files.");
    write(&work.join(".cursorrules"), "Prefer small functions.");
    write(
        &work.join(".github").join("copilot-instructions.md"),
        "Answer in concise bullets.",
    );
    write(
        &work.join(".codex").join("config.toml"),
        r#"model = "gpt-5-codex"
model_provider = "openai"
approval_policy = "on-request"

[mcp_servers.docs]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "/tmp"]
"#,
    );
    let tipple_md = work.join("TIPPLE.md");
    let config_file = root.join("config").join("tippletree").join("config.toml");

    let dry = run_tipple(&root, &["migrate"]);
    assert_eq!(dry.status.code(), Some(0), "stderr: {}", stderr(&dry));
    let rendered = stdout(&dry);
    assert!(rendered.contains("Import (dry run)"), "{rendered}");
    assert!(rendered.contains("CLAUDE.md"), "{rendered}");
    assert!(!tipple_md.exists(), "dry run wrote TIPPLE.md");
    assert!(!config_file.exists(), "dry run wrote config.toml");

    let applied = run_tipple(&root, &["migrate", "--apply"]);
    assert_eq!(
        applied.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&applied)
    );
    assert!(stdout(&applied).contains("Import (applied)"));
    let markdown = fs::read_to_string(&tipple_md).unwrap();
    assert!(markdown.starts_with("# Project instructions"), "{markdown}");
    assert!(
        markdown.contains("## Imported from CLAUDE.md"),
        "{markdown}"
    );
    assert!(
        markdown.contains("Use pnpm and run tests first."),
        "{markdown}"
    );
    assert!(
        markdown.contains("Never edit generated files."),
        "{markdown}"
    );
    assert!(markdown.contains("Prefer small functions."), "{markdown}");
    assert!(
        markdown.contains("Answer in concise bullets."),
        "{markdown}"
    );
    let config = fs::read_to_string(&config_file).unwrap();
    assert!(config.contains("gpt-5-codex"), "{config}");
    assert!(config.contains("openai"), "{config}");
    assert!(config.contains("[mcp.docs]"), "{config}");
    assert!(config.contains("npx"), "{config}");

    let rerun = run_tipple(&root, &["migrate", "--apply", "--json"]);
    assert_eq!(rerun.status.code(), Some(0), "stderr: {}", stderr(&rerun));
    let report: Value = serde_json::from_str(&stdout(&rerun)).unwrap();
    assert_eq!(report["applied"], true);
    let actions = report["actions"].as_array().unwrap();
    assert!(!actions.is_empty());
    assert!(
        actions.iter().all(|action| action["action"] == "skip"),
        "{actions:?}"
    );
    assert_eq!(fs::read_to_string(&tipple_md).unwrap(), markdown);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn migrate_cli_global_reads_home_files() {
    let root = temp_root("global");
    write(
        &root.join(".claude").join("CLAUDE.md"),
        "Global Claude rule.",
    );
    write(
        &root.join(".codex").join("config.toml"),
        "model = \"o4-mini\"\n",
    );
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();

    let output = run_tipple(&root, &["migrate", "--global", "--apply"]);
    assert_eq!(output.status.code(), Some(0), "stderr: {}", stderr(&output));
    let markdown =
        fs::read_to_string(root.join("config").join("tippletree").join("TIPPLE.md")).unwrap();
    assert!(markdown.starts_with("# Global instructions"), "{markdown}");
    assert!(markdown.contains("Global Claude rule."), "{markdown}");
    let config =
        fs::read_to_string(root.join("config").join("tippletree").join("config.toml")).unwrap();
    assert!(config.contains("o4-mini"), "{config}");
    let _ = fs::remove_dir_all(&root);
}
