use std::fs;
use std::path::{Path, PathBuf};

use crate::mentions::fuzzy_score;

pub const RECENT_LIMIT: usize = 10;
pub const RECENT_FILE: &str = "workspaces.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceEntryKind {
    Current,
    Parent,
    Dir,
    Recent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceEntry {
    pub name: String,
    pub path: String,
    pub kind: WorkspaceEntryKind,
}

impl WorkspaceEntry {
    pub fn hint(&self) -> &'static str {
        match self.kind {
            WorkspaceEntryKind::Current => "current folder",
            WorkspaceEntryKind::Parent => "parent",
            WorkspaceEntryKind::Dir => "directory",
            WorkspaceEntryKind::Recent => "recent",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspacePicker {
    pub current: String,
    pub query: String,
    pub selected: usize,
    pub entries: Vec<WorkspaceEntry>,
    pub recents: Vec<String>,
}

pub fn is_path_query(query: &str) -> bool {
    let query = query.trim();
    query.starts_with('/')
        || query.starts_with('~')
        || query.starts_with("./")
        || query.starts_with("../")
}

pub fn expand_path(current: &str, query: &str) -> PathBuf {
    let query = query.trim();
    if let Some(rest) = query.strip_prefix('~') {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".to_string());
        let joined = Path::new(&home).join(rest.trim_start_matches('/'));
        return joined.canonicalize().unwrap_or(joined);
    }
    let path = PathBuf::from(query);
    let joined = if path.is_absolute() {
        path
    } else {
        Path::new(current).join(path)
    };
    joined.canonicalize().unwrap_or(joined)
}

fn dir_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.to_string())
}

pub fn list_entries(current: &Path) -> Vec<WorkspaceEntry> {
    let mut entries = Vec::new();
    let current_label = current.display().to_string();
    entries.push(WorkspaceEntry {
        name: ".".to_string(),
        path: current_label.clone(),
        kind: WorkspaceEntryKind::Current,
    });
    if let Some(parent) = current.parent() {
        entries.push(WorkspaceEntry {
            name: "..".to_string(),
            path: parent.display().to_string(),
            kind: WorkspaceEntryKind::Parent,
        });
    }
    let mut dirs: Vec<WorkspaceEntry> = Vec::new();
    if let Ok(items) = fs::read_dir(current) {
        for item in items.flatten() {
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = item.path();
            if path.is_dir() {
                dirs.push(WorkspaceEntry {
                    name,
                    path: path.display().to_string(),
                    kind: WorkspaceEntryKind::Dir,
                });
            }
        }
    }
    dirs.sort_by(|left, right| left.name.cmp(&right.name));
    entries.extend(dirs);
    entries
}

pub fn open_picker(current: &str, recents: Vec<String>) -> WorkspacePicker {
    WorkspacePicker {
        current: current.to_string(),
        query: String::new(),
        selected: 0,
        entries: list_entries(Path::new(current)),
        recents,
    }
}

pub fn refresh_entries(picker: &mut WorkspacePicker) {
    picker.entries = list_entries(Path::new(&picker.current));
}

impl WorkspacePicker {
    fn recent_entries(&self) -> Vec<WorkspaceEntry> {
        self.recents
            .iter()
            .filter(|path| Path::new(path).is_dir())
            .map(|path| WorkspaceEntry {
                name: dir_name(path),
                path: path.clone(),
                kind: WorkspaceEntryKind::Recent,
            })
            .collect()
    }

    pub fn visible_entries(&self) -> Vec<WorkspaceEntry> {
        let query = self.query.trim();
        if is_path_query(query) {
            return Vec::new();
        }
        let mut candidates: Vec<WorkspaceEntry> = self.entries.clone();
        for recent in self.recent_entries() {
            if !candidates.iter().any(|entry| entry.path == recent.path) {
                candidates.push(recent);
            }
        }
        if query.is_empty() {
            return candidates;
        }
        let mut scored: Vec<(i32, usize, WorkspaceEntry)> = candidates
            .into_iter()
            .enumerate()
            .filter_map(|(index, entry)| {
                let score = fuzzy_score(query, &entry.name)
                    .into_iter()
                    .chain(fuzzy_score(query, &entry.path))
                    .max()?;
                Some((score, index, entry))
            })
            .collect();
        scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
        scored.into_iter().map(|(_, _, entry)| entry).collect()
    }

    pub fn selected_index(&self) -> usize {
        let len = self.visible_entries().len();
        if len == 0 {
            0
        } else {
            self.selected.min(len - 1)
        }
    }

    pub fn selected_entry(&self) -> Option<WorkspaceEntry> {
        let entries = self.visible_entries();
        entries.get(self.selected_index()).cloned()
    }

    pub fn selected_path(&self) -> Option<String> {
        let query = self.query.trim();
        if is_path_query(query) {
            return Some(expand_path(&self.current, query).display().to_string());
        }
        self.selected_entry().map(|entry| entry.path)
    }
}

pub fn browse_into(picker: &mut WorkspacePicker, path: &str) -> bool {
    let target = Path::new(path);
    if !target.is_dir() {
        return false;
    }
    let resolved = target
        .canonicalize()
        .unwrap_or_else(|_| target.to_path_buf());
    picker.current = resolved.display().to_string();
    picker.query.clear();
    picker.selected = 0;
    refresh_entries(picker);
    true
}

