use serde_json::{json, Value};
use tipple_swarm::{BoardTask, MergeQueue, QueueItem, SwarmBoard};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn format_task(task: &BoardTask) -> String {
    let mut out = format!("{} [{}] {}", task.id, task.status.label(), task.title);
    if let Some(owner) = &task.owner {
        out.push_str(&format!(" — owner: {owner}"));
    }
    if let Some(branch) = &task.branch {
        out.push_str(&format!(" — branch: {branch}"));
    }
    if !task.description.is_empty() {
        out.push_str(&format!("\n  {}", task.description));
    }
    if !task.notes.is_empty() {
        out.push_str(&format!("\n  notes: {}", task.notes));
    }
    out
}

fn format_board(tasks: &[BoardTask]) -> String {
    if tasks.is_empty() {
        return "the swarm board is empty".to_string();
    }
    tasks.iter().map(format_task).collect::<Vec<_>>().join("\n")
}

fn format_item(item: &QueueItem) -> String {
    let mut out = format!("{} [{}] {}", item.id, item.status.label(), item.branch);
    if let Some(task) = &item.task_id {
        out.push_str(&format!(" — task: {task}"));
    }
    if let Some(owner) = &item.owner {
        out.push_str(&format!(" — owner: {owner}"));
    }
    if let Some(error) = &item.error {
        out.push_str(&format!("\n  error: {error}"));
    }
    out
}

fn format_queue(items: &[QueueItem]) -> String {
    if items.is_empty() {
        return "the merge queue is empty".to_string();
    }
    items.iter().map(format_item).collect::<Vec<_>>().join("\n")
}

fn text_field<'a>(input: &'a Value, key: &str) -> Option<&'a str> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

pub struct SwarmBoardTool {
    board: SwarmBoard,
}

impl SwarmBoardTool {
    pub fn new() -> Self {
        Self {
            board: SwarmBoard::from_env(),
        }
    }

    pub fn with_board(board: SwarmBoard) -> Self {
        Self { board }
    }
}

impl Default for SwarmBoardTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for SwarmBoardTool {
    fn name(&self) -> &str {
        "swarm_board"
    }

    fn description(&self) -> &str {
        "Shared task board for parallel agents: add a task, list tasks, claim one, complete it, release it, or read the next open task"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["add", "list", "get", "claim", "complete", "release", "next"],
                    "description": "Operation to perform"
                },
                "id": {"type": "string", "description": "Board task id like T-1"},
                "title": {"type": "string", "description": "Task title for action=add"},
                "description": {"type": "string", "description": "Task detail for action=add"},
                "owner": {"type": "string", "description": "Agent name claiming or owning the task"},
                "branch": {"type": "string", "description": "Branch the task is worked on"},
                "notes": {"type": "string", "description": "Completion note for action=complete"},
                "force": {"type": "boolean", "description": "Reassign a task claimed by another agent"}
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = text_field(&input, "action")
            .ok_or_else(|| ToolError::InvalidArgs("missing action".to_string()))?;
        match action {
            "add" => {
                let title = text_field(&input, "title")
                    .ok_or_else(|| ToolError::InvalidArgs("missing title".to_string()))?;
                let task = self
                    .board
                    .add(
                        title,
                        text_field(&input, "description").unwrap_or(""),
                        text_field(&input, "owner"),
                        text_field(&input, "branch"),
                    )
                    .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
                let content = format_task(&task);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("board add {}", task.id))
                        .with_preview(content),
                ))
            }
            "list" => {
                let tasks = self
                    .board
                    .list()
                    .map_err(|err| ToolError::Io(err.to_string()))?;
                let content = format_board(&tasks);
                let preview = format!("{} board task(s)", tasks.len());
                Ok(ToolOutput::new(
                    content,
                    ToolDisplay::new(ToolKind::Other, "board list").with_preview(preview),
                ))
            }
            "get" => {
                let id = text_field(&input, "id")
                    .ok_or_else(|| ToolError::InvalidArgs("missing id".to_string()))?;
                let task = self
                    .board
                    .get(id)
                    .map_err(|err| ToolError::Io(err.to_string()))?
                    .ok_or_else(|| ToolError::InvalidArgs(format!("no board task with id {id}")))?;
                let content = format_task(&task);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, "board get").with_preview(content),
                ))
            }
            "next" => {
                let task = self
                    .board
                    .next_open()
                    .map_err(|err| ToolError::Io(err.to_string()))?;
                let content = match &task {
                    Some(task) => format_task(task),
                    None => "no open board tasks".to_string(),
                };
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, "board next").with_preview(content),
                ))
            }
            "claim" => {
                let id = text_field(&input, "id")
                    .ok_or_else(|| ToolError::InvalidArgs("missing id".to_string()))?;
                let owner = text_field(&input, "owner")
                    .ok_or_else(|| ToolError::InvalidArgs("missing owner".to_string()))?;
                let force = input.get("force").and_then(Value::as_bool).unwrap_or(false);
                let task = self
                    .board
                    .claim(id, owner, force)
                    .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
                let content = format_task(&task);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("board claim {}", task.id))
                        .with_preview(content),
                ))
            }
            "complete" => {
                let id = text_field(&input, "id")
                    .ok_or_else(|| ToolError::InvalidArgs("missing id".to_string()))?;
                let task = self
                    .board
                    .complete(id, text_field(&input, "notes"))
                    .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
                let content = format_task(&task);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("board complete {}", task.id))
                        .with_preview(content),
                ))
            }
            "release" => {
                let id = text_field(&input, "id")
                    .ok_or_else(|| ToolError::InvalidArgs("missing id".to_string()))?;
                let task = self
                    .board
                    .release(id)
                    .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
                let content = format_task(&task);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("board release {}", task.id))
                        .with_preview(content),
                ))
            }
            other => Err(ToolError::InvalidArgs(format!(
                "unknown swarm_board action: {other}"
            ))),
        }
    }
}

