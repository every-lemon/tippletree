use std::path::Path;

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::registry::Tool;
use crate::snapshot::{RestoreReport, SnapshotLimits, SnapshotMeta, SnapshotStore};
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn preview_content(content: String) -> String {
    content
        .lines()
        .next()
        .unwrap_or("")
        .chars()
        .take(120)
        .collect()
}

fn format_meta(meta: &SnapshotMeta) -> String {
    format!(
        "{}  {}  {} files  {} bytes  {}{}",
        meta.id,
        meta.label,
        meta.file_count,
        meta.total_bytes,
        meta.workspace,
        if meta.truncated { "  [truncated]" } else { "" }
    )
}

fn format_restore(report: &RestoreReport) -> String {
    format!(
        "restored snapshot {}: {} file(s) restored, {} file(s) removed",
        report.id,
        report.restored.len(),
        report.removed.len()
    )
}

pub struct SnapshotTool {
    store: SnapshotStore,
    limits: SnapshotLimits,
}

impl SnapshotTool {
    pub fn new(store: SnapshotStore, limits: SnapshotLimits) -> Self {
        Self { store, limits }
    }
}

impl Default for SnapshotTool {
    fn default() -> Self {
        Self::new(SnapshotStore::default_state(), SnapshotLimits::default())
    }
}

#[async_trait::async_trait]
impl Tool for SnapshotTool {
    fn name(&self) -> &str {
        "snapshot"
    }

    fn description(&self) -> &str {
        "Create, list, restore, or delete workspace filesystem snapshots for rolling back risky changes"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["create", "list", "restore", "delete"]},
                "label": {"type": "string", "description": "Optional label for a created snapshot"},
                "id": {"type": "string", "description": "Snapshot id for restore or delete"}
            },
            "required": ["action"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let root = workspace_root(ctx);
        match action {
            "create" => {
                let label = input
                    .get("label")
                    .and_then(Value::as_str)
                    .unwrap_or("manual snapshot");
                match self.store.create(root, label, None, &self.limits) {
                    Ok(meta) => Ok(ToolOutput::new(
                        format_meta(&meta),
                        ToolDisplay::new(ToolKind::Other, "snapshot create")
                            .with_preview(preview_content(format_meta(&meta))),
                    )),
                    Err(message) => Ok(ToolOutput::error(ToolKind::Other, "snapshot", message)),
                }
            }
            "list" => {
                let snapshots = self.store.list();
                let content = if snapshots.is_empty() {
                    "no snapshots".to_string()
                } else {
                    snapshots
                        .iter()
                        .map(format_meta)
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, "snapshot list")
                        .with_preview(preview_content(content)),
                ))
            }
            "restore" => {
                let Some(id) = input.get("id").and_then(Value::as_str) else {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "snapshot",
                        "id is required for restore",
                    ));
                };
                match self.store.restore(id, root) {
                    Ok(report) => {
                        let content = format_restore(&report);
                        Ok(ToolOutput::new(
                            content.clone(),
                            ToolDisplay::new(ToolKind::Other, "snapshot restore")
                                .with_preview(preview_content(content)),
                        ))
                    }
                    Err(message) => Ok(ToolOutput::error(ToolKind::Other, "snapshot", message)),
                }
            }
            "delete" => {
                let Some(id) = input.get("id").and_then(Value::as_str) else {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "snapshot",
                        "id is required for delete",
                    ));
                };
                match self.store.delete(id) {
                    Ok(()) => Ok(ToolOutput::new(
                        format!("deleted snapshot {id}"),
                        ToolDisplay::new(ToolKind::Other, "snapshot delete"),
                    )),
                    Err(message) => Ok(ToolOutput::error(ToolKind::Other, "snapshot", message)),
                }
            }
            other => Ok(ToolOutput::error(
                ToolKind::Other,
                "snapshot",
                format!("unknown snapshot action `{other}`"),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn temp_workspace(label: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("tipple-snapshot-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("state")).unwrap();
        std::fs::create_dir_all(root.join("ws")).unwrap();
        std::fs::write(root.join("ws").join("notes.txt"), "hello\n").unwrap();
        root
    }

    fn tool_for(root: &Path) -> SnapshotTool {
        SnapshotTool::new(
            SnapshotStore::new(root.join("state")),
            SnapshotLimits::default(),
        )
    }

    #[tokio::test]
    async fn missing_action_lists_and_reports_no_snapshots() {
        let root = temp_workspace("empty");
        let ctx = ToolContext::new(root.join("ws"));
        let output = tool_for(&root).execute(json!({}), &ctx).await.unwrap();
        assert!(!output.is_error);
        assert_eq!(output.content, "no snapshots");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn unknown_action_returns_an_error_output() {
        let root = temp_workspace("unknown");
        let ctx = ToolContext::new(root.join("ws"));
        let output = tool_for(&root)
            .execute(json!({"action": "explode"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("unknown snapshot action `explode`"),
            "{}",
            output.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn restore_and_delete_require_an_id() {
        let root = temp_workspace("needs-id");
        let ctx = ToolContext::new(root.join("ws"));
        for (action, expected) in [
            ("restore", "id is required for restore"),
            ("delete", "id is required for delete"),
        ] {
            let output = tool_for(&root)
                .execute(json!({"action": action}), &ctx)
                .await
                .unwrap();
            assert!(output.is_error);
            assert!(
                output.content.contains(expected),
                "{action}: {}",
                output.content
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn create_list_and_delete_round_trip() {
        let root = temp_workspace("round-trip");
        let ctx = ToolContext::new(root.join("ws"));
        let tool = tool_for(&root);
        let created = tool
            .execute(json!({"action": "create", "label": "before edit"}), &ctx)
            .await
            .unwrap();
        assert!(!created.is_error, "{}", created.content);
        assert!(
            created.content.contains("before edit"),
            "{}",
            created.content
        );

        let snapshots = SnapshotStore::new(root.join("state")).list();
        assert_eq!(snapshots.len(), 1);
        let id = snapshots[0].id.clone();

        let listed = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert!(listed.content.contains(&id), "{}", listed.content);

        let deleted = tool
            .execute(json!({"action": "delete", "id": id}), &ctx)
            .await
            .unwrap();
        assert!(!deleted.is_error, "{}", deleted.content);
        assert!(
            deleted.content.contains(&format!("deleted snapshot {id}")),
            "{}",
            deleted.content
        );

        let after = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert_eq!(after.content, "no snapshots");
        let _ = std::fs::remove_dir_all(&root);
    }
}
