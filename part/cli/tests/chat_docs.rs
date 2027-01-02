use std::path::PathBuf;

use tipple_cli::chat::CHAT_HELP;

#[test]
fn chat_help_commands_are_documented() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let docs = std::fs::read_to_string(root.join("docs/commands.md")).expect("docs/commands.md");
    for line in CHAT_HELP.lines() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with('/') {
            continue;
        }
        let name = trimmed.split_whitespace().next().unwrap_or("");
        assert!(
            docs.contains(&format!("`{name}")),
            "chat command {name} missing from docs/commands.md"
        );
    }
}
