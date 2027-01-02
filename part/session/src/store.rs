use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tipple_config::Paths;
use tipple_provider::{Message, Role, TokenUsage};

use crate::error::SessionError;
use crate::index::SessionIndex;

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn next_id() -> String {
    let counter = ID_COUNTER.fetch_add(1, Ordering::SeqCst);
    format!(
        "{:x}{:04x}{:02x}",
        now_millis(),
        std::process::id() & 0xffff,
        counter & 0xff
    )
}

fn validate_id(id: &str) -> Result<(), SessionError> {
    if id.is_empty()
        || !id.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
    {
        return Err(SessionError::InvalidId(id.to_string()));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionBookmark {
    pub message_index: usize,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionTodo {
    pub id: String,
    pub content: String,
    pub status: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub created_at: u64,
    pub cwd: String,
    pub model: String,
    pub parent_id: Option<String>,
    pub origin_id: Option<String>,
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    Message {
        ts: u64,
        message: Message,
    },
    Usage {
        ts: u64,
        usage: TokenUsage,
        cost_usd: Option<f64>,
    },
    Custom {
        ts: u64,
        name: String,
        data: Value,
    },
    Todos {
        ts: u64,
        items: Vec<SessionTodo>,
    },
    AgentMode {
        ts: u64,
        mode: String,
    },
}

impl SessionEvent {
    pub fn message(message: Message) -> Self {
        Self::Message {
            ts: now_millis(),
            message,
        }
    }

    pub fn usage(usage: TokenUsage, cost_usd: Option<f64>) -> Self {
        Self::Usage {
            ts: now_millis(),
            usage,
            cost_usd,
        }
    }

    pub fn custom(name: impl Into<String>, data: Value) -> Self {
        Self::Custom {
            ts: now_millis(),
            name: name.into(),
            data,
        }
    }

    pub fn todos(items: Vec<SessionTodo>) -> Self {
        Self::Todos {
            ts: now_millis(),
            items,
        }
    }

    pub fn agent_mode(mode: impl Into<String>) -> Self {
        Self::AgentMode {
            ts: now_millis(),
            mode: mode.into(),
        }
    }

    pub fn with_ts(mut self, ts: u64) -> Self {
        match &mut self {
            Self::Message { ts: value, .. }
            | Self::Usage { ts: value, .. }
            | Self::Custom { ts: value, .. }
            | Self::Todos { ts: value, .. }
            | Self::AgentMode { ts: value, .. } => *value = ts,
        }
        self
    }

    pub fn timestamp(&self) -> u64 {
        match self {
            Self::Message { ts, .. }
            | Self::Usage { ts, .. }
            | Self::Custom { ts, .. }
            | Self::Todos { ts, .. }
            | Self::AgentMode { ts, .. } => *ts,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum RawLine {
    Meta {
        id: String,
        created_at: u64,
        cwd: String,
        model: String,
        #[serde(default)]
        parent_id: Option<String>,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        origin_id: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        version: Option<u32>,
    },
    Message {
        ts: u64,
        message: Message,
    },
    Usage {
        ts: u64,
        usage: TokenUsage,
        cost_usd: Option<f64>,
    },
    Custom {
        ts: u64,
        name: String,
        data: Value,
    },
    Todos {
        ts: u64,
        items: Vec<SessionTodo>,
    },
    AgentMode {
        ts: u64,
        mode: String,
    },
}

#[derive(Deserialize)]
struct SummaryLine<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    #[serde(default)]
    ts: Option<u64>,
    #[serde(default)]
    created_at: Option<u64>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    parent_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    origin_id: Option<String>,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    data: Option<Value>,
    #[serde(default)]
    message: serde::de::IgnoredAny,
}

pub const SESSION_SCHEMA_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq)]
pub struct SessionState {
    pub schema_version: u32,
    pub id: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub cwd: String,
    pub model: String,
    pub parent_id: Option<String>,
    pub origin_id: Option<String>,
    pub label: Option<String>,
    pub title: Option<String>,
    pub agent_mode: Option<String>,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub folder: Option<String>,
    pub bookmarks: Vec<SessionBookmark>,
    pub messages: Vec<Message>,
    pub todos: Vec<SessionTodo>,
    pub usage: TokenUsage,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactionOutcome {
    pub id: String,
    pub messages: usize,
    pub lines_before: usize,
    pub lines_after: usize,
    pub bytes_before: usize,
    pub bytes_after: usize,
    pub written: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionTurn {
    pub index: usize,
    pub ts: u64,
    pub preview: String,
    pub messages: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RewindOutcome {
    pub kept_turns: usize,
    pub removed_turns: usize,
    pub removed_messages: usize,
    pub cutoff_ts: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMessage {
    pub index: usize,
    pub ts: u64,
    pub role: Role,
    pub preview: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevertOutcome {
    pub kept_messages: usize,
    pub removed_messages: usize,
    pub cutoff_ts: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionInspection {
    pub id: String,
    pub title: Option<String>,
    pub cwd: String,
    pub model: String,
    pub agent_mode: Option<String>,
    pub todos: Vec<SessionTodo>,
    pub usage: TokenUsage,
    pub cost_usd: Option<f64>,
    pub message_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedSession {
    pub id: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub cwd: String,
    pub model: String,
    pub parent_id: Option<String>,
    pub origin_id: Option<String>,
    pub label: Option<String>,
    pub title: Option<String>,
    pub tags: Vec<String>,
    pub pinned: bool,
    pub folder: Option<String>,
    pub message_count: usize,
}

#[derive(Debug, Clone)]
pub struct SessionFork {
    pub session: Session,
    pub origin_id: String,
    pub at_turn: usize,
    pub kept_messages: usize,
    pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionSearchFilter {
    pub cwd: Option<String>,
    pub model: Option<String>,
    pub since: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionSearchResult {
    pub session_id: String,
    pub title: Option<String>,
    pub last_used: u64,
    pub snippet: String,
    pub message_index: usize,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionExport {
    pub version: u32,
    pub exported_at: u64,
    pub title: Option<String>,
    pub cwd: String,
    pub model: String,
    pub messages: Vec<Message>,
    pub usage: TokenUsage,
    pub cost_usd: Option<f64>,
    #[serde(default)]
    pub agent_mode: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub folder: Option<String>,
    #[serde(default)]
    pub bookmarks: Vec<SessionBookmark>,
    #[serde(default)]
    pub todos: Vec<SessionTodo>,
}

#[derive(Debug, Clone)]
pub struct SessionStore {
    root: PathBuf,
}

impl SessionStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn from_paths(paths: &Paths) -> Self {
        Self::new(paths.sessions_dir.clone())
    }

    pub fn default_store() -> Self {
        Self::from_paths(&tipple_config::paths())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn session_path(&self, id: &str) -> PathBuf {
        self.root.join(format!("{id}.jsonl"))
    }

    pub fn create(
        &self,
        cwd: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Session, SessionError> {
        self.create_with_id(next_id(), cwd, model)
    }

    pub fn create_with_id(
        &self,
        id: impl Into<String>,
        cwd: impl Into<String>,
        model: impl Into<String>,
    ) -> Result<Session, SessionError> {
        self.create_internal(id.into(), cwd, model, None)
    }

    pub fn create_child(
        &self,
        cwd: impl Into<String>,
        model: impl Into<String>,
        parent_id: impl Into<String>,
    ) -> Result<Session, SessionError> {
        self.create_internal(next_id(), cwd, model, Some(parent_id.into()))
    }

    fn create_internal(
        &self,
        id: String,
        cwd: impl Into<String>,
        model: impl Into<String>,
        parent_id: Option<String>,
    ) -> Result<Session, SessionError> {
        validate_id(&id)?;
        fs::create_dir_all(&self.root).map_err(|err| SessionError::Io(err.to_string()))?;
        let path = self.session_path(&id);
        if path.exists() {
            return Err(SessionError::AlreadyExists(id));
        }
        let meta = SessionMeta {
            id: id.clone(),
            created_at: now_millis(),
            cwd: cwd.into(),
            model: model.into(),
            parent_id,
            origin_id: None,
            label: None,
        };
        let header = RawLine::Meta {
            id: meta.id.clone(),
            created_at: meta.created_at,
            cwd: meta.cwd.clone(),
            model: meta.model.clone(),
            parent_id: meta.parent_id.clone(),
            title: None,
            origin_id: None,
            label: None,
            version: Some(SESSION_SCHEMA_VERSION),
        };
        let mut line =
            serde_json::to_string(&header).map_err(|err| SessionError::Parse(err.to_string()))?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|err| SessionError::Io(err.to_string()))?;
        file.write_all(line.as_bytes())
            .map_err(|err| SessionError::Io(err.to_string()))?;
        file.sync_data()
            .map_err(|err| SessionError::Io(err.to_string()))?;
        Ok(Session {
            store: self.clone(),
            meta,
        })
    }

    pub fn fork_session(
        &self,
        id: &str,
        at_turn: Option<usize>,
        label: Option<&str>,
    ) -> Result<SessionFork, SessionError> {
        validate_id(id)?;
        let state = self.load(id)?;
        let user_turns = state
            .messages
            .iter()
            .filter(|message| message.role == Role::User)
            .count();
        let keep_turns = at_turn.unwrap_or(user_turns);
        if keep_turns == 0 || keep_turns > user_turns {
            return Err(SessionError::InvalidFork(format!(
                "cannot fork at turn {keep_turns}: session has {user_turns} user turn(s)"
            )));
        }
        let mut cutoff = state.messages.len();
        if at_turn.is_some() {
            let mut seen = 0usize;
            for (index, message) in state.messages.iter().enumerate() {
                if message.role == Role::User {
                    seen += 1;
                    if seen == keep_turns + 1 {
                        cutoff = index;
                        break;
                    }
                }
            }
        }
        self.fork_with_cutoff(id, &state, cutoff, keep_turns, None, label)
    }

    pub fn fork_session_at_message(
        &self,
        id: &str,
        at_message: usize,
        label: Option<&str>,
    ) -> Result<SessionFork, SessionError> {
        validate_id(id)?;
        let state = self.load(id)?;
        let total = state.messages.len();
        if at_message == 0 || at_message > total {
            return Err(SessionError::InvalidFork(format!(
                "cannot fork at message {at_message}: session has {total} message(s)"
            )));
        }
        let keep_turns = state.messages[..at_message]
            .iter()
            .filter(|message| message.role == Role::User)
            .count();
        self.fork_with_cutoff(id, &state, at_message, keep_turns, Some(at_message), label)
    }

    fn fork_with_cutoff(
        &self,
        id: &str,
        state: &SessionState,
        cutoff: usize,
        keep_turns: usize,
        at_message: Option<usize>,
        label: Option<&str>,
    ) -> Result<SessionFork, SessionError> {
        let kept = state.messages[..cutoff].to_vec();
        let fork_id = next_id();
        validate_id(&fork_id)?;
        fs::create_dir_all(&self.root).map_err(|err| SessionError::Io(err.to_string()))?;
        let label_text = label
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!(
                    "fork-{}",
                    self.forks_of(id).map(|f| f.len()).unwrap_or(0) + 1
                )
            });
        let created_at = now_millis();
        let header = RawLine::Meta {
            id: fork_id.clone(),
            created_at,
            cwd: state.cwd.clone(),
            model: state.model.clone(),
            parent_id: None,
            title: Some(label_text.clone()),
            origin_id: Some(id.to_string()),
            label: Some(label_text.clone()),
            version: Some(SESSION_SCHEMA_VERSION),
        };
        let mut line =
            serde_json::to_string(&header).map_err(|err| SessionError::Parse(err.to_string()))?;
        line.push('\n');
        let path = self.session_path(&fork_id);
        let mut file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|err| SessionError::Io(err.to_string()))?;
        file.write_all(line.as_bytes())
            .map_err(|err| SessionError::Io(err.to_string()))?;
        file.sync_data()
            .map_err(|err| SessionError::Io(err.to_string()))?;
        let fork = Session {
            store: self.clone(),
            meta: SessionMeta {
                id: fork_id.clone(),
                created_at,
                cwd: state.cwd.clone(),
                model: state.model.clone(),
                parent_id: None,
                origin_id: Some(id.to_string()),
                label: Some(label_text.clone()),
            },
        };
        for message in &kept {
            fork.append_message(message)?;
        }
        if let Some(mode) = &state.agent_mode {
            fork.set_agent_mode(mode)?;
        }
        let parent = self.open(id)?;
        let mut payload = serde_json::json!({
            "child_id": fork_id,
            "at_turn": keep_turns,
            "label": label_text
        });
        if let Some(at_message) = at_message {
            payload["at_message"] = serde_json::json!(at_message);
        }
        parent.append_event(&SessionEvent::custom("fork", payload))?;
        Ok(SessionFork {
            session: fork,
            origin_id: id.to_string(),
            at_turn: keep_turns,
            kept_messages: kept.len(),
            label: label_text,
        })
    }

    pub fn forks_of(&self, id: &str) -> Result<Vec<SessionSummary>, SessionError> {
        let mut forks: Vec<SessionSummary> = self
            .list()?
            .into_iter()
            .filter(|summary| summary.origin_id.as_deref() == Some(id))
            .collect();
        forks.sort_by(|left, right| left.created_at.cmp(&right.created_at));
        Ok(forks)
    }

    pub fn load(&self, id: &str) -> Result<SessionState, SessionError> {
        validate_id(id)?;
        let path = self.session_path(id);
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(SessionError::NotFound(id.to_string()));
            }
            Err(err) => return Err(SessionError::Io(err.to_string())),
        };
        let mut state = parse_state(id, &contents)?;
        if state.schema_version < SESSION_SCHEMA_VERSION {
            let _lock = lock_session(&path).ok();
            let fresh = fs::read_to_string(&path).unwrap_or_else(|_| contents.clone());
            let migrated = migrate_contents(&fresh);
            if replace_contents(&path, &migrated).is_ok() {
                state.schema_version = SESSION_SCHEMA_VERSION;
            }
        }
        Ok(state)
    }

    pub fn resume(&self, id: &str) -> Result<SessionState, SessionError> {
        self.load(id)
    }

    pub fn compact(&self, id: &str, write: bool) -> Result<CompactionOutcome, SessionError> {
        validate_id(id)?;
        let path = self.session_path(id);
        let _lock = lock_session(&path)?;
        let contents =
            fs::read_to_string(&path).map_err(|err| SessionError::Io(err.to_string()))?;
        let state = parse_state(id, &contents)?;
        if state.schema_version > SESSION_SCHEMA_VERSION {
            return Err(SessionError::Parse(format!(
                "session {id} is schema version {} but this build supports up to {SESSION_SCHEMA_VERSION}; leaving it untouched",
                state.schema_version
            )));
        }
        let compacted = compact_contents(&contents)?;
        let mut before = state.clone();
        let mut after = parse_state(id, &compacted)?;
        before.schema_version = 0;
        after.schema_version = 0;
        before
            .bookmarks
            .retain(|bookmark| bookmark.message_index < before.messages.len());
        if before != after {
            return Err(SessionError::Parse(format!(
                "compacting session {id} would change its contents"
            )));
        }
        if write {
            replace_contents(&path, &compacted)?;
        }
        Ok(CompactionOutcome {
            id: id.to_string(),
            messages: state.messages.len(),
            lines_before: contents.lines().count(),
            lines_after: compacted.lines().count(),
            bytes_before: contents.len(),
            bytes_after: compacted.len(),
            written: write,
        })
    }

    pub fn open(&self, id: &str) -> Result<Session, SessionError> {
        validate_id(id)?;
        let state = self.load(id)?;
        Ok(Session {
            store: self.clone(),
            meta: SessionMeta {
                id: state.id,
                created_at: state.created_at,
                cwd: state.cwd,
                model: state.model,
                parent_id: state.parent_id,
                origin_id: state.origin_id,
                label: state.label,
            },
        })
    }

    pub fn inspect(&self, id: &str) -> Result<SessionInspection, SessionError> {
        let state = self.load(id)?;
        Ok(SessionInspection {
            id: state.id,
            title: state.title,
            cwd: state.cwd,
            model: state.model,
            agent_mode: state.agent_mode,
            todos: state.todos,
            usage: state.usage,
            cost_usd: state.cost_usd,
            message_count: state.messages.len(),
        })
    }

    pub fn list(&self) -> Result<Vec<SessionSummary>, SessionError> {
        Ok(self.list_with_skipped()?.0)
    }

    pub fn list_with_skipped(
        &self,
    ) -> Result<(Vec<SessionSummary>, Vec<SkippedSession>), SessionError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok((Vec::new(), Vec::new()))
            }
            Err(err) => return Err(SessionError::Io(err.to_string())),
        };
        let mut summaries = Vec::new();
        let mut skipped = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let is_jsonl = path.extension().and_then(|ext| ext.to_str()) == Some("jsonl");
            if !is_jsonl {
                continue;
            }
            let id = match path.file_stem().and_then(|stem| stem.to_str()) {
                Some(id) => id.to_string(),
                None => continue,
            };
            if validate_id(&id).is_err() {
                continue;
            }
            match fs::read_to_string(self.session_path(&id)) {
                Ok(contents) => match parse_summary(&id, &contents) {
                    Ok(summary) => summaries.push(summary),
                    Err(err) => skipped.push(SkippedSession {
                        id,
                        reason: err.to_string(),
                    }),
                },
                Err(err) => skipped.push(SkippedSession {
                    id,
                    reason: err.to_string(),
                }),
            }
        }
        summaries.sort_by(|left, right| {
            right
                .pinned
                .cmp(&left.pinned)
                .then_with(|| right.updated_at.cmp(&left.updated_at))
                .then_with(|| left.id.cmp(&right.id))
        });
        skipped.sort_by(|left, right| left.id.cmp(&right.id));
        Ok((summaries, skipped))
    }

    pub fn search(&self, query: &str) -> Result<Vec<SessionSearchResult>, SessionError> {
        self.search_with(query, &SessionSearchFilter::default())
    }

    pub fn search_with(
        &self,
        query: &str,
        filter: &SessionSearchFilter,
    ) -> Result<Vec<SessionSearchResult>, SessionError> {
        self.search_limited(query, filter, 0)
    }

    pub fn search_limited(
        &self,
        query: &str,
        filter: &SessionSearchFilter,
        limit: usize,
    ) -> Result<Vec<SessionSearchResult>, SessionError> {
        if query.trim().is_empty() {
            return Ok(Vec::new());
        }
        SessionIndex::from_store(self).search(query, filter, limit)
    }

    pub fn reindex(&self) -> Result<crate::index::IndexStats, SessionError> {
        SessionIndex::from_store(self).reindex()
    }

    pub fn index_stats(&self) -> Result<crate::index::IndexStats, SessionError> {
        SessionIndex::from_store(self).refresh()
    }

    pub fn read_index_stats(&self) -> crate::index::IndexStats {
        SessionIndex::from_store(self).read_stats()
    }

    fn refresh_index_session(&self, id: &str) {
        let _ = SessionIndex::from_store(self).refresh_session(id);
    }

    fn drop_index_session(&self, id: &str) {
        let _ = SessionIndex::from_store(self).remove_session(id);
    }

    pub fn export_json(&self, id: &str) -> Result<String, SessionError> {
        let state = self.load(id)?;
        let export = SessionExport {
            version: 1,
            exported_at: now_millis(),
            title: state.title,
            cwd: state.cwd,
            model: state.model,
            messages: state.messages,
            usage: state.usage,
            cost_usd: state.cost_usd,
            agent_mode: state.agent_mode,
            tags: state.tags,
            pinned: state.pinned,
            folder: state.folder,
            bookmarks: state.bookmarks,
            todos: state.todos,
        };
        serde_json::to_string_pretty(&export).map_err(|err| SessionError::Parse(err.to_string()))
    }

    pub fn export_json_to(&self, id: &str, path: &Path) -> Result<(), SessionError> {
        let contents = self.export_json(id)?;
        write_export(path, &contents)
    }

    pub fn export_markdown(&self, id: &str) -> Result<String, SessionError> {
        let state = self.load(id)?;
        Ok(render_markdown(&state))
    }

    pub fn export_markdown_to(&self, id: &str, path: &Path) -> Result<(), SessionError> {
        let contents = self.export_markdown(id)?;
        write_export(path, &contents)
    }

    pub fn export_cast(&self, id: &str) -> Result<String, SessionError> {
        validate_id(id)?;
        let path = self.session_path(id);
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(SessionError::NotFound(id.to_string()))
            }
            Err(err) => return Err(SessionError::Io(err.to_string())),
        };
        Ok(crate::cast::render_cast(&contents, id))
    }

    pub fn export_cast_to(&self, id: &str, path: &Path) -> Result<(), SessionError> {
        let contents = self.export_cast(id)?;
        write_export(path, &contents)
    }

    pub fn import_json(&self, contents: &str) -> Result<Session, SessionError> {
        let export: SessionExport =
            serde_json::from_str(contents).map_err(|err| SessionError::Parse(err.to_string()))?;
        if export.messages.is_empty() && export.cwd.trim().is_empty() {
            return Err(SessionError::Parse(
                "import is missing session data".to_string(),
            ));
        }
        let session = self.create(&export.cwd, &export.model)?;
        for message in &export.messages {
            session.append_message(message)?;
        }
        if export.usage.input_tokens > 0
            || export.usage.output_tokens > 0
            || export.cost_usd.is_some()
        {
            session.append_usage(&export.usage, export.cost_usd)?;
        }
        if let Some(title) = export.title.as_deref() {
            session.set_title(title)?;
        }
        if let Some(mode) = export.agent_mode.as_deref() {
            session.set_agent_mode(mode)?;
        }
        if !export.tags.is_empty() {
            session.set_tags(&export.tags)?;
        }
        if export.pinned {
            session.set_pinned(true)?;
        }
        if let Some(folder) = export.folder.as_deref() {
            session.set_folder(Some(folder))?;
        }
        if !export.todos.is_empty() {
            session.set_todos(&export.todos)?;
        }
        for bookmark in &export.bookmarks {
            if bookmark.message_index < export.messages.len() {
                session.add_bookmark(bookmark.message_index, &bookmark.label)?;
            }
        }
        Ok(session)
    }

    pub fn import_json_from(&self, path: &Path) -> Result<Session, SessionError> {
        let contents = fs::read_to_string(path).map_err(|err| SessionError::Io(err.to_string()))?;
        self.import_json(&contents)
    }

    pub fn prune_older_than(&self, older_than: u64) -> Result<Vec<String>, SessionError> {
        let mut removed = Vec::new();
        for summary in self.list()? {
            if summary.updated_at < older_than {
                self.delete(&summary.id)?;
                removed.push(summary.id);
            }
        }
        Ok(removed)
    }

    pub fn prune(&self, older_than: u64) -> Result<Vec<String>, SessionError> {
        self.prune_older_than(older_than)
    }

    pub fn prune_days(&self, days: u64) -> Result<Vec<String>, SessionError> {
        let cutoff = now_millis().saturating_sub(days.saturating_mul(86_400_000));
        self.prune_older_than(cutoff)
    }

    pub fn auto_prune(
        &self,
        sessions: &tipple_config::SessionsConfig,
    ) -> Result<Vec<String>, SessionError> {
        match sessions.auto_prune_days {
            Some(days) => self.prune_days(days),
            None => Ok(Vec::new()),
        }
    }

    pub fn delete(&self, id: &str) -> Result<(), SessionError> {
        validate_id(id)?;
        let path = self.session_path(id);
        match fs::remove_file(&path) {
            Ok(()) => {
                let _ = fs::remove_file(lock_path(&path));
                self.drop_index_session(id);
                Ok(())
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(SessionError::NotFound(id.to_string()))
            }
            Err(err) => Err(SessionError::Io(err.to_string())),
        }
    }
}

fn write_export(path: &Path, contents: &str) -> Result<(), SessionError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| SessionError::Io(err.to_string()))?;
        }
    }
    fs::write(path, contents).map_err(|err| SessionError::Io(err.to_string()))
}

