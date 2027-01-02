use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointRecord {
    pub id: u64,
    pub session: String,
    pub tool_call_id: String,
    pub tool: String,
    pub path: String,
    pub timestamp: u64,
    pub existed: bool,
    pub prior_content: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckpointError {
    Io(String),
    Parse(String),
}

impl std::fmt::Display for CheckpointError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(message) => write!(f, "checkpoint io error: {message}"),
            Self::Parse(message) => write!(f, "checkpoint parse error: {message}"),
        }
    }
}

impl std::error::Error for CheckpointError {}

#[derive(Debug, Clone)]
pub struct CheckpointStore {
    root: PathBuf,
}

impl CheckpointStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn default_state() -> Self {
        let paths = tipple_config::paths();
        Self::new(paths.state_dir.join("checkpoints"))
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

    pub fn capture_before(
        &self,
        session: &str,
        tool_call_id: &str,
        tool: &str,
        path: &Path,
    ) -> Result<CheckpointRecord, CheckpointError> {
        let mut records = self.list(session)?;
        let id = records.iter().map(|record| record.id).max().unwrap_or(0) + 1;
        let (existed, prior_content) = match fs::read_to_string(path) {
            Ok(content) => (true, Some(content)),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => (false, None),
            Err(err) => return Err(CheckpointError::Io(err.to_string())),
        };
        let record = CheckpointRecord {
            id,
            session: session.to_string(),
            tool_call_id: tool_call_id.to_string(),
            tool: tool.to_string(),
            path: path.to_string_lossy().to_string(),
            timestamp: now_millis(),
            existed,
            prior_content,
        };
        records.push(record.clone());
        self.save(session, &records)?;
        Ok(record)
    }

