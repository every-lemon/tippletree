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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-checklist-cli-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(path: Option<String>, json: bool) -> ChecklistArgs {
        ChecklistArgs { path, json }
    }

    #[test]
    fn rejects_a_path_that_is_not_a_directory() {
        let dir = temp_dir("file");
        let file = dir.join("plain.txt");
        std::fs::write(&file, "not a directory").unwrap();
        let output = checklist_command(args(Some(file.display().to_string()), false));
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("not a directory"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_a_missing_checklist() {
        let dir = temp_dir("missing");
        let output = checklist_command(args(Some(dir.display().to_string()), false));
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("no review checklist at"));
        assert!(output
            .stderr
            .contains(review_checklist::REVIEW_CHECKLIST_PATH));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_checklist_items_as_text() {
        let dir = temp_dir("text");
        let path = dir.join(review_checklist::REVIEW_CHECKLIST_PATH);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            "- [ ] Public functions documented\n- [ ] No new warnings\n",
        )
        .unwrap();
        let output = checklist_command(args(Some(dir.display().to_string()), false));
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("review checklist (2 items) from"));
        assert!(output.stdout.contains("- [R1] Public functions documented"));
        assert!(output.stdout.contains("- [R2] No new warnings"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn renders_checklist_as_json() {
        let dir = temp_dir("json");
        let path = dir.join(review_checklist::REVIEW_CHECKLIST_PATH);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "- [ ] Public functions documented\n").unwrap();
        let output = checklist_command(args(Some(dir.display().to_string()), true));
        assert_eq!(output.code, 0);
        let value: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        assert_eq!(value["path"], path.display().to_string());
        assert_eq!(value["items"][0]["id"], "R1");
        assert_eq!(value["items"][0]["text"], "Public functions documented");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reports_an_empty_checklist() {
        let dir = temp_dir("empty");
        let path = dir.join(review_checklist::REVIEW_CHECKLIST_PATH);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "\n").unwrap();
        let output = checklist_command(args(Some(dir.display().to_string()), false));
        assert_eq!(output.code, 0);
        assert!(output.stdout.contains("review checklist is empty:"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
