use std::fmt;
use std::fs;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub const MAX_MEMORY_ENTRIES: usize = 256;
pub const MAX_MEMORY_ENTRY_CHARS: usize = 500;
pub const PROMPT_MAX_ENTRIES: usize = 50;
pub const PROMPT_MAX_BYTES: usize = 4000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum MemoryScope {
    Global,
    Project,
}

impl MemoryScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Project => "project",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "global" | "user" => Some(Self::Global),
            "project" | "repo" | "local" => Some(Self::Project),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryEntry {
    pub scope: MemoryScope,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryPaths {
    pub global: PathBuf,
    pub project: PathBuf,
}

impl MemoryPaths {
    pub fn resolve(project_root: &Path) -> Self {
        Self {
            global: crate::paths().config_dir.join("memory.md"),
            project: project_root.join(".tippletree").join("memory.md"),
        }
    }

    pub fn with_global(mut self, global: impl Into<PathBuf>) -> Self {
        self.global = global.into();
        self
    }
}

#[derive(Debug)]
pub enum MemoryError {
    Io(String),
    Invalid(String),
    Full(usize),
}

impl fmt::Display for MemoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(f, "memory io error: {message}"),
            Self::Invalid(message) => write!(f, "invalid memory entry: {message}"),
            Self::Full(limit) => write!(f, "memory store is full (max {limit} entries)"),
        }
    }
}

impl std::error::Error for MemoryError {}

#[derive(Debug, Clone)]
pub struct MemoryStore {
    paths: MemoryPaths,
}

pub type MemoryResolver = MemoryStore;

impl MemoryStore {
    pub fn new(paths: MemoryPaths) -> Self {
        Self { paths }
    }

    pub fn from_project_root(project_root: impl AsRef<Path>) -> Self {
        Self::new(MemoryPaths::resolve(project_root.as_ref()))
    }

    pub fn paths(&self) -> &MemoryPaths {
        &self.paths
    }

    pub fn path_for(&self, scope: MemoryScope) -> &Path {
        match scope {
            MemoryScope::Global => &self.paths.global,
            MemoryScope::Project => &self.paths.project,
        }
    }

    pub fn list(&self) -> Result<Vec<MemoryEntry>, MemoryError> {
        let mut entries = self.read_scope(MemoryScope::Global)?;
        entries.extend(self.read_scope(MemoryScope::Project)?);
        Ok(entries)
    }

    pub fn list_scope(&self, scope: MemoryScope) -> Result<Vec<MemoryEntry>, MemoryError> {
        self.read_scope(scope)
    }

    pub fn add(&self, scope: MemoryScope, text: &str) -> Result<MemoryEntry, MemoryError> {
        let normalized = normalize_entry(text);
        if normalized.is_empty() {
            return Err(MemoryError::Invalid("entry is empty".to_string()));
        }
        if normalized.chars().count() > MAX_MEMORY_ENTRY_CHARS {
            return Err(MemoryError::Invalid(format!(
                "entry exceeds {MAX_MEMORY_ENTRY_CHARS} characters"
            )));
        }
        let _lock = ScopeLock::acquire(self.path_for(scope))?;
        let mut entries = self.read_scope(scope)?;
        if let Some(existing) = entries.iter().find(|entry| entry.text == normalized) {
            return Ok(existing.clone());
        }
        if entries.len() >= MAX_MEMORY_ENTRIES {
            return Err(MemoryError::Full(MAX_MEMORY_ENTRIES));
        }
        entries.push(MemoryEntry {
            scope,
            text: normalized.clone(),
        });
        self.write_scope(scope, &entries)?;
        Ok(MemoryEntry {
            scope,
            text: normalized,
        })
    }

    pub fn add_many(
        &self,
        scope: MemoryScope,
        texts: &[String],
    ) -> Result<Vec<Result<MemoryEntry, MemoryError>>, MemoryError> {
        let _lock = ScopeLock::acquire(self.path_for(scope))?;
        let mut entries = self.read_scope(scope)?;
        let mut results = Vec::with_capacity(texts.len());
        let mut changed = false;
        for text in texts {
            let normalized = normalize_entry(text);
            if normalized.is_empty() {
                results.push(Err(MemoryError::Invalid("entry is empty".to_string())));
                continue;
            }
            if normalized.chars().count() > MAX_MEMORY_ENTRY_CHARS {
                results.push(Err(MemoryError::Invalid(format!(
                    "entry exceeds {MAX_MEMORY_ENTRY_CHARS} characters"
                ))));
                continue;
            }
            if let Some(existing) = entries.iter().find(|entry| entry.text == normalized) {
                results.push(Ok(existing.clone()));
                continue;
            }
            if entries.len() >= MAX_MEMORY_ENTRIES {
                results.push(Err(MemoryError::Full(MAX_MEMORY_ENTRIES)));
                continue;
            }
            entries.push(MemoryEntry {
                scope,
                text: normalized.clone(),
            });
            changed = true;
            results.push(Ok(MemoryEntry {
                scope,
                text: normalized,
            }));
        }
        if changed {
            self.write_scope(scope, &entries)?;
        }
        Ok(results)
    }

