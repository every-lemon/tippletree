use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tipple_provider::{Content, Message, Role};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-interface-extras-{label}-{}-{}",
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

fn run_tipple(root: &Path, cwd: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .env_remove("TIPPLETREE_DEMO")
        .env_remove("TIPPLETREE_OFFLINE")
        .output()
        .expect("run tipple")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn session_store(root: &Path) -> tipple_session::SessionStore {
    tipple_session::SessionStore::new(root.join("state").join("tippletree").join("sessions"))
}

#[test]
fn man_pages_cover_every_subcommand_and_install_to_a_directory() {
    let root = temp_root("man");
    let work = root.join("work");
    let listed = run_tipple(&root, &work, &["man", "--list"]);
    assert!(listed.status.success(), "stderr: {}", stderr(&listed));
    let names = stdout(&listed);
    for expected in [
        "tipple",
        "tipple-run",
        "tipple-sessions",
        "tipple-sessions-export",
        "tipple-keys-preset",
        "tipple-man",
    ] {
        assert!(
            names.lines().any(|line| line.trim() == expected),
            "missing page {expected} in:\n{names}"
        );
    }
    let root_page = run_tipple(&root, &work, &["man"]);
    assert!(root_page.status.success());
    let text = stdout(&root_page);
    assert!(text.contains(".TH \"TIPPLE\" \"1\""));
    assert!(text.contains(".SH COMMANDS"));
    assert!(text.contains(".SH OPTIONS"));
    let nested = run_tipple(&root, &work, &["man", "sessions", "export"]);
    assert!(nested.status.success());
    let nested_text = stdout(&nested);
    assert!(nested_text.contains(".TH \"TIPPLE-SESSIONS-EXPORT\" \"1\""));
    assert!(nested_text.contains(".SH SYNOPSIS"));
    assert!(nested_text.contains(".SH GLOBAL OPTIONS"));
    let dir = root.join("man-pages");
    let written = run_tipple(&root, &work, &["man", "--dir", dir.to_str().unwrap()]);
    assert!(written.status.success(), "stderr: {}", stderr(&written));
    for name in names.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let file = dir.join(format!("{name}.1"));
        assert!(file.is_file(), "missing {}", file.display());
        let page = fs::read_to_string(&file).unwrap();
        assert!(
            page.starts_with(&format!(".TH \"{}\" \"1\"", name.to_uppercase())),
            "bad header for {name}"
        );
        assert!(page.contains(".SH NAME"), "missing name for {name}");
    }
    let unknown = run_tipple(&root, &work, &["man", "frobnicate"]);
    assert_eq!(unknown.status.code(), Some(1));
    assert!(stderr(&unknown).contains("unknown command"));
}

#[test]
fn keybinding_presets_apply_list_and_validate() {
    let root = temp_root("keys");
    let work = root.join("work");
    let listed = run_tipple(&root, &work, &["keys", "preset", "list"]);
    assert!(listed.status.success());
    let presets = stdout(&listed);
    for preset in ["vim", "emacs", "chrome"] {
        assert!(presets.contains(preset), "missing {preset} in {presets}");
    }
    let applied = run_tipple(&root, &work, &["keys", "preset", "vim"]);
    assert!(applied.status.success(), "stderr: {}", stderr(&applied));
    let keys = stdout(&run_tipple(&root, &work, &["keys"]));
    let row = |name: &str| -> String {
        keys.lines()
            .find(|line| line.trim_start().starts_with(name))
            .unwrap_or_default()
            .to_string()
    };
    assert!(row("leader").contains("ctrl+w"), "keys:\n{keys}");
    assert!(row("close_tab").contains("ctrl+q"), "keys:\n{keys}");
    assert!(row("copy_last_reply").contains("ctrl+y"), "keys:\n{keys}");
    let reset = run_tipple(&root, &work, &["keys", "preset", "default"]);
    assert!(reset.status.success());
    let default_keys = stdout(&run_tipple(&root, &work, &["keys"]));
    assert!(default_keys
        .lines()
        .find(|line| line.trim_start().starts_with("leader"))
        .unwrap_or_default()
        .contains("ctrl+x"));
    let set = run_tipple(&root, &work, &["config", "set", "keys.preset", "emacs"]);
    assert!(set.status.success(), "stderr: {}", stderr(&set));
    assert!(stdout(&set).contains("emacs"));
    let emacs_keys = stdout(&run_tipple(&root, &work, &["keys"]));
    assert!(emacs_keys
        .lines()
        .find(|line| line.trim_start().starts_with("command_palette"))
        .unwrap_or_default()
        .contains("alt+x"));
    assert!(emacs_keys
        .lines()
        .find(|line| line.trim_start().starts_with("find"))
        .unwrap_or_default()
        .contains("ctrl+s"));
    let validated = run_tipple(&root, &work, &["config", "validate"]);
    assert!(validated.status.success(), "stderr: {}", stderr(&validated));
    let bad_cli = run_tipple(&root, &work, &["keys", "preset", "bogus"]);
    assert_eq!(bad_cli.status.code(), Some(1));
    assert!(stderr(&bad_cli).contains("unknown preset"));
    let bad_config = run_tipple(&root, &work, &["config", "set", "keys.preset", "bogus"]);
    assert_eq!(bad_config.status.code(), Some(1));
    assert!(stderr(&bad_config).contains("unknown preset"));
}