    pub fn list(&self, session: &str) -> Result<Vec<CheckpointRecord>, CheckpointError> {
        let path = self.session_path(session);
        match fs::read_to_string(&path) {
            Ok(contents) => serde_json::from_str(&contents)
                .map_err(|err| CheckpointError::Parse(err.to_string())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(err) => Err(CheckpointError::Io(err.to_string())),
        }
    }

    pub fn list_checkpoints(
        &self,
        session: &str,
    ) -> Result<Vec<CheckpointRecord>, CheckpointError> {
        self.list(session)
    }

    pub fn undo_last(
        &self,
        session: &str,
        count: usize,
    ) -> Result<Vec<CheckpointRecord>, CheckpointError> {
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut records = self.list(session)?;
        let mut reverted = Vec::new();
        for _ in 0..count {
            let Some(record) = records.pop() else {
                break;
            };
            let restored = restore_record(&record);
            reverted.push(record);
            if let Err(err) = restored {
                self.save(session, &records)?;
                return Err(err);
            }
        }
        self.save(session, &records)?;
        Ok(reverted)
    }

    pub fn revert_after(
        &self,
        session: &str,
        timestamp: u64,
    ) -> Result<Vec<CheckpointRecord>, CheckpointError> {
        let records = self.list(session)?;
        let (mut kept, reverted): (Vec<CheckpointRecord>, Vec<CheckpointRecord>) = records
            .into_iter()
            .partition(|record| record.timestamp < timestamp);
        let mut restored = 0usize;
        let mut failure = None;
        for record in reverted.iter().rev() {
            match restore_record(record) {
                Ok(()) => restored += 1,
                Err(err) => {
                    failure = Some(err);
                    break;
                }
            }
        }
        if let Some(err) = failure {
            let unprocessed = reverted.len().saturating_sub(restored);
            kept.extend(reverted.iter().take(unprocessed).cloned());
            self.save(session, &kept)?;
            return Err(err);
        }
        if restored > 0 {
            self.save(session, &kept)?;
        }
        Ok(reverted)
    }

    fn save(&self, session: &str, records: &[CheckpointRecord]) -> Result<(), CheckpointError> {
        fs::create_dir_all(&self.root).map_err(|err| CheckpointError::Io(err.to_string()))?;
        let path = self.session_path(session);
        let contents = serde_json::to_string_pretty(records)
            .map_err(|err| CheckpointError::Parse(err.to_string()))?;
        fs::write(&path, contents).map_err(|err| CheckpointError::Io(err.to_string()))
    }
}

fn restore_record(record: &CheckpointRecord) -> Result<(), CheckpointError> {
    let path = Path::new(&record.path);
    if record.existed {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| CheckpointError::Io(err.to_string()))?;
        }
        let content = record.prior_content.as_deref().unwrap_or("");
        tipple_sandbox::write_file_no_follow(path, content.as_bytes())
            .map_err(|err| CheckpointError::Io(err.to_string()))?;
    } else if path.exists() {
        fs::remove_file(path).map_err(|err| CheckpointError::Io(err.to_string()))?;
    }
    Ok(())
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
            "tipple-checkpoint-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn undo_refuses_a_symlinked_restore_target() {
        let dir = temp_dir("symlink");
        let store = CheckpointStore::new(dir.join("state"));
        let file = dir.join("file.txt");
        fs::write(&file, "one").unwrap();
        store
            .capture_before("session-symlink", "call-1", "write", &file)
            .unwrap();
        let outside = dir.join("outside.txt");
        fs::write(&outside, "keep").unwrap();
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink(&outside, &file).unwrap();
        let error = store.undo_last("session-symlink", 1).unwrap_err();
        assert!(
            error.to_string().contains("Too many levels")
                || error.to_string().contains("symbolic link"),
            "{error}"
        );
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn captures_and_reverts_existing_and_created_files_in_order() {
        let dir = temp_dir("order");
        let store = CheckpointStore::new(dir.join("state"));
        let file = dir.join("file.txt");
        fs::write(&file, "one").unwrap();
        let first = store
            .capture_before("session-1", "call-1", "write", &file)
            .unwrap();
        assert_eq!(first.id, 1);
        assert!(first.existed);
        assert_eq!(first.prior_content.as_deref(), Some("one"));
        fs::write(&file, "two").unwrap();
        let second = store
            .capture_before("session-1", "call-2", "edit", &file)
            .unwrap();
        assert_eq!(second.id, 2);
        let created = dir.join("new.txt");
        let third = store
            .capture_before("session-1", "call-3", "apply_patch", &created)
            .unwrap();
        assert!(!third.existed);
        fs::write(&file, "three").unwrap();
        fs::write(&created, "new").unwrap();
        assert_eq!(store.list("session-1").unwrap().len(), 3);
        let reverted = store.undo_last("session-1", 1).unwrap();
        assert_eq!(reverted.len(), 1);
        assert_eq!(reverted[0].id, 3);
        assert!(!created.exists());
        assert_eq!(fs::read_to_string(&file).unwrap(), "three");
        let reverted = store.undo_last("session-1", 1).unwrap();
        assert_eq!(reverted[0].id, 2);
        assert_eq!(fs::read_to_string(&file).unwrap(), "two");
        let reverted = store.undo_last("session-1", 4).unwrap();
        assert_eq!(reverted.len(), 1);
        assert_eq!(fs::read_to_string(&file).unwrap(), "one");
        assert!(store.list("session-1").unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn revert_after_restores_only_later_records() {
        let dir = temp_dir("after");
        let store = CheckpointStore::new(dir.join("state"));
        let file = dir.join("file.txt");
        fs::write(&file, "v4").unwrap();
        let path = file.to_string_lossy().to_string();
        let record = |id: u64, timestamp: u64, prior: &str| CheckpointRecord {
            id,
            session: "session-3".to_string(),
            tool_call_id: format!("call-{id}"),
            tool: "write".to_string(),
            path: path.clone(),
            timestamp,
            existed: true,
            prior_content: Some(prior.to_string()),
        };
        store
            .save(
                "session-3",
                &[
                    record(1, 1000, "v1"),
                    record(2, 2000, "v2"),
                    record(3, 3000, "v3"),
                ],
            )
            .unwrap();
        let reverted = store.revert_after("session-3", 3000).unwrap();
        assert_eq!(reverted.len(), 1);
        assert_eq!(reverted[0].id, 3);
        assert_eq!(fs::read_to_string(&file).unwrap(), "v3");
        assert_eq!(store.list("session-3").unwrap().len(), 2);
        let reverted = store.revert_after("session-3", 0).unwrap();
        assert_eq!(reverted.len(), 2);
        assert_eq!(fs::read_to_string(&file).unwrap(), "v1");
        assert!(store.list("session-3").unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tolerates_missing_files_and_restores_deleted_content() {
        let dir = temp_dir("missing");
        let store = CheckpointStore::new(dir.join("state"));
        let file = dir.join("file.txt");
        fs::write(&file, "keep").unwrap();
        let record = store
            .capture_before("session-2", "call-1", "write", &file)
            .unwrap();
        fs::remove_file(&file).unwrap();
        let reverted = store.undo_last("session-2", 1).unwrap();
        assert_eq!(reverted[0].id, record.id);
        assert_eq!(fs::read_to_string(&file).unwrap(), "keep");
        let created = dir.join("gone.txt");
        store
            .capture_before("session-2", "call-2", "write", &created)
            .unwrap();
        let reverted = store.undo_last("session-2", 1).unwrap();
        assert_eq!(reverted.len(), 1);
        assert!(!created.exists());
        assert!(store.undo_last("session-2", 5).unwrap().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_undo_still_records_the_checkpoint_it_reverted() {
        let dir = temp_dir("undo-failure");
        let store = CheckpointStore::new(&dir);
        let first = dir.join("first.txt");
        let second = dir.join("second.txt");
        fs::write(&first, "one").unwrap();
        fs::write(&second, "two").unwrap();
        store
            .capture_before("sess", "call_1", "write", &first)
            .unwrap();
        let latest = store
            .capture_before("sess", "call_2", "write", &second)
            .unwrap();
        fs::remove_file(&second).unwrap();
        fs::create_dir_all(&second).unwrap();
        let error = store.undo_last("sess", 1).err();
        assert!(error.is_some(), "restoring over a directory should fail");
        let remaining = store.list_checkpoints("sess").unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, 1);
        assert_ne!(remaining[0].id, latest.id);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_revert_after_keeps_only_the_checkpoints_it_did_not_restore() {
        let dir = temp_dir("revert-failure");
        let store = CheckpointStore::new(&dir);
        let first = dir.join("first.txt");
        fs::write(&first, "one").unwrap();
        store
            .capture_before("sess", "call_1", "write", &first)
            .unwrap();
        let cutoff = now_millis() + 1;
        std::thread::sleep(std::time::Duration::from_millis(5));
        let second = dir.join("second.txt");
        let third = dir.join("third.txt");
        fs::write(&second, "two").unwrap();
        fs::write(&third, "three").unwrap();
        store
            .capture_before("sess", "call_2", "write", &second)
            .unwrap();
        store
            .capture_before("sess", "call_3", "write", &third)
            .unwrap();
        fs::remove_file(&second).unwrap();
        fs::create_dir_all(&second).unwrap();
        let error = store.revert_after("sess", cutoff).err();
        assert!(error.is_some(), "restoring over a directory should fail");
        assert_eq!(fs::read_to_string(&third).unwrap(), "three");
        let remaining = store.list_checkpoints("sess").unwrap();
        let ids: Vec<u64> = remaining.iter().map(|record| record.id).collect();
        assert_eq!(ids, vec![1, 2]);
        let _ = fs::remove_dir_all(&dir);
    }
}
