use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwarmError {
    Io(String),
    NotFound(String),
    Conflict(String),
    Invalid(String),
}

impl fmt::Display for SwarmError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message)
            | Self::NotFound(message)
            | Self::Conflict(message)
            | Self::Invalid(message) => formatter.write_str(message),
        }
    }
}

impl std::error::Error for SwarmError {}

fn swarm_root() -> PathBuf {
    if let Ok(dir) = std::env::var("TIPPLE_SWARM_DIR") {
        if !dir.trim().is_empty() {
            return PathBuf::from(dir);
        }
    }
    tipple_config::paths().state_dir.join("swarm")
}

struct LockGuard {
    path: PathBuf,
    token: String,
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Ok(existing) = fs::read_to_string(&self.path) {
            if existing.trim() == self.token {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

const LOCK_TIMEOUT: Duration = Duration::from_secs(5);

fn lock_token() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!("{}-{nanos}", std::process::id())
}

fn lock_owner_alive(path: &Path) -> bool {
    let Ok(content) = fs::read_to_string(path) else {
        return true;
    };
    let Some(pid) = content
        .trim()
        .split('-')
        .next()
        .and_then(|value| value.parse::<u32>().ok())
    else {
        return true;
    };
    #[cfg(target_os = "linux")]
    {
        Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        true
    }
}

fn acquire_lock(root: &Path) -> Result<LockGuard, SwarmError> {
    fs::create_dir_all(root).map_err(|err| SwarmError::Io(err.to_string()))?;
    let path = root.join(".lock");
    let token = lock_token();
    let started = std::time::Instant::now();
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                let _ = writeln!(file, "{token}");
                return Ok(LockGuard { path, token });
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                if started.elapsed() > LOCK_TIMEOUT {
                    if lock_owner_alive(&path) {
                        return Err(SwarmError::Conflict(format!(
                            "swarm store is locked by another writer ({})",
                            path.display()
                        )));
                    }
                    let _ = fs::remove_file(&path);
                    continue;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(SwarmError::Io(err.to_string())),
        }
    }
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(path: &Path) -> Result<T, SwarmError> {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|err| SwarmError::Invalid(format!("corrupt {}: {err}", path.display()))),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(err) => Err(SwarmError::Io(err.to_string())),
    }
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), SwarmError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| SwarmError::Io(err.to_string()))?;
    }
    let body =
        serde_json::to_string_pretty(value).map_err(|err| SwarmError::Io(err.to_string()))?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, body).map_err(|err| SwarmError::Io(err.to_string()))?;
    fs::rename(&tmp, path).map_err(|err| SwarmError::Io(err.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Open,
    Claimed,
    Blocked,
    Done,
}

impl TaskStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Claimed => "claimed",
            Self::Blocked => "blocked",
            Self::Done => "done",
        }
    }

    pub fn is_open(&self) -> bool {
        matches!(self, Self::Open)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardTask {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub status: TaskStatus,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub notes: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct BoardFile {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    tasks: Vec<BoardTask>,
}

pub struct SwarmBoard {
    root: PathBuf,
}

impl SwarmBoard {
    pub fn from_env() -> Self {
        Self::new(swarm_root())
    }

    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn file(&self) -> PathBuf {
        self.root.join("board.json")
    }

    fn load(&self) -> Result<BoardFile, SwarmError> {
        read_json(&self.file())
    }

    fn save(&self, file: &BoardFile) -> Result<(), SwarmError> {
        write_json(&self.file(), file)
    }

    pub fn add(
        &self,
        title: &str,
        description: &str,
        owner: Option<&str>,
        branch: Option<&str>,
    ) -> Result<BoardTask, SwarmError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(SwarmError::Invalid(
                "task title must not be empty".to_string(),
            ));
        }
        let _lock = acquire_lock(&self.root)?;
        let mut file = self.load()?;
        file.next_id += 1;
        let now = now_ms();
        let task = BoardTask {
            id: format!("T-{}", file.next_id),
            title: title.to_string(),
            description: description.trim().to_string(),
            status: match owner.map(str::trim).filter(|owner| !owner.is_empty()) {
                Some(_) => TaskStatus::Claimed,
                None => TaskStatus::Open,
            },
            owner: owner
                .map(str::trim)
                .filter(|owner| !owner.is_empty())
                .map(str::to_string),
            branch: branch
                .map(str::trim)
                .filter(|branch| !branch.is_empty())
                .map(str::to_string),
            notes: String::new(),
            created_at_ms: now,
            updated_at_ms: now,
        };
        file.tasks.push(task.clone());
        self.save(&file)?;
        Ok(task)
    }

    pub fn list(&self) -> Result<Vec<BoardTask>, SwarmError> {
        Ok(self.load()?.tasks)
    }

    pub fn get(&self, id: &str) -> Result<Option<BoardTask>, SwarmError> {
        let id = id.trim();
        Ok(self.load()?.tasks.into_iter().find(|task| task.id == id))
    }

    pub fn next_open(&self) -> Result<Option<BoardTask>, SwarmError> {
        Ok(self
            .load()?
            .tasks
            .into_iter()
            .find(|task| task.status.is_open()))
    }

    pub fn claim(&self, id: &str, owner: &str, force: bool) -> Result<BoardTask, SwarmError> {
        let owner = owner.trim();
        if owner.is_empty() {
            return Err(SwarmError::Invalid("owner must not be empty".to_string()));
        }
        let _lock = acquire_lock(&self.root)?;
        let mut file = self.load()?;
        let task = file
            .tasks
            .iter_mut()
            .find(|task| task.id == id.trim())
            .ok_or_else(|| SwarmError::NotFound(format!("no board task with id {id}")))?;
        if let Some(current) = &task.owner {
            if current != owner && !force && task.status != TaskStatus::Done {
                return Err(SwarmError::Conflict(format!(
                    "task {} is already claimed by {current} (use force to reassign)",
                    task.id
                )));
            }
        }
        task.owner = Some(owner.to_string());
        task.status = TaskStatus::Claimed;
        task.updated_at_ms = now_ms();
        let cloned = task.clone();
        self.save(&file)?;
        Ok(cloned)
    }

    pub fn complete(&self, id: &str, notes: Option<&str>) -> Result<BoardTask, SwarmError> {
        let _lock = acquire_lock(&self.root)?;
        let mut file = self.load()?;
        let task = file
            .tasks
            .iter_mut()
            .find(|task| task.id == id.trim())
            .ok_or_else(|| SwarmError::NotFound(format!("no board task with id {id}")))?;
        task.status = TaskStatus::Done;
        if let Some(notes) = notes.map(str::trim).filter(|notes| !notes.is_empty()) {
            task.notes = notes.to_string();
        }
        task.updated_at_ms = now_ms();
        let cloned = task.clone();
        self.save(&file)?;
        Ok(cloned)
    }

    pub fn release(&self, id: &str) -> Result<BoardTask, SwarmError> {
        let _lock = acquire_lock(&self.root)?;
        let mut file = self.load()?;
        let task = file
            .tasks
            .iter_mut()
            .find(|task| task.id == id.trim())
            .ok_or_else(|| SwarmError::NotFound(format!("no board task with id {id}")))?;
        task.owner = None;
        task.status = TaskStatus::Open;
        task.updated_at_ms = now_ms();
        let cloned = task.clone();
        self.save(&file)?;
        Ok(cloned)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueStatus {
    Queued,
    Merged,
    Failed,
    Cancelled,
}

impl QueueStatus {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Merged => "merged",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn is_queued(&self) -> bool {
        matches!(self, Self::Queued)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueItem {
    pub id: String,
    pub branch: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    pub status: QueueStatus,
    #[serde(default)]
    pub error: Option<String>,
    pub enqueued_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct QueueFile {
    #[serde(default)]
    next_id: u64,
    #[serde(default)]
    items: Vec<QueueItem>,
}

pub struct MergeQueue {
    root: PathBuf,
}

impl MergeQueue {
    pub fn from_env() -> Self {
        Self::new(swarm_root())
    }

    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn file(&self) -> PathBuf {
        self.root.join("queue.json")
    }

    fn load(&self) -> Result<QueueFile, SwarmError> {
        read_json(&self.file())
    }

    fn save(&self, file: &QueueFile) -> Result<(), SwarmError> {
        write_json(&self.file(), file)
    }

    pub fn enqueue(
        &self,
        branch: &str,
        task_id: Option<&str>,
        owner: Option<&str>,
    ) -> Result<QueueItem, SwarmError> {
        let branch = branch.trim();
        if branch.is_empty() {
            return Err(SwarmError::Invalid("branch must not be empty".to_string()));
        }
        if branch.starts_with('-') {
            return Err(SwarmError::Invalid(
                "branch must not start with '-'".to_string(),
            ));
        }
        let _lock = acquire_lock(&self.root)?;
        let mut file = self.load()?;
        if let Some(existing) = file
            .items
            .iter()
            .find(|item| item.branch == branch && item.status.is_queued())
        {
            return Err(SwarmError::Conflict(format!(
                "branch {branch} is already queued as {}",
                existing.id
            )));
        }
        file.next_id += 1;
        let now = now_ms();
        let item = QueueItem {
            id: format!("Q-{}", file.next_id),
            branch: branch.to_string(),
            task_id: task_id
                .map(str::trim)
                .filter(|task| !task.is_empty())
                .map(str::to_string),
            owner: owner
                .map(str::trim)
                .filter(|owner| !owner.is_empty())
                .map(str::to_string),
            status: QueueStatus::Queued,
            error: None,
            enqueued_at_ms: now,
            updated_at_ms: now,
        };
        file.items.push(item.clone());
        self.save(&file)?;
        Ok(item)
    }

    pub fn list(&self) -> Result<Vec<QueueItem>, SwarmError> {
        Ok(self.load()?.items)
    }

    pub fn next(&self) -> Result<Option<QueueItem>, SwarmError> {
        let mut items = self.load()?.items;
        items.retain(|item| item.status.is_queued());
        items.sort_by_key(|item| item.enqueued_at_ms);
        Ok(items.into_iter().next())
    }

    fn transition(
        &self,
        id: &str,
        status: QueueStatus,
        error: Option<&str>,
    ) -> Result<QueueItem, SwarmError> {
        let _lock = acquire_lock(&self.root)?;
        let mut file = self.load()?;
        let item = file
            .items
            .iter_mut()
            .find(|item| item.id == id.trim())
            .ok_or_else(|| SwarmError::NotFound(format!("no queue item with id {id}")))?;
        item.status = status;
        item.error = error.map(str::to_string);
        item.updated_at_ms = now_ms();
        let cloned = item.clone();
        self.save(&file)?;
        Ok(cloned)
    }

    pub fn complete(&self, id: &str) -> Result<QueueItem, SwarmError> {
        self.transition(id, QueueStatus::Merged, None)
    }

    pub fn fail(&self, id: &str, error: &str) -> Result<QueueItem, SwarmError> {
        self.transition(id, QueueStatus::Failed, Some(error))
    }

    pub fn cancel(&self, id: &str) -> Result<QueueItem, SwarmError> {
        self.transition(id, QueueStatus::Cancelled, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tipple-swarm-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn lock_is_not_stolen_from_a_live_owner() {
        let root = temp_root("live-lock");
        let path = root.join(".lock");
        fs::write(&path, format!("{}-0\n", std::process::id())).unwrap();
        let result = acquire_lock(&root);
        assert!(
            matches!(result, Err(SwarmError::Conflict(_))),
            "a live lock must not be stolen"
        );
        assert!(path.exists(), "the live lock file must stay in place");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn lock_reclaims_a_dead_owners_lock_and_releases_its_own() {
        let root = temp_root("stale-lock");
        let path = root.join(".lock");
        fs::write(&path, "4294967295-0\n").unwrap();
        let guard = acquire_lock(&root).expect("a dead owner's lock is reclaimed");
        let held = fs::read_to_string(&path).unwrap();
        assert_ne!(held.trim(), "4294967295-0");
        drop(guard);
        assert!(!path.exists(), "the guard removes its own lock on drop");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn guard_leaves_another_owners_lock_alone() {
        let root = temp_root("other-lock");
        let path = root.join(".lock");
        fs::write(&path, "other-owner\n").unwrap();
        drop(LockGuard {
            path: path.clone(),
            token: "mine-1".to_string(),
        });
        assert!(
            path.exists(),
            "dropping a guard must not delete a lock it does not own"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn board_add_claim_complete_and_persist() {
        let root = temp_root("board");
        let board = SwarmBoard::new(&root);
        let first = board
            .add("parse config", "read config.toml", None, None)
            .unwrap();
        assert_eq!(first.id, "T-1");
        assert_eq!(first.status, TaskStatus::Open);
        let second = board
            .add("ship docs", "", Some("alice"), Some("docs-branch"))
            .unwrap();
        assert_eq!(second.id, "T-2");
        assert_eq!(second.status, TaskStatus::Claimed);
        assert_eq!(second.owner.as_deref(), Some("alice"));
        assert_eq!(second.branch.as_deref(), Some("docs-branch"));

        let reopened = SwarmBoard::new(&root);
        let tasks = reopened.list().unwrap();
        assert_eq!(tasks.len(), 2);
        assert_eq!(reopened.next_open().unwrap().unwrap().id, "T-1");

        let claimed = reopened.claim("T-1", "bob", false).unwrap();
        assert_eq!(claimed.status, TaskStatus::Claimed);
        assert_eq!(claimed.owner.as_deref(), Some("bob"));
        let conflict = reopened.claim("T-1", "carol", false).unwrap_err();
        assert!(matches!(conflict, SwarmError::Conflict(_)), "{conflict}");
        let forced = reopened.claim("T-1", "carol", true).unwrap();
        assert_eq!(forced.owner.as_deref(), Some("carol"));

        let done = reopened.complete("T-1", Some("merged")).unwrap();
        assert_eq!(done.status, TaskStatus::Done);
        assert_eq!(done.notes, "merged");
        assert_eq!(reopened.next_open().unwrap().map(|task| task.id), None);

        let released = reopened.release("T-2").unwrap();
        assert_eq!(released.status, TaskStatus::Open);
        assert_eq!(released.owner, None);
        assert!(matches!(
            reopened.complete("T-9", None).unwrap_err(),
            SwarmError::NotFound(_)
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn board_rejects_empty_title() {
        let root = temp_root("empty");
        let board = SwarmBoard::new(&root);
        let err = board.add("   ", "", None, None).unwrap_err();
        assert!(matches!(err, SwarmError::Invalid(_)), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn queue_enqueue_next_and_transitions() {
        let root = temp_root("queue");
        let queue = MergeQueue::new(&root);
        let first = queue
            .enqueue("agent/a", Some("T-1"), Some("alice"))
            .unwrap();
        assert_eq!(first.id, "Q-1");
        assert_eq!(first.status, QueueStatus::Queued);
        let duplicate = queue.enqueue("agent/a", None, None).unwrap_err();
        assert!(matches!(duplicate, SwarmError::Conflict(_)), "{duplicate}");
        let second = queue.enqueue("agent/b", None, None).unwrap();
        assert_eq!(second.id, "Q-2");

        let reloaded = MergeQueue::new(&root);
        assert_eq!(reloaded.list().unwrap().len(), 2);
        assert_eq!(reloaded.next().unwrap().unwrap().branch, "agent/a");

        let merged = reloaded.complete("Q-1").unwrap();
        assert_eq!(merged.status, QueueStatus::Merged);
        assert_eq!(reloaded.next().unwrap().unwrap().branch, "agent/b");

        let failed = reloaded.fail("Q-2", "merge conflict").unwrap();
        assert_eq!(failed.status, QueueStatus::Failed);
        assert_eq!(failed.error.as_deref(), Some("merge conflict"));
        assert!(reloaded.next().unwrap().is_none());

        let retry = reloaded.enqueue("agent/b", None, None).unwrap();
        assert_eq!(retry.id, "Q-3");
        let cancelled = reloaded.cancel("Q-3").unwrap();
        assert_eq!(cancelled.status, QueueStatus::Cancelled);
        assert!(reloaded.next().unwrap().is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn status_labels_and_open_flags_match_their_variants() {
        assert_eq!(TaskStatus::Open.label(), "open");
        assert_eq!(TaskStatus::Claimed.label(), "claimed");
        assert_eq!(TaskStatus::Blocked.label(), "blocked");
        assert_eq!(TaskStatus::Done.label(), "done");
        assert!(TaskStatus::Open.is_open());
        assert!(!TaskStatus::Claimed.is_open());
        assert!(!TaskStatus::Blocked.is_open());
        assert!(!TaskStatus::Done.is_open());
        assert_eq!(QueueStatus::Queued.label(), "queued");
        assert_eq!(QueueStatus::Merged.label(), "merged");
        assert_eq!(QueueStatus::Failed.label(), "failed");
        assert_eq!(QueueStatus::Cancelled.label(), "cancelled");
        assert!(QueueStatus::Queued.is_queued());
        assert!(!QueueStatus::Merged.is_queued());
        assert!(!QueueStatus::Failed.is_queued());
        assert!(!QueueStatus::Cancelled.is_queued());
    }

    #[test]
    fn blank_inputs_and_unknown_ids_are_rejected() {
        let root = temp_root("invalid");
        let board = SwarmBoard::new(&root);
        let queue = MergeQueue::new(&root);
        let task = board
            .add("triage bug", "   ", Some("   "), Some("   "))
            .unwrap();
        assert_eq!(task.status, TaskStatus::Open);
        assert_eq!(task.owner, None);
        assert_eq!(task.branch, None);
        assert_eq!(task.description, "");
        assert!(matches!(
            board.claim("T-1", "   ", false).unwrap_err(),
            SwarmError::Invalid(_)
        ));
        assert!(matches!(
            board.claim("T-9", "alice", false).unwrap_err(),
            SwarmError::NotFound(_)
        ));
        assert!(matches!(
            board.release("T-9").unwrap_err(),
            SwarmError::NotFound(_)
        ));
        assert!(board.get("T-9").unwrap().is_none());
        assert!(matches!(
            queue.enqueue("   ", None, None).unwrap_err(),
            SwarmError::Invalid(_)
        ));
        assert!(matches!(
            queue.complete("Q-9").unwrap_err(),
            SwarmError::NotFound(_)
        ));
        assert!(matches!(
            queue.fail("Q-9", "boom").unwrap_err(),
            SwarmError::NotFound(_)
        ));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn corrupt_state_files_report_invalid_json() {
        let root = temp_root("corrupt");
        fs::write(root.join("board.json"), "{not json").unwrap();
        fs::write(root.join("queue.json"), "{not json").unwrap();
        let board = SwarmBoard::new(&root);
        let queue = MergeQueue::new(&root);
        assert!(matches!(board.list().unwrap_err(), SwarmError::Invalid(_)));
        assert!(matches!(queue.list().unwrap_err(), SwarmError::Invalid(_)));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn concurrent_adds_keep_every_task_with_unique_ids() {
        let root = temp_root("concurrent");
        let mut handles = Vec::new();
        for worker in 0..6 {
            let root = root.clone();
            handles.push(std::thread::spawn(move || {
                let board = SwarmBoard::new(&root);
                for index in 0..5 {
                    board
                        .add(
                            &format!("worker {worker} task {index}"),
                            "",
                            Some(&format!("worker-{worker}")),
                            None,
                        )
                        .unwrap();
                }
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
        let board = SwarmBoard::new(&root);
        let tasks = board.list().unwrap();
        assert_eq!(tasks.len(), 30);
        let mut ids: Vec<String> = tasks.iter().map(|task| task.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 30);
        let queue = MergeQueue::new(&root);
        let mut handles = Vec::new();
        for worker in 0..4 {
            let root = root.clone();
            handles.push(std::thread::spawn(move || {
                let queue = MergeQueue::new(&root);
                let item = queue
                    .enqueue(&format!("agent/{worker}"), None, None)
                    .unwrap();
                item.id
            }));
        }
        let mut queue_ids: Vec<String> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect();
        queue_ids.sort();
        queue_ids.dedup();
        assert_eq!(queue_ids.len(), 4);
        assert_eq!(queue.list().unwrap().len(), 4);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn error_display_matches_its_message() {
        let messages = ["io failed", "missing task", "already claimed", "bad input"];
        let errors = [
            SwarmError::Io(messages[0].to_string()),
            SwarmError::NotFound(messages[1].to_string()),
            SwarmError::Conflict(messages[2].to_string()),
            SwarmError::Invalid(messages[3].to_string()),
        ];
        for (error, message) in errors.iter().zip(messages) {
            assert_eq!(error.to_string(), message);
            let as_std: &dyn std::error::Error = error;
            assert_eq!(as_std.to_string(), message);
        }
    }

    #[test]
    fn done_tasks_can_be_reclaimed_and_notes_survive_blank_updates() {
        let root = temp_root("done");
        let board = SwarmBoard::new(&root);
        assert_eq!(board.root(), root.as_path());
        let task = board.add("audit crate", "check swarm", None, None).unwrap();
        let fetched = board.get("  T-1  ").unwrap().unwrap();
        assert_eq!(fetched.title, "audit crate");
        assert_eq!(fetched.description, "check swarm");
        assert_eq!(fetched.notes, "");
        assert_eq!(board.next_open().unwrap().unwrap().id, "T-1");

        let completed = board.complete(&task.id, Some("  first pass  ")).unwrap();
        assert_eq!(completed.notes, "first pass");
        board.complete(&task.id, Some("   ")).unwrap();
        assert_eq!(board.get(&task.id).unwrap().unwrap().notes, "first pass");
        assert!(board.next_open().unwrap().is_none());

        let taken = board.claim(&task.id, "alice", false).unwrap();
        assert_eq!(taken.owner.as_deref(), Some("alice"));
        assert_eq!(taken.status, TaskStatus::Claimed);
        let same_owner = board.claim(&task.id, "alice", false).unwrap();
        assert_eq!(same_owner.owner.as_deref(), Some("alice"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn queue_next_skips_finished_items_and_keeps_enqueue_order() {
        let root = temp_root("order");
        let queue = MergeQueue::new(&root);
        assert_eq!(queue.root(), root.as_path());
        queue.enqueue("agent/a", None, None).unwrap();
        queue.enqueue("agent/b", None, None).unwrap();
        queue.enqueue("agent/c", None, None).unwrap();
        assert_eq!(queue.next().unwrap().unwrap().id, "Q-1");

        queue.complete("Q-2").unwrap();
        assert_eq!(queue.next().unwrap().unwrap().id, "Q-1");
        queue.cancel("Q-1").unwrap();
        let remaining = queue.next().unwrap().unwrap();
        assert_eq!(remaining.id, "Q-3");
        assert_eq!(remaining.branch, "agent/c");
        assert!(remaining.task_id.is_none());
        assert!(remaining.owner.is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn queue_next_keeps_enqueue_order_for_items_with_the_same_timestamp() {
        let root = temp_root("fifo");
        let queue = MergeQueue::new(&root);
        let file = QueueFile {
            next_id: 10,
            items: vec![
                QueueItem {
                    id: "Q-9".to_string(),
                    branch: "agent/nine".to_string(),
                    task_id: None,
                    owner: None,
                    status: QueueStatus::Queued,
                    error: None,
                    enqueued_at_ms: 100,
                    updated_at_ms: 100,
                },
                QueueItem {
                    id: "Q-10".to_string(),
                    branch: "agent/ten".to_string(),
                    task_id: None,
                    owner: None,
                    status: QueueStatus::Queued,
                    error: None,
                    enqueued_at_ms: 100,
                    updated_at_ms: 100,
                },
            ],
        };
        queue.save(&file).unwrap();
        let next = queue.next().unwrap().unwrap();
        assert_eq!(next.id, "Q-9");
        assert_eq!(next.branch, "agent/nine");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn queue_rejects_branch_names_that_look_like_options() {
        let root = temp_root("dash-branch");
        let queue = MergeQueue::new(&root);
        for branch in ["-s", "--no-ff", "-"] {
            let err = queue.enqueue(branch, None, None).unwrap_err();
            assert!(matches!(err, SwarmError::Invalid(_)), "{branch}: {err}");
        }
        assert!(queue.list().unwrap().is_empty());
        let item = queue.enqueue("agent/alice", None, None).unwrap();
        assert_eq!(item.branch, "agent/alice");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn from_env_reads_the_swarm_dir_override() {
        let root = temp_root("env");
        let previous = std::env::var("TIPPLE_SWARM_DIR").ok();
        std::env::set_var("TIPPLE_SWARM_DIR", &root);
        assert_eq!(SwarmBoard::from_env().root(), root.as_path());
        assert_eq!(MergeQueue::from_env().root(), root.as_path());
        match previous {
            Some(value) => std::env::set_var("TIPPLE_SWARM_DIR", value),
            None => std::env::remove_var("TIPPLE_SWARM_DIR"),
        }
        let _ = fs::remove_dir_all(&root);
    }
}
