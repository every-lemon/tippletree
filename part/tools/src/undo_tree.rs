use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::util::{line_diff, walk_files};

const MAX_SNAPSHOT_BYTES: u64 = 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnFile {
    pub path: String,
    pub key: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified_nanos: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnSnapshot {
    pub turn: u64,
    pub session: String,
    pub label: String,
    pub timestamp: u64,
    pub files: Vec<TurnFile>,
}

impl TurnSnapshot {
    pub fn key_for(&self, path: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.key.as_str())
    }

    pub fn size_for(&self, path: &str) -> u64 {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.size)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UndoTreeError {
    Io(String),
    Parse(String),
    NotFound(String),
}

impl std::fmt::Display for UndoTreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(f, "undo tree io error: {message}"),
            Self::Parse(message) => write!(f, "undo tree parse error: {message}"),
            Self::NotFound(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for UndoTreeError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeStatus {
    Added,
    Modified,
    Removed,
}

impl ChangeStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Modified => "modified",
            Self::Removed => "removed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileChange {
    pub path: String,
    pub status: ChangeStatus,
    pub before_size: u64,
    pub after_size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreConflict {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnRestoreReport {
    pub turn: u64,
    pub restored: Vec<String>,
    pub removed: Vec<String>,
    pub unchanged: usize,
    pub conflicts: Vec<RestoreConflict>,
    pub snapshot: Option<u64>,
    pub applied: bool,
}

impl TurnRestoreReport {
    pub fn has_conflicts(&self) -> bool {
        !self.conflicts.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct UndoTree {
    root: PathBuf,
}

impl UndoTree {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn default_state() -> Self {
        let paths = tipple_config::paths();
        Self::new(paths.state_dir.join("undo-tree"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn session_path(&self, session: &str) -> PathBuf {
        let safe: String = session
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                    character
                } else {
                    '_'
                }
            })
            .collect();
        self.root.join(format!("{safe}.json"))
    }

    fn blob_path(&self, key: &str) -> PathBuf {
        self.root.join("blobs").join(key)
    }

    fn load(&self, session: &str) -> Result<Vec<TurnSnapshot>, UndoTreeError> {
        let path = self.session_path(session);
        match fs::read_to_string(&path) {
            Ok(contents) => {
                serde_json::from_str(&contents).map_err(|err| UndoTreeError::Parse(err.to_string()))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(UndoTreeError::Io(err.to_string())),
        }
    }

    fn save(&self, session: &str, snapshots: &[TurnSnapshot]) -> Result<(), UndoTreeError> {
        fs::create_dir_all(&self.root).map_err(|err| UndoTreeError::Io(err.to_string()))?;
        let path = self.session_path(session);
        let contents = serde_json::to_string_pretty(snapshots)
            .map_err(|err| UndoTreeError::Parse(err.to_string()))?;
        fs::write(&path, contents).map_err(|err| UndoTreeError::Io(err.to_string()))
    }

    fn store_blob(&self, key: &str, bytes: &[u8]) -> Result<(), UndoTreeError> {
        let path = self.blob_path(key);
        if path.exists() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| UndoTreeError::Io(err.to_string()))?;
        }
        fs::write(&path, bytes).map_err(|err| UndoTreeError::Io(err.to_string()))
    }

    fn load_blob(&self, key: &str) -> Result<Vec<u8>, UndoTreeError> {
        fs::read(self.blob_path(key))
            .map_err(|err| UndoTreeError::NotFound(format!("missing snapshot blob {key}: {err}")))
    }

    pub fn capture(
        &self,
        session: &str,
        workspace: &Path,
        label: &str,
    ) -> Result<TurnSnapshot, UndoTreeError> {
        let mut snapshots = self.load(session)?;
        let turn = snapshots.last().map(|snapshot| snapshot.turn).unwrap_or(0) + 1;
        let mut files = Vec::new();
        let previous: BTreeMap<String, (String, u64, Option<u64>)> = snapshots
            .last()
            .map(|snapshot| {
                snapshot
                    .files
                    .iter()
                    .map(|file| {
                        (
                            file.path.clone(),
                            (file.key.clone(), file.size, file.modified_nanos),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        for relative in walk_files(workspace) {
            let full = workspace.join(&relative);
            let Ok(meta) = fs::metadata(&full) else {
                continue;
            };
            if meta.len() > MAX_SNAPSHOT_BYTES {
                continue;
            }
            let path = relative.to_string_lossy().replace('\\', "/");
            let modified_nanos = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos() as u64);
            if let (Some((key, size, previous_modified)), Some(modified)) =
                (previous.get(&path), modified_nanos)
            {
                if *size == meta.len()
                    && *previous_modified == Some(modified)
                    && self.blob_path(key).exists()
                {
                    files.push(TurnFile {
                        path,
                        key: key.clone(),
                        size: *size,
                        modified_nanos,
                    });
                    continue;
                }
            }
            let Ok(bytes) = fs::read(&full) else {
                continue;
            };
            let key = content_key(&bytes);
            self.store_blob(&key, &bytes)?;
            files.push(TurnFile {
                path,
                key,
                size: bytes.len() as u64,
                modified_nanos,
            });
        }
        files.sort_by(|left, right| left.path.cmp(&right.path));
        let snapshot = TurnSnapshot {
            turn,
            session: session.to_string(),
            label: label.trim().to_string(),
            timestamp: now_millis(),
            files,
        };
        snapshots.push(snapshot.clone());
        self.save(session, &snapshots)?;
        Ok(snapshot)
    }

    pub fn list(&self, session: &str) -> Result<Vec<TurnSnapshot>, UndoTreeError> {
        self.load(session)
    }

    pub fn snapshot(&self, session: &str, turn: u64) -> Result<TurnSnapshot, UndoTreeError> {
        self.load(session)?
            .into_iter()
            .find(|snapshot| snapshot.turn == turn)
            .ok_or_else(|| UndoTreeError::NotFound(format!("no turn {turn} in session {session}")))
    }

    pub fn changes(&self, session: &str, turn: u64) -> Result<Vec<FileChange>, UndoTreeError> {
        let snapshots = self.load(session)?;
        let target = snapshots
            .iter()
            .find(|snapshot| snapshot.turn == turn)
            .ok_or_else(|| {
                UndoTreeError::NotFound(format!("no turn {turn} in session {session}"))
            })?;
        let previous = snapshots
            .iter()
            .filter(|snapshot| snapshot.turn < turn)
            .next_back();
        let before: BTreeMap<&str, &TurnFile> = previous
            .map(|snapshot| {
                snapshot
                    .files
                    .iter()
                    .map(|file| (file.path.as_str(), file))
                    .collect()
            })
            .unwrap_or_default();
        let after: BTreeMap<&str, &TurnFile> = target
            .files
            .iter()
            .map(|file| (file.path.as_str(), file))
            .collect();
        let mut paths: BTreeSet<&str> = BTreeSet::new();
        paths.extend(before.keys().copied());
        paths.extend(after.keys().copied());
        let mut changes = Vec::new();
        for path in paths {
            let old = before.get(path);
            let new = after.get(path);
            let status = match (old, new) {
                (None, Some(_)) => ChangeStatus::Added,
                (Some(_), None) => ChangeStatus::Removed,
                (Some(old), Some(new)) if old.key != new.key => ChangeStatus::Modified,
                _ => continue,
            };
            changes.push(FileChange {
                path: path.to_string(),
                status,
                before_size: old.map(|file| file.size).unwrap_or(0),
                after_size: new.map(|file| file.size).unwrap_or(0),
            });
        }
        Ok(changes)
    }

    pub fn file_diff(&self, session: &str, turn: u64, path: &str) -> Result<String, UndoTreeError> {
        let snapshots = self.load(session)?;
        let target = snapshots
            .iter()
            .find(|snapshot| snapshot.turn == turn)
            .ok_or_else(|| {
                UndoTreeError::NotFound(format!("no turn {turn} in session {session}"))
            })?;
        let previous = snapshots
            .iter()
            .filter(|snapshot| snapshot.turn < turn)
            .next_back();
        let path = path.trim().trim_start_matches("./");
        let old_key = previous.and_then(|snapshot| snapshot.key_for(path));
        let new_key = target.key_for(path);
        if old_key == new_key {
            return Ok(format!("{path}: unchanged in turn {turn}\n"));
        }
        let old_text = match old_key {
            Some(key) => String::from_utf8_lossy(&self.load_blob(key)?).to_string(),
            None => String::new(),
        };
        let new_text = match new_key {
            Some(key) => String::from_utf8_lossy(&self.load_blob(key)?).to_string(),
            None => String::new(),
        };
        let header = format!("--- turn {}\n+++ turn {turn}\n", turn as i64 - 1);
        Ok(format!("{header}{}", line_diff(&old_text, &new_text)))
    }

    pub fn restore(
        &self,
        session: &str,
        workspace: &Path,
        turn: u64,
        path: Option<&str>,
        force: bool,
    ) -> Result<TurnRestoreReport, UndoTreeError> {
        let snapshots = self.load(session)?;
        let target = snapshots
            .iter()
            .find(|snapshot| snapshot.turn == turn)
            .ok_or_else(|| {
                UndoTreeError::NotFound(format!("no turn {turn} in session {session}"))
            })?;
        let latest = snapshots.last();
        let target_keys: BTreeMap<String, String> = target
            .files
            .iter()
            .map(|file| (file.path.clone(), file.key.clone()))
            .collect();
        let latest_keys: BTreeMap<String, String> = latest
            .map(|snapshot| {
                snapshot
                    .files
                    .iter()
                    .map(|file| (file.path.clone(), file.key.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let current = self.scan(workspace)?;
        let filter = path.map(|value| value.trim().trim_start_matches("./").to_string());
        let mut paths: BTreeSet<String> = BTreeSet::new();
        paths.extend(target_keys.keys().cloned());
        paths.extend(current.keys().cloned());
        let mut report = TurnRestoreReport {
            turn,
            ..Default::default()
        };
        let mut writes: Vec<(String, Option<String>)> = Vec::new();
        let mut matched_filter = filter.is_none();
        for candidate in paths {
            if let Some(filter) = &filter {
                if &candidate != filter {
                    continue;
                }
                matched_filter = true;
            }
            let desired = target_keys.get(&candidate).cloned();
            let actual = current.get(&candidate).cloned();
            if desired == actual {
                report.unchanged += 1;
                continue;
            }
            if !force && latest_keys.get(&candidate).cloned() != actual {
                report.conflicts.push(RestoreConflict {
                    path: candidate,
                    reason: "changed on disk since the last checkpoint".to_string(),
                });
                continue;
            }
            writes.push((candidate, desired));
        }
        if !matched_filter {
            return Err(UndoTreeError::NotFound(format!(
                "{} is not part of turn {turn} or the current workspace",
                filter.unwrap_or_default()
            )));
        }
        if report.has_conflicts() {
            return Ok(report);
        }
        let mut prepared: Vec<(String, Option<Vec<u8>>)> = Vec::new();
        for (candidate, desired) in writes {
            let bytes = match desired {
                Some(key) => Some(self.load_blob(&key)?),
                None => None,
            };
            prepared.push((candidate, bytes));
        }
        for (candidate, bytes) in prepared {
            let full = workspace.join(&candidate);
            match bytes {
                Some(bytes) => {
                    if let Some(parent) = full.parent() {
                        fs::create_dir_all(parent)
                            .map_err(|err| UndoTreeError::Io(err.to_string()))?;
                    }
                    tipple_sandbox::write_file_no_follow(&full, &bytes)
                        .map_err(|err| UndoTreeError::Io(err.to_string()))?;
                    report.restored.push(candidate);
                }
                None => {
                    if full.exists() {
                        fs::remove_file(&full).map_err(|err| UndoTreeError::Io(err.to_string()))?;
                    }
                    report.removed.push(candidate);
                }
            }
        }
        if !report.restored.is_empty() || !report.removed.is_empty() {
            report.applied = true;
            let snapshot = self.capture(session, workspace, &format!("restore to turn {turn}"))?;
            report.snapshot = Some(snapshot.turn);
        }
        Ok(report)
    }

    fn scan(&self, workspace: &Path) -> Result<BTreeMap<String, String>, UndoTreeError> {
        let mut map = BTreeMap::new();
        for relative in walk_files(workspace) {
            let full = workspace.join(&relative);
            let Ok(meta) = fs::metadata(&full) else {
                continue;
            };
            if meta.len() > MAX_SNAPSHOT_BYTES {
                continue;
            }
            let Ok(bytes) = fs::read(&full) else {
                continue;
            };
            map.insert(
                relative.to_string_lossy().replace('\\', "/"),
                content_key(&bytes),
            );
        }
        Ok(map)
    }
}

fn content_key(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}-{}", bytes.len())
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-undo-tree-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn tree(root: &Path, workspace: &Path, session: &str) -> Vec<TurnSnapshot> {
        let store = UndoTree::new(root.join("state"));
        store.capture(session, workspace, "first").unwrap();
        fs::write(workspace.join("notes.md"), "second\n").unwrap();
        store.capture(session, workspace, "second").unwrap();
        fs::write(workspace.join("extra.txt"), "extra\n").unwrap();
        store.capture(session, workspace, "third").unwrap();
        store.list(session).unwrap()
    }

    #[test]
    fn reuses_unchanged_files_by_size_and_mtime() {
        let dir = temp_dir("stat-cache");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("a.txt"), "alpha\n").unwrap();
        fs::write(workspace.join("b.txt"), "beta\n").unwrap();
        let store = UndoTree::new(dir.join("state"));
        let first = store.capture("session-a", &workspace, "one").unwrap();
        let first_key = first
            .files
            .iter()
            .find(|file| file.path == "a.txt")
            .unwrap()
            .key
            .clone();
        assert!(first.files[0].modified_nanos.is_some());

        let second = store.capture("session-a", &workspace, "two").unwrap();
        assert_eq!(second.files.len(), 2);
        assert_eq!(
            second
                .files
                .iter()
                .find(|file| file.path == "a.txt")
                .unwrap()
                .key,
            first_key
        );
        assert!(second
            .files
            .iter()
            .all(|file| file.modified_nanos.is_some()));

        std::thread::sleep(std::time::Duration::from_millis(5));
        fs::write(workspace.join("a.txt"), "gamma\n").unwrap();
        let third = store.capture("session-a", &workspace, "three").unwrap();
        let changed = third
            .files
            .iter()
            .find(|file| file.path == "a.txt")
            .unwrap();
        assert_ne!(changed.key, first_key);
        assert_eq!(
            third
                .files
                .iter()
                .find(|file| file.path == "b.txt")
                .unwrap()
                .key,
            second
                .files
                .iter()
                .find(|file| file.path == "b.txt")
                .unwrap()
                .key
        );
        let restored = store
            .restore("session-a", &workspace, 1, None, true)
            .unwrap();
        assert!(restored.snapshot.is_some());
        assert_eq!(
            fs::read_to_string(workspace.join("a.txt")).unwrap(),
            "alpha\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn captures_workspace_turns_and_lists_changes() {
        let dir = temp_dir("capture");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("notes.md"), "first\n").unwrap();
        let snapshots = tree(&dir, &workspace, "session-a");
        assert_eq!(snapshots.len(), 3);
        assert_eq!(snapshots[0].turn, 1);
        assert_eq!(snapshots[1].label, "second");
        assert_eq!(snapshots[1].files.len(), 1);
        assert!(snapshots[2]
            .files
            .iter()
            .any(|file| file.path == "extra.txt"));
        let store = UndoTree::new(dir.join("state"));
        let changes = store.changes("session-a", 2).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].path, "notes.md");
        assert_eq!(changes[0].status, ChangeStatus::Modified);
        let changes = store.changes("session-a", 3).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(changes[0].status, ChangeStatus::Added);
        let diff = store.file_diff("session-a", 2, "notes.md").unwrap();
        assert!(diff.contains("-first"));
        assert!(diff.contains("+second"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_whole_tree_and_repeat_restore_is_a_no_op() {
        let dir = temp_dir("restore");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("notes.md"), "first\n").unwrap();
        tree(&dir, &workspace, "session-b");
        let store = UndoTree::new(dir.join("state"));
        let report = store
            .restore("session-b", &workspace, 1, None, false)
            .unwrap();
        assert!(report.applied);
        assert_eq!(report.restored, vec!["notes.md".to_string()]);
        assert_eq!(report.removed, vec!["extra.txt".to_string()]);
        assert!(report.conflicts.is_empty());
        assert_eq!(
            fs::read_to_string(workspace.join("notes.md")).unwrap(),
            "first\n"
        );
        assert!(!workspace.join("extra.txt").exists());
        let recorded = store.list("session-b").unwrap();
        assert_eq!(recorded.len(), 4);
        assert_eq!(recorded[3].label, "restore to turn 1");
        let repeat = store
            .restore("session-b", &workspace, 1, None, false)
            .unwrap();
        assert!(!repeat.applied);
        assert!(repeat.conflicts.is_empty());
        assert!(repeat.restored.is_empty());
        assert!(repeat.removed.is_empty());
        assert_eq!(repeat.unchanged, 1);
        assert_eq!(store.list("session-b").unwrap().len(), 4);
        let forward = store
            .restore("session-b", &workspace, 3, None, false)
            .unwrap();
        assert!(forward.applied);
        assert!(forward.conflicts.is_empty());
        assert_eq!(forward.restored.len(), 2);
        assert_eq!(
            fs::read_to_string(workspace.join("notes.md")).unwrap(),
            "second\n"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("extra.txt")).unwrap(),
            "extra\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_single_file_leaves_other_files_alone() {
        let dir = temp_dir("single");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("notes.md"), "first\n").unwrap();
        fs::write(workspace.join("keep.txt"), "keep\n").unwrap();
        tree(&dir, &workspace, "session-c");
        fs::write(workspace.join("keep.txt"), "later\n").unwrap();
        let store = UndoTree::new(dir.join("state"));
        let report = store
            .restore("session-c", &workspace, 1, Some("notes.md"), false)
            .unwrap();
        assert!(report.applied);
        assert_eq!(report.restored, vec!["notes.md".to_string()]);
        assert_eq!(
            fs::read_to_string(workspace.join("notes.md")).unwrap(),
            "first\n"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("keep.txt")).unwrap(),
            "later\n"
        );
        assert!(workspace.join("extra.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_reports_conflicts_for_later_edits_without_overwriting() {
        let dir = temp_dir("conflict");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("notes.md"), "first\n").unwrap();
        tree(&dir, &workspace, "session-d");
        fs::write(workspace.join("notes.md"), "out of band edit\n").unwrap();
        let store = UndoTree::new(dir.join("state"));
        let report = store
            .restore("session-d", &workspace, 1, None, false)
            .unwrap();
        assert!(!report.applied);
        assert_eq!(report.conflicts.len(), 1);
        assert_eq!(report.conflicts[0].path, "notes.md");
        assert_eq!(
            fs::read_to_string(workspace.join("notes.md")).unwrap(),
            "out of band edit\n"
        );
        assert!(workspace.join("extra.txt").exists());
        assert_eq!(store.list("session-d").unwrap().len(), 3);
        let forced = store
            .restore("session-d", &workspace, 1, None, true)
            .unwrap();
        assert!(forced.applied);
        assert!(forced.conflicts.is_empty());
        assert_eq!(
            fs::read_to_string(workspace.join("notes.md")).unwrap(),
            "first\n"
        );
        assert!(!workspace.join("extra.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_is_idempotent_and_conflict_safe_across_turns() {
        for file_count in [1usize, 3, 6] {
            for turn in 1usize..=4 {
                let dir = temp_dir("property");
                let workspace = dir.join("ws");
                fs::create_dir_all(&workspace).unwrap();
                for file in 0..file_count {
                    fs::write(
                        workspace.join(format!("file{file}.txt")),
                        format!("turn 1 file {file}\n"),
                    )
                    .unwrap();
                }
                let store = UndoTree::new(dir.join("state"));
                store.capture("session-p", &workspace, "turn 1").unwrap();
                for next in 2..=4usize {
                    for file in 0..file_count {
                        fs::write(
                            workspace.join(format!("file{file}.txt")),
                            format!("turn {next} file {file}\n"),
                        )
                        .unwrap();
                    }
                    store
                        .capture("session-p", &workspace, &format!("turn {next}"))
                        .unwrap();
                }
                let before = store.list("session-p").unwrap();
                let target = turn as u64;
                let first = store
                    .restore("session-p", &workspace, target, None, false)
                    .unwrap();
                assert!(first.conflicts.is_empty());
                for file in 0..file_count {
                    assert_eq!(
                        fs::read_to_string(workspace.join(format!("file{file}.txt"))).unwrap(),
                        format!("turn {target} file {file}\n")
                    );
                }
                let count_after_first = store.list("session-p").unwrap().len();
                let second = store
                    .restore("session-p", &workspace, target, None, false)
                    .unwrap();
                assert!(!second.applied, "second restore must be a no-op");
                assert!(second.conflicts.is_empty());
                assert!(second.restored.is_empty());
                assert!(second.removed.is_empty());
                assert_eq!(store.list("session-p").unwrap().len(), count_after_first);
                let expected_count = if target == 4 {
                    before.len()
                } else {
                    before.len() + 1
                };
                assert_eq!(count_after_first, expected_count);
                fs::write(workspace.join("file0.txt"), "conflicting edit\n").unwrap();
                let conflict = store
                    .restore("session-p", &workspace, target, None, false)
                    .unwrap();
                assert!(!conflict.applied);
                assert_eq!(conflict.conflicts.len(), 1);
                assert_eq!(
                    fs::read_to_string(workspace.join("file0.txt")).unwrap(),
                    "conflicting edit\n"
                );
                let _ = fs::remove_dir_all(&dir);
            }
        }
    }

    #[test]
    fn restore_unknown_turn_or_path_is_a_not_found_error() {
        let dir = temp_dir("missing");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("notes.md"), "first\n").unwrap();
        tree(&dir, &workspace, "session-e");
        let store = UndoTree::new(dir.join("state"));
        assert!(matches!(
            store
                .restore("session-e", &workspace, 9, None, false)
                .unwrap_err(),
            UndoTreeError::NotFound(_)
        ));
        assert!(matches!(
            store
                .restore("session-e", &workspace, 1, Some("nope.txt"), false)
                .unwrap_err(),
            UndoTreeError::NotFound(_)
        ));
        assert!(store.list("session-unknown").unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restore_leaves_the_workspace_untouched_when_a_blob_is_missing() {
        let dir = temp_dir("missing-blob");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("a.txt"), "a-first\n").unwrap();
        fs::write(workspace.join("z.txt"), "z-first\n").unwrap();
        tree(&dir, &workspace, "session-g");
        let store = UndoTree::new(dir.join("state"));
        let target = store.snapshot("session-g", 1).unwrap();
        let z_key = target.key_for("z.txt").unwrap().to_string();
        fs::write(workspace.join("a.txt"), "a-later\n").unwrap();
        fs::write(workspace.join("z.txt"), "z-later\n").unwrap();
        store.capture("session-g", &workspace, "later").unwrap();
        fs::remove_file(store.blob_path(&z_key)).unwrap();
        let error = store.restore("session-g", &workspace, 1, None, false).err();
        assert!(error.is_some(), "a missing blob should fail the restore");
        assert_eq!(
            fs::read_to_string(workspace.join("a.txt")).unwrap(),
            "a-later\n"
        );
        assert_eq!(
            fs::read_to_string(workspace.join("z.txt")).unwrap(),
            "z-later\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn restore_refuses_a_symlinked_target() {
        let dir = temp_dir("symlink-target");
        let workspace = dir.join("ws");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("a.txt"), "one\n").unwrap();
        let store = UndoTree::new(dir.join("state"));
        store.capture("session-s", &workspace, "one").unwrap();
        fs::write(workspace.join("a.txt"), "two\n").unwrap();
        store.capture("session-s", &workspace, "two").unwrap();
        let outside = dir.join("outside.txt");
        fs::write(&outside, "keep\n").unwrap();
        fs::remove_file(workspace.join("a.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, workspace.join("a.txt")).unwrap();
        let error = store.restore("session-s", &workspace, 1, None, true);
        assert!(error.is_err(), "restoring through a symlink should fail");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep\n");
        let _ = fs::remove_dir_all(&dir);
    }
}
