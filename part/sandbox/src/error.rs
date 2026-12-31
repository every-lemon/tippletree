use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxError {
    Escape(String),
    Sensitive(String),
    InvalidPath(String),
    Network(String),
}

impl fmt::Display for SandboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Escape(message) => write!(f, "path escapes the workspace: {message}"),
            Self::Sensitive(message) => write!(f, "protected path: {message}"),
            Self::InvalidPath(message) => write!(f, "invalid path: {message}"),
            Self::Network(message) => write!(f, "network request blocked: {message}"),
        }
    }
}

impl std::error::Error for SandboxError {}
