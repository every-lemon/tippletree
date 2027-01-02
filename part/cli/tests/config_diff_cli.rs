use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-config-diff-cli-{label}-{}-{}",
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
        .env_remove("TIPPLETREE_SAFE_MODE")
        .output()
        .unwrap()
}

fn config_dir(root: &Path) -> PathBuf {
    root.join("config").join("tippletree")
}

fn entry<'a>(entries: &'a [serde_json::Value], key: &str) -> &'a serde_json::Value {
    entries
        .iter()
        .find(|entry| entry["key"] == key)
        .unwrap_or_else(|| panic!("missing diff entry for {key}"))
}

#[test]
fn diff_reports_user_values_against_defaults() {
    let root = temp_root("user");
    fs::create_dir_all(config_dir(&root)).unwrap();
    fs::write(
        config_dir(&root).join("config.toml"),
        "[general]\ntheme = \"forest\"\n",
    )
    .unwrap();
    let output = run_tipple(&root, &["config", "diff"]);
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    assert!(
        text.contains("general.theme = forest (default: tippletree) [user ("),
        "{text}"
    );
    assert!(text.contains("config_version = "), "{text}");
    let json = run_tipple(&root, &["config", "diff", "--json"]);
    assert!(json.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    let entries = payload["entries"].as_array().unwrap();
    let theme = entry(entries, "general.theme");
    assert_eq!(theme["value"], "forest");
    assert_eq!(theme["default"], "tippletree");
    assert_eq!(theme["changed"], true);
    assert!(theme["source"].as_str().unwrap().starts_with("user ("));
    let untouched = entry(entries, "config_version");
    assert_eq!(untouched["changed"], false);
    assert_eq!(untouched["source"], "default");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn diff_names_the_profile_and_safe_mode_layers() {
    let root = temp_root("profile");
    fs::create_dir_all(config_dir(&root).join("profiles")).unwrap();
    fs::write(
        config_dir(&root).join("config.toml"),
        "[general]\ntheme = \"forest\"\n",
    )
    .unwrap();
    fs::write(
        config_dir(&root).join("profiles").join("work.toml"),
        "[budget]\nsession_usd = 2.0\n",
    )
    .unwrap();
    fs::create_dir_all(root.join("work").join(".tippletree")).unwrap();
    fs::write(
        root.join("work").join(".tippletree").join("profile"),
        "work\n",
    )
    .unwrap();
    fs::write(root.join("work").join(".tippletree").join("safe-mode"), "").unwrap();
    let json = run_tipple(&root, &["config", "diff", "--json"]);
    assert!(json.status.success());
    let payload: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(payload["profile"], "work");
    let entries = payload["entries"].as_array().unwrap();
    assert_eq!(
        entry(entries, "budget.session_usd")["source"],
        "profile:work"
    );
    assert_eq!(entry(entries, "budget.session_usd")["value"], "2");
    assert_eq!(entry(entries, "safe_mode.enabled")["source"], "safe-mode");
    assert_eq!(entry(entries, "safe_mode.enabled")["value"], "true");
    let text = run_tipple(&root, &["config", "diff"]);
    let text = String::from_utf8_lossy(&text.stdout).into_owned();
    assert!(
        text.contains("safe_mode.enabled = true (default: false) [safe-mode]"),
        "{text}"
    );
    let _ = fs::remove_dir_all(&root);
}
