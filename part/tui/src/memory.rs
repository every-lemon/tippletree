use std::path::Path;

use tipple_config::{MemoryEntry, MemoryScope, MemoryStore};

pub fn store(cwd: &str) -> MemoryStore {
    MemoryStore::from_project_root(Path::new(cwd))
}

pub fn load_entries(cwd: &str) -> Vec<MemoryEntry> {
    store(cwd).list().unwrap_or_default()
}

pub fn add_entry(cwd: &str, scope: MemoryScope, text: &str) -> Result<MemoryEntry, String> {
    store(cwd).add(scope, text).map_err(|err| err.to_string())
}

pub fn remove_entry(cwd: &str, entry: &MemoryEntry) -> Result<usize, String> {
    store(cwd)
        .remove(Some(entry.scope), &entry.text)
        .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_memory_round_trips_through_the_store() {
        let dir = std::env::temp_dir().join(format!("tipple-tui-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cwd = dir.display().to_string();
        assert!(load_entries(&cwd)
            .iter()
            .all(|entry| entry.scope != MemoryScope::Project));
        let entry = add_entry(&cwd, MemoryScope::Project, "Prefer small diffs").unwrap();
        assert_eq!(entry.scope, MemoryScope::Project);
        let again = add_entry(&cwd, MemoryScope::Project, "Prefer small diffs").unwrap();
        assert_eq!(again.text, "Prefer small diffs");
        let project: Vec<MemoryEntry> = load_entries(&cwd)
            .into_iter()
            .filter(|entry| entry.scope == MemoryScope::Project)
            .collect();
        assert_eq!(project.len(), 1);
        assert_eq!(project[0].text, "Prefer small diffs");
        let removed = remove_entry(&cwd, &project[0]).unwrap();
        assert_eq!(removed, 1);
        assert!(load_entries(&cwd)
            .iter()
            .all(|entry| entry.scope != MemoryScope::Project));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
