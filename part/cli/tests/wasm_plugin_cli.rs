use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};

use serde_json::json;
use tipple_tools::registry::Execution;
use tipple_tools::types::ToolContext;

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-wasm-plugin-cli-{label}-{}-{}",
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

fn install_plugin(root: &Path, name: &str, tool: &str, wasm: &str) {
    let config_dir = root.join("config").join("tippletree");
    let plugin_dir = config_dir.join("plugins").join(name);
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(plugin_dir.join("tool.wasm"), wasm).unwrap();
    fs::write(
        plugin_dir.join(".tipple-plugin.toml"),
        format!(
            "name = \"{name}\"\nversion = \"0.0.1\"\ndescription = \"test plugin\"\n\n[[tools]]\nname = \"{tool}\"\ndescription = \"test wasm tool\"\nwasm = \"tool.wasm\"\ntimeout_ms = 1000\n"
        ),
    )
    .unwrap();
    let installed = config_dir.join("installed.json");
    let mut registry: serde_json::Value = fs::read_to_string(&installed)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| json!({"skills": {}, "plugins": {}}));
    registry["plugins"][name] = json!({
        "source": "local",
        "commit": "test",
        "enabled": true,
        "version": "0.0.1",
    });
    fs::write(&installed, serde_json::to_string_pretty(&registry).unwrap()).unwrap();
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
        .env_remove("TIPPLETREE_SECRETS_FILE")
        .env_remove("TIPPLETREE_KEYCHAIN_PROGRAM")
        .output()
        .unwrap()
}

const PONG_WAT: &str = r#"(module
  (memory (export "memory") 1)
  (data (i32.const 0) "\11\00\00\00{\"output\":\"pong\"}")
  (func (export "tipple_alloc") (param i32) (result i32) i32.const 1024)
  (func (export "tipple_tool") (param i32 i32) (result i32) i32.const 0)
)"#;

const ERROR_WAT: &str = r#"(module
  (memory (export "memory") 1)
  (data (i32.const 0) "\10\00\00\00{\"error\":\"boom\"}")
  (func (export "tipple_alloc") (param i32) (result i32) i32.const 1024)
  (func (export "tipple_tool") (param i32 i32) (result i32) i32.const 0)
)"#;

#[tokio::test]
async fn installed_wasm_plugin_tool_executes_and_reports_errors() {
    let _guard = env_lock().lock().unwrap();
    let root = temp_root("run");
    install_plugin(&root, "echo-pack", "echo_tool", PONG_WAT);
    install_plugin(&root, "fail-pack", "fail_tool", ERROR_WAT);
    std::env::set_var("HOME", &root);
    std::env::set_var("XDG_CONFIG_HOME", root.join("config"));
    std::env::set_var("XDG_STATE_HOME", root.join("state"));

    let listed = run_tipple(&root, &["plugins", "list"]);
    assert!(listed.status.success());
    let text = String::from_utf8_lossy(&listed.stdout);
    assert!(text.contains("echo-pack"), "{text}");
    assert!(text.contains("fail-pack"), "{text}");

    let mut config = tipple_config::Config::default();
    config
        .tools
        .permissions
        .insert("echo_tool".to_string(), tipple_config::Permission::Allow);
    config
        .tools
        .permissions
        .insert("fail_tool".to_string(), tipple_config::Permission::Allow);
    let work = root.join("work");
    let registry = tipple_tools::ToolRegistry::from_config_in(&config, &work);
    let ctx = ToolContext::new(&work);

    match registry
        .execute("echo_tool", json!({"message": "hi"}), &ctx)
        .await
    {
        Execution::Completed(output) => {
            assert!(!output.is_error, "{}", output.content);
            assert_eq!(output.content, "pong");
        }
        other => panic!("unexpected execution: {other:?}"),
    }
    match registry.execute("fail_tool", json!({}), &ctx).await {
        Execution::Completed(output) => {
            assert!(output.is_error);
            assert_eq!(output.content, "boom");
        }
        other => panic!("unexpected execution: {other:?}"),
    }
    match registry.execute("missing_tool", json!({}), &ctx).await {
        Execution::Completed(output) => {
            assert!(output.is_error);
            assert!(
                output.content.contains("unknown tool"),
                "{}",
                output.content
            );
        }
        other => panic!("unexpected execution: {other:?}"),
    }

    let _ = fs::remove_dir_all(&root);
}
