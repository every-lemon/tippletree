use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tipple_config::Paths;
use tipple_provider::{Message, TokenUsage};

use crate::error::SessionError;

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
        || !id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_')
    {
        return Err(SessionError::InvalidId(id.to_string()));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionMeta {
    pub id: String,
    pub created_at: u64,
    pub cwd: String,
    pub model: String,
    pub parent_id: Option<String>,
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

    pub fn with_ts(mut self, ts: u64) -> Self {
        match &mut self {
            Self::Message { ts: value, .. }
            | Self::Usage { ts: value, .. }
            | Self::Custom { ts: value, .. } => *value = ts,
        }
        self
    }

    pub fn timestamp(&self) -> u64 {
        match self {
            Self::Message { ts, .. } | Self::Usage { ts, .. } | Self::Custom { ts, .. } => *ts,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RawLine {
    Meta {
        id: String,
        created_at: u64,
        cwd: String,
        model: String,
        #[serde(default)]
        parent_id: Option<String>,
        #[serde(default)]
        title: Option<String>,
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionState {
    pub id: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub cwd: String,
    pub model: String,
    pub parent_id: Option<String>,
    pub title: Option<String>,
    pub messages: Vec<Message>,
    pub usage: TokenUsage,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub created_at: u64,
    pub updated_at: u64,
    pub cwd: String,
    pub model: String,
    pub parent_id: Option<String>,
    pub title: Option<String>,
    pub message_count: usize,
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
        };
        let header = RawLine::Meta {
            id: meta.id.clone(),
            created_at: meta.created_at,
            cwd: meta.cwd.clone(),
            model: meta.model.clone(),
            parent_id: meta.parent_id.clone(),
            title: None,
        };
        let mut line = serde_json::to_string(&header)
            .map_err(|err| SessionError::Parse(err.to_string()))?;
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
        parse_state(id, &contents)
    }

    pub fn resume(&self, id: &str) -> Result<SessionState, SessionError> {
        self.load(id)
    }

    pub fn list(&self) -> Result<Vec<SessionSummary>, SessionError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(SessionError::Io(err.to_string())),
        };
        let mut summaries = Vec::new();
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
            if let Ok(state) = self.load(&id) {
                summaries.push(SessionSummary {
                    id: state.id,
                    created_at: state.created_at,
                    updated_at: state.updated_at,
                    cwd: state.cwd,
                    model: state.model,
                    parent_id: state.parent_id,
                    title: state.title,
                    message_count: state.messages.len(),
                });
            }
        }
        summaries.sort_by(|left, right| {
            right
                .updated_at
                .cmp(&left.updated_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(summaries)
    }

    pub fn delete(&self, id: &str) -> Result<(), SessionError> {
        validate_id(id)?;
        let path = self.session_path(id);
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(SessionError::NotFound(id.to_string()))
            }
            Err(err) => Err(SessionError::Io(err.to_string())),
        }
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
    let mut updated_at = 0u64;
    for line in lines.iter() {
        match serde_json::from_str::<RawLine>(line) {
            Ok(RawLine::Meta {
                id: line_id,
                created_at,
                cwd,
                model,
                parent_id,
                title: header_title,
            }) => {
                if meta.is_none() {
                    meta = Some(SessionMeta {
                        id: line_id,
                        created_at,
                        cwd,
                        model,
                        parent_id,
                    });
                    if let Some(header_title) = header_title {
                        title = Some(header_title);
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
            }
            Err(_) => continue,
        }
    }
    let meta = meta.ok_or_else(|| {
        SessionError::Parse(format!("session {id} is missing metadata"))
    })?;
    Ok(SessionState {
        id: meta.id,
        created_at: meta.created_at,
        updated_at,
        cwd: meta.cwd,
        model: meta.model,
        parent_id: meta.parent_id,
        title,
        messages,
        usage,
        cost_usd,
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

fn append_line(path: &Path, value: &impl Serialize) -> Result<(), SessionError> {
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
        append_line(&self.path(), event)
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
    fn resume_returns_continuable_state() {
        let dir = TestDir::new("resume");
        let store = SessionStore::new(&dir.path);
        let session = store.create("proj", "model").unwrap();
        session.append_message(&Message::user("first")).unwrap();
        let resumed = store.resume(session.id()).unwrap();
        assert_eq!(resumed.messages.len(), 1);
        assert_eq!(resumed.messages[0].text(), "first");
        session.append_message(&Message::assistant("second")).unwrap();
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
        assert!(state.messages.iter().any(|message| message.text() == "first"));
        assert!(state.messages.iter().any(|message| message.text() == "second"));
    }

    #[test]
    fn delete_removes_session() {
        let dir = TestDir::new("delete");
        let store = SessionStore::new(&dir.path);
        let session = store.create("proj", "model").unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
        store.delete(session.id()).unwrap();
        assert!(matches!(store.load(session.id()), Err(SessionError::NotFound(_))));
        assert!(matches!(store.delete(session.id()), Err(SessionError::NotFound(_))));
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn invalid_ids_are_rejected() {
        let dir = TestDir::new("ids");
        let store = SessionStore::new(&dir.path);
        assert!(matches!(store.load("../escape"), Err(SessionError::InvalidId(_))));
        assert!(matches!(store.delete("a/b"), Err(SessionError::InvalidId(_))));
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
        session.append_message(&Message::assistant("old reply")).unwrap();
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
        session.append_message(&Message::assistant("after")).unwrap();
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
}
