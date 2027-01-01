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
