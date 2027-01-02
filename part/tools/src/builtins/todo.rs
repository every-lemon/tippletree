use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tipple_config::Permission;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum TodoStatus {
    #[default]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    pub content: String,
    pub status: TodoStatus,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

pub fn validate_dependencies(items: &[TodoItem]) -> Result<(), String> {
    let ids: std::collections::BTreeSet<&str> = items.iter().map(|item| item.id.as_str()).collect();
    for item in items {
        for dependency in &item.depends_on {
            if dependency == &item.id {
                return Err(format!("todo {} depends on itself", item.id));
            }
            if !ids.contains(dependency.as_str()) {
                return Err(format!(
                    "todo {} depends on unknown id {dependency}",
                    item.id
                ));
            }
        }
    }
    dependency_order(items).map(|_| ())
}

pub fn dependency_order(items: &[TodoItem]) -> Result<Vec<String>, String> {
    let mut done: Vec<String> = Vec::new();
    let mut ordered: Vec<String> = Vec::new();
    while ordered.len() < items.len() {
        let mut progressed = false;
        for item in items {
            if ordered.contains(&item.id) {
                continue;
            }
            if item.depends_on.iter().all(|dep| done.contains(dep)) {
                ordered.push(item.id.clone());
                done.push(item.id.clone());
                progressed = true;
            }
        }
        if !progressed {
            let cycle: Vec<String> = items
                .iter()
                .filter(|item| !ordered.contains(&item.id))
                .map(|item| item.id.clone())
                .collect();
            return Err(format!("dependency cycle involving {}", cycle.join(", ")));
        }
    }
    Ok(ordered)
}

pub fn blocked_by<'a>(item: &TodoItem, items: &'a [TodoItem]) -> Vec<&'a TodoItem> {
    item.depends_on
        .iter()
        .filter_map(|dependency| {
            items.iter().find(|candidate| {
                &candidate.id == dependency && candidate.status != TodoStatus::Completed
            })
        })
        .collect()
}

pub fn ready_items(items: &[TodoItem]) -> Vec<&TodoItem> {
    items
        .iter()
        .filter(|item| item.status != TodoStatus::Completed && blocked_by(item, items).is_empty())
        .collect()
}

pub fn ordered_items(items: &[TodoItem]) -> Vec<TodoItem> {
    match dependency_order(items) {
        Ok(order) => order
            .iter()
            .filter_map(|id| items.iter().find(|item| &item.id == id).cloned())
            .collect(),
        Err(_) => items.to_vec(),
    }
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
    ordered_items(items)
        .iter()
        .map(|item| {
            let deps = if item.depends_on.is_empty() {
                String::new()
            } else {
                format!(" (depends on: {})", item.depends_on.join(", "))
            };
            format!(
                "{} [{}] {}{}",
                item.id,
                item.status.as_str(),
                item.content,
                deps
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn format_plan(items: &[TodoItem]) -> String {
    let mut out = format_items(items);
    let ready = ready_items(items);
    if !ready.is_empty() {
        let ready_ids: Vec<&str> = ready.iter().map(|item| item.id.as_str()).collect();
        out.push_str(&format!("\nReady: {}", ready_ids.join(", ")));
    }
    for item in items {
        if item.status == TodoStatus::Completed {
            continue;
        }
        let blockers = blocked_by(item, items);
        if blockers.is_empty() {
            continue;
        }
        let blocked_ids: Vec<&str> = blockers.iter().map(|dep| dep.id.as_str()).collect();
        out.push_str(&format!(
            "\nBlocked: {} (waiting on {})",
            item.id,
            blocked_ids.join(", ")
        ));
    }
    out
}

#[async_trait::async_trait]
impl Tool for TodoTool {
    fn name(&self) -> &str {
        "todo"
    }

    fn description(&self) -> &str {
        "Replace the agent's structured task list with items that have id, content, status (pending, in_progress, completed), and optional blocked_by ids (alias depends_on); items are returned in dependency order with the ready and blocked tasks marked"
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
                            },
                            "depends_on": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Ids of todos that must be completed first (alias: blocked_by)"
                            },
                            "blocked_by": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Ids of todos that block this one; accepted in place of depends_on"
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
            let depends_on: Vec<String> = raw
                .get("depends_on")
                .or_else(|| raw.get("blocked_by"))
                .and_then(Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            items.push(TodoItem {
                id,
                content: content.to_string(),
                status,
                depends_on,
            });
        }
        validate_dependencies(&items).map_err(ToolError::InvalidArgs)?;
        self.list.replace(items.clone());
        let content = format_plan(&items);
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

    #[tokio::test]
    async fn orders_dependent_todos_and_rejects_cycles() {
        let list = TodoList::new();
        let tool = TodoTool::new(list.clone());
        let ctx = ToolContext::new(".");
        let output = tool
            .execute(
                json!({"todos": [
                    {"id": "tests", "content": "write tests", "depends_on": ["impl"]},
                    {"id": "impl", "content": "implement it"}
                ]}),
                &ctx,
            )
            .await
            .unwrap();
        let impl_pos = output.content.find("impl [pending]").unwrap();
        let tests_pos = output.content.find("tests [pending]").unwrap();
        assert!(impl_pos < tests_pos);
        assert!(output
            .content
            .contains("tests [pending] write tests (depends on: impl)"));
        assert!(output.content.contains("Ready: impl"));
        assert!(output.content.contains("Blocked: tests (waiting on impl)"));
        let cycle = tool
            .execute(
                json!({"todos": [
                    {"id": "a", "content": "first", "depends_on": ["b"]},
                    {"id": "b", "content": "second", "depends_on": ["a"]}
                ]}),
                &ctx,
            )
            .await;
        assert!(cycle.is_err());
        let unknown = tool
            .execute(
                json!({"todos": [{"id": "a", "content": "first", "depends_on": ["nope"]}]}),
                &ctx,
            )
            .await;
        assert!(unknown.is_err());
        assert_eq!(list.items().len(), 2);
        assert_eq!(list.items()[0].id, "tests");
    }

    #[tokio::test]
    async fn accepts_blocked_by_edges() {
        let list = TodoList::new();
        let tool = TodoTool::new(list.clone());
        let ctx = ToolContext::new(".");
        let output = tool
            .execute(
                json!({"todos": [
                    {"id": "tests", "content": "write tests", "blocked_by": ["impl"]},
                    {"id": "impl", "content": "implement it"}
                ]}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(output
            .content
            .contains("tests [pending] write tests (depends on: impl)"));
        assert!(output.content.contains("Ready: impl"));
        assert!(output.content.contains("Blocked: tests (waiting on impl)"));
        assert_eq!(list.items()[0].depends_on, vec!["impl".to_string()]);
    }
}
