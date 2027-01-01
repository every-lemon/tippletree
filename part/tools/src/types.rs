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
    read_hashes: Arc<Mutex<HashMap<PathBuf, u64>>>,
}

impl ToolContext {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            sandbox: None,
            offline: false,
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "tipple-tool-types-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn tool_display_builders_chain_optional_fields() {
        let display = ToolDisplay::new(ToolKind::Write, "Write file")
            .with_source(ToolSource::Mcp)
            .with_checkpoint(7)
            .with_preview("preview")
            .with_diff("diff");
        assert_eq!(display.kind, ToolKind::Write);
        assert_eq!(display.title, "Write file");
        assert_eq!(display.source, ToolSource::Mcp);
        assert_eq!(display.checkpoint_id, Some(7));
        assert_eq!(display.preview.as_deref(), Some("preview"));
        assert_eq!(display.diff.as_deref(), Some("diff"));
        let default = ToolDisplay::new(ToolKind::Read, "Read");
        assert_eq!(default.source, ToolSource::Builtin);
        assert!(default.preview.is_none());
        assert!(default.diff.is_none());
        assert!(default.checkpoint_id.is_none());
    }

    #[test]
    fn tool_output_constructors_mark_errors_and_carry_display() {
        let ok = ToolOutput::new("done", ToolDisplay::new(ToolKind::Other, "Run"));
        assert!(!ok.is_error);
        assert_eq!(ok.content, "done");
        assert!(ok.images.is_empty());
        assert!(ok.usage.is_none());
        assert_eq!(ok.cost_usd, None);
        assert_eq!(ok.display.kind, ToolKind::Other);
        let err = ToolOutput::error(ToolKind::Shell, "Shell", "boom");
        assert!(err.is_error);
        assert_eq!(err.content, "boom");
        assert_eq!(err.display.kind, ToolKind::Shell);
        assert_eq!(err.display.title, "Shell");
        assert_eq!(err.display.preview.as_deref(), Some("boom"));
        assert!(err.display.diff.is_none());
    }

    #[test]
    fn tool_error_display_prefixes_each_variant() {
        assert_eq!(
            ToolError::InvalidArgs("bad".to_string()).to_string(),
            "invalid arguments: bad"
        );
        assert_eq!(ToolError::Io("io".to_string()).to_string(), "io error: io");
        assert_eq!(
            ToolError::NotFound("gone".to_string()).to_string(),
            "not found: gone"
        );
        assert_eq!(
            ToolError::Timeout("slow".to_string()).to_string(),
            "timed out: slow"
        );
        assert_eq!(
            ToolError::Denied("no".to_string()).to_string(),
            "permission denied: no"
        );
        assert_eq!(ToolError::Other("plain".to_string()).to_string(), "plain");
    }

    #[test]
    fn display_and_kinds_round_trip_through_json() {
        let display = ToolDisplay::new(ToolKind::Grep, "Grep")
            .with_source(ToolSource::Custom)
            .with_checkpoint(3)
            .with_preview("pattern")
            .with_diff("changes");
        let encoded = serde_json::to_value(&display).unwrap();
        assert_eq!(encoded["kind"], "grep");
        assert_eq!(encoded["source"], "custom");
        assert_eq!(encoded["checkpoint_id"], 3);
        let decoded: ToolDisplay = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, display);
        assert_eq!(serde_json::to_string(&ToolKind::Edit).unwrap(), "\"edit\"");
        assert_eq!(
            serde_json::to_string(&ToolSource::Subagent).unwrap(),
            "\"subagent\""
        );
        let without_source: ToolDisplay = serde_json::from_value(serde_json::json!({
            "kind": "shell",
            "title": "Shell",
            "preview": null,
            "diff": null,
            "checkpoint_id": null
        }))
        .unwrap();
        assert_eq!(without_source.source, ToolSource::Builtin);
    }

    #[test]
    fn context_resolves_relative_and_absolute_paths() {
        let ctx = ToolContext::new("/workspace/demo");
        assert_eq!(
            ctx.resolve("src/main.rs"),
            PathBuf::from("/workspace/demo/src/main.rs")
        );
        assert_eq!(ctx.resolve("/etc/hosts"), PathBuf::from("/etc/hosts"));
        assert!(!ctx.offline);
        assert!(ctx.sandbox.is_none());
        assert!(
            ToolContext::new("/workspace/demo")
                .with_offline(true)
                .offline
        );
    }

    #[test]
    fn context_check_path_maps_sandbox_errors_to_tool_errors() {
        let dir = TempDir::new("sandbox");
        let sandbox = Arc::new(Sandbox::new(&dir.path));
        let ctx = ToolContext::new(&dir.path).with_sandbox(sandbox);
        let inside = ctx.check_path("notes.txt", PathMode::Write).unwrap();
        assert_eq!(inside, dir.path.canonicalize().unwrap().join("notes.txt"));
        let escape = ctx.check_path("/etc/passwd", PathMode::Read).unwrap_err();
        assert!(matches!(escape, ToolError::Denied(_)), "{escape:?}");
        let empty = ctx.check_path("   ", PathMode::Read).unwrap_err();
        assert!(matches!(empty, ToolError::InvalidArgs(_)), "{empty:?}");
        let plain = ToolContext::new(&dir.path);
        assert_eq!(
            plain.check_path("notes.txt", PathMode::Write).unwrap(),
            dir.path.join("notes.txt")
        );
    }

    #[test]
    fn recorded_content_flags_external_edits_until_rerecorded() {
        let dir = TempDir::new("fresh");
        let path = dir.path.join("notes.txt");
        fs::write(&path, "one").unwrap();
        let ctx = ToolContext::new(&dir.path);
        assert!(ctx.ensure_fresh(&path).is_ok());
        ctx.record_content(&path, "one");
        assert!(ctx.ensure_fresh(&path).is_ok());
        fs::write(&path, "two").unwrap();
        let error = ctx.ensure_fresh(&path).unwrap_err();
        assert!(error.contains("file changed since last read"), "{error}");
        ctx.record_content(&path, "two");
        assert!(ctx.ensure_fresh(&path).is_ok());
        ctx.forget_content(&path);
        fs::write(&path, "three").unwrap();
        assert!(ctx.ensure_fresh(&path).is_ok());
        ctx.record_content(&path, "recorded");
        fs::remove_file(&path).unwrap();
        assert!(ctx.ensure_fresh(&path).is_err());
        let missing = dir.path.join("missing.txt");
        ctx.record_content(&missing, "x");
        assert!(ctx.ensure_fresh(&missing).is_err());
    }
}
