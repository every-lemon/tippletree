use tipple_session::SessionStore;
use tipple_tools::{
    blocked_by, dependency_order, format_plan, ready_items, validate_dependencies, TodoItem,
    TodoStatus,
};

use crate::{Output, TodoArgs};

fn session_todos(items: &[tipple_session::SessionTodo]) -> Vec<TodoItem> {
    items
        .iter()
        .map(|todo| TodoItem {
            id: todo.id.clone(),
            content: todo.content.clone(),
            status: TodoStatus::parse(&todo.status).unwrap_or(TodoStatus::Pending),
            depends_on: todo.depends_on.clone(),
        })
        .collect()
}

fn todo_report(session: &str, items: &[TodoItem], json: bool) -> Output {
    if items.is_empty() {
        return Output::ok(format!("no todos in session {session}\n"));
    }
    if let Err(err) = validate_dependencies(items) {
        return Output::error(format!("tipple: todo: {session}: {err}"));
    }
    if json {
        let rows: Vec<serde_json::Value> = items
            .iter()
            .map(|item| {
                let blocked: Vec<&str> = blocked_by(item, items)
                    .iter()
                    .map(|dep| dep.id.as_str())
                    .collect();
                serde_json::json!({
                    "id": item.id,
                    "content": item.content,
                    "status": item.status.as_str(),
                    "blocked_by": blocked,
                })
            })
            .collect();
        let ready: Vec<&str> = ready_items(items)
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        let value = serde_json::json!({
            "session": session,
            "order": dependency_order(items).unwrap_or_default(),
            "ready": ready,
            "items": rows,
        });
        return Output::ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
        ));
    }
    Output::ok(format!("session {session}\n{}\n", format_plan(items)))
}

pub fn todo_command(args: TodoArgs) -> Output {
    let store = SessionStore::default_store();
    let session = match &args.session {
        Some(id) => id.clone(),
        None => {
            let sessions = match store.list() {
                Ok(sessions) => sessions,
                Err(err) => return Output::error(format!("tipple: todo: {err}")),
            };
            match sessions
                .into_iter()
                .max_by_key(|summary| summary.updated_at)
            {
                Some(summary) => summary.id,
                None => return Output::error("tipple: todo: no saved sessions".to_string()),
            }
        }
    };
    let state = match store.load(&session) {
        Ok(state) => state,
        Err(err) => return Output::error(format!("tipple: todo: {err}")),
    };
    todo_report(&session, &session_todos(&state.todos), args.json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn todo(id: &str, status: &str, blocked_by: &[&str]) -> tipple_session::SessionTodo {
        tipple_session::SessionTodo {
            id: id.to_string(),
            content: format!("task {id}"),
            status: status.to_string(),
            depends_on: blocked_by.iter().map(|value| value.to_string()).collect(),
        }
    }

    #[test]
    fn prints_ready_set_and_blocked_edges() {
        let todos = session_todos(&[
            todo("tests", "pending", &["impl"]),
            todo("impl", "pending", &[]),
        ]);
        let output = todo_report("s1", &todos, false);
        let text = output.stdout;
        assert!(text.contains("impl [pending] task impl"), "{text}");
        assert!(
            text.contains("tests [pending] task tests (depends on: impl)"),
            "{text}"
        );
        assert!(text.contains("Ready: impl"), "{text}");
        assert!(text.contains("Blocked: tests (waiting on impl)"), "{text}");
    }

    #[test]
    fn json_lists_order_ready_and_blocked_by() {
        let todos = session_todos(&[
            todo("tests", "pending", &["impl"]),
            todo("impl", "completed", &[]),
        ]);
        let output = todo_report("s1", &todos, true);
        let value: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        assert_eq!(value["session"], "s1");
        assert_eq!(value["order"], serde_json::json!(["impl", "tests"]));
        assert_eq!(value["ready"], serde_json::json!(["tests"]));
        assert_eq!(value["items"][0]["id"], "tests");
        assert_eq!(value["items"][0]["blocked_by"], serde_json::json!([]));
    }

    #[test]
    fn rejects_a_cycle() {
        let todos = session_todos(&[todo("a", "pending", &["b"]), todo("b", "pending", &["a"])]);
        let output = todo_report("s1", &todos, false);
        assert!(
            output.stderr.contains("dependency cycle"),
            "{}",
            output.stderr
        );
    }
}
