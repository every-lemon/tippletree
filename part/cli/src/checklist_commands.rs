use std::path::PathBuf;

use tipple_config::review_checklist;

use crate::{ChecklistArgs, Output};

pub fn checklist_command(args: ChecklistArgs) -> Output {
    let cwd = match &args.path {
        Some(path) => {
            let path = PathBuf::from(path);
            if !path.is_dir() {
                return Output::error(format!(
                    "tipple: checklist: not a directory: {}",
                    path.display()
                ));
            }
            path
        }
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let Some(checklist) = review_checklist::load_review_checklist(&cwd) else {
        return Output::error(format!(
            "tipple: no review checklist at {}/{}",
            cwd.display(),
            review_checklist::REVIEW_CHECKLIST_PATH
        ));
    };
    if args.json {
        let items = checklist
            .items
            .iter()
            .map(|item| serde_json::json!({"id": item.id, "text": item.text}))
            .collect::<Vec<_>>();
        let value = serde_json::json!({
            "path": checklist.path.display().to_string(),
            "items": items,
        });
        return Output::ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
        ));
    }
    if checklist.items.is_empty() {
        return Output::ok(format!(
            "review checklist is empty: {}\n",
            checklist.path.display()
        ));
    }
    let mut text = format!(
        "review checklist ({} items) from {}:\n",
        checklist.items.len(),
        checklist.path.display()
    );
    for item in &checklist.items {
        text.push_str(&format!("- [{}] {}\n", item.id, item.text));
    }
    Output::ok(text)
}
