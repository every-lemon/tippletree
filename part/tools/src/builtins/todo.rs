use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tipple_config::Permission;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

impl TodoStatus {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "pending" => Some(Self::Pending),
            "in_progress" => Some(Self::InProgress),
            "completed" => Some(Self::Completed),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        }
    }
}

impl Default for TodoStatus {
    fn default() -> Self {
        Self::Pending
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    pub content: String,
    pub status: TodoStatus,
}

#[derive(Debug, Clone, Default)]
pub struct TodoList {
    inner: Arc<Mutex<Vec<TodoItem>>>,
}

impl TodoList {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn items(&self) -> Vec<TodoItem> {
        self.inner.lock().unwrap().clone()
    }

    pub fn replace(&self, items: Vec<TodoItem>) {
        *self.inner.lock().unwrap() = items;
    }

    pub fn clear(&self) {
        self.replace(Vec::new());
    }

    pub fn is_empty(&self) -> bool {
        self.inner.lock().unwrap().is_empty()
    }
}

pub struct TodoTool {
    list: TodoList,
}

impl TodoTool {
    pub fn new(list: TodoList) -> Self {
        Self { list }
    }
}

fn format_items(items: &[TodoItem]) -> String {
    items
        .iter()
        .map(|item| format!("{} [{}] {}", item.id, item.status.as_str(), item.content))
        .collect::<Vec<_>>()
        .join("\n")
}

#[async_trait::async_trait]
impl Tool for TodoTool {
    fn name(&self) -> &str {
        "todo"
    }

    fn description(&self) -> &str {
        "Replace the agent's structured task list with items that have id, content, and status (pending, in_progress, completed)"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "todos": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "content": {"type": "string"},
                            "status": {
                                "type": "string",
                                "enum": ["pending", "in_progress", "completed"],
                                "default": "pending"
                            }
                        },
                        "required": ["content"]
                    }
                }
            },
            "required": ["todos"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let raw_items = input
            .get("todos")
            .or_else(|| input.get("items"))
            .and_then(Value::as_array)
            .ok_or_else(|| ToolError::InvalidArgs("missing todos array".to_string()))?;
        let mut items = Vec::with_capacity(raw_items.len());
        let mut seen_ids = std::collections::BTreeSet::new();
        for (index, raw) in raw_items.iter().enumerate() {
            let content = raw
                .get("content")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|content| !content.is_empty())
                .ok_or_else(|| ToolError::InvalidArgs(format!("todo {index} missing content")))?;
            let id = raw
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("{}", index + 1));
            if !seen_ids.insert(id.clone()) {
                return Err(ToolError::InvalidArgs(format!("duplicate todo id: {id}")));
            }
            let status = match raw.get("status").and_then(Value::as_str) {
                Some(text) => TodoStatus::parse(text)
                    .ok_or_else(|| ToolError::InvalidArgs(format!("invalid status: {text}")))?,
                None => TodoStatus::Pending,
            };
            items.push(TodoItem {
                id,
                content: content.to_string(),
                status,
            });
        }
        self.list.replace(items.clone());
        let content = format_items(&items);
        let preview = content.chars().take(300).collect::<String>();
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Other, "todo").with_preview(preview),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn updates_shared_todo_list() {
        let list = TodoList::new();
        let tool = TodoTool::new(list.clone());
        let ctx = ToolContext::new(".");
        let output = tool
            .execute(
                json!({"todos": [
                    {"content": "read code", "status": "in_progress"},
                    {"id": "b", "content": "write tests"}
                ]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(list.items().len(), 2);
        assert_eq!(list.items()[0].status, TodoStatus::InProgress);
        assert_eq!(list.items()[1].status, TodoStatus::Pending);
        assert!(output.content.contains("1 [in_progress] read code"));
        let error = tool
            .execute(
                json!({"todos": [{"content": "x", "status": "bogus"}]}),
                &ctx,
            )
            .await;
        assert!(error.is_err());
        assert_eq!(list.items().len(), 2);
    }
}