pub(crate) fn searchable_text(message: &Message) -> String {
    let mut text = String::new();
    for block in &message.content {
        match block {
            tipple_provider::Content::Text { text: content } => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(content);
            }
            tipple_provider::Content::ToolResult { content, .. } => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(content);
            }
            _ => {}
        }
    }
    text
}

pub(crate) fn extract_snippet(text: &str, needle_lower: &str) -> Option<String> {
    let lower = text.to_lowercase();
    let byte_pos = lower.find(needle_lower)?;
    let char_pos = lower[..byte_pos].chars().count();
    let chars: Vec<char> = text.chars().collect();
    let needle_chars = needle_lower.chars().count();
    let start = char_pos.saturating_sub(60).min(chars.len());
    let end = (char_pos + needle_chars + 60).min(chars.len()).max(start);
    let mut snippet = String::new();
    if start > 0 {
        snippet.push('…');
    }
    let slice: String = chars[start..end].iter().collect();
    snippet.push_str(&slice.split_whitespace().collect::<Vec<_>>().join(" "));
    if end < chars.len() {
        snippet.push('…');
    }
    Some(snippet)
}

fn summarize_input(input: &serde_json::Value, limit: usize) -> String {
    let text = serde_json::to_string(input).unwrap_or_else(|_| "{}".to_string());
    let compact: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = compact.chars().take(limit).collect();
    if compact.chars().count() > limit {
        format!("{truncated}…")
    } else {
        truncated
    }
}

fn render_markdown(state: &SessionState) -> String {
    let mut output = String::new();
    let title = state.title.as_deref().unwrap_or("Session");
    output.push_str(&format!("# {title}\n\n"));
    output.push_str(&format!("- Session: {}\n", state.id));
    output.push_str(&format!("- Model: {}\n", state.model));
    output.push_str(&format!("- CWD: {}\n", state.cwd));
    output.push_str(&format!("- Created: {}\n", state.created_at));
    output.push_str(&format!("- Updated: {}\n\n", state.updated_at));
    for message in &state.messages {
        let heading = match message.role {
            Role::User => "User",
            Role::Assistant => "Assistant",
            Role::System => "System",
            Role::Tool => "Tool",
        };
        let mut body = String::new();
        for block in &message.content {
            match block {
                tipple_provider::Content::Text { text } => {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        body.push_str(trimmed);
                        body.push_str("\n\n");
                    }
                }
                tipple_provider::Content::Thinking { thinking, .. } => {
                    let trimmed = thinking.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    body.push_str("> Thinking:\n");
                    for line in trimmed.lines() {
                        body.push_str(&format!("> {}\n", line.trim_end()));
                    }
                    body.push('\n');
                }
                tipple_provider::Content::ToolUse { name, input, .. } => {
                    body.push_str(&format!(
                        "- Tool call `{name}`: {}\n",
                        summarize_input(input, 120)
                    ));
                }
                tipple_provider::Content::ToolResult {
                    content, is_error, ..
                } => {
                    let preview: String = content.lines().take(4).collect::<Vec<_>>().join(" ");
                    let preview: String = preview.chars().take(200).collect();
                    let marker = if *is_error { "error" } else { "result" };
                    body.push_str(&format!("- Tool {marker}: {preview}\n"));
                }
                tipple_provider::Content::Image(image) => {
                    body.push_str(&format!("- Image: {}\n", image.media_type));
                }
            }
        }
        if body.is_empty() {
            continue;
        }
        output.push_str(&format!("## {heading}\n\n"));
        output.push_str(&body);
        if !body.ends_with("\n\n") {
            output.push('\n');
        }
    }
    output
}

