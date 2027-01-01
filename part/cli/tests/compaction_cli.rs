use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-compaction-cli-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn run_chat(root: &Path, args: &[&str], input: &str) -> std::process::Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn tipple chat");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn session_id(output: &str) -> String {
    let mut tokens = output.split_whitespace();
    while let Some(token) = tokens.next() {
        if token == "session" {
            if let Some(id) = tokens.next() {
                return id.to_string();
            }
        }
    }
    panic!("chat banner did not include a session id:\n{output}");
}

fn write_compaction_config(root: &Path) {
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        "[compaction]\nenabled = true\nthreshold = 0.1\nkeep_recent_turns = 1\n",
    )
    .unwrap();
}

#[test]
fn compact_preview_reports_plan_without_changing_history() {
    let root = temp_root();
    write_compaction_config(&root);
    let first = run_chat(&root, &["--demo", "chat"], "hello\n/quit\n");
    assert!(
        first.status.success(),
        "{}",
        String::from_utf8_lossy(&first.stderr)
    );
    let first_out = stdout(&first);
    let id = session_id(&first_out);

    let preview = run_chat(
        &root,
        &["--demo", "chat", "--resume", &id],
        "/compact preview\n/quit\n",
    );
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    let preview_out = stdout(&preview);
    assert!(
        preview_out.contains("compaction preview (nothing changed yet)"),
        "{preview_out}"
    );
    assert!(preview_out.contains("budget:"), "{preview_out}");
    assert!(preview_out.contains("kept:"), "{preview_out}");
    assert!(
        preview_out.contains("summarized + dropped:"),
        "{preview_out}"
    );

    let empty = temp_root();
    let nothing = run_chat(&empty, &["--demo", "chat"], "/compact preview\n/quit\n");
    assert!(nothing.status.success());
    assert!(
        stdout(&nothing).contains("(nothing to compact)"),
        "{}",
        stdout(&nothing)
    );

    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&empty);
}
