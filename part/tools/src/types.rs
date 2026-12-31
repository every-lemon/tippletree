use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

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
pub enum ToolSource {
    Builtin,
    Mcp,
    Custom,
    Subagent,
}

impl Default for ToolSource {
    fn default() -> Self {
        Self::Builtin
    }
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
}

impl ToolOutput {
    pub fn new(content: impl Into<String>, display: ToolDisplay) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            display,
            images: Vec::new(),
        }
    }

    pub fn error(kind: ToolKind, title: impl Into<String>, message: impl Into<String>) -> Self {
        let message = message.into();
        Self {
            content: message.clone(),
            is_error: true,
            display: ToolDisplay::new(kind, title).with_preview(message),
            images: Vec::new(),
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
}

impl ToolContext {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            sandbox: None,
        }
    }

    pub fn with_sandbox(mut self, sandbox: Arc<Sandbox>) -> Self {
        self.sandbox = Some(sandbox);
        self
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