fn turn_preview(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let single: String = line.chars().take(60).collect();
    if text.lines().count() > 1 || line.chars().count() > 60 {
        format!("{single}…")
    } else {
        single
    }
}

fn sanitize_message(message: &Message) -> Message {
    let content = message
        .content
        .iter()
        .map(|block| match block {
            tipple_provider::Content::Image(image) => {
                tipple_provider::Content::Image(image.sanitize_for_session())
            }
            other => other.clone(),
        })
        .collect();
    Message::new(message.role, content)
}

fn parse_summary(id: &str, contents: &str) -> Result<SessionSummary, SessionError> {
    let mut meta: Option<SessionMeta> = None;
    let mut title: Option<String> = None;
    let mut tags: Vec<String> = Vec::new();
    let mut pinned = false;
    let mut folder: Option<String> = None;
    let mut updated_at = 0u64;
    let mut message_count = 0usize;
    for line in contents.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(record) = serde_json::from_str::<SummaryLine>(line) else {
            continue;
        };
        match record.kind {
            "meta" => {
                let (Some(created_at), Some(line_id), Some(cwd), Some(model)) =
                    (record.created_at, record.id, record.cwd, record.model)
                else {
                    continue;
                };
                if meta.is_none() {
                    let label = record.label;
                    meta = Some(SessionMeta {
                        id: line_id,
                        created_at,
                        cwd,
                        model,
                        parent_id: record.parent_id,
                        origin_id: record.origin_id,
                        label: label.clone(),
                    });
                    if let Some(header_title) = record.title {
                        title = Some(header_title);
                    }
                    if let Some(value) = label {
                        if title.is_none() {
                            title = Some(value);
                        }
                    }
                    updated_at = created_at;
                }
            }
            "message" => {
                let Some(ts) = record.ts else {
                    continue;
                };
                updated_at = updated_at.max(ts);
                message_count += 1;
            }
            "usage" | "todos" | "agent_mode" => {
                if let Some(ts) = record.ts {
                    updated_at = updated_at.max(ts);
                }
            }
            "custom" => {
                let (Some(ts), Some(name), Some(data)) = (record.ts, record.name, record.data)
                else {
                    continue;
                };
                updated_at = updated_at.max(ts);
                if name == "compaction" {
                    if let Some(snapshot) = data.get("messages") {
                        if let Ok(compacted) =
                            serde_json::from_value::<Vec<Message>>(snapshot.clone())
                        {
                            message_count = compacted.len();
                        }
                    }
                }
                if name == "title" {
                    if let Some(value) = data.get("title").and_then(Value::as_str) {
                        let value = value.trim();
                        if !value.is_empty() {
                            title = Some(value.to_string());
                        }
                    }
                }
                if name == "tags" {
                    tags = data
                        .get("tags")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::trim)
                                .filter(|tag| !tag.is_empty())
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                }
                if name == "pinned" {
                    if let Some(value) = data.get("pinned").and_then(Value::as_bool) {
                        pinned = value;
                    }
                }
                if name == "folder" {
                    folder = data
                        .get("folder")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|folder| !folder.is_empty())
                        .map(str::to_string);
                }
            }
            _ => continue,
        }
    }
    let meta =
        meta.ok_or_else(|| SessionError::Parse(format!("session {id} is missing metadata")))?;
    Ok(SessionSummary {
        id: id.to_string(),
        created_at: meta.created_at,
        updated_at,
        cwd: meta.cwd,
        model: meta.model,
        parent_id: meta.parent_id,
        origin_id: meta.origin_id,
        label: meta.label,
        title,
        tags,
        pinned,
        folder,
        message_count,
    })
}

fn migrate_contents(contents: &str) -> String {
    let mut out = String::with_capacity(contents.len() + 16);
    let mut migrated_header = false;
    for line in contents.lines() {
        let trimmed = line.trim();
        if !migrated_header && !trimmed.is_empty() {
            if let Ok(mut value) = serde_json::from_str::<Value>(trimmed) {
                if value.get("type").and_then(Value::as_str) == Some("meta") {
                    let current = value
                        .get("version")
                        .and_then(Value::as_u64)
                        .unwrap_or_default();
                    if current >= SESSION_SCHEMA_VERSION as u64 {
                        out.push_str(line);
                        out.push('\n');
                        migrated_header = true;
                        continue;
                    }
                    if let Some(map) = value.as_object_mut() {
                        map.insert("version".to_string(), Value::from(SESSION_SCHEMA_VERSION));
                        if let Ok(rewritten) = serde_json::to_string(&value) {
                            out.push_str(&rewritten);
                            out.push('\n');
                            migrated_header = true;
                            continue;
                        }
                    }
                }
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    let _ = migrated_header;
    out
}

fn compact_contents(contents: &str) -> Result<String, SessionError> {
    let migrated = migrate_contents(contents);
    let lines: Vec<&str> = migrated.lines().collect();
    let mut last_compaction: Option<usize> = None;
    let mut last_usage: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        match serde_json::from_str::<RawLine>(line) {
            Ok(RawLine::Custom { name, data, .. }) if name == "compaction" => {
                if data
                    .get("messages")
                    .cloned()
                    .and_then(|value| serde_json::from_value::<Vec<Message>>(value).ok())
                    .is_some()
                {
                    last_compaction = Some(index);
                }
            }
            Ok(RawLine::Usage { .. }) => last_usage = Some(index),
            _ => {}
        }
    }
    let mut out: Vec<String> = Vec::new();
    let mut messages = 0usize;
    for (index, line) in lines.iter().enumerate() {
        let parsed = serde_json::from_str::<RawLine>(line);
        match parsed {
            Ok(RawLine::Message { .. }) => {
                if last_compaction.map(|at| index < at).unwrap_or(false) {
                    continue;
                }
                messages += 1;
                out.push(line.to_string());
            }
            Ok(RawLine::Custom { ts, name, data }) if name == "compaction" => {
                if last_compaction != Some(index) {
                    continue;
                }
                let Some(snapshot) = data
                    .get("messages")
                    .cloned()
                    .and_then(|value| serde_json::from_value::<Vec<Message>>(value).ok())
                else {
                    continue;
                };
                for message in snapshot {
                    let entry = RawLine::Message { ts, message };
                    let line = serde_json::to_string(&entry)
                        .map_err(|err| SessionError::Parse(err.to_string()))?;
                    messages += 1;
                    out.push(line);
                }
            }
            Ok(RawLine::Usage { .. }) => {
                if last_usage != Some(index) {
                    continue;
                }
                out.push(line.to_string());
            }
            Ok(_) => out.push(line.to_string()),
            Err(_) => continue,
        }
    }
    let mut compacted = drop_stale_bookmarks(out, messages).join("\n");
    compacted.push('\n');
    Ok(compacted)
}

fn parse_state(id: &str, contents: &str) -> Result<SessionState, SessionError> {
    let lines: Vec<&str> = contents
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let mut meta: Option<SessionMeta> = None;
    let mut messages = Vec::new();
    let mut usage = TokenUsage::default();
    let mut cost_usd: Option<f64> = None;
    let mut title: Option<String> = None;
    let mut agent_mode: Option<String> = None;
    let mut tags: Vec<String> = Vec::new();
    let mut pinned = false;
    let mut folder: Option<String> = None;
    let mut bookmarks: Vec<SessionBookmark> = Vec::new();
    let mut todos: Vec<SessionTodo> = Vec::new();
    let mut updated_at = 0u64;
    let mut schema_version = 1u32;
    for line in lines.iter() {
        match serde_json::from_str::<RawLine>(line) {
            Ok(RawLine::Meta {
                id: line_id,
                created_at,
                cwd,
                model,
                parent_id,
                title: header_title,
                origin_id: header_origin,
                label: header_label,
                version: header_version,
            }) => {
                if meta.is_none() {
                    schema_version = header_version.unwrap_or(1);
                    meta = Some(SessionMeta {
                        id: line_id,
                        created_at,
                        cwd,
                        model,
                        parent_id,
                        origin_id: header_origin.clone(),
                        label: header_label.clone(),
                    });
                    if let Some(header_title) = header_title {
                        title = Some(header_title);
                    }
                    if let Some(value) = header_label {
                        if title.is_none() {
                            title = Some(value);
                        }
                    }
                    updated_at = created_at;
                }
            }
            Ok(RawLine::Message { ts, message }) => {
                updated_at = updated_at.max(ts);
                messages.push(message);
            }
            Ok(RawLine::Usage {
                ts,
                usage: record_usage,
                cost_usd: record_cost,
            }) => {
                updated_at = updated_at.max(ts);
                usage = record_usage;
                if record_cost.is_some() {
                    cost_usd = record_cost;
                }
            }
            Ok(RawLine::Custom { ts, name, data }) => {
                updated_at = updated_at.max(ts);
                if name == "compaction" {
                    if let Some(snapshot) = data.get("messages") {
                        if let Ok(compacted) =
                            serde_json::from_value::<Vec<Message>>(snapshot.clone())
                        {
                            messages = compacted;
                        }
                    }
                }
                if name == "title" {
                    if let Some(value) = data.get("title").and_then(Value::as_str) {
                        let value = value.trim();
                        if !value.is_empty() {
                            title = Some(value.to_string());
                        }
                    }
                }
                if name == "tags" {
                    tags = data
                        .get("tags")
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::trim)
                                .filter(|tag| !tag.is_empty())
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                }
                if name == "pinned" {
                    if let Some(value) = data.get("pinned").and_then(Value::as_bool) {
                        pinned = value;
                    }
                }
                if name == "folder" {
                    folder = data
                        .get("folder")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|folder| !folder.is_empty())
                        .map(str::to_string);
                }
                if name == "bookmark" {
                    if let Some(index) = data.get("message_index").and_then(Value::as_u64) {
                        let label = data
                            .get("label")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .trim()
                            .to_string();
                        bookmarks.retain(|item| item.message_index != index as usize);
                        bookmarks.push(SessionBookmark {
                            message_index: index as usize,
                            label,
                        });
                    }
                }
                if name == "bookmark_remove" {
                    if let Some(index) = data.get("message_index").and_then(Value::as_u64) {
                        bookmarks.retain(|item| item.message_index != index as usize);
                    }
                }
            }
            Ok(RawLine::Todos { ts, items }) => {
                updated_at = updated_at.max(ts);
                todos = items;
            }
            Ok(RawLine::AgentMode { ts, mode }) => {
                updated_at = updated_at.max(ts);
                if !mode.trim().is_empty() {
                    agent_mode = Some(mode);
                }
            }
            Err(_) => continue,
        }
    }
    let meta =
        meta.ok_or_else(|| SessionError::Parse(format!("session {id} is missing metadata")))?;
    Ok(SessionState {
        schema_version,
        id: id.to_string(),
        created_at: meta.created_at,
        updated_at,
        cwd: meta.cwd,
        model: meta.model,
        parent_id: meta.parent_id,
        origin_id: meta.origin_id,
        label: meta.label,
        title,
        agent_mode,
        tags,
        pinned,
        folder,
        bookmarks,
        messages,
        todos,
        usage,
        cost_usd,
    })
}

thread_local! {
    static HELD_SESSION_LOCKS: RefCell<HashSet<PathBuf>> = RefCell::new(HashSet::new());
}

struct SessionLock {
    path: Option<PathBuf>,
    file: Option<File>,
}

impl Drop for SessionLock {
    fn drop(&mut self) {
        if let (Some(path), Some(file)) = (self.path.as_ref(), self.file.as_ref()) {
            let _ = file.unlock();
            let _ = HELD_SESSION_LOCKS.with(|held| held.borrow_mut().remove(path));
        }
    }
}

fn lock_path(path: &Path) -> PathBuf {
    path.with_extension("jsonl.lock")
}

fn lock_session(path: &Path) -> Result<SessionLock, SessionError> {
    if HELD_SESSION_LOCKS.with(|held| held.borrow().contains(path)) {
        return Ok(SessionLock {
            path: None,
            file: None,
        });
    }
    let lock_file_path = lock_path(path);
    if let Some(parent) = lock_file_path.parent() {
        fs::create_dir_all(parent).map_err(|err| SessionError::Io(err.to_string()))?;
    }
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&lock_file_path)
        .map_err(|err| SessionError::Io(err.to_string()))?;
    file.lock()
        .map_err(|err| SessionError::Io(err.to_string()))?;
    HELD_SESSION_LOCKS.with(|held| held.borrow_mut().insert(path.to_path_buf()));
    Ok(SessionLock {
        path: Some(path.to_path_buf()),
        file: Some(file),
    })
}

fn ensure_trailing_newline(path: &Path) -> Result<(), SessionError> {
    let metadata = fs::metadata(path).map_err(|err| SessionError::Io(err.to_string()))?;
    if metadata.len() == 0 {
        return Ok(());
    }
    let mut file = File::open(path).map_err(|err| SessionError::Io(err.to_string()))?;
    file.seek(SeekFrom::End(-1))
        .map_err(|err| SessionError::Io(err.to_string()))?;
    let mut last = [0u8; 1];
    file.read_exact(&mut last)
        .map_err(|err| SessionError::Io(err.to_string()))?;
    if last[0] != b'\n' {
        let mut append = OpenOptions::new()
            .append(true)
            .open(path)
            .map_err(|err| SessionError::Io(err.to_string()))?;
        append
            .write_all(b"\n")
            .map_err(|err| SessionError::Io(err.to_string()))?;
        append
            .sync_data()
            .map_err(|err| SessionError::Io(err.to_string()))?;
    }
    Ok(())
}

