use serde_json::{json, Value};

use crate::code_index;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;
const MAX_OUTPUT_CHARS: usize = 40_000;

pub struct CodeSearchTool;

#[async_trait::async_trait]
impl Tool for CodeSearchTool {
    fn name(&self) -> &str {
        "code_search"
    }

    fn description(&self) -> &str {
        "Search the workspace's tree-sitter symbol index: ranked matches across symbols, file paths, and content lines, rebuilt incrementally"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Symbol, path, or text to search for"},
                "limit": {"type": "integer", "description": "Maximum hits (default 20, max 100)"},
                "rebuild": {"type": "boolean", "description": "Ignore the cached index and rebuild from scratch"}
            },
            "required": ["query"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let query = input
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|query| !query.is_empty())
            .ok_or_else(|| ToolError::InvalidArgs("missing query".to_string()))?;
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(DEFAULT_LIMIT)
            .min(MAX_LIMIT);
        let force_rebuild = input
            .get("rebuild")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let root = match &ctx.sandbox {
            Some(sandbox) => sandbox.workspace_root().to_path_buf(),
            None => ctx.cwd.clone(),
        };
        let state_dir = tipple_config::paths().state_dir;
        let (hits, stats) =
            code_index::search_workspace(&root, &state_dir, query, limit, force_rebuild)
                .map_err(ToolError::Io)?;
        let payload = json!({
            "query": query,
            "hits": hits,
            "stats": {
                "files_indexed": stats.files_indexed,
                "files_skipped": stats.files_skipped,
                "files_removed": stats.files_removed,
                "symbols": stats.symbols
            }
        });
        let rendered = serde_json::to_string_pretty(&payload)
            .map_err(|err| ToolError::Other(err.to_string()))?;
        let content = truncate_output(&rendered, MAX_OUTPUT_CHARS);
        Ok(ToolOutput {
            is_error: false,
            display: ToolDisplay::new(ToolKind::Grep, "code_search")
                .with_preview(first_lines(&content, 8)),
            content,
            images: Vec::new(),
            usage: None,
            cost_usd: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-code-search-{label}-{}-{nanos}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[tokio::test]
    async fn rejects_missing_or_blank_query() {
        let root = temp_dir("args");
        let ctx = ToolContext::new(&root);
        let tool = CodeSearchTool;
        let missing = tool.execute(json!({}), &ctx).await.unwrap_err();
        assert!(missing.to_string().contains("missing query"));
        let blank = tool
            .execute(json!({"query": "   "}), &ctx)
            .await
            .unwrap_err();
        assert!(blank.to_string().contains("missing query"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn searches_workspace_and_respects_limit() {
        let root = temp_dir("search");
        std::fs::write(
            root.join("alpha.rs"),
            "pub fn alpha_one() -> i32 { 1 }\npub fn alpha_two() -> i32 { 2 }\n",
        )
        .unwrap();
        std::fs::write(
            root.join("beta.py"),
            "def alpha_three():\n    return alpha_one()\n",
        )
        .unwrap();
        let ctx = ToolContext::new(&root);
        let tool = CodeSearchTool;
        let output = tool
            .execute(json!({"query": "alpha", "limit": 2, "rebuild": true}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        let payload: Value = serde_json::from_str(&output.content).unwrap();
        let hits = payload["hits"].as_array().unwrap();
        assert!(!hits.is_empty());
        assert!(hits.len() <= 2);
        assert_eq!(payload["query"], "alpha");
        assert!(payload["stats"]["symbols"].as_u64().unwrap() >= 1);
        let indexed = output.content.contains("alpha.rs");
        assert!(indexed, "{}", output.content);
        let _ = std::fs::remove_dir_all(&root);
    }
}
