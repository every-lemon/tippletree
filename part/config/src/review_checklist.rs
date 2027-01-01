use std::fs;
use std::path::{Path, PathBuf};

pub const REVIEW_CHECKLIST_PATH: &str = ".tipple/review.md";
const MAX_ITEMS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChecklistItem {
    pub id: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewChecklist {
    pub path: PathBuf,
    pub items: Vec<ChecklistItem>,
}

fn strip_marker(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let without_bullet = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
        .or_else(|| trimmed.strip_prefix("+ "))
        .or_else(|| {
            let rest = trimmed.split_once(". ")?;
            rest.0
                .chars()
                .all(|ch| ch.is_ascii_digit())
                .then_some(rest.1)
        })?;
    let text = without_bullet.trim();
    let unchecked = text
        .strip_prefix("[ ]")
        .or_else(|| text.strip_prefix("[x]"))
        .or_else(|| text.strip_prefix("[X]"));
    Some(unchecked.unwrap_or(text).trim())
}

pub fn parse_checklist(markdown: &str) -> Vec<ChecklistItem> {
    let mut items = Vec::new();
    let mut in_code = false;
    for line in markdown.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code || trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" {
            continue;
        }
        let Some(text) = strip_marker(line) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        items.push(ChecklistItem {
            id: format!("R{}", items.len() + 1),
            text: text.to_string(),
        });
        if items.len() >= MAX_ITEMS {
            break;
        }
    }
    items
}

pub fn load_review_checklist(cwd: &Path) -> Option<ReviewChecklist> {
    let path = cwd.join(REVIEW_CHECKLIST_PATH);
    let text = fs::read_to_string(&path).ok()?;
    Some(ReviewChecklist {
        path,
        items: parse_checklist(&text),
    })
}

pub fn prompt_section(checklist: &ReviewChecklist) -> String {
    if checklist.items.is_empty() {
        return String::new();
    }
    let mut text = format!(
        "Repository review checklist ({}). Every item must be satisfied before the work is complete:\n",
        REVIEW_CHECKLIST_PATH
    );
    for item in &checklist.items {
        text.push_str(&format!("- [{}] {}\n", item.id, item.text));
    }
    text.trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bullets_checkboxes_and_numbers() {
        let markdown = "# Review checklist\n\n- [ ] No unwrap in production code\n- [x] Tests added\n* Keep PRs small\n1. Changelog updated\n\n```\n- not an item\n```\n---\n";
        let items = parse_checklist(markdown);
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].id, "R1");
        assert_eq!(items[0].text, "No unwrap in production code");
        assert_eq!(items[1].text, "Tests added");
        assert_eq!(items[2].text, "Keep PRs small");
        assert_eq!(items[3].text, "Changelog updated");
    }

    #[test]
    fn loads_checklist_from_workspace() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-checklist-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join(".tipple")).unwrap();
        assert!(load_review_checklist(&dir).is_none());
        fs::write(
            dir.join(REVIEW_CHECKLIST_PATH),
            "- [ ] Public functions documented\n- [ ] No new warnings\n",
        )
        .unwrap();
        let checklist = load_review_checklist(&dir).unwrap();
        assert_eq!(checklist.items.len(), 2);
        let section = prompt_section(&checklist);
        assert!(section.contains("Repository review checklist (.tipple/review.md)"));
        assert!(section.contains("- [R1] Public functions documented"));
        assert!(section.contains("- [R2] No new warnings"));
        let _ = fs::remove_dir_all(&dir);
    }
}
