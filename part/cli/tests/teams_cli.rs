use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-teams-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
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
        .output()
        .unwrap()
}

fn write_config(root: &Path, body: &str) {
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        body,
    )
    .unwrap();
}

const REVIEW_TEAM: &str = "[teams.review]\ndescription = \"review crew\"\n\n[[teams.review.members]]\nname = \"scout\"\nagent = \"explore\"\ndescription = \"maps the codebase\"\n\n[[teams.review.members]]\nname = \"critic\"\ndescription = \"finds bugs\"\nmodel = \"claude-haiku-4-5\"\nmax_turns = 4\n";

#[test]
fn team_list_and_show_from_config() {
    let root = temp_root("list");
    write_config(&root, REVIEW_TEAM);

    let list = run_tipple(&root, &["team", "list"]);
    assert!(list.status.success());
    let text = String::from_utf8_lossy(&list.stdout);
    assert!(text.contains("review"), "list: {text}");
    assert!(text.contains("members: scout, critic"), "list: {text}");
    assert!(text.contains("review crew"), "list: {text}");

    let json = run_tipple(&root, &["team", "list", "--json"]);
    assert!(json.status.success());
    let payload: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("team list --json parses");
    let teams = payload["teams"].as_array().expect("teams array");
    assert_eq!(teams.len(), 1);
    assert_eq!(teams[0]["name"], "review");
    assert_eq!(teams[0]["members"][0]["name"], "scout");
    assert_eq!(teams[0]["members"][0]["agent"], "explore");
    assert_eq!(teams[0]["members"][1]["model"], "claude-haiku-4-5");
    assert_eq!(teams[0]["members"][1]["max_turns"], 4);

    let show = run_tipple(&root, &["team", "show", "review"]);
    assert!(show.status.success());
    let text = String::from_utf8_lossy(&show.stdout);
    assert!(text.contains("name: review"), "show: {text}");
    assert!(text.contains("review crew"), "show: {text}");
    assert!(
        text.contains("scout [explore] maps the codebase"),
        "show: {text}"
    );
    assert!(text.contains("critic [general] finds bugs"), "show: {text}");
    assert!(text.contains("model: claude-haiku-4-5"), "show: {text}");
    assert!(text.contains("max_turns: 4"), "show: {text}");

    let missing = run_tipple(&root, &["team", "show", "nope"]);
    assert!(!missing.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&missing.stdout),
        String::from_utf8_lossy(&missing.stderr)
    );
    assert!(output.contains("unknown team: nope"), "missing: {output}");
    assert!(output.contains("review"), "missing: {output}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn team_list_empty_and_validate_flags_bad_teams() {
    let root = temp_root("validate");
    let empty = run_tipple(&root, &["team", "list"]);
    assert!(empty.status.success());
    assert!(String::from_utf8_lossy(&empty.stdout).contains("no agent teams configured"));

    write_config(
        &root,
        "[teams.broken]\n\n[[teams.broken.members]]\nname = \"dup\"\n\n[[teams.broken.members]]\nname = \"dup\"\nmax_turns = 0\n\n[teams.empty]\n",
    );
    let invalid = run_tipple(&root, &["config", "validate"]);
    assert!(!invalid.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&invalid.stdout),
        String::from_utf8_lossy(&invalid.stderr)
    );
    assert!(
        output.contains("duplicate team member name"),
        "validate: {output}"
    );
    assert!(
        output.contains("max_turns must be at least 1"),
        "validate: {output}"
    );
    assert!(output.contains("team has no members"), "validate: {output}");
    let _ = fs::remove_dir_all(&root);
}
