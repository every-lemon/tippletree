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
