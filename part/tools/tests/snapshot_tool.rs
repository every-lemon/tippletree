use std::path::PathBuf;

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_tools::builtins::snapshot::SnapshotTool;
use tipple_tools::snapshot::{SnapshotLimits, SnapshotStore};
use tipple_tools::{Tool, ToolContext, ToolOutput};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tipple-snapshot-tool-{label}-{}-{}",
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

fn tool_for(state: &PathBuf, limits: SnapshotLimits) -> SnapshotTool {
    SnapshotTool::new(SnapshotStore::new(state.clone()), limits)
}

async fn call(tool: &SnapshotTool, workspace: &PathBuf, input: Value) -> ToolOutput {
    tool.execute(input, &ToolContext::new(workspace.clone()))
        .await
        .unwrap_or_else(|err| panic!("unexpected tool error: {err}"))
}

#[test]
fn declares_snapshot_schema_and_permission() {
    let state = temp_dir("schema");
    let tool = tool_for(&state, SnapshotLimits::default());
    assert_eq!(tool.name(), "snapshot");
    assert_eq!(tool.default_permission(), Some(Permission::Allow));
    let schema = tool.input_schema();
    assert_eq!(schema["type"], "object");
    assert!(schema["properties"]["action"].is_object());
    assert!(!tool.description().is_empty());
    let default_tool = SnapshotTool::default();
    assert_eq!(default_tool.name(), "snapshot");
    let _ = std::fs::remove_dir_all(&state);
}

#[tokio::test]
async fn create_list_restore_and_delete_round_trip() {
    let state = temp_dir("state");
    let workspace = temp_dir("workspace");
    std::fs::write(workspace.join("keep.txt"), "original\n").unwrap();
    std::fs::create_dir_all(workspace.join("nested")).unwrap();
    std::fs::write(workspace.join("nested/deep.txt"), "deep\n").unwrap();
    let tool = tool_for(&state, SnapshotLimits::default());

    let empty = call(&tool, &workspace, json!({"action": "list"})).await;
    assert!(!empty.is_error);
    assert_eq!(empty.content, "no snapshots");

    let created = call(
        &tool,
        &workspace,
        json!({"action": "create", "label": "before edit"}),
    )
    .await;
    assert!(!created.is_error, "create failed: {}", created.content);
    assert!(created.content.contains("before edit"));
    assert!(created.content.contains("2 files"));
    let id = created
        .content
        .split_whitespace()
        .next()
        .expect("snapshot id in output")
        .to_string();

    let listed = call(&tool, &workspace, json!({"action": "list"})).await;
    assert!(listed.content.contains(&id));

    std::fs::write(workspace.join("keep.txt"), "changed\n").unwrap();
    std::fs::write(workspace.join("extra.txt"), "new file\n").unwrap();
    let restored = call(&tool, &workspace, json!({"action": "restore", "id": id})).await;
    assert!(!restored.is_error, "restore failed: {}", restored.content);
    assert!(restored.content.contains("restored snapshot"));
    assert_eq!(
        std::fs::read_to_string(workspace.join("keep.txt")).unwrap(),
        "original\n"
    );
    assert!(!workspace.join("extra.txt").exists());

    let deleted = call(&tool, &workspace, json!({"action": "delete", "id": id})).await;
    assert!(!deleted.is_error);
    assert!(deleted.content.contains("deleted snapshot"));
    let after = call(&tool, &workspace, json!({"action": "list"})).await;
    assert_eq!(after.content, "no snapshots");
    let _ = std::fs::remove_dir_all(&state);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[tokio::test]
async fn reports_missing_ids_and_unknown_actions() {
    let state = temp_dir("errors");
    let workspace = temp_dir("errors-workspace");
    let tool = tool_for(&state, SnapshotLimits::default());
    let restore = call(&tool, &workspace, json!({"action": "restore"})).await;
    assert!(restore.is_error);
    assert!(restore.content.contains("id is required for restore"));
    let delete = call(&tool, &workspace, json!({"action": "delete"})).await;
    assert!(delete.is_error);
    assert!(delete.content.contains("id is required for delete"));
    let bogus = call(&tool, &workspace, json!({"action": "replay"})).await;
    assert!(bogus.is_error);
    assert!(bogus.content.contains("unknown snapshot action `replay`"));
    let missing = call(
        &tool,
        &workspace,
        json!({"action": "restore", "id": "snapshot-does-not-exist"}),
    )
    .await;
    assert!(missing.is_error);
    let _ = std::fs::remove_dir_all(&state);
    let _ = std::fs::remove_dir_all(&workspace);
}

#[tokio::test]
async fn limits_mark_and_cap_large_workspaces() {
    let state = temp_dir("limits");
    let workspace = temp_dir("limits-workspace");
    for index in 0..5 {
        std::fs::write(workspace.join(format!("file_{index}.txt")), "data\n").unwrap();
    }
    let tool = tool_for(
        &state,
        SnapshotLimits {
            max_files: 2,
            max_bytes: 1024,
        },
    );
    let created = call(&tool, &workspace, json!({"action": "create"})).await;
    assert!(!created.is_error, "create failed: {}", created.content);
    assert!(created.content.contains("manual snapshot"));
    assert!(created.content.contains("[truncated]"));
    let _ = std::fs::remove_dir_all(&state);
    let _ = std::fs::remove_dir_all(&workspace);
}
