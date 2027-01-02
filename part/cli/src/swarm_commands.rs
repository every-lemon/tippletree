use std::path::Path;
use std::process::Command;

use serde_json::json;
use tipple_swarm::{BoardTask, MergeQueue, QueueItem, SwarmBoard, TaskStatus};

use crate::{Output, SwarmAction, SwarmArgs};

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

fn task_json(task: &BoardTask) -> serde_json::Value {
    json!({
        "id": task.id,
        "title": task.title,
        "description": task.description,
        "status": task.status.label(),
        "owner": task.owner,
        "branch": task.branch,
        "notes": task.notes,
        "created_at_ms": task.created_at_ms,
        "updated_at_ms": task.updated_at_ms,
    })
}

fn item_json(item: &QueueItem) -> serde_json::Value {
    json!({
        "id": item.id,
        "branch": item.branch,
        "task_id": item.task_id,
        "owner": item.owner,
        "status": item.status.label(),
        "error": item.error,
        "enqueued_at_ms": item.enqueued_at_ms,
        "updated_at_ms": item.updated_at_ms,
    })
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

fn board_output(board: &SwarmBoard, as_json: bool) -> Output {
    match board.list() {
        Ok(tasks) => {
            if as_json {
                let payload = json!({
                    "tasks": tasks.iter().map(task_json).collect::<Vec<_>>()
                });
                return Output::ok(format!("{payload}\n"));
            }
            if tasks.is_empty() {
                return Output::ok("the swarm board is empty\n".to_string());
            }
            let mut out = String::new();
            for task in &tasks {
                out.push_str(&format_task(task));
                out.push('\n');
            }
            Output::ok(out)
        }
        Err(err) => Output::error(format!("tipple swarm: {err}")),
    }
}

fn queue_output(queue: &MergeQueue, as_json: bool) -> Output {
    match queue.list() {
        Ok(items) => {
            if as_json {
                let payload = json!({
                    "items": items.iter().map(item_json).collect::<Vec<_>>()
                });
                return Output::ok(format!("{payload}\n"));
            }
            if items.is_empty() {
                return Output::ok("the merge queue is empty\n".to_string());
            }
            let mut out = String::new();
            for item in &items {
                out.push_str(&format_item(item));
                out.push('\n');
            }
            Output::ok(out)
        }
        Err(err) => Output::error(format!("tipple swarm: {err}")),
    }
}

fn git(directory: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(directory)
        .output()
        .map_err(|err| format!("git {}: {err}", args.join(" ")))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if output.status.success() {
        Ok(if stdout.trim().is_empty() {
            stderr
        } else {
            stdout
        })
    } else {
        let detail = stderr.trim();
        Err(if detail.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            detail.lines().take(4).collect::<Vec<_>>().join("; ")
        })
    }
}

fn merge_queue(directory: &Path, queue: &MergeQueue, board: &SwarmBoard, once: bool) -> Output {
    let mut out = String::new();
    loop {
        let item = match queue.next() {
            Ok(Some(item)) => item,
            Ok(None) => {
                if out.is_empty() {
                    out.push_str("merge queue is empty");
                }
                break;
            }
            Err(err) => return Output::error(format!("tipple swarm: {err}")),
        };
        match git(directory, &["merge", "--no-ff", "--no-edit", &item.branch]) {
            Ok(_) => match queue.complete(&item.id) {
                Ok(done) => {
                    out.push_str(&format!("{} merged\n", format_item(&done)));
                    if let Some(task_id) = &item.task_id {
                        let notes = format!("merged {}", item.branch);
                        match board.complete(task_id, Some(&notes)) {
                            Ok(task) => out.push_str(&format!("{} done\n", format_task(&task))),
                            Err(err) => out.push_str(&format!(
                                "warning: could not close board task {task_id}: {err}\n"
                            )),
                        }
                    }
                }
                Err(err) => return Output::error(format!("tipple swarm: {err}")),
            },
            Err(error) => {
                let _ = git(directory, &["merge", "--abort"]);
                let failed = queue.fail(&item.id, &error);
                match failed {
                    Ok(failed) => {
                        out.push_str(&format!("{}\n", format_item(&failed)));
                        return Output {
                            stdout: out,
                            stderr: format!("tipple swarm: merge failed for {}\n", item.branch),
                            code: 1,
                        };
                    }
                    Err(err) => return Output::error(format!("tipple swarm: {err}")),
                }
            }
        }
        if once {
            break;
        }
    }
    Output::ok(format!("{out}\n"))
}

