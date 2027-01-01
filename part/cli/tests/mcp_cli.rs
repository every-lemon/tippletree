use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-mcp-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    root
}

fn fixture_server(root: &Path) -> PathBuf {
    let script = root.join("mcp-fixture.sh");
    fs::write(
        &script,
        r#"#!/bin/sh
while IFS= read -r line; do
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fixture","version":"0.1.0"}}}\n' "$id" ;;
    *'"method":"tools/list"'*) printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"echo","description":"Echo text","inputSchema":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}},{"name":"fail","description":"Fail","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
  esac
done
"#,
    )
    .unwrap();
    let mut permissions = fs::metadata(&script).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(&script, permissions).unwrap();
    script
}

fn run_tipple(root: &PathBuf, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .output()
        .unwrap()
}

#[test]
fn mcp_add_list_test_remove_round_trip() {
    let root = temp_root("roundtrip");
    let script = fixture_server(&root);
    let script_text = script.to_str().unwrap();

    let added = run_tipple(
        &root,
        &[
            "mcp",
            "add",
            "demo",
            "--env",
            "TOKEN=value",
            "--",
            script_text,
            "--flag",
        ],
    );
    assert!(
        added.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&added.stdout),
        String::from_utf8_lossy(&added.stderr)
    );
    assert!(String::from_utf8_lossy(&added.stdout).contains("added MCP server demo"));
    let config =
        fs::read_to_string(root.join("config").join("tippletree").join("config.toml")).unwrap();
    assert!(config.contains("[mcp.demo]"), "config: {config}");
    assert!(config.contains("TOKEN = \"value\""), "config: {config}");
    assert!(config.contains("--flag"), "config: {config}");

    let listed = run_tipple(&root, &["mcp", "list"]);
    let list_text = String::from_utf8_lossy(&listed.stdout);
    assert!(listed.status.success());
    assert!(
        list_text.contains("demo  enabled  stdio"),
        "list: {list_text}"
    );
    assert!(list_text.contains(script_text), "list: {list_text}");

    let tested = run_tipple(&root, &["mcp", "test", "demo"]);
    let test_text = String::from_utf8_lossy(&tested.stdout);
    assert!(
        tested.status.success(),
        "stdout: {test_text} stderr: {}",
        String::from_utf8_lossy(&tested.stderr)
    );
    assert!(
        test_text.contains("MCP server demo connected: 2 tools"),
        "test: {test_text}"
    );
    assert!(
        test_text.contains("mcp__demo__echo - Echo text"),
        "test: {test_text}"
    );

    let removed = run_tipple(&root, &["mcp", "remove", "demo"]);
    assert!(removed.status.success());
    assert!(String::from_utf8_lossy(&removed.stdout).contains("removed MCP server demo"));
    let listed = run_tipple(&root, &["mcp", "list"]);
    assert!(String::from_utf8_lossy(&listed.stdout).contains("no MCP servers configured"));

    let missing = run_tipple(&root, &["mcp", "test", "demo"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("no MCP server named"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn mcp_add_http_server_and_list_it() {
    let root = temp_root("http");
    let added = run_tipple(
        &root,
        &[
            "mcp",
            "add",
            "remote",
            "--url",
            "https://mcp.example.test/mcp",
            "--header",
            "Authorization=Bearer token",
        ],
    );
    assert!(
        added.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&added.stderr)
    );
    let listed = run_tipple(&root, &["mcp", "list"]);
    let text = String::from_utf8_lossy(&listed.stdout);
    assert!(
        text.contains("remote  enabled  http  https://mcp.example.test/mcp"),
        "list: {text}"
    );
    let config =
        fs::read_to_string(root.join("config").join("tippletree").join("config.toml")).unwrap();
    assert!(config.contains("transport = \"http\""), "config: {config}");
    assert!(
        config.contains("https://mcp.example.test/mcp"),
        "config: {config}"
    );
    let _ = fs::remove_dir_all(&root);
}
