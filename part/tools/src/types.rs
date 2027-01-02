use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tipple_sandbox::{PathMode, Sandbox, SandboxError};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Shell,
    Read,
    Write,
    Edit,
    Glob,
    Grep,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ToolSource {
    #[default]
    Builtin,
    Mcp,
    Custom,
    Subagent,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDisplay {
    pub kind: ToolKind,
    pub title: String,
    pub preview: Option<String>,
    pub diff: Option<String>,
    pub checkpoint_id: Option<u64>,
    #[serde(default)]
    pub source: ToolSource,
}

impl ToolDisplay {
    pub fn new(kind: ToolKind, title: impl Into<String>) -> Self {
        Self {
            kind,
            title: title.into(),
            preview: None,
            diff: None,
            checkpoint_id: None,
            source: ToolSource::Builtin,
        }
    }

    pub fn with_source(mut self, source: ToolSource) -> Self {
        self.source = source;
        self
    }

    pub fn with_checkpoint(mut self, checkpoint_id: u64) -> Self {
        self.checkpoint_id = Some(checkpoint_id);
        self
    }

    pub fn with_preview(mut self, preview: impl Into<String>) -> Self {
        self.preview = Some(preview.into());
        self
    }

    pub fn with_diff(mut self, diff: impl Into<String>) -> Self {
        self.diff = Some(diff.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolOutput {
    pub content: String,
    pub is_error: bool,
    pub display: ToolDisplay,
    pub images: Vec<tipple_provider::ImageContent>,
    pub usage: Option<tipple_provider::TokenUsage>,
    pub cost_usd: Option<f64>,
}

impl ToolOutput {
    pub fn new(content: impl Into<String>, display: ToolDisplay) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            display,
            images: Vec::new(),
            usage: None,
            cost_usd: None,
        }
    }

    pub fn error(kind: ToolKind, title: impl Into<String>, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            content: message.clone(),
            is_error: true,
            display: ToolDisplay::new(kind, title).with_preview(message),
            images: Vec::new(),
            usage: None,
            cost_usd: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Debug, Clone)]
pub struct ToolContext {
    pub cwd: PathBuf,
    pub sandbox: Option<Arc<Sandbox>>,
    pub offline: bool,
    pub hook_allow: bool,
    read_hashes: Arc<Mutex<HashMap<PathBuf, u64>>>,
}

impl ToolContext {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            sandbox: None,
            offline: false,
            hook_allow: false,
            read_hashes: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn with_sandbox(mut self, sandbox: Arc<Sandbox>) -> Self {
        self.sandbox = Some(sandbox);
        self
    }

    pub fn with_offline(mut self, offline: bool) -> Self {
        self.offline = offline;
        self
    }

    pub fn with_hook_allow(mut self, allowed: bool) -> Self {
        self.hook_allow = allowed;
        self
    }

    pub fn record_content(&self, path: &Path, content: &str) {
        let key = content_key(path);
        let mut guard = self
            .read_hashes
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        guard.insert(key, content_hash(content));
    }

    pub fn forget_content(&self, path: &Path) {
        let key = content_key(path);
        let mut guard = self
            .read_hashes
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        guard.remove(&key);
    }

    pub fn ensure_fresh(&self, path: &Path) -> Result<(), String> {
        let expected = {
            let guard = self
                .read_hashes
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            guard.get(&content_key(path)).copied()
        };
        let Some(expected) = expected else {
            return Ok(());
        };
        let current = std::fs::read_to_string(path)
            .map(|content| content_hash(&content))
            .ok();
        if current != Some(expected) {
            return Err("file changed since last read — re-read first".to_string());
        }
        Ok(())
    }

    pub fn resolve(&self, path: &str) -> PathBuf {
        let candidate = Path::new(path);
        if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.cwd.join(candidate)
        }
    }

    pub fn check_path(&self, path: &str, mode: PathMode) -> Result<PathBuf, ToolError> {
        match &self.sandbox {
            Some(sandbox) => sandbox.check_path(path, mode).map_err(|err| match err {
                SandboxError::InvalidPath(message) => ToolError::InvalidArgs(message),
                other => ToolError::Denied(other.to_string()),
            }),
            None => Ok(self.resolve(path)),
        }
    }
}

fn content_key(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
    }
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
        if let Ok(parent) = std::fs::canonicalize(parent) {
            return parent.join(name);
        }
    }
    path.to_path_buf()
}

