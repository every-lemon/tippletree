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
