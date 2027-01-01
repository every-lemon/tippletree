use serde_json::{json, Value};
use tipple_config::Permission;

use crate::builtins::todo::{
    format_plan, ready_items, validate_dependencies, TodoItem, TodoList, TodoStatus,
};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

pub struct PlanTool {
    list: TodoList,
}

impl PlanTool {
    pub fn new(list: TodoList) -> Self {
        Self { list }
    }
}

fn parse_tasks(raw_tasks: &[Value]) -> Result<Vec<TodoItem>, ToolError> {
    let mut items = Vec::with_capacity(raw_tasks.len());
    let mut seen_ids = std::collections::BTreeSet::new();
    for (index, raw) in raw_tasks.iter().enumerate() {
        let content = raw
            .get("content")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|content| !content.is_empty())
            .ok_or_else(|| ToolError::InvalidArgs(format!("task {index} missing content")))?;
        let id = raw
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}", index + 1));
        if !seen_ids.insert(id.clone()) {
            return Err(ToolError::InvalidArgs(format!("duplicate task id: {id}")));
        }
        let depends_on: Vec<String> = raw
            .get("after")
            .or_else(|| raw.get("depends_on"))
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
            status: TodoStatus::Pending,
            depends_on,
        });
    }
    validate_dependencies(&items).map_err(ToolError::InvalidArgs)?;
    Ok(items)
}

fn next_lines(items: &[TodoItem]) -> String {
    let ready = ready_items(items);
    if ready.is_empty() {
        let open = items
            .iter()
            .filter(|item| item.status != TodoStatus::Completed)
            .count();
        return if open == 0 {
            "no ready tasks: every task is completed".to_string()
        } else {
            format!("no ready tasks: {open} task(s) are waiting on dependencies")
        };
    }
    let lines: Vec<String> = ready
        .iter()
        .map(|item| format!("{}: {}", item.id, item.content))
        .collect();
    format!("next tasks:\n{}", lines.join("\n"))
}

#[async_trait::async_trait]
impl Tool for PlanTool {
    fn name(&self) -> &str {
        "plan"
    }

    fn description(&self) -> &str {
        "Create a dependency-ordered task plan and report which tasks are ready to start next"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["create", "next", "show"],
                    "description": "Defaults to show"
                },
                "tasks": {
                    "type": "array",
                    "description": "Tasks for create; ids default to their 1-based position",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": {"type": "string"},
                            "content": {"type": "string"},
                            "after": {
                                "type": "array",
                                "items": {"type": "string"},
                                "description": "Ids of tasks that must be completed first"
                            }
                        },
                        "required": ["content"]
                    }
                }
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("show");
        let display = ToolDisplay::new(ToolKind::Other, format!("plan {action}"));
        match action {
            "create" => {
                let raw_tasks = input
                    .get("tasks")
                    .or_else(|| input.get("todos"))
                    .and_then(Value::as_array)
                    .ok_or_else(|| ToolError::InvalidArgs("missing tasks array".to_string()))?;
                let items = parse_tasks(raw_tasks)?;
                self.list.replace(items.clone());
                let content = format!("{}\n{}", format_plan(&items), next_lines(&items));
                let preview = content.chars().take(300).collect::<String>();
                Ok(ToolOutput::new(content, display.with_preview(preview)))
            }
            "next" => Ok(ToolOutput::new(next_lines(&self.list.items()), display)),
            "show" => {
                let items = self.list.items();
                if items.is_empty() {
                    return Ok(ToolOutput::new("no plan yet", display));
                }
                Ok(ToolOutput::new(format_plan(&items), display))
            }
            other => Err(ToolError::InvalidArgs(format!("unknown action: {other}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn create_orders_tasks_and_reports_ready_work() {
        let list = TodoList::new();
        let tool = PlanTool::new(list.clone());
        let ctx = ToolContext::new(".");
        let output = tool
            .execute(
                json!({
                    "action": "create",
                    "tasks": [
                        {"id": "tests", "content": "write tests", "after": ["impl"]},
                        {"id": "impl", "content": "implement the parser"},
                        {"id": "docs", "content": "document it", "after": ["tests"]}
                    ]
                }),
                &ctx,
            )
            .await
            .unwrap();
        let content = output.content;
        let impl_pos = content.find("impl [pending]").unwrap();
        let tests_pos = content.find("tests [pending]").unwrap();
        let docs_pos = content.find("docs [pending]").unwrap();
        assert!(impl_pos < tests_pos);
        assert!(tests_pos < docs_pos);
        assert!(content.contains("Ready: impl"));
        assert!(content.contains("Blocked: tests (waiting on impl)"));
        assert!(content.contains("Blocked: docs (waiting on tests)"));
        assert!(content.contains("next tasks:\nimpl: implement the parser"));

        list.replace(vec![
            TodoItem {
                id: "impl".to_string(),
                content: "implement the parser".to_string(),
                status: TodoStatus::Completed,
                depends_on: Vec::new(),
            },
            TodoItem {
                id: "tests".to_string(),
                content: "write tests".to_string(),
                status: TodoStatus::Pending,
                depends_on: vec!["impl".to_string()],
            },
        ]);
        let next = tool.execute(json!({"action": "next"}), &ctx).await.unwrap();
        assert!(next.content.contains("tests: write tests"));
        let shown = tool.execute(json!({"action": "show"}), &ctx).await.unwrap();
        assert!(shown.content.contains("Ready: tests"));
    }

    #[tokio::test]
    async fn rejects_cycles_and_unknown_dependencies() {
        let list = TodoList::new();
        let tool = PlanTool::new(list.clone());
        let ctx = ToolContext::new(".");
        let cycle = tool
            .execute(
                json!({
                    "action": "create",
                    "tasks": [
                        {"id": "a", "content": "first", "after": ["b"]},
                        {"id": "b", "content": "second", "after": ["a"]}
                    ]
                }),
                &ctx,
            )
            .await;
        assert!(cycle.is_err());
        let unknown = tool
            .execute(
                json!({
                    "action": "create",
                    "tasks": [{"id": "a", "content": "first", "after": ["missing"]}]
                }),
                &ctx,
            )
            .await;
        assert!(unknown.is_err());
        assert!(list.items().is_empty());
    }
}
