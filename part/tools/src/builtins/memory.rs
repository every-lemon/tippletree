use serde_json::{json, Value};
use tipple_config::{MemoryError, MemoryScope, MemoryStore, Permission};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

pub struct MemoryTool {
    store: MemoryStore,
}

impl MemoryTool {
    pub fn new(store: MemoryStore) -> Self {
        Self { store }
    }

    fn parse_scope(input: &Value) -> Result<Option<MemoryScope>, ToolError> {
        match input.get("scope").and_then(Value::as_str) {
            None | Some("") => Ok(None),
            Some(value) => MemoryScope::parse(value)
                .map(Some)
                .ok_or_else(|| ToolError::InvalidArgs(format!("unknown memory scope: {value}"))),
        }
    }
}

#[async_trait::async_trait]
impl Tool for MemoryTool {
    fn name(&self) -> &str {
        "memory"
    }

    fn description(&self) -> &str {
        "Save, remove, or list durable user and project memory facts"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["add", "remove", "list"],
                    "description": "Memory operation"
                },
                "text": {
                    "type": "string",
                    "description": "Fact to add or remove"
                },
                "scope": {
                    "type": "string",
                    "enum": ["global", "project"],
                    "description": "Memory scope; defaults to project for add/remove and both for list"
                }
            },
            "required": ["action"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing action".to_string()))?;
        let scope = Self::parse_scope(&input)?;
        let result = match action {
            "list" => match scope {
                Some(scope) => self.store.list_scope(scope),
                None => self.store.list(),
            }
            .map(|entries| {
                if entries.is_empty() {
                    "No memory entries.".to_string()
                } else {
                    entries
                        .iter()
                        .map(|entry| format!("- [{}] {}", entry.scope.as_str(), entry.text))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            }),
            "add" => {
                let text = input
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArgs("missing text".to_string()))?;
                let scope = scope.unwrap_or(MemoryScope::Project);
                self.store.add(scope, text).map(|entry| {
                    format!("Saved to {} memory: {}", entry.scope.as_str(), entry.text)
                })
            }
            "remove" => {
                let text = input
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArgs("missing text".to_string()))?;
                self.store.remove(scope, text).map(|removed| {
                    if removed == 0 {
                        "No matching memory entry found.".to_string()
                    } else {
                        format!(
                            "Removed {removed} memory entr{}",
                            if removed == 1 { "y" } else { "ies" }
                        )
                    }
                })
            }
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown memory action: {other}"
                )))
            }
        };
        match result {
            Ok(content) => {
                let preview: String = content.chars().take(200).collect();
                let display = ToolDisplay::new(ToolKind::Other, format!("memory: {action}"))
                    .with_preview(preview);
                Ok(ToolOutput::new(content, display))
            }
            Err(err) => {
                let message = match err {
                    MemoryError::Io(message) => message,
                    other => other.to_string(),
                };
                Ok(ToolOutput::error(
                    ToolKind::Other,
                    format!("memory: {action}"),
                    message,
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use crate::registry::{Execution, ToolRegistry};
    use tipple_config::MemoryPaths;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-memory-tool-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tool_for(dir: &std::path::Path) -> MemoryTool {
        let store = MemoryStore::new(MemoryPaths {
            global: dir.join("global-memory.md"),
            project: dir.join(".tippletree").join("memory.md"),
        });
        MemoryTool::new(store)
    }

    #[tokio::test]
    async fn adds_lists_and_removes_memory() {
        let dir = temp_dir("actions");
        let tool = tool_for(&dir);
        let ctx = ToolContext::new(&dir);
        let added = tool
            .execute(
                json!({"action": "add", "text": "prefers tabs", "scope": "global"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(added.content.contains("Saved to global memory"));
        tool.execute(json!({"action": "add", "text": "this repo uses uv"}), &ctx)
            .await
            .unwrap();
        let listed = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert!(listed.content.contains("[global] prefers tabs"));
        assert!(listed.content.contains("[project] this repo uses uv"));
        let removed = tool
            .execute(
                json!({"action": "remove", "text": "prefers tabs", "scope": "global"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(removed.content.contains("Removed 1 memory entry"));
        let listed = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert!(!listed.content.contains("prefers tabs"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn memory_tool_defaults_to_allow_and_reports_cap() {
        let dir = temp_dir("allow");
        let tool = Arc::new(tool_for(&dir));
        assert_eq!(tool.default_permission(), Some(Permission::Allow));
        let mut registry = ToolRegistry::new();
        registry.register(tool);
        let ctx = ToolContext::new(&dir);
        for index in 0..tipple_config::memory::MAX_MEMORY_ENTRIES {
            let execution = registry
                .execute(
                    "memory",
                    json!({"action": "add", "text": format!("note {index}"), "scope": "global"}),
                    &ctx,
                )
                .await;
            if let Execution::Completed(output) = execution {
                assert!(!output.is_error);
            }
        }
        let execution = registry
            .execute(
                "memory",
                json!({"action": "add", "text": "overflow", "scope": "global"}),
                &ctx,
            )
            .await;
        match execution {
            Execution::Completed(output) => {
                assert!(output.is_error);
                assert!(output.content.contains("full"));
            }
            other => panic!("unexpected execution: {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
