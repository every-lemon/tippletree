use std::path::PathBuf;

use serde_json::{json, Value};
use tipple_config::{Config, Permission};
use tipple_tools::{Execution, ToolContext, ToolRegistry};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tipple-code-search-e2e-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[tokio::test]
async fn code_search_tool_returns_ranked_json_and_incremental_stats() {
    let dir = temp_dir("tool");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(
        dir.join("src/engine.rs"),
        "pub struct Engine {}\npub fn start_engine() {}\nfn helper() {}\n",
    )
    .unwrap();
    let mut config = Config::default();
    config.tools.default = Permission::Allow;
    let registry = ToolRegistry::from_config_in(&config, &dir);
    let ctx = ToolContext::new(dir.clone());
    let first = registry
        .execute("code_search", json!({"query": "start_engine"}), &ctx)
        .await;
    let output = match first {
        Execution::Completed(output) => output,
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert!(!output.is_error, "{}", output.content);
    let payload: Value = serde_json::from_str(&output.content).unwrap();
    assert_eq!(payload["query"], json!("start_engine"));
    assert_eq!(payload["hits"][0]["path"], json!("src/engine.rs"));
    assert_eq!(payload["hits"][0]["kind"], json!("symbol/function"));
    assert_eq!(payload["stats"]["files_indexed"], json!(1));
    let second = registry
        .execute("code_search", json!({"query": "engine", "limit": 2}), &ctx)
        .await;
    let output = match second {
        Execution::Completed(output) => output,
        other => panic!("unexpected outcome: {other:?}"),
    };
    assert!(!output.is_error, "{}", output.content);
    let payload: Value = serde_json::from_str(&output.content).unwrap();
    assert_eq!(payload["stats"]["files_indexed"], json!(0));
    assert_eq!(payload["stats"]["files_skipped"], json!(1));
    assert!(payload["hits"].as_array().unwrap().len() <= 2);
    std::fs::write(
        dir.join("src/engine.rs"),
        "pub struct Engine {}\npub fn start_engine() {}\nfn helper() {}\nfn reboot() {}\n",
    )
    .unwrap();
    let third = registry
        .execute("code_search", json!({"query": "reboot"}), &ctx)
        .await;
    let output = match third {
        Execution::Completed(output) => output,
        other => panic!("unexpected outcome: {other:?}"),
    };
    let payload: Value = serde_json::from_str(&output.content).unwrap();
    assert_eq!(payload["stats"]["files_indexed"], json!(1));
    assert_eq!(payload["hits"][0]["name"], json!("reboot"));
    let missing = registry
        .execute("code_search", json!({"query": "  "}), &ctx)
        .await;
    match missing {
        Execution::Completed(output) => assert!(output.is_error),
        other => panic!("unexpected outcome: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