    pub fn remove(&self, scope: Option<MemoryScope>, text: &str) -> Result<usize, MemoryError> {
        let normalized = normalize_entry(text);
        if normalized.is_empty() {
            return Err(MemoryError::Invalid("entry is empty".to_string()));
        }
        let scopes: Vec<MemoryScope> = match scope {
            Some(scope) => vec![scope],
            None => vec![MemoryScope::Global, MemoryScope::Project],
        };
        let mut removed = 0;
        for scope in scopes {
            let _lock = ScopeLock::acquire(self.path_for(scope))?;
            let mut entries = self.read_scope(scope)?;
            let before = entries.len();
            entries.retain(|entry| entry.text != normalized);
            if entries.len() != before {
                removed += before - entries.len();
                self.write_scope(scope, &entries)?;
            }
        }
        Ok(removed)
    }

    pub fn prompt(&self, max_entries: usize, max_bytes: usize) -> Result<String, MemoryError> {
        let all = self.list()?;
        prompt_from_entries(&all, max_entries, max_bytes)
    }

    pub fn prompt_default(&self) -> Result<String, MemoryError> {
        self.prompt(PROMPT_MAX_ENTRIES, PROMPT_MAX_BYTES)
    }

    fn read_scope(&self, scope: MemoryScope) -> Result<Vec<MemoryEntry>, MemoryError> {
        let path = self.path_for(scope);
        let bytes = match fs::read(path) {
            Ok(bytes) => bytes,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(MemoryError::Io(err.to_string())),
        };
        let contents = String::from_utf8_lossy(&bytes);
        let mut entries = Vec::new();
        for line in contents.lines() {
            let trimmed = line.trim();
            let text = trimmed
                .strip_prefix("- ")
                .or_else(|| trimmed.strip_prefix("* "));
            let Some(text) = text else {
                continue;
            };
            let normalized = normalize_entry(text);
            if normalized.is_empty() {
                continue;
            }
            entries.push(MemoryEntry {
                scope,
                text: normalized,
            });
        }
        Ok(entries)
    }

    fn write_scope(&self, scope: MemoryScope, entries: &[MemoryEntry]) -> Result<(), MemoryError> {
        let path = self.path_for(scope);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| MemoryError::Io(err.to_string()))?;
        }
        let mut contents = String::new();
        let preserved = preserved_lines(path);
        for line in &preserved {
            contents.push_str(line);
            contents.push('\n');
        }
        if !preserved.is_empty() && !entries.is_empty() {
            contents.push('\n');
        }
        for entry in entries {
            contents.push_str("- ");
            contents.push_str(&entry.text);
            contents.push('\n');
        }
        write_atomic(path, &contents)
    }
}

fn preserved_lines(path: &Path) -> Vec<String> {
    let contents = match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).to_string(),
        Err(_) => return Vec::new(),
    };
    let mut lines = Vec::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty()
            || trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || trimmed == "-"
            || trimmed == "*"
        {
            continue;
        }
        lines.push(line.trim_end().to_string());
    }
    lines
}

fn write_atomic(path: &Path, contents: &str) -> Result<(), MemoryError> {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "memory.md".to_string());
    let temp = path.with_file_name(format!(".{file_name}.{}.tmp", std::process::id()));
    fs::write(&temp, contents).map_err(|err| MemoryError::Io(err.to_string()))?;
    match fs::rename(&temp, path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&temp);
            Err(MemoryError::Io(err.to_string()))
        }
    }
}

const LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const STALE_LOCK_AGE: Duration = Duration::from_secs(30);

struct ScopeLock {
    path: PathBuf,
}

impl ScopeLock {
    fn acquire(target: &Path) -> Result<Self, MemoryError> {
        let lock_path = target.with_extension("md.lock");
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent).map_err(|err| MemoryError::Io(err.to_string()))?;
        }
        let deadline = Instant::now() + LOCK_TIMEOUT;
        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(_) => return Ok(Self { path: lock_path }),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    if lock_is_stale(&lock_path) {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err(MemoryError::Io(format!(
                            "timed out waiting for the memory lock at {}",
                            lock_path.display()
                        )));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(err) => return Err(MemoryError::Io(err.to_string())),
            }
        }
    }
}