fn content_hash(content: &str) -> u64 {
    let mut hash = 0xcbf29ce484222325u64;
    for byte in content.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolError {
    InvalidArgs(String),
    Io(String),
    NotFound(String),
    Timeout(String),
    Denied(String),
    Other(String),
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgs(message) => write!(f, "invalid arguments: {message}"),
            Self::Io(message) => write!(f, "io error: {message}"),
            Self::NotFound(message) => write!(f, "not found: {message}"),
            Self::Timeout(message) => write!(f, "timed out: {message}"),
            Self::Denied(message) => write!(f, "permission denied: {message}"),
            Self::Other(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for ToolError {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tipple-types-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    #[test]
    fn tool_kind_serializes_in_snake_case() {
        assert_eq!(
            serde_json::to_string(&ToolKind::Shell).expect("encode kind"),
            "\"shell\""
        );
        assert_eq!(
            serde_json::to_string(&ToolKind::Other).expect("encode kind"),
            "\"other\""
        );
        assert_eq!(
            serde_json::from_str::<ToolKind>("\"grep\"").expect("decode kind"),
            ToolKind::Grep
        );
    }

    #[test]
    fn tool_display_builders_set_every_field() {
        let display = ToolDisplay::new(ToolKind::Read, "read src/lib.rs")
            .with_preview("12 lines")
            .with_diff("-old\n+new")
            .with_checkpoint(7)
            .with_source(ToolSource::Mcp);
        assert_eq!(display.kind, ToolKind::Read);
        assert_eq!(display.title, "read src/lib.rs");
        assert_eq!(display.preview.as_deref(), Some("12 lines"));
        assert_eq!(display.diff.as_deref(), Some("-old\n+new"));
        assert_eq!(display.checkpoint_id, Some(7));
        assert_eq!(display.source, ToolSource::Mcp);
    }

    #[test]
    fn tool_display_defaults_to_builtin_source_and_round_trips() {
        let display = ToolDisplay::new(ToolKind::Write, "write out.txt");
        assert_eq!(display.source, ToolSource::Builtin);
        assert!(display.preview.is_none());
        assert!(display.diff.is_none());
        assert!(display.checkpoint_id.is_none());
        let encoded = serde_json::to_string(&display).expect("encode display");
        assert_eq!(
            serde_json::from_str::<ToolDisplay>(&encoded).expect("decode display"),
            display
        );
        let legacy: ToolDisplay =
            serde_json::from_str(r#"{"kind":"shell","title":"run cargo"}"#).expect("decode legacy");
        assert_eq!(legacy.source, ToolSource::Builtin);
        assert!(legacy.preview.is_none());
    }

    #[test]
    fn tool_source_defaults_to_builtin() {
        assert_eq!(ToolSource::default(), ToolSource::Builtin);
        assert_eq!(
            serde_json::to_string(&ToolSource::Subagent).expect("encode source"),
            "\"subagent\""
        );
    }

    #[test]
    fn tool_output_new_is_a_success_and_error_carries_the_message() {
        let output = ToolOutput::new("hello", ToolDisplay::new(ToolKind::Other, "noop"));
        assert!(!output.is_error);
        assert!(output.images.is_empty());
        assert!(output.usage.is_none());
        assert!(output.cost_usd.is_none());

        let failure = ToolOutput::error(ToolKind::Shell, "run cargo test", "exit code 1");
        assert!(failure.is_error);
        assert_eq!(failure.content, "exit code 1");
        assert_eq!(failure.display.kind, ToolKind::Shell);
        assert_eq!(failure.display.title, "run cargo test");
        assert_eq!(failure.display.preview.as_deref(), Some("exit code 1"));
    }

    #[test]
    fn tool_output_round_trips_through_json() {
        let output = ToolOutput::new(
            "done",
            ToolDisplay::new(ToolKind::Grep, "grep fn").with_preview("3 matches"),
        );
        let encoded = serde_json::to_string(&output).expect("encode output");
        assert_eq!(
            serde_json::from_str::<ToolOutput>(&encoded).expect("decode output"),
            output
        );
    }

    #[test]
    fn tool_error_messages_name_the_variant() {
        assert_eq!(
            ToolError::InvalidArgs("bad path".into()).to_string(),
            "invalid arguments: bad path"
        );
        assert_eq!(
            ToolError::Io("closed".into()).to_string(),
            "io error: closed"
        );
        assert_eq!(
            ToolError::NotFound("missing".into()).to_string(),
            "not found: missing"
        );
        assert_eq!(
            ToolError::Timeout("60s".into()).to_string(),
            "timed out: 60s"
        );
        assert_eq!(
            ToolError::Denied("outside workspace".into()).to_string(),
            "permission denied: outside workspace"
        );
        assert_eq!(ToolError::Other("boom".into()).to_string(), "boom");
    }

    #[test]
    fn context_resolves_relative_and_absolute_paths() {
        let ctx = ToolContext::new("/tmp/tipple-cwd");
        assert_eq!(
            ctx.resolve("src/lib.rs"),
            PathBuf::from("/tmp/tipple-cwd/src/lib.rs")
        );
        assert_eq!(ctx.resolve("/etc/hosts"), PathBuf::from("/etc/hosts"));
        assert!(ctx.sandbox.is_none());
        assert!(!ctx.offline);
        assert_eq!(
            ctx.check_path("notes.txt", PathMode::Read)
                .expect("resolve without sandbox"),
            PathBuf::from("/tmp/tipple-cwd/notes.txt")
        );
        assert!(ctx.with_offline(true).offline);
    }

    #[test]
    fn check_path_with_a_sandbox_blocks_escapes() {
        let dir = scratch_dir("sandbox");
        let sandbox = Arc::new(Sandbox::new(dir.clone()));
        let ctx = ToolContext::new(dir.clone()).with_sandbox(sandbox);
        let inside = ctx
            .check_path("notes.txt", PathMode::Read)
            .expect("path inside workspace");
        assert!(inside.ends_with("notes.txt"));
        assert!(matches!(
            ctx.check_path("/etc/hosts", PathMode::Read),
            Err(ToolError::Denied(_))
        ));
        assert!(matches!(
            ctx.check_path("   ", PathMode::Read),
            Err(ToolError::InvalidArgs(_))
        ));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_fresh_detects_content_changes_after_a_read() {
        let dir = scratch_dir("fresh");
        let file = dir.join("example.txt");
        fs::write(&file, "one").expect("write scratch file");
        let ctx = ToolContext::new(dir.clone());
        assert!(ctx.ensure_fresh(&file).is_ok());
        ctx.record_content(&file, "one");
        assert!(ctx.ensure_fresh(&file).is_ok());
        fs::write(&file, "two").expect("rewrite scratch file");
        let stale = ctx.ensure_fresh(&file).expect_err("content changed");
        assert!(stale.contains("re-read"), "{stale}");
        ctx.record_content(&file, "two");
        assert!(ctx.ensure_fresh(&file).is_ok());
        ctx.forget_content(&file);
        fs::write(&file, "three").expect("rewrite scratch file");
        assert!(ctx.ensure_fresh(&file).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}