fn replace_contents(path: &Path, contents: &str) -> Result<(), SessionError> {
    let temp = path.with_extension("jsonl.tmp");
    let mut file = File::create(&temp).map_err(|err| SessionError::Io(err.to_string()))?;
    if let Err(err) = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&temp);
        return Err(SessionError::Io(err.to_string()));
    }
    drop(file);
    if let Err(err) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(SessionError::Io(err.to_string()));
    }
    if let Some(parent) = path.parent() {
        if let Ok(dir) = File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}

fn drop_stale_bookmarks(lines: Vec<String>, message_count: usize) -> Vec<String> {
    lines
        .into_iter()
        .filter(|line| {
            let Ok(RawLine::Custom { name, data, .. }) = serde_json::from_str::<RawLine>(line)
            else {
                return true;
            };
            if name != "bookmark" {
                return true;
            }
            match data.get("message_index").and_then(Value::as_u64) {
                Some(index) => (index as usize) < message_count,
                None => true,
            }
        })
        .collect()
}

fn append_line(path: &Path, value: &impl Serialize) -> Result<(), SessionError> {
    let _lock = lock_session(path)?;
    ensure_trailing_newline(path)?;
    let mut line =
        serde_json::to_string(value).map_err(|err| SessionError::Parse(err.to_string()))?;
    line.push('\n');
    let mut file = OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(|err| SessionError::Io(err.to_string()))?;
    file.write_all(line.as_bytes())
        .map_err(|err| SessionError::Io(err.to_string()))?;
    file.sync_data()
        .map_err(|err| SessionError::Io(err.to_string()))?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct Session {
    store: SessionStore,
    meta: SessionMeta,
}

impl Session {
    pub fn id(&self) -> &str {
        &self.meta.id
    }

    pub fn meta(&self) -> &SessionMeta {
        &self.meta
    }

    pub fn path(&self) -> PathBuf {
        self.store.session_path(&self.meta.id)
    }

    pub fn append_event(&self, event: &SessionEvent) -> Result<(), SessionError> {
        append_line(&self.path(), event)?;
        self.store.refresh_index_session(&self.meta.id);
        Ok(())
    }

    pub fn append_message(&self, message: &Message) -> Result<(), SessionError> {
        self.append_event(&SessionEvent::message(sanitize_message(message)))
    }

    pub fn append_usage(
        &self,
        usage: &TokenUsage,
        cost_usd: Option<f64>,
    ) -> Result<(), SessionError> {
        self.append_event(&SessionEvent::usage(usage.clone(), cost_usd))
    }

    pub fn state(&self) -> Result<SessionState, SessionError> {
        self.store.load(&self.meta.id)
    }

    pub fn truncate_messages(&self, keep: usize) -> Result<usize, SessionError> {
        let path = self.path();
        let _lock = lock_session(&path)?;
        let contents =
            fs::read_to_string(&path).map_err(|err| SessionError::Io(err.to_string()))?;
        let mut kept_lines: Vec<String> = Vec::new();
        let mut seen_messages = 0usize;
        let mut removed = 0usize;
        for line in contents.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let is_message = matches!(
                serde_json::from_str::<RawLine>(line),
                Ok(RawLine::Message { .. })
            );
            if is_message {
                seen_messages += 1;
                if seen_messages > keep {
                    removed += 1;
                    continue;
                }
            }
            kept_lines.push(line.to_string());
        }
        if removed == 0 {
            return Ok(0);
        }
        let kept_lines = drop_stale_bookmarks(kept_lines, seen_messages - removed);
        let mut rewritten = kept_lines.join("\n");
        rewritten.push('\n');
        replace_contents(&path, &rewritten)?;
        self.store.refresh_index_session(&self.meta.id);
        Ok(removed)
    }

    pub fn truncate_user_messages(&self, keep_user_messages: usize) -> Result<usize, SessionError> {
        let path = self.path();
        let _lock = lock_session(&path)?;
        let contents =
            fs::read_to_string(&path).map_err(|err| SessionError::Io(err.to_string()))?;
        let mut kept_lines: Vec<String> = Vec::new();
        let mut seen_users = 0usize;
        let mut removed = 0usize;
        let mut cutoff = false;
        for line in contents.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(RawLine::Message { message, .. }) = serde_json::from_str::<RawLine>(line) else {
                kept_lines.push(line.to_string());
                continue;
            };
            if cutoff {
                removed += 1;
                continue;
            }
            if message.role == Role::User {
                seen_users += 1;
                if seen_users > keep_user_messages {
                    cutoff = true;
                    removed += 1;
                    continue;
                }
            }
            kept_lines.push(line.to_string());
        }
        if removed == 0 {
            return Ok(0);
        }
        let kept_messages = kept_lines
            .iter()
            .filter(|line| {
                matches!(
                    serde_json::from_str::<RawLine>(line),
                    Ok(RawLine::Message { .. })
                )
            })
            .count();
        let kept_lines = drop_stale_bookmarks(kept_lines, kept_messages);
        let mut rewritten = kept_lines.join("\n");
        rewritten.push('\n');
        replace_contents(&path, &rewritten)?;
        self.store.refresh_index_session(&self.meta.id);
        Ok(removed)
    }

    pub fn turns(&self) -> Result<Vec<SessionTurn>, SessionError> {
        let contents =
            fs::read_to_string(self.path()).map_err(|err| SessionError::Io(err.to_string()))?;
        let mut turns: Vec<SessionTurn> = Vec::new();
        for line in contents.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(RawLine::Message { ts, message }) = serde_json::from_str::<RawLine>(line) else {
                continue;
            };
            if message.role == Role::User {
                turns.push(SessionTurn {
                    index: turns.len() + 1,
                    ts,
                    preview: turn_preview(&message.text()),
                    messages: 1,
                });
            } else if let Some(turn) = turns.last_mut() {
                turn.messages += 1;
            }
        }
        Ok(turns)
    }

    pub fn rewind_to_turn(&self, keep_turns: usize) -> Result<RewindOutcome, SessionError> {
        let path = self.path();
        let _lock = lock_session(&path)?;
        let contents =
            fs::read_to_string(&path).map_err(|err| SessionError::Io(err.to_string()))?;
        let mut kept: Vec<String> = Vec::new();
        let mut message_index = 0usize;
        let mut user_count = 0usize;
        let mut cut: Option<usize> = None;
        let mut cutoff_ts: Option<u64> = None;
        let mut removed_messages = 0usize;
        let mut removed_turns = 0usize;
        for line in contents.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(RawLine::Message { ts, message }) = serde_json::from_str::<RawLine>(line) else {
                kept.push(line.to_string());
                continue;
            };
            let is_user = message.role == Role::User;
            if cut.is_none() && (keep_turns == 0 || (is_user && user_count == keep_turns)) {
                cut = Some(message_index);
                cutoff_ts = Some(ts);
            }
            message_index += 1;
            if cut.is_some() {
                removed_messages += 1;
                if is_user {
                    removed_turns += 1;
                }
                continue;
            }
            if is_user {
                user_count += 1;
            }
            kept.push(line.to_string());
        }
        if removed_messages == 0 {
            return Ok(RewindOutcome {
                kept_turns: user_count,
                removed_turns: 0,
                removed_messages: 0,
                cutoff_ts: None,
            });
        }
        let mut rewritten = drop_stale_bookmarks(kept, message_index - removed_messages).join("\n");
        rewritten.push('\n');
        replace_contents(&path, &rewritten)?;
        self.append_event(&SessionEvent::custom(
            "session_rewind",
            serde_json::json!({
                "kept_turns": user_count,
                "removed_turns": removed_turns,
                "removed_messages": removed_messages,
                "cutoff_ts": cutoff_ts,
            }),
        ))?;
        self.store.refresh_index_session(&self.meta.id);
        Ok(RewindOutcome {
            kept_turns: user_count,
            removed_turns,
            removed_messages,
            cutoff_ts,
        })
    }

    pub fn messages(&self) -> Result<Vec<SessionMessage>, SessionError> {
        let contents =
            fs::read_to_string(self.path()).map_err(|err| SessionError::Io(err.to_string()))?;
        let mut messages: Vec<SessionMessage> = Vec::new();
        for line in contents.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(RawLine::Message { ts, message }) = serde_json::from_str::<RawLine>(line) else {
                continue;
            };
            messages.push(SessionMessage {
                index: messages.len() + 1,
                ts,
                role: message.role,
                preview: turn_preview(&message.text()),
            });
        }
        Ok(messages)
    }

    pub fn revert_to_message(&self, keep_messages: usize) -> Result<RevertOutcome, SessionError> {
        let path = self.path();
        let _lock = lock_session(&path)?;
        let contents =
            fs::read_to_string(&path).map_err(|err| SessionError::Io(err.to_string()))?;
        let mut kept: Vec<String> = Vec::new();
        let mut message_index = 0usize;
        let mut removed_messages = 0usize;
        let mut last_kept_ts: Option<u64> = None;
        for line in contents.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(RawLine::Message { ts, .. }) = serde_json::from_str::<RawLine>(line) else {
                kept.push(line.to_string());
                continue;
            };
            message_index += 1;
            if message_index > keep_messages {
                removed_messages += 1;
                continue;
            }
            last_kept_ts = Some(ts);
            kept.push(line.to_string());
        }
        let kept_messages = message_index - removed_messages;
        if removed_messages == 0 {
            return Ok(RevertOutcome {
                kept_messages,
                removed_messages: 0,
                cutoff_ts: None,
            });
        }
        let cutoff_ts = Some(last_kept_ts.unwrap_or(0));
        let mut rewritten = drop_stale_bookmarks(kept, kept_messages).join("\n");
        rewritten.push('\n');
        replace_contents(&path, &rewritten)?;
        self.append_event(&SessionEvent::custom(
            "session_revert",
            serde_json::json!({
                "kept_messages": kept_messages,
                "removed_messages": removed_messages,
                "cutoff_ts": cutoff_ts,
            }),
        ))?;
        self.store.refresh_index_session(&self.meta.id);
        Ok(RevertOutcome {
            kept_messages,
            removed_messages,
            cutoff_ts,
        })
    }

    pub fn set_todos(&self, items: &[SessionTodo]) -> Result<(), SessionError> {
        self.append_event(&SessionEvent::todos(items.to_vec()))
    }

    pub fn set_agent_mode(&self, mode: &str) -> Result<(), SessionError> {
        let mode = mode.trim();
        if mode.is_empty() {
            return Ok(());
        }
        self.append_event(&SessionEvent::agent_mode(mode))
    }

    pub fn set_title(&self, title: &str) -> Result<(), SessionError> {
        let title = title.trim();
        if title.is_empty() {
            return Ok(());
        }
        self.append_event(&SessionEvent::custom(
            "title",
            serde_json::json!({"title": title}),
        ))
    }

    pub fn title(&self) -> Result<Option<String>, SessionError> {
        Ok(self.state()?.title)
    }

    pub fn set_tags(&self, tags: &[String]) -> Result<(), SessionError> {
        let mut clean: Vec<String> = Vec::new();
        for tag in tags {
            let tag = tag.trim().trim_start_matches('#').to_string();
            if !tag.is_empty() && !clean.iter().any(|existing| existing == &tag) {
                clean.push(tag);
            }
        }
        self.append_event(&SessionEvent::custom(
            "tags",
            serde_json::json!({"tags": clean}),
        ))
    }

    pub fn set_pinned(&self, pinned: bool) -> Result<(), SessionError> {
        self.append_event(&SessionEvent::custom(
            "pinned",
            serde_json::json!({"pinned": pinned}),
        ))
    }

    pub fn set_folder(&self, folder: Option<&str>) -> Result<(), SessionError> {
        let folder = folder.map(str::trim).filter(|value| !value.is_empty());
        self.append_event(&SessionEvent::custom(
            "folder",
            serde_json::json!({"folder": folder}),
        ))
    }

    pub fn add_bookmark(&self, message_index: usize, label: &str) -> Result<(), SessionError> {
        let state = self.state()?;
        if message_index >= state.messages.len() {
            return Err(SessionError::InvalidBookmark(format!(
                "message index {message_index} is out of range for session {} ({} message(s))",
                self.meta.id,
                state.messages.len()
            )));
        }
        self.append_event(&SessionEvent::custom(
            "bookmark",
            serde_json::json!({"message_index": message_index, "label": label.trim()}),
        ))
    }

    pub fn remove_bookmark(&self, message_index: usize) -> Result<(), SessionError> {
        let state = self.state()?;
        if !state
            .bookmarks
            .iter()
            .any(|bookmark| bookmark.message_index == message_index)
        {
            return Err(SessionError::InvalidBookmark(format!(
                "message {message_index} has no bookmark in session {}",
                self.meta.id
            )));
        }
        self.append_event(&SessionEvent::custom(
            "bookmark_remove",
            serde_json::json!({"message_index": message_index}),
        ))
    }

    pub fn store(&self) -> &SessionStore {
        &self.store
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use tipple_provider::{Content, Role};

    static TEST_DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new(label: &str) -> Self {
            let id = TEST_DIRS.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "tipple-session-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn sample_messages() -> Vec<Message> {
        vec![
            Message::user("hello"),
            Message::new(
                Role::Assistant,
                vec![
                    Content::text("checking"),
                    Content::tool_use("call_1", "shell", serde_json::json!({"command": "ls"})),
                ],
            ),
            Message::new(
                Role::Tool,
                vec![Content::tool_result("call_1", "file.txt", false)],
            ),
        ]
    }

    #[test]
    fn round_trip_round_trips_messages_and_usage() {
        let dir = TestDir::new("roundtrip");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/tmp/project", "claude-sonnet-4-5").unwrap();
        for message in sample_messages() {
            session.append_message(&message).unwrap();
        }
        session
            .append_usage(
                &TokenUsage {
                    input_tokens: 100,
                    output_tokens: 50,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 10,
                },
                Some(0.01),
            )
            .unwrap();
        let state = store.load(session.id()).unwrap();
        assert_eq!(state.id, session.id());
        assert_eq!(state.cwd, "/tmp/project");
        assert_eq!(state.model, "claude-sonnet-4-5");
        assert_eq!(state.messages, sample_messages());
        assert_eq!(state.usage.input_tokens, 100);
        assert_eq!(state.usage.output_tokens, 50);
        assert_eq!(state.cost_usd, Some(0.01));
        assert!(state.updated_at >= state.created_at);
        assert!(session.path().exists());
    }

    #[test]
    fn list_orders_by_last_used_descending() {
        let dir = TestDir::new("list");
        let store = SessionStore::new(&dir.path);
        let first = store.create("a", "m1").unwrap();
        let second = store.create("b", "m2").unwrap();
        let third = store.create("c", "m3").unwrap();
        let base = first.meta().created_at;
        first
            .append_event(&SessionEvent::message(Message::user("one")).with_ts(base + 1_000))
            .unwrap();
        second
            .append_event(&SessionEvent::message(Message::user("two")).with_ts(base + 3_000))
            .unwrap();
        third
            .append_event(&SessionEvent::message(Message::user("three")).with_ts(base + 2_000))
            .unwrap();
        let listed = store.list().unwrap();
        let ids: Vec<&str> = listed.iter().map(|summary| summary.id.as_str()).collect();
        assert_eq!(ids, vec![second.id(), third.id(), first.id()]);
        assert_eq!(listed[0].message_count, 1);
        assert_eq!(listed[1].cwd, "c");
    }

    #[test]
    fn list_summary_matches_loaded_state() {
        let dir = TestDir::new("list-summary");
        let store = SessionStore::new(&dir.path);
        let session = store.create("proj", "model").unwrap();
        session.append_message(&Message::user("old one")).unwrap();
        session
            .append_message(&Message::assistant("old reply"))
            .unwrap();
        session
            .append_event(&SessionEvent::custom(
                "title",
                serde_json::json!({"title": "  Renamed  "}),
            ))
            .unwrap();
        session
            .append_event(&SessionEvent::custom(
                "tags",
                serde_json::json!({"tags": ["perf", " ", "list"]}),
            ))
            .unwrap();
        session
            .append_event(&SessionEvent::custom(
                "pinned",
                serde_json::json!({"pinned": true}),
            ))
            .unwrap();
        session
            .append_event(&SessionEvent::custom(
                "folder",
                serde_json::json!({"folder": "work"}),
            ))
            .unwrap();
        let compacted = vec![Message::user("summary"), Message::user("recent")];
        session
            .append_event(&SessionEvent::custom(
                "compaction",
                serde_json::json!({"messages": compacted}),
            ))
            .unwrap();
        session
            .append_message(&Message::assistant("after"))
            .unwrap();
        let path = session.path();
        let mut contents = fs::read_to_string(&path).unwrap();
        contents.push_str("{\"type\":\"message\",\"ts\":1");
        fs::write(&path, contents).unwrap();
        let state = store.load(session.id()).unwrap();
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        let summary = &listed[0];
        assert_eq!(summary.id, state.id);
        assert_eq!(summary.created_at, state.created_at);
        assert_eq!(summary.updated_at, state.updated_at);
        assert_eq!(summary.cwd, state.cwd);
        assert_eq!(summary.model, state.model);
        assert_eq!(summary.parent_id, state.parent_id);
        assert_eq!(summary.origin_id, state.origin_id);
        assert_eq!(summary.label, state.label);
        assert_eq!(summary.title, state.title);
        assert_eq!(summary.tags, state.tags);
        assert_eq!(summary.pinned, state.pinned);
        assert_eq!(summary.folder, state.folder);
        assert_eq!(summary.message_count, state.messages.len());
        assert_eq!(summary.title.as_deref(), Some("Renamed"));
        assert_eq!(summary.tags, vec!["perf".to_string(), "list".to_string()]);
        assert_eq!(summary.message_count, 3);
    }

    #[test]
    fn resume_returns_continuable_state() {
        let dir = TestDir::new("resume");
        let store = SessionStore::new(&dir.path);
        let session = store.create("proj", "model").unwrap();
        session.append_message(&Message::user("first")).unwrap();
        let resumed = store.resume(session.id()).unwrap();
        assert_eq!(resumed.messages.len(), 1);
        assert_eq!(resumed.messages[0].text(), "first");
        session
            .append_message(&Message::assistant("second"))
            .unwrap();
        let reloaded = store.load(session.id()).unwrap();
        assert_eq!(reloaded.messages.len(), 2);
    }

    #[test]
    fn truncated_last_line_is_tolerated() {
        let dir = TestDir::new("truncated");
        let store = SessionStore::new(&dir.path);
        let session = store.create("proj", "model").unwrap();
        session.append_message(&Message::user("keep me")).unwrap();
        let path = session.path();
        let mut contents = fs::read_to_string(&path).unwrap();
        contents.push_str("{\"type\":\"message\",\"ts\":123,\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"cut");
        fs::write(&path, contents).unwrap();
        let state = store.load(session.id()).unwrap();
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].text(), "keep me");
    }

    #[test]
    fn append_after_truncated_line_keeps_parsing() {
        let dir = TestDir::new("append-after-truncation");
        let store = SessionStore::new(&dir.path);
        let session = store.create("proj", "model").unwrap();
        session.append_message(&Message::user("first")).unwrap();
        let path = session.path();
        let mut contents = fs::read_to_string(&path).unwrap();
        contents.push_str("{\"type\":\"message\",\"ts\":1");
        fs::write(&path, contents).unwrap();
        session.append_message(&Message::user("second")).unwrap();
        let state = store.load(session.id()).unwrap();
        assert!(state
            .messages
            .iter()
            .any(|message| message.text() == "first"));
        assert!(state
            .messages
            .iter()
            .any(|message| message.text() == "second"));
    }

    #[test]
    fn delete_removes_session() {
        let dir = TestDir::new("delete");
        let store = SessionStore::new(&dir.path);
        let session = store.create("proj", "model").unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
        store.delete(session.id()).unwrap();
        assert!(matches!(
            store.load(session.id()),
            Err(SessionError::NotFound(_))
        ));
        assert!(matches!(
            store.delete(session.id()),
            Err(SessionError::NotFound(_))
        ));
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn invalid_ids_are_rejected() {
        let dir = TestDir::new("ids");
        let store = SessionStore::new(&dir.path);
        assert!(matches!(
            store.load("../escape"),
            Err(SessionError::InvalidId(_))
        ));
        assert!(matches!(
            store.delete("a/b"),
            Err(SessionError::InvalidId(_))
        ));
        assert!(matches!(
            store.create_with_id("bad id", "cwd", "model"),
            Err(SessionError::InvalidId(_))
        ));
    }

    #[test]
    fn compaction_snapshot_replaces_history_on_resume() {
        let dir = TestDir::new("compaction");
        let store = SessionStore::new(&dir.path);
        let session = store.create("proj", "model").unwrap();
        session.append_message(&Message::user("old one")).unwrap();
        session
            .append_message(&Message::assistant("old reply"))
            .unwrap();
        session.append_message(&Message::user("recent")).unwrap();
        let compacted = vec![
            Message::user("summary of earlier turns"),
            Message::user("recent"),
        ];
        session
            .append_event(&SessionEvent::custom(
                "compaction",
                serde_json::json!({"saved_tokens": 42, "messages": compacted}),
            ))
            .unwrap();
        session
            .append_message(&Message::assistant("after"))
            .unwrap();
        let state = store.resume(session.id()).unwrap();
        assert_eq!(state.messages.len(), 3);
        assert_eq!(state.messages[0].text(), "summary of earlier turns");
        assert_eq!(state.messages[1].text(), "recent");
        assert_eq!(state.messages[2].text(), "after");
    }

    #[test]
    fn child_sessions_record_parent_id() {
        let dir = TestDir::new("child");
        let store = SessionStore::new(&dir.path);
        let parent = store.create("proj", "model").unwrap();
        let child = store
            .create_child("proj", "child-model", parent.id())
            .unwrap();
        let state = store.load(child.id()).unwrap();
        assert_eq!(state.parent_id.as_deref(), Some(parent.id()));
        assert_eq!(state.model, "child-model");
        let parent_state = store.load(parent.id()).unwrap();
        assert_eq!(parent_state.parent_id, None);
    }

    #[test]
    fn search_matches_case_insensitively_with_filters_and_snippets() {
        let dir = TestDir::new("search");
        let store = SessionStore::new(&dir.path);
        let alpha = store.create("/work/alpha", "model-a").unwrap();
        alpha
            .append_message(&Message::user("Please fix the Login Bug now"))
            .unwrap();
        alpha
            .append_message(&Message::assistant("I will inspect login flow"))
            .unwrap();
        alpha.set_title("Login bug fix").unwrap();
        let beta = store.create("/work/beta", "model-b").unwrap();
        beta.append_message(&Message::user("unrelated content"))
            .unwrap();
        let results = store.search("login bug").unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].session_id, alpha.id());
        assert_eq!(results[0].title.as_deref(), Some("Login bug fix"));
        assert!(results[0].snippet.contains("Login Bug"));
        assert!(results[0].last_used >= alpha.meta().created_at);
        let filtered = store
            .search_with(
                "login",
                &SessionSearchFilter {
                    cwd: Some("/work/alpha".to_string()),
                    model: Some("model-a".to_string()),
                    since: Some(alpha.meta().created_at),
                },
            )
            .unwrap();
        assert_eq!(filtered.len(), 1);
        let wrong = store
            .search_with(
                "login",
                &SessionSearchFilter {
                    cwd: Some("/work/beta".to_string()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(wrong.is_empty());
        assert!(store.search("missing phrase").unwrap().is_empty());
        assert!(store.search("   ").unwrap().is_empty());
    }

    #[test]
    fn export_import_round_trip_and_markdown() {
        let dir = TestDir::new("export");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/project", "model-x").unwrap();
        session
            .append_message(&Message::user("inspect main"))
            .unwrap();
        session
            .append_message(&Message::new(
                Role::Assistant,
                vec![
                    Content::text("checking the file"),
                    Content::tool_use("call_1", "shell", serde_json::json!({"command": "ls"})),
                ],
            ))
            .unwrap();
        session
            .append_message(&Message::new(
                Role::Tool,
                vec![Content::tool_result("call_1", "file.txt", false)],
            ))
            .unwrap();
        session
            .append_usage(
                &TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                },
                Some(0.001),
            )
            .unwrap();
        session.set_title("Inspect main").unwrap();
        session.set_agent_mode("plan").unwrap();
        let json = store.export_json(session.id()).unwrap();
        assert!(json.contains("inspect main"));
        let exported_path = dir.path.join("export.json");
        store.export_json_to(session.id(), &exported_path).unwrap();
        let imported = store.import_json_from(&exported_path).unwrap();
        assert_ne!(imported.id(), session.id());
        let state = store.load(imported.id()).unwrap();
        assert_eq!(state.title.as_deref(), Some("Inspect main"));
        assert_eq!(state.model, "model-x");
        assert_eq!(state.cwd, "/work/project");
        assert_eq!(state.messages.len(), 3);
        assert_eq!(state.messages[0].text(), "inspect main");
        assert_eq!(state.usage.input_tokens, 10);
        assert_eq!(state.cost_usd, Some(0.001));
        assert_eq!(state.agent_mode.as_deref(), Some("plan"));
        let mut legacy: serde_json::Value = serde_json::from_str(&json).unwrap();
        legacy.as_object_mut().unwrap().remove("agent_mode");
        let legacy_import = store.import_json(&legacy.to_string()).unwrap();
        assert_eq!(
            store.load(legacy_import.id()).unwrap().agent_mode,
            None,
            "an export without agent_mode should still import"
        );
        let markdown = store.export_markdown(session.id()).unwrap();
        assert!(markdown.contains("# Inspect main"));
        assert!(markdown.contains("## User"));
        assert!(markdown.contains("## Assistant"));
        assert!(markdown.contains("Tool call `shell`"));
        assert!(markdown.contains("inspect main"));
        let md_path = dir.path.join("session.md");
        store.export_markdown_to(session.id(), &md_path).unwrap();
        assert!(std::fs::read_to_string(md_path)
            .unwrap()
            .contains("## User"));
    }

    #[test]
    fn markdown_export_keeps_thinking_blocks_and_skips_empty_messages() {
        let dir = TestDir::new("markdown-thinking");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/project", "model-x").unwrap();
        session
            .append_message(&Message::new(
                Role::Assistant,
                vec![
                    Content::thinking("checking the tests first\nsecond line"),
                    Content::text("running the suite"),
                ],
            ))
            .unwrap();
        session
            .append_message(&Message::new(
                Role::Assistant,
                vec![Content::thinking("   ")],
            ))
            .unwrap();
        let markdown = store.export_markdown(session.id()).unwrap();
        assert!(markdown.contains("> Thinking:\n> checking the tests first\n> second line\n"));
        assert!(markdown.contains("running the suite"));
        assert_eq!(markdown.matches("## Assistant").count(), 1, "{markdown}");
    }

    #[test]
    fn corrupt_session_files_are_skipped_and_named() {
        let dir = TestDir::new("corrupt-session-files");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/project", "model-x").unwrap();
        session
            .append_message(&Message::user("inspect main"))
            .unwrap();
        fs::write(
            store.session_path("brokenmeta"),
            "{\"type\":\"message\",\"ts\":1,\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"half written\"}]}}\n",
        )
        .unwrap();
        fs::write(store.session_path("halfgarbage"), "{not json at all\n").unwrap();

        let summaries = store.list().unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].id, session.id());

        let (_, skipped) = store.list_with_skipped().unwrap();
        let ids: Vec<&str> = skipped.iter().map(|item| item.id.as_str()).collect();
        assert_eq!(ids, vec!["brokenmeta", "halfgarbage"]);
        assert!(skipped.iter().all(|item| !item.reason.trim().is_empty()));

        assert!(store.load("brokenmeta").is_err());
        assert_eq!(
            store.load(session.id()).unwrap().messages.len(),
            1,
            "the healthy session stays usable"
        );
    }

    #[test]
    fn delete_removes_the_session_file_and_its_index_entry() {
        let dir = TestDir::new("delete-sidecars");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/project", "model-x").unwrap();
        session
            .append_message(&Message::user("needle in the haystack"))
            .unwrap();
        store.reindex().unwrap();
        assert_eq!(store.search("needle").unwrap().len(), 1);

        store.delete(session.id()).unwrap();
        assert!(!store.session_path(session.id()).exists());
        assert!(store.list().unwrap().is_empty());
        assert!(store.search("needle").unwrap().is_empty());

        let err = store.delete(session.id()).unwrap_err();
        assert!(
            err.to_string().contains(session.id()),
            "the error names the missing session: {err}"
        );
    }

    #[test]
    fn prune_removes_old_sessions_and_respects_auto_prune_config() {
        let dir = TestDir::new("prune");
        let store = SessionStore::new(&dir.path);
        let first = store.create("proj", "model").unwrap();
        let second = store.create("proj", "model").unwrap();
        let config = tipple_config::SessionsConfig::default();
        assert!(store.auto_prune(&config).unwrap().is_empty());
        assert!(store.prune(0).unwrap().is_empty());
        let removed = store.prune_older_than(u64::MAX).unwrap();
        assert_eq!(removed.len(), 2);
        assert!(store.list().unwrap().is_empty());
        assert!(store.load(first.id()).is_err());
        assert!(store.load(second.id()).is_err());
    }

    #[test]
    fn custom_events_update_last_used() {
        let dir = TestDir::new("custom");
        let store = SessionStore::new(&dir.path);
        let session = store.create("proj", "model").unwrap();
        let timestamp = session.meta().created_at + 5_000;
        session
            .append_event(
                &SessionEvent::custom("note", serde_json::json!({"a": 1})).with_ts(timestamp),
            )
            .unwrap();
        let state = store.load(session.id()).unwrap();
        assert_eq!(state.updated_at, timestamp);
    }
    #[test]
    fn persists_todos_agent_mode_and_inspect_summary() {
        let dir = TestDir::new("state");
        let store = SessionStore::new(&dir.path);
        let session = store.create(".", "model").unwrap();
        session
            .set_todos(&[
                SessionTodo {
                    id: "1".to_string(),
                    content: "write tests".to_string(),
                    status: "in_progress".to_string(),
                    depends_on: Vec::new(),
                },
                SessionTodo {
                    id: "2".to_string(),
                    content: "ship".to_string(),
                    status: "pending".to_string(),
                    depends_on: Vec::new(),
                },
            ])
            .unwrap();
        session.set_agent_mode("plan").unwrap();
        session
            .append_usage(
                &TokenUsage {
                    input_tokens: 100,
                    output_tokens: 50,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                },
                Some(0.25),
            )
            .unwrap();
        let state = store.resume(session.id()).unwrap();
        assert_eq!(state.todos.len(), 2);
        assert_eq!(state.todos[0].status, "in_progress");
        assert_eq!(state.agent_mode.as_deref(), Some("plan"));
        let inspection = store.inspect(session.id()).unwrap();
        assert_eq!(inspection.id, session.id());
        assert_eq!(inspection.todos.len(), 2);
        assert_eq!(inspection.agent_mode.as_deref(), Some("plan"));
        assert_eq!(inspection.usage.input_tokens, 100);
        assert_eq!(inspection.cost_usd, Some(0.25));
        let _ = fs::remove_dir_all(&dir.path);
    }

    #[test]
    fn old_session_files_load_without_todos_or_mode() {
        let dir = TestDir::new("old");
        fs::create_dir_all(&dir.path).unwrap();
        let path = dir.path.join("legacy.jsonl");
        fs::write(
            &path,
            "{\"type\":\"meta\",\"id\":\"legacy\",\"created_at\":1,\"cwd\":\".\",\"model\":\"old-model\",\"parent_id\":null}\n{\"type\":\"message\",\"ts\":2,\"message\":{\"role\":\"user\",\"content\":[{\"type\":\"text\",\"text\":\"hi\"}]}}\n",
        )
        .unwrap();
        let store = SessionStore::new(&dir.path);
        let state = store.resume("legacy").unwrap();
        assert_eq!(state.messages.len(), 1);
        assert!(state.todos.is_empty());
        assert_eq!(state.agent_mode, None);
        let inspection = store.inspect("legacy").unwrap();
        assert!(inspection.todos.is_empty());
        assert_eq!(inspection.agent_mode, None);
        let _ = fs::remove_dir_all(&dir.path);
    }

    #[test]
    fn truncate_messages_keeps_prefix_and_preserves_metadata() {
        let dir = TestDir::new("truncate");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/repo", "model").unwrap();
        let id = session.id().to_string();
        session.append_message(&Message::user("one")).unwrap();
        session
            .append_message(&Message::new(Role::Assistant, vec![Content::text("two")]))
            .unwrap();
        session.append_message(&Message::user("three")).unwrap();
        session.set_title("my title").unwrap();
        assert_eq!(session.truncate_messages(1).unwrap(), 2);
        let state = store.load(&id).unwrap();
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].text(), "one");
        assert_eq!(state.title.as_deref(), Some("my title"));
        assert_eq!(session.truncate_messages(5).unwrap(), 0);
        assert_eq!(session.truncate_messages(0).unwrap(), 1);
        assert!(store.load(&id).unwrap().messages.is_empty());
    }

    #[test]
    fn truncate_messages_ignores_malformed_message_lines() {
        let dir = TestDir::new("truncate-malformed");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/repo", "model").unwrap();
        let id = session.id().to_string();
        session.append_message(&Message::user("one")).unwrap();
        session.append_message(&Message::user("two")).unwrap();
        let path = session.path();
        let mut contents = fs::read_to_string(&path).unwrap();
        contents.push_str("{\"type\":\"message\"}\n");
        fs::write(&path, contents).unwrap();
        assert_eq!(session.truncate_messages(2).unwrap(), 0);
        assert_eq!(store.load(&id).unwrap().messages.len(), 2);
        assert_eq!(session.truncate_user_messages(2).unwrap(), 0);
        assert_eq!(store.load(&id).unwrap().messages.len(), 2);
        assert_eq!(session.truncate_messages(1).unwrap(), 1);
        let state = store.load(&id).unwrap();
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.messages[0].text(), "one");
        let _ = fs::remove_dir_all(&dir.path);
    }

    #[test]
    fn failed_rewrite_keeps_the_session_intact() {
        let dir = TestDir::new("rewrite-atomic");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/repo", "model").unwrap();
        let id = session.id().to_string();
        session.append_message(&Message::user("one")).unwrap();
        session.append_message(&Message::user("two")).unwrap();
        let path = session.path();
        let before = fs::read_to_string(&path).unwrap();
        let blocked = path.with_extension("jsonl.tmp");
        fs::create_dir_all(&blocked).unwrap();
        assert!(session.truncate_messages(1).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        assert_eq!(store.load(&id).unwrap().messages.len(), 2);
        fs::remove_dir_all(&blocked).unwrap();
        assert_eq!(session.truncate_messages(1).unwrap(), 1);
        assert!(!blocked.exists());
        assert_eq!(store.load(&id).unwrap().messages.len(), 1);
    }

    #[test]
    fn tags_pins_folders_and_bookmarks_persist() {
        let dir = TestDir::new("metadata");
        let store = SessionStore::new(&dir.path);
        let first = store.create("/repo", "model").unwrap();
        let first_id = first.id().to_string();
        first
            .set_tags(&[
                "#bug".to_string(),
                "bug".to_string(),
                "".to_string(),
                "ui".to_string(),
            ])
            .unwrap();
        first.set_pinned(true).unwrap();
        first.set_folder(Some("release")).unwrap();
        first.append_message(&Message::user("one")).unwrap();
        first.append_message(&Message::assistant("two")).unwrap();
        first.append_message(&Message::assistant("three")).unwrap();
        first.add_bookmark(2, "reply two").unwrap();
        first.add_bookmark(0, "first").unwrap();
        let second = store.create("/repo", "model").unwrap();
        second.set_tags(&["ui".to_string()]).unwrap();
        let state = store.load(&first_id).unwrap();
        assert_eq!(state.tags, vec!["bug".to_string(), "ui".to_string()]);
        assert!(state.pinned);
        assert_eq!(state.folder.as_deref(), Some("release"));
        assert_eq!(state.bookmarks.len(), 2);
        assert_eq!(state.bookmarks[1].message_index, 0);
        let summaries = store.list().unwrap();
        assert_eq!(summaries[0].id, first_id);
        assert!(summaries[0].pinned);
        assert_eq!(summaries[0].folder.as_deref(), Some("release"));
        assert_eq!(summaries[0].tags, vec!["bug".to_string(), "ui".to_string()]);
        first.remove_bookmark(2).unwrap();
        first.set_folder(None).unwrap();
        first.set_pinned(false).unwrap();
        first.set_tags(&[]).unwrap();
        let state = store.load(&first_id).unwrap();
        assert_eq!(state.bookmarks.len(), 1);
        assert_eq!(state.bookmarks[0].message_index, 0);
        assert!(state.folder.is_none());
        assert!(!state.pinned);
        assert!(state.tags.is_empty());
    }

    #[test]
    fn truncate_user_messages_removes_target_turn_and_later() {
        let dir = TestDir::new("truncate-users");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/repo", "model").unwrap();
        let id = session.id().to_string();
        session.append_message(&Message::user("one")).unwrap();
        session
            .append_message(&Message::new(
                Role::Assistant,
                vec![Content::text("reply one")],
            ))
            .unwrap();
        session.append_message(&Message::user("two")).unwrap();
        session
            .append_message(&Message::new(
                Role::Assistant,
                vec![Content::text("reply two")],
            ))
            .unwrap();
        session.append_message(&Message::user("three")).unwrap();
        assert_eq!(session.truncate_user_messages(1).unwrap(), 3);
        let state = store.load(&id).unwrap();
        assert_eq!(state.messages.len(), 2);
        assert_eq!(state.messages[0].text(), "one");
        assert_eq!(state.messages[1].text(), "reply one");
        assert_eq!(session.truncate_user_messages(0).unwrap(), 2);
        assert!(store.load(&id).unwrap().messages.is_empty());
    }

    #[test]
    fn turns_list_and_rewind_keeps_earlier_turns() {
        let dir = TestDir::new("rewind");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/repo", "model").unwrap();
        let id = session.id().to_string();
        let base = 1_700_000_000_000u64;
        session
            .append_event(&SessionEvent::message(Message::user("first task")).with_ts(base + 1_000))
            .unwrap();
        session
            .append_event(
                &SessionEvent::message(Message::new(
                    Role::Assistant,
                    vec![Content::text("first reply")],
                ))
                .with_ts(base + 2_000),
            )
            .unwrap();
        session
            .append_event(
                &SessionEvent::message(Message::user("second task\nwith details"))
                    .with_ts(base + 3_000),
            )
            .unwrap();
        session
            .append_event(
                &SessionEvent::message(Message::new(
                    Role::Assistant,
                    vec![Content::text("second reply")],
                ))
                .with_ts(base + 4_000),
            )
            .unwrap();
        session
            .append_event(&SessionEvent::message(Message::user("third task")).with_ts(base + 5_000))
            .unwrap();
        let turns = session.turns().unwrap();
        assert_eq!(turns.len(), 3);
        assert_eq!(turns[0].index, 1);
        assert_eq!(turns[0].preview, "first task");
        assert_eq!(turns[0].messages, 2);
        assert_eq!(turns[0].ts, base + 1_000);
        assert_eq!(turns[1].preview, "second task…");
        assert_eq!(turns[2].messages, 1);
        let outcome = session.rewind_to_turn(1).unwrap();
        assert_eq!(outcome.kept_turns, 1);
        assert_eq!(outcome.removed_turns, 2);
        assert_eq!(outcome.removed_messages, 3);
        assert_eq!(outcome.cutoff_ts, Some(base + 3_000));
        let state = store.load(&id).unwrap();
        assert_eq!(state.messages.len(), 2);
        assert_eq!(state.messages[0].text(), "first task");
        assert_eq!(state.messages[1].text(), "first reply");
        let contents = fs::read_to_string(session.path()).unwrap();
        assert!(contents.contains("session_rewind"));
        let outcome = session.rewind_to_turn(5).unwrap();
        assert_eq!(outcome.removed_messages, 0);
        assert!(outcome.cutoff_ts.is_none());
        let outcome = session.rewind_to_turn(0).unwrap();
        assert_eq!(outcome.kept_turns, 0);
        assert_eq!(outcome.removed_messages, 2);
        assert!(store.load(&id).unwrap().messages.is_empty());
    }

    #[test]
    fn messages_list_and_revert_to_message_keeps_prefix() {
        let dir = TestDir::new("revert-message");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/repo", "model").unwrap();
        let id = session.id().to_string();
        let base = 1_700_000_000_000u64;
        session
            .append_event(&SessionEvent::message(Message::user("first task")).with_ts(base + 1_000))
            .unwrap();
        session
            .append_event(
                &SessionEvent::message(Message::new(
                    Role::Assistant,
                    vec![Content::text("first reply")],
                ))
                .with_ts(base + 2_000),
            )
            .unwrap();
        session
            .append_event(
                &SessionEvent::message(Message::user("second task")).with_ts(base + 3_000),
            )
            .unwrap();
        session
            .append_event(
                &SessionEvent::message(Message::new(
                    Role::Assistant,
                    vec![Content::text("second reply")],
                ))
                .with_ts(base + 4_000),
            )
            .unwrap();
        let messages = session.messages().unwrap();
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[0].index, 1);
        assert_eq!(messages[0].role, Role::User);
        assert_eq!(messages[0].preview, "first task");
        assert_eq!(messages[2].index, 3);
        assert_eq!(messages[2].ts, base + 3_000);
        assert_eq!(messages[3].role, Role::Assistant);
        let outcome = session.revert_to_message(2).unwrap();
        assert_eq!(outcome.kept_messages, 2);
        assert_eq!(outcome.removed_messages, 2);
        assert_eq!(outcome.cutoff_ts, Some(base + 2_000));
        let state = store.load(&id).unwrap();
        assert_eq!(state.messages.len(), 2);
        assert_eq!(state.messages[0].text(), "first task");
        assert_eq!(state.messages[1].text(), "first reply");
        let contents = fs::read_to_string(session.path()).unwrap();
        assert!(contents.contains("session_revert"));
        assert_eq!(session.messages().unwrap().len(), 2);
        let outcome = session.revert_to_message(9).unwrap();
        assert_eq!(outcome.kept_messages, 2);
        assert_eq!(outcome.removed_messages, 0);
        assert!(outcome.cutoff_ts.is_none());
        let outcome = session.revert_to_message(0).unwrap();
        assert_eq!(outcome.kept_messages, 0);
        assert_eq!(outcome.removed_messages, 2);
        assert_eq!(outcome.cutoff_ts, Some(0));
        assert!(store.load(&id).unwrap().messages.is_empty());
    }

    #[test]
    fn export_import_keeps_tags_pins_folders_bookmarks_and_todos() {
        let dir = TestDir::new("export-metadata");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/project", "model-x").unwrap();
        session.append_message(&Message::user("first")).unwrap();
        session
            .append_message(&Message::assistant("second"))
            .unwrap();
        session
            .set_tags(&["bug".to_string(), "ui".to_string()])
            .unwrap();
        session.set_pinned(true).unwrap();
        session.set_folder(Some("release")).unwrap();
        session.add_bookmark(1, "answer").unwrap();
        session
            .set_todos(&[SessionTodo {
                id: "1".to_string(),
                content: "ship it".to_string(),
                status: "open".to_string(),
                depends_on: Vec::new(),
            }])
            .unwrap();
        let json = store.export_json(session.id()).unwrap();
        let imported = store.import_json(&json).unwrap();
        let state = store.load(imported.id()).unwrap();
        assert_eq!(state.tags, vec!["bug".to_string(), "ui".to_string()]);
        assert!(state.pinned);
        assert_eq!(state.folder.as_deref(), Some("release"));
        assert_eq!(state.bookmarks.len(), 1);
        assert_eq!(state.bookmarks[0].message_index, 1);
        assert_eq!(state.bookmarks[0].label, "answer");
        assert_eq!(state.todos.len(), 1);
        assert_eq!(state.todos[0].content, "ship it");
        let mut stripped: serde_json::Value = serde_json::from_str(&json).unwrap();
        for field in ["tags", "pinned", "folder", "bookmarks", "todos"] {
            stripped.as_object_mut().unwrap().remove(field);
        }
        let legacy = store.import_json(&stripped.to_string()).unwrap();
        let legacy_state = store.load(legacy.id()).unwrap();
        assert!(legacy_state.tags.is_empty());
        assert!(!legacy_state.pinned);
        assert!(legacy_state.bookmarks.is_empty());
        assert!(legacy_state.todos.is_empty());
    }
}