impl Drop for ScopeLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn lock_is_stale(path: &Path) -> bool {
    lock_is_stale_within(path, STALE_LOCK_AGE)
}

fn lock_is_stale_within(path: &Path, age_limit: Duration) -> bool {
    let Ok(modified) = fs::metadata(path).and_then(|meta| meta.modified()) else {
        return true;
    };
    match SystemTime::now().duration_since(modified) {
        Ok(age) => age > age_limit,
        Err(_) => true,
    }
}

pub fn normalize_entry(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim_start_matches('-')
        .trim_start_matches('*')
        .trim()
        .to_string()
}

pub fn prompt_from_entries(
    entries: &[MemoryEntry],
    max_entries: usize,
    max_bytes: usize,
) -> Result<String, MemoryError> {
    let global: Vec<&MemoryEntry> = entries
        .iter()
        .filter(|entry| entry.scope == MemoryScope::Global)
        .collect();
    let project: Vec<&MemoryEntry> = entries
        .iter()
        .filter(|entry| entry.scope == MemoryScope::Project)
        .collect();
    if global.is_empty() && project.is_empty() {
        return Ok(String::new());
    }
    let mut selected: Vec<&MemoryEntry> = Vec::new();
    for scope_entries in [&global, &project] {
        let start = scope_entries.len().saturating_sub(max_entries);
        for entry in &scope_entries[start..] {
            selected.push(entry);
        }
    }
    let mut lines = vec!["Memory (durable facts saved by the user or agent):".to_string()];
    let mut used = lines[0].len();
    if !global.is_empty() && !project.is_empty() {
        lines.push("Sources: global and project memory.".to_string());
        used += lines.last().map(|line| line.len()).unwrap_or(0);
    }
    let mut current_scope = None;
    let mut count = 0;
    for entry in selected {
        if count >= max_entries {
            break;
        }
        let line = format!("- {}", entry.text);
        let header = if current_scope != Some(entry.scope) {
            Some(match entry.scope {
                MemoryScope::Global => "Global memory:",
                MemoryScope::Project => "Project memory:",
            })
        } else {
            None
        };
        let addition = header.map(|value| value.len() + 1).unwrap_or(0) + line.len() + 1;
        if used + addition > max_bytes {
            break;
        }
        if let Some(header) = header {
            lines.push(header.to_string());
            used += header.len() + 1;
            current_scope = Some(entry.scope);
        }
        lines.push(line);
        used += addition - header.map(|value| value.len() + 1).unwrap_or(0);
        count += 1;
    }
    if count == 0 {
        return Ok(String::new());
    }
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn concurrent_adds_keep_every_entry() {
        let (store, dir) = temp_store("concurrent");
        let mut handles = Vec::new();
        for index in 0..12 {
            let store = store.clone();
            handles.push(std::thread::spawn(move || {
                for round in 0..4 {
                    store
                        .add(MemoryScope::Project, &format!("fact {index}-{round}"))
                        .unwrap();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let entries = store.list_scope(MemoryScope::Project).unwrap();
        assert_eq!(entries.len(), 48);
        let lock = store
            .path_for(MemoryScope::Project)
            .with_extension("md.lock");
        assert!(!lock.exists());
        let leftovers: Vec<String> =
            fs::read_dir(store.path_for(MemoryScope::Project).parent().unwrap())
                .unwrap()
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .filter(|name| name.ends_with(".tmp") || name.ends_with(".lock"))
                .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_age_and_removal_are_bounded() {
        let (store, dir) = temp_store("lock-age");
        let path = store.path_for(MemoryScope::Global).to_path_buf();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lock_path = path.with_extension("md.lock");
        {
            let _lock = ScopeLock::acquire(&path).unwrap();
            assert!(lock_path.exists());
            assert!(!lock_is_stale(&lock_path));
            assert!(lock_is_stale_within(&lock_path, Duration::ZERO));
        }
        assert!(!lock_path.exists());
        assert!(lock_is_stale(&lock_path));
        let _ = fs::remove_dir_all(&dir);
    }

    fn temp_store(label: &str) -> (MemoryStore, PathBuf) {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tipple-memory-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = MemoryPaths {
            global: dir.join("global").join("memory.md"),
            project: dir.join("project").join(".tippletree").join("memory.md"),
        };
        (MemoryStore::new(paths), dir)
    }

    #[test]
    fn add_many_merges_entries_in_one_write() {
        let (store, _dir) = temp_store("batch");
        store.add(MemoryScope::Global, "existing").unwrap();
        let too_long = format!("x{}", "y".repeat(MAX_MEMORY_ENTRY_CHARS + 1));
        let texts = vec![
            "existing".to_string(),
            "new one".to_string(),
            "   ".to_string(),
            too_long,
        ];
        let results = store.add_many(MemoryScope::Global, &texts).unwrap();
        assert_eq!(results.len(), 4);
        assert!(results[0].is_ok());
        assert_eq!(results[1].as_ref().unwrap().text, "new one");
        assert!(matches!(results[2], Err(MemoryError::Invalid(_))));
        assert!(matches!(results[3], Err(MemoryError::Invalid(_))));
        let entries = store.list_scope(MemoryScope::Global).unwrap();
        assert_eq!(entries.len(), 2);
    }

    #[test]
    fn hand_written_lines_survive_writes() {
        let (store, dir) = temp_store("preserve");
        let path = store.path_for(MemoryScope::Project).to_path_buf();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            &path,
            "# Team memory\n\nPlain note kept for humans.\n\n- this repo uses uv\n",
        )
        .unwrap();
        store
            .add(MemoryScope::Project, "prefers small diffs")
            .unwrap();
        let contents = fs::read_to_string(&path).unwrap();
        assert!(contents.contains("# Team memory"));
        assert!(contents.contains("Plain note kept for humans."));
        assert!(contents.contains("- this repo uses uv"));
        assert!(contents.contains("- prefers small diffs"));
        assert_eq!(
            contents,
            "# Team memory\nPlain note kept for humans.\n\n- this repo uses uv\n- prefers small diffs\n"
        );
        store
            .remove(Some(MemoryScope::Project), "this repo uses uv")
            .unwrap();
        let after = fs::read_to_string(&path).unwrap();
        assert!(after.contains("# Team memory"));
        assert!(!after.contains("this repo uses uv"));
        let entries = store.list_scope(MemoryScope::Project).unwrap();
        assert_eq!(entries.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn adds_lists_and_removes_entries() {
        let (store, dir) = temp_store("basic");
        let added = store.add(MemoryScope::Global, "prefers tabs").unwrap();
        assert_eq!(added.scope, MemoryScope::Global);
        store.add(MemoryScope::Global, "prefers tabs").unwrap();
        store
            .add(MemoryScope::Project, "this repo uses uv")
            .unwrap();
        let entries = store.list().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].scope, MemoryScope::Global);
        assert_eq!(entries[1].scope, MemoryScope::Project);
        let removed = store
            .remove(Some(MemoryScope::Project), "this repo uses uv")
            .unwrap();
        assert_eq!(removed, 1);
        assert_eq!(store.list().unwrap().len(), 1);
        let removed = store.remove(None, "prefers tabs").unwrap();
        assert_eq!(removed, 1);
        assert!(store.list().unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_empty_and_oversized_entries() {
        let (store, dir) = temp_store("limits");
        assert!(store.add(MemoryScope::Global, "   ").is_err());
        let huge = "x".repeat(MAX_MEMORY_ENTRY_CHARS + 1);
        assert!(store.add(MemoryScope::Global, &huge).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforces_store_capacity() {
        let (store, dir) = temp_store("full");
        for index in 0..MAX_MEMORY_ENTRIES {
            store
                .add(MemoryScope::Global, &format!("entry {index}"))
                .unwrap();
        }
        let err = store.add(MemoryScope::Global, "one more").unwrap_err();
        assert!(err.to_string().contains("full"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_lines_are_ignored() {
        let (store, dir) = temp_store("malformed");
        let path = store.path_for(MemoryScope::Project);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(
            path,
            "# Notes\n\nnot a bullet\n- valid one\n  - valid two\n-   \n* star entry\n",
        )
        .unwrap();
        let entries = store.list_scope(MemoryScope::Project).unwrap();
        let texts: Vec<String> = entries.into_iter().map(|entry| entry.text).collect();
        assert_eq!(
            texts,
            vec![
                "valid one".to_string(),
                "valid two".to_string(),
                "star entry".to_string()
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn prompt_notes_sources_and_respects_bounds() {
        let (store, dir) = temp_store("prompt");
        store.add(MemoryScope::Global, "prefers tabs").unwrap();
        store
            .add(MemoryScope::Project, "this repo uses uv")
            .unwrap();
        let prompt = store.prompt_default().unwrap();
        assert!(prompt.contains("Global memory:"));
        assert!(prompt.contains("Project memory:"));
        assert!(prompt.contains("prefers tabs"));
        assert!(prompt.contains("this repo uses uv"));
        assert!(prompt.contains("Sources: global and project memory."));
        for index in 0..20 {
            store
                .add(MemoryScope::Global, &format!("extra entry {index}"))
                .unwrap();
        }
        let bounded = store.prompt(3, 200).unwrap();
        assert!(bounded.len() <= 200);
        assert!(bounded.lines().count() <= 8);
        let _ = fs::remove_dir_all(&dir);
    }
}