pub fn go_parent(picker: &mut WorkspacePicker) -> bool {
    let parent = Path::new(&picker.current).parent().map(Path::to_path_buf);
    match parent {
        Some(parent) => browse_into(picker, &parent.display().to_string()),
        None => false,
    }
}

pub fn recent_file(state_dir: &Path) -> PathBuf {
    state_dir.join(RECENT_FILE)
}

pub fn load_recents_from(state_dir: &Path) -> Vec<String> {
    let contents = match fs::read_to_string(recent_file(state_dir)) {
        Ok(contents) => contents,
        Err(_) => return Vec::new(),
    };
    let value: serde_json::Value = match serde_json::from_str(&contents) {
        Ok(value) => value,
        Err(_) => return Vec::new(),
    };
    value
        .get("recent")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn save_recents_to(state_dir: &Path, recents: &[String]) -> std::io::Result<()> {
    fs::create_dir_all(state_dir)?;
    let body = serde_json::json!({ "recent": recents });
    fs::write(recent_file(state_dir), body.to_string())
}

pub fn push_recent(recents: &mut Vec<String>, path: &str) {
    recents.retain(|existing| existing != path);
    recents.insert(0, path.to_string());
    recents.truncate(RECENT_LIMIT);
}

pub fn remember_in(state_dir: &Path, path: &str) -> Vec<String> {
    let mut recents = load_recents_from(state_dir);
    push_recent(&mut recents, path);
    let _ = save_recents_to(state_dir, &recents);
    recents
}

pub fn load_recents() -> Vec<String> {
    load_recents_from(&tipple_config::paths().state_dir)
}

pub fn remember(path: &str) -> Vec<String> {
    remember_in(&tipple_config::paths().state_dir, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-workspaces-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn project(root: &Path) -> PathBuf {
        let dir = root.join("app");
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("docs")).unwrap();
        fs::create_dir_all(dir.join(".hidden")).unwrap();
        fs::write(dir.join("README.md"), "hi").unwrap();
        dir
    }

    #[test]
    fn picker_lists_current_parent_and_subdirectories() {
        let root = temp_dir("list");
        let dir = project(&root);
        let picker = open_picker(&dir.display().to_string(), Vec::new());
        let names: Vec<String> = picker
            .entries
            .iter()
            .map(|entry| entry.name.clone())
            .collect();
        assert_eq!(names[0], ".");
        assert_eq!(names[1], "..");
        assert!(names.contains(&"docs".to_string()));
        assert!(names.contains(&"src".to_string()));
        assert!(!names
            .iter()
            .any(|name| name.starts_with('.') && name != "." && name != ".."));
        assert!(!names.contains(&"README.md".to_string()));
        assert_eq!(
            picker.selected_entry().map(|entry| entry.kind),
            Some(WorkspaceEntryKind::Current)
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn picker_fuzzy_filters_entries_and_recent_projects() {
        let root = temp_dir("fuzzy");
        let dir = project(&root);
        let other = root.join("other-project");
        fs::create_dir_all(&other).unwrap();
        let picker = open_picker(
            &dir.display().to_string(),
            vec![other.display().to_string()],
        );
        let mut picker = picker;
        picker.query = "othr".to_string();
        let visible = picker.visible_entries();
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].kind, WorkspaceEntryKind::Recent);
        assert_eq!(visible[0].name, "other-project");
        picker.query = "src".to_string();
        let visible = picker.visible_entries();
        assert_eq!(visible[0].path, dir.join("src").display().to_string());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn picker_browse_navigation_and_typed_paths() {
        let root = temp_dir("browse");
        let dir = project(&root);
        let mut picker = open_picker(&dir.display().to_string(), Vec::new());
        assert!(browse_into(
            &mut picker,
            &dir.join("src").display().to_string()
        ));
        assert_eq!(
            picker.current,
            dir.join("src")
                .canonicalize()
                .unwrap()
                .display()
                .to_string()
        );
        assert!(go_parent(&mut picker));
        assert_eq!(
            picker.current,
            dir.canonicalize().unwrap().display().to_string()
        );
        picker.query = dir.join("docs").display().to_string();
        assert!(is_path_query(&picker.query));
        assert_eq!(
            picker.selected_path(),
            Some(
                dir.join("docs")
                    .canonicalize()
                    .unwrap()
                    .display()
                    .to_string()
            )
        );
        assert!(picker.visible_entries().is_empty());
        picker.query = "s".to_string();
        assert_eq!(
            picker.selected_path(),
            Some(dir.join("src").display().to_string())
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn recents_persist_dedupe_and_cap_in_state_dir() {
        let root = temp_dir("recents");
        let state = root.join("state");
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        assert!(load_recents_from(&state).is_empty());
        remember_in(&state, &a.display().to_string());
        remember_in(&state, &b.display().to_string());
        remember_in(&state, &a.display().to_string());
        let recents = load_recents_from(&state);
        assert_eq!(recents.len(), 2);
        assert_eq!(recents[0], a.display().to_string());
        assert_eq!(recents[1], b.display().to_string());
        for index in 0..20 {
            remember_in(&state, &format!("/tmp/ws-{index}"));
        }
        let recents = load_recents_from(&state);
        assert_eq!(recents.len(), RECENT_LIMIT);
        assert_eq!(recents[0], "/tmp/ws-19");
        let raw = fs::read_to_string(recent_file(&state)).unwrap();
        assert!(raw.contains("recent"));
        let _ = fs::remove_dir_all(&root);
    }
}
