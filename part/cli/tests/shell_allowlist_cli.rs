use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-shell-allowlist-cli-{}-{}",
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

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .stdin(Stdio::null())
        .output()
        .expect("run tipple")
}

fn write_config(root: &Path) {
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        r#"
[policy]
shell_allowlist_mode = true
shell_allowlist = ["cargo test", "cargo build", "git status", "cargo *"]

[[policy.rules]]
name = "no-force-push"
action = "exec"
pattern = "git push*"
decision = "deny"
reason = "push needs a human"
"#,
    )
    .unwrap();
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn shell_allowlist_policy_check_allows_listed_and_asks_for_unlisted_commands() {
    let root = temp_root();
    write_config(&root);

    let allowed = run_tipple(
        &root,
        &["policy", "check", "exec", "cargo test --workspace"],
    );
    assert!(allowed.status.success(), "{}", stderr(&allowed));
    let allowed_text = stdout(&allowed);
    assert!(allowed_text.contains("decision: allow"), "{allowed_text}");
    assert!(
        allowed_text.contains("shell allowlist `cargo test`"),
        "{allowed_text}"
    );
    assert!(
        allowed_text.contains("matched shell allowlist"),
        "{allowed_text}"
    );

    let allowed_json = run_tipple(
        &root,
        &[
            "policy",
            "check",
            "exec",
            "cargo test --workspace",
            "--json",
        ],
    );
    assert!(allowed_json.status.success(), "{}", stderr(&allowed_json));
    let allowed_body: serde_json::Value =
        serde_json::from_str(&stdout(&allowed_json)).expect("allowlist JSON");
    assert_eq!(allowed_body["decision"], "allow");
    assert_eq!(allowed_body["matching"][0], "cargo test");
    assert_eq!(allowed_body["rule"], "shell allowlist `cargo test`");

    let piped = run_tipple(
        &root,
        &["policy", "check", "exec", "cargo test && git status"],
    );
    assert!(piped.status.success(), "{}", stderr(&piped));
    let piped_text = stdout(&piped);
    assert!(piped_text.contains("decision: allow"), "{piped_text}");
    assert!(piped_text.contains("every segment matches"), "{piped_text}");

    let env_prefixed = run_tipple(
        &root,
        &["policy", "check", "exec", "RUST_LOG=debug cargo test"],
    );
    assert!(env_prefixed.status.success(), "{}", stderr(&env_prefixed));
    assert!(stdout(&env_prefixed).contains("decision: allow"));

    let unlisted = run_tipple(&root, &["policy", "check", "exec", "rm -rf target"]);
    assert!(unlisted.status.success(), "{}", stderr(&unlisted));
    let unlisted_text = stdout(&unlisted);
    assert!(unlisted_text.contains("decision: ask"), "{unlisted_text}");
    assert!(
        unlisted_text.contains("did not match any entry"),
        "{unlisted_text}"
    );

    let mixed = run_tipple(
        &root,
        &["policy", "check", "exec", "cargo test && rm -rf target"],
    );
    assert!(mixed.status.success(), "{}", stderr(&mixed));
    let mixed_text = stdout(&mixed);
    assert!(mixed_text.contains("decision: ask"), "{mixed_text}");
    assert!(
        mixed_text.contains("did not match any entry"),
        "{mixed_text}"
    );

    let denied = run_tipple(&root, &["policy", "check", "exec", "git push origin main"]);
    assert!(denied.status.success(), "{}", stderr(&denied));
    let denied_text = stdout(&denied);
    assert!(denied_text.contains("decision: deny"), "{denied_text}");
    assert!(denied_text.contains("no-force-push"), "{denied_text}");
    assert!(denied_text.contains("push needs a human"), "{denied_text}");

    let subshell = run_tipple(
        &root,
        &["policy", "check", "exec", "cargo test $(rm -rf target)"],
    );
    assert!(subshell.status.success(), "{}", stderr(&subshell));
    assert!(
        stdout(&subshell).contains("decision: ask"),
        "{}",
        stdout(&subshell)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn policy_simulate_reports_decision_and_source() {
    let root = temp_root();
    write_config(&root);

    let allowed = run_tipple(
        &root,
        &["policy", "simulate", "cargo test --workspace", "--json"],
    );
    assert!(allowed.status.success(), "{}", stderr(&allowed));
    let allowed_body: serde_json::Value =
        serde_json::from_str(&stdout(&allowed)).expect("simulate JSON");
    assert_eq!(allowed_body["decision"], "allow");
    assert_eq!(allowed_body["source"], "allowlist");
    assert_eq!(allowed_body["rule"], "shell allowlist `cargo test`");

    let denied = run_tipple(
        &root,
        &["policy", "simulate", "git push origin main", "--json"],
    );
    assert!(denied.status.success(), "{}", stderr(&denied));
    let denied_body: serde_json::Value =
        serde_json::from_str(&stdout(&denied)).expect("simulate deny JSON");
    assert_eq!(denied_body["decision"], "deny");
    assert_eq!(denied_body["source"], "rule");
    assert_eq!(denied_body["rule"], "no-force-push");

    let text = run_tipple(&root, &["policy", "simulate", "git push origin main"]);
    assert!(text.status.success(), "{}", stderr(&text));
    let text_out = stdout(&text);
    assert!(text_out.contains("decision: deny"), "{text_out}");
    assert!(text_out.contains("source: rule"), "{text_out}");
    assert!(text_out.contains("no-force-push"), "{text_out}");

    let _ = fs::remove_dir_all(&root);
}