pub struct SwarmQueueTool {
    queue: MergeQueue,
}

impl SwarmQueueTool {
    pub fn new() -> Self {
        Self {
            queue: MergeQueue::from_env(),
        }
    }

    pub fn with_queue(queue: MergeQueue) -> Self {
        Self { queue }
    }
}

impl Default for SwarmQueueTool {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait::async_trait]
impl Tool for SwarmQueueTool {
    fn name(&self) -> &str {
        "swarm_queue"
    }

    fn description(&self) -> &str {
        "FIFO merge queue for parallel agents: enqueue a finished branch, list the queue, read the next queued branch, or mark it merged, failed, or cancelled"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["enqueue", "list", "next", "complete", "fail", "cancel"],
                    "description": "Operation to perform"
                },
                "id": {"type": "string", "description": "Queue item id like Q-1"},
                "branch": {"type": "string", "description": "Branch to enqueue for merging"},
                "task_id": {"type": "string", "description": "Board task the branch finishes"},
                "owner": {"type": "string", "description": "Agent that produced the branch"},
                "error": {"type": "string", "description": "Failure reason for action=fail"}
            },
            "required": ["action"]
        })
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = text_field(&input, "action")
            .ok_or_else(|| ToolError::InvalidArgs("missing action".to_string()))?;
        match action {
            "enqueue" => {
                let branch = text_field(&input, "branch")
                    .ok_or_else(|| ToolError::InvalidArgs("missing branch".to_string()))?;
                let item = self
                    .queue
                    .enqueue(
                        branch,
                        text_field(&input, "task_id"),
                        text_field(&input, "owner"),
                    )
                    .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
                let content = format_item(&item);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("queue enqueue {}", item.id))
                        .with_preview(content),
                ))
            }
            "list" => {
                let items = self
                    .queue
                    .list()
                    .map_err(|err| ToolError::Io(err.to_string()))?;
                let content = format_queue(&items);
                let preview = format!("{} queue item(s)", items.len());
                Ok(ToolOutput::new(
                    content,
                    ToolDisplay::new(ToolKind::Other, "queue list").with_preview(preview),
                ))
            }
            "next" => {
                let item = self
                    .queue
                    .next()
                    .map_err(|err| ToolError::Io(err.to_string()))?;
                let content = match &item {
                    Some(item) => format_item(item),
                    None => "the merge queue is empty".to_string(),
                };
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, "queue next").with_preview(content),
                ))
            }
            "complete" => {
                let id = text_field(&input, "id")
                    .ok_or_else(|| ToolError::InvalidArgs("missing id".to_string()))?;
                let item = self
                    .queue
                    .complete(id)
                    .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
                let content = format_item(&item);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("queue complete {}", item.id))
                        .with_preview(content),
                ))
            }
            "fail" => {
                let id = text_field(&input, "id")
                    .ok_or_else(|| ToolError::InvalidArgs("missing id".to_string()))?;
                let error = text_field(&input, "error").unwrap_or("merge failed");
                let item = self
                    .queue
                    .fail(id, error)
                    .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
                let content = format_item(&item);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("queue fail {}", item.id))
                        .with_preview(content),
                ))
            }
            "cancel" => {
                let id = text_field(&input, "id")
                    .ok_or_else(|| ToolError::InvalidArgs("missing id".to_string()))?;
                let item = self
                    .queue
                    .cancel(id)
                    .map_err(|err| ToolError::InvalidArgs(err.to_string()))?;
                let content = format_item(&item);
                Ok(ToolOutput::new(
                    content.clone(),
                    ToolDisplay::new(ToolKind::Other, format!("queue cancel {}", item.id))
                        .with_preview(content),
                ))
            }
            other => Err(ToolError::InvalidArgs(format!(
                "unknown swarm_queue action: {other}"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tipple-swarm-tool-{label}-{}-{}",
            std::process::id(),
            tipple_swarm::now_ms()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[tokio::test]
    async fn board_tool_adds_claims_and_completes() {
        let root = temp_root("board");
        let tool = SwarmBoardTool::with_board(SwarmBoard::new(&root));
        let ctx = ToolContext::new(".");
        let added = tool
            .execute(json!({"action": "add", "title": "port parser"}), &ctx)
            .await
            .unwrap();
        assert!(
            added.content.contains("T-1 [open] port parser"),
            "{}",
            added.content
        );
        let claimed = tool
            .execute(
                json!({"action": "claim", "id": "T-1", "owner": "alice"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            claimed.content.contains("owner: alice"),
            "{}",
            claimed.content
        );
        let conflict = tool
            .execute(
                json!({"action": "claim", "id": "T-1", "owner": "bob"}),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(
            conflict.to_string().contains("already claimed"),
            "{conflict}"
        );
        let completed = tool
            .execute(
                json!({"action": "complete", "id": "T-1", "notes": "done"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            completed.content.contains("T-1 [done]"),
            "{}",
            completed.content
        );
        let listed = tool.execute(json!({"action": "list"}), &ctx).await.unwrap();
        assert!(listed.content.contains("T-1 [done]"), "{}", listed.content);
        let next = tool.execute(json!({"action": "next"}), &ctx).await.unwrap();
        assert!(
            next.content.contains("no open board tasks"),
            "{}",
            next.content
        );
        let missing = tool
            .execute(json!({"action": "get", "id": "T-9"}), &ctx)
            .await
            .unwrap_err();
        assert!(missing.to_string().contains("no board task"), "{missing}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn queue_tool_enqueues_and_transitions() {
        let root = temp_root("queue");
        let tool = SwarmQueueTool::with_queue(MergeQueue::new(&root));
        let ctx = ToolContext::new(".");
        let first = tool
            .execute(
                json!({"action": "enqueue", "branch": "agent/a", "task_id": "T-1"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            first.content.contains("Q-1 [queued] agent/a"),
            "{}",
            first.content
        );
        let second = tool
            .execute(json!({"action": "enqueue", "branch": "agent/b"}), &ctx)
            .await
            .unwrap();
        assert!(second.content.contains("Q-2"), "{}", second.content);
        let next = tool.execute(json!({"action": "next"}), &ctx).await.unwrap();
        assert!(next.content.contains("agent/a"), "{}", next.content);
        let completed = tool
            .execute(json!({"action": "complete", "id": "Q-1"}), &ctx)
            .await
            .unwrap();
        assert!(
            completed.content.contains("Q-1 [merged]"),
            "{}",
            completed.content
        );
        let failed = tool
            .execute(
                json!({"action": "fail", "id": "Q-2", "error": "conflict"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(
            failed.content.contains("Q-2 [failed]"),
            "{}",
            failed.content
        );
        assert!(
            failed.content.contains("error: conflict"),
            "{}",
            failed.content
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
