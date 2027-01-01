use serde_json::{json, Value};

use crate::registry::Tool;
use crate::semantic::{self, SemanticOutcome};
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

const MAX_LIMIT: usize = 25;

pub struct SemanticSearchTool;

fn render_outcome(query: &str, outcome: &SemanticOutcome) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "semantic_search \"{query}\" · ranking: {} · {} hit(s) · index: {} files, {} chunks (updated {}, reused {})\n",
        outcome.ranking,
        outcome.hits.len(),
        outcome.stats.files_indexed + outcome.stats.files_reused,
        outcome.stats.chunks,
        outcome.stats.files_updated,
        outcome.stats.files_reused
    ));
    for warning in &outcome.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    if outcome.hits.is_empty() {
        out.push_str("no semantic matches\n");
        return out;
    }
    for hit in &outcome.hits {
        let symbol = hit
            .symbol
            .as_deref()
            .map(|name| format!(" · {name}"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}:{}-{}{} · score {:.2}\n",
            hit.path, hit.start_line, hit.end_line, symbol, hit.score
        ));
        out.push_str(&format!("  {}\n", hit.snippet));
        out.push_str(&format!("  why: {}\n", hit.reason));
    }
    out
}

#[async_trait::async_trait]
impl Tool for SemanticSearchTool {
    fn name(&self) -> &str {
        "semantic_search"
    }

    fn description(&self) -> &str {
        "Search code by meaning with a local chunk index (embeddings when a local model is configured, otherwise a deterministic token and symbol ranking)"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "What to look for, in natural language or identifiers"},
                "path": {"type": "string", "description": "Directory to search (defaults to the working directory)"},
                "limit": {"type": "integer", "description": "Maximum number of hits (default from config)"},
                "rebuild": {"type": "boolean", "description": "Rebuild the index from scratch"}
            },
            "required": ["query"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let query = input
            .get("query")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|query| !query.is_empty())
            .ok_or_else(|| ToolError::InvalidArgs("missing query".to_string()))?
            .to_string();
        let target_text = input
            .get("path")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| ctx.cwd.to_string_lossy().to_string());
        let target = ctx.check_path(&target_text, PathMode::Read)?;
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| (value as usize).clamp(1, MAX_LIMIT));
        let rebuild = input
            .get("rebuild")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let state_dir = tipple_config::paths().state_dir;
        let config = tipple_config::load()
            .map(|config| config.semantic_search)
            .unwrap_or_default();
        let query_for_work = query.clone();
        let outcome = tokio::task::spawn_blocking(move || {
            semantic::search(
                &target,
                &state_dir,
                &config,
                &query_for_work,
                limit,
                rebuild,
                None,
            )
        })
        .await
        .map_err(|err| ToolError::Other(format!("semantic search task failed: {err}")))?
        .map_err(|err| ToolError::Other(err.to_string()))?;
        let content = render_outcome(&query, &outcome);
        let title = format!("semantic_search {}", query);
        let preview = outcome
            .hits
            .first()
            .map(|hit| format!("{}:{}-{}", hit.path, hit.start_line, hit.end_line))
            .or_else(|| Some("no semantic matches".to_string()));
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Grep, title).with_preview(preview.unwrap_or_default()),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_root(label: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "tipple-semantic-tool-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("repo")).unwrap();
        fs::create_dir_all(root.join("state")).unwrap();
        (root.join("repo"), root.join("state"))
    }

    #[tokio::test]
    async fn semantic_search_tool_returns_ranked_hits() {
        let (repo, _state) = temp_root("hits");
        fs::write(
            repo.join("config.rs"),
            "fn parse_config() -> Config {\n    load_toml()\n}\n",
        )
        .unwrap();
        fs::write(repo.join("ui.rs"), "fn render_widget() {\n    draw();\n}\n").unwrap();
        let ctx = ToolContext::new(&repo);
        let tool = SemanticSearchTool;
        let output = tool
            .execute(json!({"query": "parse config", "limit": 3}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(
            output.content.contains("config.rs:1-3"),
            "{}",
            output.content
        );
        assert!(
            output.content.contains("parse_config"),
            "{}",
            output.content
        );
        assert!(output.content.contains("why:"), "{}", output.content);
        assert_eq!(output.display.kind, ToolKind::Grep);
    }

    #[tokio::test]
    async fn semantic_search_tool_rejects_missing_query() {
        let (repo, _state) = temp_root("missing");
        let ctx = ToolContext::new(&repo);
        let tool = SemanticSearchTool;
        let err = tool.execute(json!({}), &ctx).await.unwrap_err();
        assert!(err.to_string().contains("missing query"));
    }
}