pub fn last_assistant_text(state: &SessionState) -> Option<String> {
    state
        .messages
        .iter()
        .rev()
        .find(|message| message.role == Role::Assistant)
        .map(Message::text)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

pub fn changed_files(state: &SessionState) -> Vec<String> {
    let mut files: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for message in &state.messages {
        for block in &message.content {
            if let tipple_provider::Content::ToolUse { name, input, .. } = block {
                if !matches!(name.as_str(), "write" | "edit" | "apply_patch") {
                    continue;
                }
                if let Some(path) = input.get("path").and_then(Value::as_str) {
                    files.insert(path.to_string());
                } else if let Some(patch) = input
                    .get("input")
                    .or_else(|| input.get("patch"))
                    .and_then(Value::as_str)
                {
                    for line in patch.lines() {
                        if let Some(rest) = line
                            .strip_prefix("*** Update File: ")
                            .or_else(|| line.strip_prefix("*** Add File: "))
                            .or_else(|| line.strip_prefix("*** Delete File: "))
                        {
                            files.insert(rest.trim().to_string());
                        }
                    }
                }
            }
        }
    }
    files.into_iter().collect()
}

#[cfg(test)]
mod fork_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tipple_provider::Content;

    static FORK_DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TestDir {
        path: PathBuf,
    }

    impl TestDir {
        fn new(label: &str) -> Self {
            let id = FORK_DIRS.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "tipple-session-fork-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn forks_copy_transcript_at_turn_and_diverge() {
        let dir = TestDir::new("fork");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/tmp/project", "model-x").unwrap();
        session.append_message(&Message::user("first")).unwrap();
        session
            .append_message(&Message::assistant("answer one"))
            .unwrap();
        session.append_message(&Message::user("second")).unwrap();
        session
            .append_message(&Message::assistant("answer two"))
            .unwrap();
        session.set_agent_mode("plan").unwrap();

        let fork = store
            .fork_session(session.id(), Some(1), Some("alt"))
            .unwrap();
        assert_eq!(fork.label, "alt");
        assert_eq!(fork.at_turn, 1);
        assert_eq!(fork.kept_messages, 2);
        let state = fork.session.state().unwrap();
        assert_eq!(state.messages.len(), 2);
        assert_eq!(state.messages[1].text(), "answer one");
        assert_eq!(state.agent_mode.as_deref(), Some("plan"));
        assert_eq!(state.origin_id.as_deref(), Some(session.id()));
        assert_eq!(state.label.as_deref(), Some("alt"));
        assert_eq!(state.cwd, "/tmp/project");
        assert_eq!(state.model, "model-x");

        fork.session
            .append_message(&Message::user("fork question"))
            .unwrap();
        assert_eq!(session.state().unwrap().messages.len(), 4);
        assert_eq!(fork.session.state().unwrap().messages.len(), 3);

        let raw = fs::read_to_string(store.session_path(session.id())).unwrap();
        assert!(raw.contains("\"name\":\"fork\""));
        assert!(raw.contains(&fork.session.id().to_string()));
        let forks = store.forks_of(session.id()).unwrap();
        assert_eq!(forks.len(), 1);
        assert_eq!(forks[0].id, fork.session.id());
        assert_eq!(forks[0].label.as_deref(), Some("alt"));

        let full = store.fork_session(session.id(), None, None).unwrap();
        assert_eq!(full.kept_messages, 4);
        assert_eq!(full.label, "fork-2");
        assert!(store.fork_session(session.id(), Some(0), None).is_err());
        assert!(store.fork_session(session.id(), Some(9), None).is_err());
    }

    #[test]
    fn compare_helpers_extract_last_answer_and_changed_files() {
        let dir = TestDir::new("compare");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/tmp/project", "model-x").unwrap();
        session.append_message(&Message::user("do work")).unwrap();
        session
            .append_message(&Message::new(
                Role::Assistant,
                vec![
                    Content::text("final answer"),
                    Content::tool_use(
                        "call_1",
                        "write",
                        serde_json::json!({"path": "src/a.rs", "content": "x"}),
                    ),
                    Content::tool_use(
                        "call_2",
                        "apply_patch",
                        serde_json::json!({"input": "*** Update File: src/b.rs\n@@\n+a\n"}),
                    ),
                ],
            ))
            .unwrap();
        let state = session.state().unwrap();
        assert_eq!(last_assistant_text(&state).as_deref(), Some("final answer"));
        assert_eq!(changed_files(&state), vec!["src/a.rs", "src/b.rs"]);
    }

    #[test]
    fn list_reports_sessions_under_their_file_names() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-store-dup-{}-{}",
            std::process::id(),
            now_millis()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let store = SessionStore::new(&dir);
        let session = store.create(".", "model".to_string()).unwrap();
        let original = session.id().to_string();
        fs::copy(
            store.session_path(&original),
            store.session_path("copy-of-session"),
        )
        .unwrap();

        let ids: Vec<String> = store.list().unwrap().into_iter().map(|s| s.id).collect();
        assert!(ids.contains(&original), "{ids:?}");
        assert!(ids.contains(&"copy-of-session".to_string()), "{ids:?}");
        assert_eq!(store.load("copy-of-session").unwrap().id, "copy-of-session");

        store.delete("copy-of-session").unwrap();
        assert!(!store.session_path("copy-of-session").exists());
        assert!(store.load(&original).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn new_sessions_write_the_schema_version() {
        let dir = TestDir::new("schema-version");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/workspace/demo", "mock-model").unwrap();
        let contents = fs::read_to_string(store.session_path(session.id())).unwrap();
        let header: serde_json::Value =
            serde_json::from_str(contents.lines().next().unwrap()).unwrap();
        assert_eq!(header["version"], SESSION_SCHEMA_VERSION);
        let state = store.load(session.id()).unwrap();
        assert_eq!(state.schema_version, SESSION_SCHEMA_VERSION);
    }

    #[test]
    fn older_files_without_a_version_load_as_schema_v1() {
        let dir = TestDir::new("schema-v1");
        let store = SessionStore::new(&dir.path);
        let id = "1a2cd91e9c3f34405";
        let path = store.session_path(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let fixture = format!(
            "{{\"type\":\"meta\",\"id\":\"{id}\",\"created_at\":1000,\"cwd\":\"/workspace/old\",\"model\":\"old-model\"}}\n{{\"type\":\"message\",\"ts\":2000,\"message\":{}}}\n",
            serde_json::to_string(&Message::user("old prompt")).unwrap()
        );
        fs::write(&path, &fixture).unwrap();
        let detected = parse_state(id, &fixture).unwrap();
        assert_eq!(detected.schema_version, 1);
        let state = store.load(id).unwrap();
        assert_eq!(state.schema_version, SESSION_SCHEMA_VERSION);
        assert_eq!(state.model, "old-model");
        assert_eq!(state.messages.len(), 1);
    }

    struct JsonlRng(u64);

    impl JsonlRng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, limit: usize) -> usize {
            (self.next() % limit as u64) as usize
        }

        fn text(&mut self, alphabet: &[char], longest: usize) -> String {
            let length = self.below(longest);
            (0..length)
                .map(|_| alphabet[self.below(alphabet.len())])
                .collect()
        }
    }

    #[test]
    fn property_parse_state_survives_arbitrary_jsonl_text() {
        let alphabet: Vec<char> = "ab{}[]\":,01é\u{1b}\t \"'\\".chars().collect();
        let mut rng = JsonlRng(0x0f0f_1234_5678_9abc);
        for _ in 0..300 {
            let line_count = rng.below(8) + 1;
            let mut text = String::new();
            for _ in 0..line_count {
                text.push_str(&rng.text(&alphabet, 40));
                text.push('\n');
            }
            match parse_state("probe", &text) {
                Ok(state) => assert_eq!(state.id, "probe"),
                Err(_) => {}
            }
        }
    }

    #[test]
    fn property_every_prefix_of_a_real_jsonl_session_parses_without_panicking() {
        let alphabet: Vec<char> = "ab \"\\{}[]:,é\u{1b}\n".chars().collect();
        let mut rng = JsonlRng(0xfeed_face_dead_beef);
        for _ in 0..20 {
            let dir = TestDir::new("jsonl-prefix");
            let store = SessionStore::new(&dir.path);
            let session = store.create("proj", "model").unwrap();
            let message_count = rng.below(4) + 1;
            let mut written = Vec::new();
            for _ in 0..message_count {
                let text = rng.text(&alphabet, 24);
                session
                    .append_message(&Message::user(text.clone()))
                    .unwrap();
                written.push(text);
            }
            let contents = fs::read_to_string(session.path()).unwrap();
            assert_eq!(
                parse_state(session.id(), &contents).unwrap().messages.len(),
                message_count
            );
            for (offset, _) in contents.char_indices() {
                let _ = parse_state(session.id(), &contents[..offset]);
            }
            let mut consumed = String::new();
            let mut complete_lines = 0usize;
            for line in contents.split_inclusive('\n') {
                consumed.push_str(line);
                if !consumed.ends_with('\n') {
                    continue;
                }
                complete_lines += 1;
                let state = parse_state(session.id(), &consumed).unwrap();
                let messages: Vec<String> = state
                    .messages
                    .iter()
                    .map(|message| message.text())
                    .collect();
                let expected: Vec<String> = written.iter().take(messages.len()).cloned().collect();
                assert!(messages.len() <= message_count);
                assert_eq!(messages, expected);
                assert!(complete_lines <= message_count + 8);
            }
        }
    }

    #[test]
    fn remove_bookmark_rejects_a_message_without_a_bookmark() {
        let dir = TestDir::new("bookmark-remove");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/a", "model-a").unwrap();
        session.append_message(&Message::user("first")).unwrap();
        let error = session.remove_bookmark(0).unwrap_err();
        assert!(
            error.to_string().contains("message 0 has no bookmark"),
            "{error}"
        );
        session.add_bookmark(0, "keep").unwrap();
        session.remove_bookmark(0).unwrap();
        assert!(session.state().unwrap().bookmarks.is_empty());
    }

    #[test]
    fn rewind_drops_bookmarks_for_removed_messages() {
        let dir = TestDir::new("bookmark-rewind");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/a", "model-a").unwrap();
        session.append_message(&Message::user("first")).unwrap();
        session
            .append_message(&Message::assistant("first reply"))
            .unwrap();
        session.append_message(&Message::user("second")).unwrap();
        session
            .append_message(&Message::assistant("second reply"))
            .unwrap();
        session.add_bookmark(1, "keep").unwrap();
        session.add_bookmark(3, "drop").unwrap();

        let outcome = session.rewind_to_turn(1).unwrap();
        assert_eq!(outcome.kept_turns, 1);

        let state = store.load(session.id()).unwrap();
        assert_eq!(state.messages.len(), 2);
        let labels: Vec<String> = state
            .bookmarks
            .iter()
            .map(|bookmark| bookmark.label.clone())
            .collect();
        assert_eq!(labels, vec!["keep".to_string()]);
        assert!(state
            .bookmarks
            .iter()
            .all(|bookmark| bookmark.message_index < state.messages.len()));
    }

    #[test]
    fn load_migrates_an_old_session_file_to_the_current_version() {
        let dir = TestDir::new("schema-migrate");
        let store = SessionStore::new(&dir.path);
        let id = "2b3dc02f0c4a45516";
        let path = store.session_path(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let fixture = format!(
            "{{\"type\":\"meta\",\"id\":\"{id}\",\"created_at\":1000,\"cwd\":\"/workspace/old\",\"model\":\"old-model\"}}\n{{\"type\":\"message\",\"ts\":2000,\"message\":{}}}\n{{\"type\":\"custom\",\"ts\":3000,\"name\":\"title\",\"data\":{{\"title\":\"kept\"}}}}\n",
            serde_json::to_string(&Message::user("old prompt")).unwrap()
        );
        fs::write(&path, fixture).unwrap();
        let state = store.load(id).unwrap();
        assert_eq!(state.schema_version, SESSION_SCHEMA_VERSION);
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.title.as_deref(), Some("kept"));
        let rewritten = fs::read_to_string(&path).unwrap();
        let header: serde_json::Value =
            serde_json::from_str(rewritten.lines().next().unwrap()).unwrap();
        assert_eq!(header["version"], SESSION_SCHEMA_VERSION);
        assert!(rewritten.contains("\"name\":\"title\""));
        let reloaded = store.load(id).unwrap();
        assert_eq!(reloaded.schema_version, SESSION_SCHEMA_VERSION);
        assert_eq!(reloaded.messages.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn load_succeeds_when_an_old_file_cannot_be_rewritten() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("schema-readonly");
        let store = SessionStore::new(&dir.path);
        let id = "3c4ed1301d5b46627";
        let path = store.session_path(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let fixture = format!(
            "{{\"type\":\"meta\",\"id\":\"{id}\",\"created_at\":1000,\"cwd\":\"/workspace/old\",\"model\":\"old-model\"}}\n{{\"type\":\"message\",\"ts\":2000,\"message\":{}}}\n",
            serde_json::to_string(&Message::user("old prompt")).unwrap()
        );
        fs::write(&path, fixture).unwrap();
        let sessions = path.parent().unwrap().to_path_buf();
        fs::set_permissions(&sessions, fs::Permissions::from_mode(0o500)).unwrap();
        let state = store.load(id);
        fs::set_permissions(&sessions, fs::Permissions::from_mode(0o700)).unwrap();
        let state = state.unwrap();
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.model, "old-model");
    }

    #[test]
    fn compact_keeps_the_state_and_drops_superseded_records() {
        let dir = TestDir::new("compact");
        let store = SessionStore::new(&dir.path);
        let id = "4d5fe2412e6c47738";
        let path = store.session_path(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let m1 = Message::user("first prompt");
        let m2 = Message::user("compacted summary");
        let m3 = Message::assistant("after compaction");
        let mut usage_one = TokenUsage::default();
        usage_one.input_tokens = 10;
        let mut usage_two = TokenUsage::default();
        usage_two.input_tokens = 20;
        let lines = vec![
            RawLine::Meta {
                id: id.to_string(),
                created_at: 1000,
                cwd: "/workspace/old".to_string(),
                model: "mock-model".to_string(),
                parent_id: None,
                title: None,
                origin_id: None,
                label: None,
                version: Some(SESSION_SCHEMA_VERSION),
            },
            RawLine::Message {
                ts: 1100,
                message: m1,
            },
            RawLine::Message {
                ts: 1200,
                message: m2.clone(),
            },
            RawLine::Custom {
                ts: 1300,
                name: "compaction".to_string(),
                data: serde_json::json!({"saved_tokens": 10, "messages": [m2.clone()]}),
            },
            RawLine::Message {
                ts: 1400,
                message: m3,
            },
            RawLine::Usage {
                ts: 1500,
                usage: usage_one,
                cost_usd: Some(0.1),
            },
            RawLine::Usage {
                ts: 1600,
                usage: usage_two,
                cost_usd: Some(0.2),
            },
            RawLine::Custom {
                ts: 1700,
                name: "title".to_string(),
                data: serde_json::json!({"title": "kept"}),
            },
        ];
        let contents: String = lines
            .iter()
            .map(|line| serde_json::to_string(line).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        fs::write(&path, &contents).unwrap();
        let before = store.load(id).unwrap();
        let outcome = store.compact(id, true).unwrap();
        assert!(outcome.written);
        assert!(outcome.lines_after < outcome.lines_before);
        let after = store.load(id).unwrap();
        assert_eq!(before.messages, after.messages);
        assert_eq!(before.usage, after.usage);
        assert_eq!(before.cost_usd, after.cost_usd);
        assert_eq!(after.title.as_deref(), Some("kept"));
        assert_eq!(after.messages.len(), 2);
        let rewritten = fs::read_to_string(&path).unwrap();
        assert!(!rewritten.contains("first prompt"));
        assert!(!rewritten.contains("saved_tokens"));
        assert_eq!(rewritten.matches("\"type\":\"usage\"").count(), 1);
        let again = store.compact(id, false).unwrap();
        assert_eq!(again.lines_before, again.lines_after);
        assert!(!again.written);
    }

    #[test]
    fn compact_drops_bookmarks_past_the_transcript() {
        let dir = TestDir::new("compact-bookmarks");
        let store = SessionStore::new(&dir.path);
        let id = "6c1b2a8f4d9e4073b";
        let path = store.session_path(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let summary = Message::user("summary");
        let lines = vec![
            RawLine::Meta {
                id: id.to_string(),
                created_at: 1000,
                cwd: "/workspace/old".to_string(),
                model: "mock-model".to_string(),
                parent_id: None,
                title: None,
                origin_id: None,
                label: None,
                version: Some(SESSION_SCHEMA_VERSION),
            },
            RawLine::Message {
                ts: 1100,
                message: Message::user("first"),
            },
            RawLine::Message {
                ts: 1200,
                message: Message::assistant("second"),
            },
            RawLine::Custom {
                ts: 1300,
                name: "bookmark".to_string(),
                data: serde_json::json!({"message_index": 1, "label": "stale"}),
            },
            RawLine::Custom {
                ts: 1400,
                name: "compaction".to_string(),
                data: serde_json::json!({"messages": [summary]}),
            },
            RawLine::Custom {
                ts: 1500,
                name: "bookmark".to_string(),
                data: serde_json::json!({"message_index": 0, "label": "kept"}),
            },
        ];
        let contents: String = lines
            .iter()
            .map(|line| serde_json::to_string(line).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        fs::write(&path, &contents).unwrap();
        store.compact(id, true).unwrap();
        let state = store.load(id).unwrap();
        assert_eq!(state.messages.len(), 1);
        assert_eq!(state.bookmarks.len(), 1);
        assert_eq!(state.bookmarks[0].label, "kept");
        assert_eq!(state.bookmarks[0].message_index, 0);
    }

    #[test]
    fn compact_keeps_an_append_that_lands_while_it_waits() {
        let dir = TestDir::new("compact-lock");
        let store = SessionStore::new(&dir.path);
        let id = "9a3c5d7e1f2b4a6c8";
        let path = store.session_path(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines = vec![
            RawLine::Meta {
                id: id.to_string(),
                created_at: 1000,
                cwd: "/workspace/old".to_string(),
                model: "mock-model".to_string(),
                parent_id: None,
                title: None,
                origin_id: None,
                label: None,
                version: Some(SESSION_SCHEMA_VERSION),
            },
            RawLine::Message {
                ts: 1100,
                message: Message::user("superseded"),
            },
            RawLine::Custom {
                ts: 1200,
                name: "compaction".to_string(),
                data: serde_json::json!({"messages": [Message::user("summary")]}),
            },
        ];
        let contents: String = lines
            .iter()
            .map(|line| serde_json::to_string(line).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        fs::write(&path, &contents).unwrap();
        let held = lock_session(&path).unwrap();
        let other = store.clone();
        let id_owned = id.to_string();
        let compacting = std::thread::spawn(move || other.compact(&id_owned, true));
        std::thread::sleep(std::time::Duration::from_millis(200));
        let appended = serde_json::to_string(&RawLine::Message {
            ts: 2000,
            message: Message::assistant("appended while compacting"),
        })
        .unwrap();
        let mut file = OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(format!("{appended}\n").as_bytes()).unwrap();
        drop(file);
        drop(held);
        compacting.join().unwrap().unwrap();
        let state = store.load(id).unwrap();
        assert!(state
            .messages
            .iter()
            .any(|message| message.text().contains("appended while compacting")));
        assert_eq!(state.messages.len(), 2);
        assert!(!fs::read_to_string(&path).unwrap().contains("superseded"));
    }

    #[test]
    fn compact_refuses_a_session_from_a_newer_schema_version() {
        let dir = TestDir::new("compact-future");
        let store = SessionStore::new(&dir.path);
        let id = "5a6b7c8d9e0f10213";
        let path = store.session_path(id);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let fixture = format!(
            "{{\"type\":\"meta\",\"id\":\"{id}\",\"created_at\":1000,\"cwd\":\"/workspace/new\",\"model\":\"future-model\",\"version\":{}}}\n{{\"type\":\"message\",\"ts\":2000,\"message\":{}}}\n",
            SESSION_SCHEMA_VERSION + 1,
            serde_json::to_string(&Message::user("from a newer build")).unwrap()
        );
        fs::write(&path, &fixture).unwrap();
        let error = store.compact(id, true).unwrap_err();
        assert!(error.to_string().contains("schema version 3"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), fixture);
        let state = store.load(id).unwrap();
        assert_eq!(state.schema_version, SESSION_SCHEMA_VERSION + 1);
        assert_eq!(state.messages.len(), 1);
    }

    #[test]
    fn add_bookmark_rejects_an_index_past_the_transcript() {
        let dir = TestDir::new("bookmark-range");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/workspace/demo", "model-a").unwrap();
        session
            .append_message(&Message::user("only prompt"))
            .unwrap();
        let error = session.add_bookmark(3, "late").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("message index 3 is out of range"),
            "{error}"
        );
        assert!(session.state().unwrap().bookmarks.is_empty());
        session.add_bookmark(0, "first").unwrap();
        let state = session.state().unwrap();
        assert_eq!(state.bookmarks.len(), 1);
        assert_eq!(state.bookmarks[0].message_index, 0);
        assert_eq!(state.bookmarks[0].label, "first");
    }

    #[test]
    fn delete_removes_the_session_lock_file() {
        let dir = TestDir::new("delete-lock");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/work/project", "model-x").unwrap();
        session.append_message(&Message::user("hello")).unwrap();
        let path = store.session_path(session.id());
        let lock = lock_path(&path);
        assert!(lock.exists());
        store.delete(session.id()).unwrap();
        assert!(!path.exists());
        assert!(!lock.exists());
    }

    #[test]
    fn fork_from_any_message_copies_the_prefix() {
        let dir = TestDir::new("fork-message");
        let store = SessionStore::new(&dir.path);
        let session = store.create("/tmp/project", "model-x").unwrap();
        session.append_message(&Message::user("first")).unwrap();
        session
            .append_message(&Message::assistant("answer one"))
            .unwrap();
        session.append_message(&Message::user("second")).unwrap();
        session
            .append_message(&Message::assistant("answer two"))
            .unwrap();

        let fork = store
            .fork_session_at_message(session.id(), 3, Some("mid"))
            .unwrap();
        assert_eq!(fork.kept_messages, 3);
        assert_eq!(fork.at_turn, 2);
        assert_eq!(fork.label, "mid");
        let state = fork.session.state().unwrap();
        assert_eq!(state.messages.len(), 3);
        assert_eq!(state.messages[2].text(), "second");
        assert_eq!(state.origin_id.as_deref(), Some(session.id()));
        assert_eq!(state.cwd, "/tmp/project");
        assert_eq!(state.model, "model-x");

        fork.session
            .append_message(&Message::assistant("forked answer"))
            .unwrap();
        let parent_state = store.load(session.id()).unwrap();
        assert_eq!(parent_state.messages.len(), 4);
        assert_eq!(parent_state.messages[3].text(), "answer two");

        let whole = store
            .fork_session_at_message(session.id(), 4, None)
            .unwrap();
        assert_eq!(whole.kept_messages, 4);
        assert_eq!(whole.label, "fork-2");

        let zero = store
            .fork_session_at_message(session.id(), 0, None)
            .unwrap_err();
        assert!(zero.to_string().contains("cannot fork at message 0"));
        let past = store
            .fork_session_at_message(session.id(), 9, None)
            .unwrap_err();
        assert!(past.to_string().contains("cannot fork at message 9"));
    }
}