#[test]
fn session_metadata_round_trips_through_cli_and_json() {
    let root = temp_root("sessions");
    let work = root.join("work");
    let store = session_store(&root);
    let session = store
        .create(work.to_string_lossy().as_ref(), "demo-model")
        .unwrap();
    session
        .append_message(&Message::user("first question"))
        .unwrap();
    session
        .append_message(&Message::new(
            Role::Assistant,
            vec![Content::text("second reply about frobnicate")],
        ))
        .unwrap();
    let id = session.id().to_string();

    let tagged = run_tipple(&root, &work, &["sessions", "tag", &id, "#bug", "ui"]);
    assert!(tagged.status.success(), "stderr: {}", stderr(&tagged));
    assert!(stdout(&tagged).contains("bug, ui"));
    let pinned = run_tipple(&root, &work, &["sessions", "pin", &id]);
    assert!(pinned.status.success());
    let foldered = run_tipple(&root, &work, &["sessions", "folder", &id, "release"]);
    assert!(foldered.status.success());
    let bookmarked = run_tipple(
        &root,
        &work,
        &["sessions", "bookmark", &id, "1", "final reply"],
    );
    assert!(
        bookmarked.status.success(),
        "stderr: {}",
        stderr(&bookmarked)
    );
    let bookmarks = run_tipple(&root, &work, &["sessions", "bookmarks", &id]);
    assert!(bookmarks.status.success());
    assert!(stdout(&bookmarks).contains("1  final reply"));

    let listed = run_tipple(
        &root,
        &work,
        &[
            "sessions", "list", "--tag", "bug", "--folder", "release", "--pinned",
        ],
    );
    assert!(listed.status.success());
    let text = stdout(&listed);
    assert!(text.contains(&id), "listing: {text}");
    assert!(text.contains("* "), "listing: {text}");
    assert!(text.contains("[release]"), "listing: {text}");
    assert!(text.contains("#bug #ui"), "listing: {text}");
    let missing = run_tipple(&root, &work, &["sessions", "list", "--tag", "missing"]);
    assert!(stdout(&missing).contains("no saved sessions"));

    let reloaded = session_store(&root).load(&id).unwrap();
    assert_eq!(reloaded.tags, vec!["bug".to_string(), "ui".to_string()]);
    assert!(reloaded.pinned);
    assert_eq!(reloaded.folder.as_deref(), Some("release"));
    assert_eq!(reloaded.bookmarks.len(), 1);
    assert_eq!(reloaded.bookmarks[0].message_index, 1);
    assert_eq!(reloaded.bookmarks[0].label, "final reply");

    let exported = run_tipple(
        &root,
        &work,
        &["sessions", "export", &id, "--format", "json"],
    );
    assert!(exported.status.success(), "stderr: {}", stderr(&exported));
    let json: serde_json::Value = serde_json::from_str(&stdout(&exported)).unwrap();
    assert_eq!(json["messages"].as_array().unwrap().len(), 2);

    let reindex = run_tipple(&root, &work, &["sessions", "reindex"]);
    assert!(reindex.status.success(), "stderr: {}", stderr(&reindex));
    let searched = run_tipple(
        &root,
        &work,
        &["sessions", "search", "frobnicate", "--json"],
    );
    assert!(searched.status.success(), "stderr: {}", stderr(&searched));
    let results: serde_json::Value = serde_json::from_str(&stdout(&searched)).unwrap();
    let rows = results.as_array().unwrap();
    assert!(rows.iter().any(|row| row["session_id"] == id));

    let untagged = run_tipple(&root, &work, &["sessions", "untag", &id, "bug"]);
    assert!(untagged.status.success());
    for args in [
        vec!["sessions", "unpin", id.as_str()],
        vec!["sessions", "folder", id.as_str()],
        vec!["sessions", "unbookmark", id.as_str(), "1"],
    ] {
        let cleared = run_tipple(&root, &work, &args);
        assert!(
            cleared.status.success(),
            "args {args:?}: {}",
            stderr(&cleared)
        );
    }
    let cleared = session_store(&root).load(&id).unwrap();
    assert_eq!(cleared.tags, vec!["ui".to_string()]);
    assert!(!cleared.pinned);
    assert!(cleared.folder.is_none());
    assert!(cleared.bookmarks.is_empty());
}