pub fn swarm_command(args: SwarmArgs, directory: Option<&Path>) -> Output {
    let board = SwarmBoard::from_env();
    let queue = MergeQueue::from_env();
    let cwd = directory
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| Path::new(".").to_path_buf());
    match args.action.unwrap_or(SwarmAction::Board { json: false }) {
        SwarmAction::Board { json } => board_output(&board, json),
        SwarmAction::Add {
            title,
            description,
            owner,
            branch,
        } => match board.add(&title, &description, owner.as_deref(), branch.as_deref()) {
            Ok(task) => Output::ok(format!("{}\n", format_task(&task))),
            Err(err) => Output::error(format!("tipple swarm: {err}")),
        },
        SwarmAction::Claim { id, owner, force } => match board.claim(&id, &owner, force) {
            Ok(task) => Output::ok(format!("{}\n", format_task(&task))),
            Err(err) => Output::error(format!("tipple swarm: {err}")),
        },
        SwarmAction::Done { id, notes } => match board.complete(&id, notes.as_deref()) {
            Ok(task) => Output::ok(format!("{}\n", format_task(&task))),
            Err(err) => Output::error(format!("tipple swarm: {err}")),
        },
        SwarmAction::Release { id } => match board.release(&id) {
            Ok(task) => Output::ok(format!("{}\n", format_task(&task))),
            Err(err) => Output::error(format!("tipple swarm: {err}")),
        },
        SwarmAction::Next => match board.next_open() {
            Ok(Some(task)) => Output::ok(format!("{}\n", format_task(&task))),
            Ok(None) => match board.list() {
                Ok(tasks) if tasks.iter().all(|task| task.status == TaskStatus::Done) => {
                    Output::ok("no open board tasks\n".to_string())
                }
                Ok(_) => Output::ok("no open board tasks\n".to_string()),
                Err(err) => Output::error(format!("tipple swarm: {err}")),
            },
            Err(err) => Output::error(format!("tipple swarm: {err}")),
        },
        SwarmAction::Queue { json } => queue_output(&queue, json),
        SwarmAction::Push {
            branch,
            task,
            owner,
        } => match queue.enqueue(&branch, task.as_deref(), owner.as_deref()) {
            Ok(item) => Output::ok(format!("{}\n", format_item(&item))),
            Err(err) => Output::error(format!("tipple swarm: {err}")),
        },
        SwarmAction::Merge { once } => merge_queue(&cwd, &queue, &board, once),
        SwarmAction::Cancel { id } => match queue.cancel(&id) {
            Ok(item) => Output::ok(format!("{}\n", format_item(&item))),
            Err(err) => Output::error(format!("tipple swarm: {err}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tipple_swarm::QueueStatus;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-swarm-commands-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_task() -> BoardTask {
        BoardTask {
            id: "task-1".to_string(),
            title: "wire the board".to_string(),
            description: "connect add and list".to_string(),
            status: TaskStatus::Claimed,
            owner: Some("agent-3".to_string()),
            branch: Some("swarm/board".to_string()),
            notes: "halfway".to_string(),
            created_at_ms: 10,
            updated_at_ms: 20,
        }
    }

    fn sample_item() -> QueueItem {
        QueueItem {
            id: "item-1".to_string(),
            branch: "swarm/board".to_string(),
            task_id: Some("task-1".to_string()),
            owner: Some("agent-3".to_string()),
            status: QueueStatus::Failed,
            error: Some("merge conflict".to_string()),
            enqueued_at_ms: 10,
            updated_at_ms: 20,
        }
    }

    #[test]
    fn format_task_prints_every_present_field() {
        let text = format_task(&sample_task());
        assert_eq!(
            text,
            "task-1 [claimed] wire the board — owner: agent-3 — branch: swarm/board\n  connect add and list\n  notes: halfway"
        );
    }

    #[test]
    fn format_task_omits_absent_optional_fields() {
        let mut task = sample_task();
        task.owner = None;
        task.branch = None;
        task.description = String::new();
        task.notes = String::new();
        assert_eq!(format_task(&task), "task-1 [claimed] wire the board");
    }

    #[test]
    fn task_json_and_item_json_carry_status_labels_and_timestamps() {
        let task = task_json(&sample_task());
        assert_eq!(task["id"], "task-1");
        assert_eq!(task["status"], "claimed");
        assert_eq!(task["owner"], "agent-3");
        assert_eq!(task["branch"], "swarm/board");
        assert_eq!(task["created_at_ms"], 10);
        assert_eq!(task["updated_at_ms"], 20);

        let item = item_json(&sample_item());
        assert_eq!(item["status"], "failed");
        assert_eq!(item["task_id"], "task-1");
        assert_eq!(item["error"], "merge conflict");
        assert_eq!(item["enqueued_at_ms"], 10);
    }

    #[test]
    fn format_item_appends_task_owner_and_error() {
        let text = format_item(&sample_item());
        assert_eq!(
            text,
            "item-1 [failed] swarm/board — task: task-1 — owner: agent-3\n  error: merge conflict"
        );
        let mut item = sample_item();
        item.task_id = None;
        item.owner = None;
        item.error = None;
        assert_eq!(format_item(&item), "item-1 [failed] swarm/board");
    }

    #[test]
    fn board_output_reports_empty_text_and_json() {
        let dir = temp_dir("board");
        let board = SwarmBoard::new(dir.clone());
        let text = board_output(&board, false);
        assert_eq!(text.stdout, "the swarm board is empty\n");
        assert_eq!(text.code, 0);
        let json_out = board_output(&board, true);
        let payload: serde_json::Value = serde_json::from_str(&json_out.stdout).unwrap();
        assert_eq!(payload["tasks"].as_array().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn queue_output_reports_empty_text_and_json() {
        let dir = temp_dir("queue");
        let queue = MergeQueue::new(dir.clone());
        let text = queue_output(&queue, false);
        assert_eq!(text.stdout, "the merge queue is empty\n");
        let enqueued = queue
            .enqueue("swarm/board", Some("task-1"), Some("agent-3"))
            .unwrap();
        let listing = queue_output(&queue, false);
        assert!(listing
            .stdout
            .contains(&format!("{} [queued] swarm/board", enqueued.id)));
        assert!(listing.stdout.contains("— task: task-1"));
        let json_out = queue_output(&queue, true);
        let payload: serde_json::Value = serde_json::from_str(&json_out.stdout).unwrap();
        assert_eq!(payload["items"][0]["branch"], "swarm/board");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn merge_queue_reports_empty_queue_and_single_pass() {
        let dir = temp_dir("merge-empty");
        let board = SwarmBoard::new(dir.clone());
        let queue = MergeQueue::new(dir.clone());
        let output = merge_queue(&dir, &queue, &board, true);
        assert_eq!(output.stdout, "merge queue is empty\n");
        assert_eq!(output.code, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_swarm::QueueStatus;

    fn task(id: &str, status: TaskStatus) -> BoardTask {
        BoardTask {
            id: id.to_string(),
            title: "Add merge queue".to_string(),
            description: String::new(),
            status,
            owner: None,
            branch: None,
            notes: String::new(),
            created_at_ms: 10,
            updated_at_ms: 20,
        }
    }

    fn item(id: &str, status: QueueStatus) -> QueueItem {
        QueueItem {
            id: id.to_string(),
            branch: "feature/queue".to_string(),
            task_id: None,
            owner: None,
            status,
            error: None,
            enqueued_at_ms: 100,
            updated_at_ms: 200,
        }
    }

    #[test]
    fn format_task_renders_optional_fields() {
        let mut rich = task("T-1", TaskStatus::Claimed);
        rich.description = "Port the queue".to_string();
        rich.owner = Some("agent-1".to_string());
        rich.branch = Some("feature/queue".to_string());
        rich.notes = "waiting on CI".to_string();
        let text = format_task(&rich);
        assert_eq!(
            text,
            "T-1 [claimed] Add merge queue — owner: agent-1 — branch: feature/queue\n  Port the queue\n  notes: waiting on CI"
        );
        let plain = format_task(&task("T-2", TaskStatus::Open));
        assert_eq!(plain, "T-2 [open] Add merge queue");
    }

    #[test]
    fn task_json_contains_all_board_fields() {
        let mut value = task("T-3", TaskStatus::Blocked);
        value.owner = Some("agent-2".to_string());
        let json = task_json(&value);
        assert_eq!(json["id"], "T-3");
        assert_eq!(json["status"], "blocked");
        assert_eq!(json["owner"], "agent-2");
        assert_eq!(json["branch"], serde_json::Value::Null);
        assert_eq!(json["created_at_ms"], 10);
        assert_eq!(json["updated_at_ms"], 20);
    }

    #[test]
    fn format_item_renders_optional_fields() {
        let mut rich = item("Q-1", QueueStatus::Failed);
        rich.task_id = Some("T-1".to_string());
        rich.owner = Some("agent-1".to_string());
        rich.error = Some("merge conflict".to_string());
        let text = format_item(&rich);
        assert_eq!(
            text,
            "Q-1 [failed] feature/queue — task: T-1 — owner: agent-1\n  error: merge conflict"
        );
        let plain = format_item(&item("Q-2", QueueStatus::Queued));
        assert_eq!(plain, "Q-2 [queued] feature/queue");
    }

    #[test]
    fn item_json_contains_all_queue_fields() {
        let mut value = item("Q-3", QueueStatus::Merged);
        value.task_id = Some("T-9".to_string());
        value.error = Some("stale".to_string());
        let json = item_json(&value);
        assert_eq!(json["id"], "Q-3");
        assert_eq!(json["branch"], "feature/queue");
        assert_eq!(json["status"], "merged");
        assert_eq!(json["task_id"], "T-9");
        assert_eq!(json["error"], "stale");
        assert_eq!(json["enqueued_at_ms"], 100);
        assert_eq!(json["updated_at_ms"], 200);
    }
}
