use regex::Regex;
use serde_json::{json, Value};
use tipple_config::Permission;

use crate::output::OutputStore;
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::truncate_output;

const MAX_PAGE_CHARS: usize = 20_000;
const DEFAULT_LIMIT: usize = 200;
const DEFAULT_MAX_MATCHES: usize = 50;

pub struct ToolOutputTool {
    store: OutputStore,
}

impl ToolOutputTool {
    pub fn new(store: OutputStore) -> Self {
        Self { store }
    }

    pub fn default_state() -> Self {
        Self::new(OutputStore::default_state())
    }
}

impl Default for ToolOutputTool {
    fn default() -> Self {
        Self::default_state()
    }
}

fn read_page(text: &str, offset: usize, limit: usize) -> String {
    let start = offset.saturating_sub(1);
    let lines: Vec<&str> = text.lines().collect();
    let total = lines.len();
    if start >= total {
        return format!("offset {offset} is past the end of {total} lines");
    }
    let mut out = String::new();
    let end = total.min(start + limit.max(1));
    for (index, line) in lines[start..end].iter().enumerate() {
        out.push_str(&format!("{}: {}\n", start + index + 1, line));
    }
    if end < total {
        out.push_str(&format!(
            "[lines {offset}-{end} of {total}; pass offset {end_next} to continue]",
            end_next = end + 1
        ));
    } else {
        out.push_str(&format!("[lines {offset}-{end} of {total}]"));
    }
    truncate_output(&out, MAX_PAGE_CHARS)
}

fn grep_page(text: &str, pattern: &str, max_matches: usize) -> Result<String, ToolError> {
    let regex = Regex::new(pattern).map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
    let mut out = String::new();
    let mut count = 0usize;
    let mut total = 0usize;
    for (index, line) in text.lines().enumerate() {
        if regex.is_match(line) {
            total += 1;
            if count < max_matches {
                out.push_str(&format!("{}: {}\n", index + 1, line));
                count += 1;
            }
        }
    }
    if total == 0 {
        return Ok(format!("no lines match {pattern}"));
    }
    if total > count {
        out.push_str(&format!("[{count} of {total} matching lines shown]"));
    }
    Ok(truncate_output(&out, MAX_PAGE_CHARS))
}

#[async_trait::async_trait]
impl Tool for ToolOutputTool {
    fn name(&self) -> &str {
        "tool_output"
    }

