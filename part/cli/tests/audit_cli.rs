use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-audit-cli-{label}-{}-{}",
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

#[test]
fn audit_log_prints_entries_and_filters_by_tool() {
    let root = temp_root("log");
    let log = root.join("audit.jsonl");
    write_config(&root, &format!("[audit]\npath = \"{}\"\n", log.display()));
    let lines = [
        r#"{"ts_ms":1,"tool":"shell","decision":"allow","session_id":"s1","args":"{\"command\":\"ls\"}"}"#,
        r#"{"ts_ms":2,"tool":"write","decision":"deny","args":"{}","error":"blocked"}"#,
    ];
    fs::write(&log, lines.join("\n") + "\n").unwrap();

    let all = run_tipple(&root, &["audit-log"]);
    assert!(all.status.success());
    let text = String::from_utf8_lossy(&all.stdout);
    assert!(text.contains("allow\tshell"), "log: {text}");
    assert!(text.contains("deny\twrite"), "log: {text}");
    assert!(text.contains("error=blocked"), "log: {text}");

    let json = run_tipple(&root, &["audit-log", "--json"]);
    assert!(json.status.success());
    let payload: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("audit log --json parses");
    let entries = payload["entries"].as_array().expect("entries array");
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0]["tool"], "shell");
    assert_eq!(entries[1]["decision"], "deny");

    let shell = run_tipple(&root, &["audit-log", "--tool", "shell", "--tail", "1"]);
    assert!(shell.status.success());
    let text = String::from_utf8_lossy(&shell.stdout);
    assert!(text.contains("allow\tshell"), "filtered: {text}");
    assert!(!text.contains("deny\twrite"), "filtered: {text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn audit_log_export_respects_the_tool_filter() {
    let root = temp_root("export-tool");
    let log = root.join("audit.jsonl");
    write_config(&root, &format!("[audit]\npath = \"{}\"\n", log.display()));
    let lines = [
        r#"{"ts_ms":1,"tool":"shell","decision":"allow","args":"{}"}"#,
        r#"{"ts_ms":2,"tool":"write","decision":"deny","args":"{}"}"#,
    ];
    fs::write(&log, lines.join("\n") + "\n").unwrap();

    let exported = run_tipple(&root, &["audit-log", "--tool", "shell", "--export", "-"]);
    assert!(exported.status.success());
    let text = String::from_utf8_lossy(&exported.stdout);
    let tools: Vec<String> = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line).expect("exported line is json")["tool"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert_eq!(tools, vec!["shell".to_string()], "export: {text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn audit_log_verify_json_reports_intact_and_broken_chains() {
    let root = temp_root("verify-json");
    let log = root.join("audit.jsonl");
    write_config(&root, &format!("[audit]\npath = \"{}\"\n", log.display()));

    let intact = run_tipple(&root, &["audit-log", "--verify", "--json"]);
    assert!(intact.status.success());
    assert!(intact.stderr.is_empty());
    let payload: serde_json::Value =
        serde_json::from_slice(&intact.stdout).expect("verify json parses");
    assert_eq!(payload["intact"], true);
    assert_eq!(payload["entries"], 0);

    fs::write(&log, "not json\n").unwrap();
    let broken = run_tipple(&root, &["audit-log", "--verify", "--json"]);
    assert_eq!(broken.status.code(), Some(1));
    assert!(broken.stderr.is_empty());
    let payload: serde_json::Value =
        serde_json::from_slice(&broken.stdout).expect("verify failure json parses");
    assert!(
        payload["error"]
            .as_str()
            .unwrap_or_default()
            .contains("audit chain broken"),
        "{payload}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn config_set_preserves_sparse_user_config() {
    let root = temp_root("sparse-set");
    write_config(&root, "[general]\ntheme = \"forest\"\n");
    let set = run_tipple(&root, &["config", "set", "budget.daily_usd", "10"]);
    assert!(
        set.status.success(),
        "{}",
        String::from_utf8_lossy(&set.stderr)
    );
    let written =
        fs::read_to_string(root.join("config").join("tippletree").join("config.toml")).unwrap();
    let document: toml::Value = toml::from_str(&written).unwrap();
    assert_eq!(document["general"]["theme"].as_str(), Some("forest"));
    assert_eq!(document["budget"]["daily_usd"].as_float(), Some(10.0));
    assert!(document.get("config_version").is_none(), "{written}");
    assert!(document.get("providers").is_none(), "{written}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn config_list_and_validate_support_json() {
    let root = temp_root("config-json");
    write_config(
        &root,
        "[providers.openai]\napi_key = \"sk-json-secret\"\n\n[general]\ntheme = \"forest\"\n",
    );
    let list = run_tipple(&root, &["config", "list", "--json"]);
    assert!(
        list.status.success(),
        "{}",
        String::from_utf8_lossy(&list.stderr)
    );
    let listed = String::from_utf8_lossy(&list.stdout);
    assert!(!listed.contains("sk-json-secret"), "{listed}");
    let parsed: serde_json::Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(parsed["providers.openai.api_key"], "<redacted>");
    assert_eq!(parsed["general.theme"], "forest");

    let validate = run_tipple(&root, &["config", "validate", "--json"]);
    assert!(validate.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&validate.stdout).expect("validate json parses");
    assert_eq!(parsed["valid"], true);
    assert_eq!(parsed["errors"], 0);

    write_config(&root, "[general]\ntheme = \"missing-theme\"\n");
    let invalid = run_tipple(&root, &["config", "validate", "--json"]);
    assert!(!invalid.status.success());
    let parsed: serde_json::Value =
        serde_json::from_slice(&invalid.stdout).expect("invalid validate json parses");
    assert_eq!(parsed["valid"], false);
    assert!(parsed["errors"].as_u64().unwrap_or(0) >= 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn config_set_policy_preset_updates_project_policy_layer() {
    let root = temp_root("policy-project");
    let policy_dir = root.join("work").join(".tippletree");
    fs::create_dir_all(&policy_dir).unwrap();
    let policy_file = policy_dir.join("policy.toml");
    fs::write(
        &policy_file,
        "[policy]\npreset = \"strict\"\n\n[[policy.rules]]\nname = \"no-secrets\"\naction = \"read\"\npattern = \"**/.env\"\ndecision = \"deny\"\n",
    )
    .unwrap();

    let set = run_tipple(&root, &["config", "set", "policy.preset", "balanced"]);
    assert!(
        set.status.success(),
        "{}",
        String::from_utf8_lossy(&set.stderr)
    );
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&set.stdout),
        String::from_utf8_lossy(&set.stderr)
    );
    assert!(output.contains("policy.preset = balanced"), "set: {output}");
    assert!(output.contains("project policy"), "set: {output}");

    let written = fs::read_to_string(&policy_file).unwrap();
    let document: toml::Value = toml::from_str(&written).unwrap();
    assert_eq!(document["policy"]["preset"].as_str(), Some("balanced"));
    assert_eq!(
        document["policy"]["rules"][0]["name"].as_str(),
        Some("no-secrets")
    );
    let user_config = root.join("config").join("tippletree").join("config.toml");
    let user_text = fs::read_to_string(&user_config).unwrap_or_default();
    assert!(!user_text.contains("preset"), "{user_text}");

    let layers = run_tipple(&root, &["policy", "layers"]);
    assert!(layers.status.success());
    let layers_text = String::from_utf8_lossy(&layers.stdout);
    assert!(layers_text.contains("preset: balanced"), "{layers_text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn policy_preset_can_be_set_and_validated() {
    let root = temp_root("policy");
    let set = run_tipple(&root, &["config", "set", "policy.preset", "yolo"]);
    assert!(set.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&set.stdout),
        String::from_utf8_lossy(&set.stderr)
    );
    assert!(output.contains("policy.preset = yolo"), "set: {output}");

    let valid = run_tipple(&root, &["config", "validate"]);
    assert!(valid.status.success());

    let bad = run_tipple(&root, &["config", "set", "policy.preset", "bogus"]);
    assert!(!bad.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&bad.stdout),
        String::from_utf8_lossy(&bad.stderr)
    );
    assert!(
        output.contains("strict, balanced, or yolo"),
        "bad: {output}"
    );
    let _ = fs::remove_dir_all(&root);
}
