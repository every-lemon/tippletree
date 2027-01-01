use serde_json::{json, Value};
use tipple_config::{KnowledgeError, KnowledgeScope, KnowledgeStore, Permission};
use tipple_sandbox::PathMode;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

pub struct KnowledgeTool {
    store: KnowledgeStore,
}

impl KnowledgeTool {
    pub fn new(store: KnowledgeStore) -> Self {
        Self { store }
    }

    fn parse_scope(input: &Value) -> Result<Option<KnowledgeScope>, ToolError> {
        match input.get("scope").and_then(Value::as_str) {
            None | Some("") => Ok(None),
            Some(value) => KnowledgeScope::parse(value)
                .map(Some)
                .ok_or_else(|| ToolError::InvalidArgs(format!("unknown knowledge scope: {value}"))),
        }
    }

    fn required_str(input: &Value, key: &str) -> Result<String, ToolError> {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(|value| value.to_string())
            .ok_or_else(|| ToolError::InvalidArgs(format!("missing {key}")))
    }

    fn tags(input: &Value) -> Vec<String> {
        input
            .get("tags")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|value| value.to_string())
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[async_trait::async_trait]
impl Tool for KnowledgeTool {
    fn name(&self) -> &str {
        "knowledge"
    }

    fn description(&self) -> &str {
        "Add, search, list, remove, or ingest durable project knowledge facts and repository docs"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["add", "search", "list", "remove", "ingest"],
                    "description": "Knowledge operation"
                },
                "text": {
                    "type": "string",
                    "description": "Fact to add"
                },
                "query": {
                    "type": "string",
                    "description": "Search query"
                },
                "target": {
                    "type": "string",
                    "description": "Entry id, text, or substring to remove"
                },
                "tags": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Tags for an added entry"
                },
                "source": {
                    "type": "string",
                    "description": "Source reference for an added entry"
                },
                "path": {
                    "type": "string",
                    "description": "Root directory to ingest docs from; defaults to the workspace root"
                },
                "scope": {
                    "type": "string",
                    "enum": ["global", "project"],
                    "description": "Knowledge scope; defaults to project for add/ingest/remove and both for search/list"
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum search or list results"
                }
            },
            "required": ["action"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = Self::required_str(&input, "action")?;
        let scope = Self::parse_scope(&input)?;
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(8)
            .clamp(1, 50);
        let result: Result<String, KnowledgeError> = match action.as_str() {
            "list" => match scope {
                Some(scope) => self.store.list_scope(scope),
                None => self.store.list(),
            }
            .map(|entries| {
                if entries.is_empty() {
                    return "No knowledge entries.".to_string();
                }
                let hits: Vec<tipple_config::KnowledgeHit> = entries
                    .into_iter()
                    .rev()
                    .take(limit)
                    .map(|entry| tipple_config::KnowledgeHit { entry, score: 0 })
                    .collect();
                tipple_config::format_hits(&hits, 64_000)
            }),
            "add" => {
                let text = Self::required_str(&input, "text")?;
                let tags = Self::tags(&input);
                let source = input.get("source").and_then(Value::as_str);
                let scope = scope.unwrap_or(KnowledgeScope::Project);
                self.store.add(scope, &text, &tags, source).map(|entry| {
                    format!(
                        "Saved to {} knowledge: {} [{}]",
                        entry.scope.as_str(),
                        entry.text,
                        entry.id
                    )
                })
            }
            "search" => {
                let query = Self::required_str(&input, "query")?;
                self.store.search(&query, scope, limit).map(|hits| {
                    if hits.is_empty() {
                        return "No matching knowledge entries.".to_string();
                    }
                    tipple_config::format_hits(&hits, 64_000)
                })
            }
            "remove" => {
                let target = Self::required_str(&input, "target")?;
                let scope = scope.unwrap_or(KnowledgeScope::Project);
                self.store.remove(Some(scope), &target).map(|removed| {
                    if removed == 0 {
                        "No matching knowledge entry found.".to_string()
                    } else {
                        format!(
                            "Removed {removed} knowledge entr{}",
                            if removed == 1 { "y" } else { "ies" }
                        )
                    }
                })
            }
            "ingest" => {
                let root = match input.get("path").and_then(Value::as_str) {
                    Some(path) if !path.trim().is_empty() => {
                        ctx.check_path(path, PathMode::Read)?
                    }
                    _ => ctx.cwd.clone(),
                };
                let scope = scope.unwrap_or(KnowledgeScope::Project);
                self.store.ingest_docs(&root, scope).map(|report| {
                    format!(
                        "Ingested {} chunks from {} files ({} unchanged, {} removed){}",
                        report.chunks_added,
                        report.files_ingested,
                        report.chunks_unchanged,
                        report.entries_removed,
                        if report.truncated {
                            ", store cap reached"
                        } else {
                            ""
                        }
                    )
                })
            }
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown knowledge action: {other}"
                )))
            }
        };
        match result {
            Ok(content) => {
                let preview: String = content.chars().take(200).collect();
                let display = ToolDisplay::new(ToolKind::Other, format!("knowledge: {action}"))
                    .with_preview(preview);
                Ok(ToolOutput::new(content, display))
            }
            Err(err) => Ok(ToolOutput::error(
                ToolKind::Other,
                format!("knowledge: {action}"),
                err.to_string(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tipple_config::KnowledgePaths;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-knowledge-tool-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tool_for(dir: &std::path::Path) -> KnowledgeTool {
        let store = KnowledgeStore::new(KnowledgePaths {
            global: dir.join("global").join("knowledge.json"),
            project: dir.join(".tippletree").join("knowledge.json"),
        });
        KnowledgeTool::new(store)
    }

    #[tokio::test]
    async fn adds_searches_and_removes_knowledge() {
        let dir = temp_dir("actions");
        let tool = tool_for(&dir);
        let ctx = ToolContext::new(&dir);
        let added = tool
            .execute(
                json!({"action": "add", "text": "Deploys go through staging", "tags": ["deploy"]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(added.content.contains("Saved to project knowledge"));
        let search = tool
            .execute(json!({"action": "search", "query": "staging"}), &ctx)
            .await
            .unwrap();
        assert!(search.content.contains("Deploys go through staging"));
        let removed = tool
            .execute(json!({"action": "remove", "target": "staging"}), &ctx)
            .await
            .unwrap();
        assert!(removed.content.contains("Removed 1 knowledge entry"));
        let listed = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert!(listed.content.contains("No knowledge entries"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ingests_docs_into_project_knowledge() {
        let dir = temp_dir("ingest");
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::write(
            dir.join("docs").join("architecture.md"),
            "# Architecture\n\nTools are registered in the tool registry.\n",
        )
        .unwrap();
        let tool = tool_for(&dir);
        let ctx = ToolContext::new(&dir);
        let ingested = tool
            .execute(json!({"action": "ingest"}), &ctx)
            .await
            .unwrap();
        assert!(ingested.content.contains("Ingested"));
        let search = tool
            .execute(json!({"action": "search", "query": "registry"}), &ctx)
            .await
            .unwrap();
        assert!(search.content.contains("docs/architecture.md"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ingest_path_is_sandbox_checked() {
        let dir = temp_dir("ingest-escape");
        let workspace = dir.join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(
            dir.join("outside.md"),
            "# Outside\n\nNot part of the workspace.\n",
        )
        .unwrap();
        let tool = tool_for(&workspace);
        let sandbox = std::sync::Arc::new(tipple_sandbox::Sandbox::new(&workspace));
        let ctx = ToolContext::new(&workspace).with_sandbox(sandbox);
        let denied = tool
            .execute(json!({"action": "ingest", "path": "../"}), &ctx)
            .await;
        assert!(matches!(denied, Err(ToolError::Denied(_))));
        assert!(tool
            .store
            .list_scope(KnowledgeScope::Project)
            .unwrap()
            .is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