    fn description(&self) -> &str {
        "Read, search, or list the full text of tool output that was compressed before reaching the model"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "description": "Stored output id from the compression note"},
                "action": {"type": "string", "enum": ["read", "grep", "list"], "description": "Defaults to read"},
                "offset": {"type": "integer", "description": "1-based first line for read"},
                "limit": {"type": "integer", "description": "Number of lines to return for read (default 200)"},
                "pattern": {"type": "string", "description": "Regular expression for grep"},
                "max_matches": {"type": "integer", "description": "Maximum grep matches to return (default 50)"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = match input.get("action").and_then(Value::as_str) {
            Some(action) => action,
            None if input.get("grep").is_some() => "grep",
            None => "read",
        };
        let display = ToolDisplay::new(ToolKind::Read, format!("tool_output {action}"));
        if action == "list" {
            let stored = self.store.list();
            if stored.is_empty() {
                return Ok(ToolOutput::new("no stored tool output", display));
            }
            let lines: Vec<String> = stored
                .iter()
                .map(|item| format!("{}  {} chars  {} lines", item.id, item.chars, item.lines))
                .collect();
            return Ok(ToolOutput::new(lines.join("\n"), display));
        }
        let id = input
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing id".to_string()))?;
        let text = self.store.load(id).map_err(ToolError::NotFound)?;
        match action {
            "read" => {
                let offset = match input.get("offset") {
                    None | Some(Value::Null) => 1,
                    Some(value) => match value.as_u64() {
                        Some(number) => (number as usize).max(1),
                        None => {
                            return Ok(ToolOutput::error(
                                ToolKind::Read,
                                format!("tool_output {action}"),
                                "offset must be a non-negative integer".to_string(),
                            ));
                        }
                    },
                };
                let limit = match input.get("limit") {
                    None | Some(Value::Null) => DEFAULT_LIMIT,
                    Some(value) => match value.as_u64() {
                        Some(number) => (number as usize).max(1),
                        None => {
                            return Ok(ToolOutput::error(
                                ToolKind::Read,
                                format!("tool_output {action}"),
                                "limit must be a non-negative integer".to_string(),
                            ));
                        }
                    },
                };
                Ok(ToolOutput::new(read_page(&text, offset, limit), display))
            }
            "grep" => {
                let pattern = input
                    .get("pattern")
                    .or_else(|| input.get("grep"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| ToolError::InvalidArgs("missing pattern".to_string()))?;
                let max_matches = match input.get("max_matches") {
                    None | Some(Value::Null) => DEFAULT_MAX_MATCHES,
                    Some(value) => match value.as_u64() {
                        Some(number) => (number as usize).max(1),
                        None => {
                            return Ok(ToolOutput::error(
                                ToolKind::Read,
                                format!("tool_output {action}"),
                                "max_matches must be a non-negative integer".to_string(),
                            ));
                        }
                    },
                };
                Ok(ToolOutput::new(
                    grep_page(&text, pattern, max_matches)?,
                    display,
                ))
            }
            other => Err(ToolError::InvalidArgs(format!("unknown action: {other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::CompressConfig;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_store(name: &str) -> OutputStore {
        let root = std::env::temp_dir().join(format!(
            "tipple-tool-output-{name}-{}-{}",
            std::process::id(),
            TEST_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        OutputStore::new(root)
    }

    #[tokio::test]
    async fn reads_and_greps_stored_output() {
        let store = temp_store("read");
        let text: String = (1..=300)
            .map(|line| {
                format!(
                    "output line {line} {}",
                    if line == 250 { "needle" } else { "" }
                )
            })
            .collect::<Vec<String>>()
            .join("\n");
        let saved = store.save(&text).unwrap();
        let tool = ToolOutputTool::new(store.clone());
        let ctx = ToolContext::new(std::env::temp_dir());
        let page = tool
            .execute(
                json!({"id": saved.id, "action": "read", "offset": 10, "limit": 5}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(page.content.contains("10: output line 10"));
        assert!(page.content.contains("14: output line 14"));
        assert!(page.content.contains("of 300"));
        let found = tool
            .execute(
                json!({"id": saved.id, "action": "grep", "pattern": "needle"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(found.content.contains("250: output line 250 needle"));
        let hinted = tool
            .execute(json!({"id": saved.id, "grep": "needle"}), &ctx)
            .await
            .unwrap();
        assert!(hinted.content.contains("250: output line 250 needle"));
        assert!(!hinted.content.contains("1: output line 1"));
        let listed = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert!(listed.content.contains(&saved.id));
        let missing = tool.execute(json!({"id": "out-missing"}), &ctx).await;
        assert!(missing.is_err());
        let _ = std::fs::remove_dir_all(store.root());
    }

    #[tokio::test]
    async fn rejects_invalid_line_bounds() {
        let store = temp_store("bounds");
        let text: String = (1..=5)
            .map(|line| format!("line {line} needle"))
            .collect::<Vec<String>>()
            .join("\n");
        let saved = store.save(&text).unwrap();
        let tool = ToolOutputTool::new(store.clone());
        let ctx = ToolContext::new(std::env::temp_dir());
        for (field, value) in [("offset", json!(-1)), ("limit", json!("5"))] {
            let output = tool
                .execute(
                    json!({"id": saved.id, "action": "read", field.clone(): value}),
                    &ctx,
                )
                .await
                .unwrap();
            assert!(output.is_error);
            assert!(output
                .content
                .contains(&format!("{field} must be a non-negative integer")));
        }
        let grep = tool
            .execute(
                json!({"id": saved.id, "action": "grep", "pattern": "needle", "max_matches": 1.5}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(grep.is_error);
        assert!(grep
            .content
            .contains("max_matches must be a non-negative integer"));
        let _ = std::fs::remove_dir_all(store.root());
    }

    #[tokio::test]
    async fn compressed_output_can_be_recovered() {
        let store = temp_store("compress");
        let text: String = (1..=4000)
            .map(|line| format!("row {line} payload data"))
            .collect::<Vec<String>>()
            .join("\n");
        let saved = store.save(&text).unwrap();
        let compressed = crate::output::compress_output(
            &text,
            &saved.id,
            &CompressConfig {
                max_chars: 500,
                head_lines: 5,
                tail_lines: 3,
            },
        );
        assert!(compressed.contains(&saved.id));
        let tool = ToolOutputTool::new(store.clone());
        let ctx = ToolContext::new(std::env::temp_dir());
        let page = tool
            .execute(
                json!({"id": saved.id, "action": "read", "offset": 2000, "limit": 2}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(page.content.contains("2000: row 2000 payload data"));
        let _ = std::fs::remove_dir_all(store.root());
    }
}
