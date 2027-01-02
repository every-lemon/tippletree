use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionError {
    Io(String),
    Parse(String),
    NotFound(String),
    InvalidId(String),
    AlreadyExists(String),
    InvalidFork(String),
    InvalidBookmark(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(f, "session io error: {message}"),
            Self::Parse(message) => write!(f, "session parse error: {message}"),
            Self::NotFound(id) => write!(f, "session not found: {id}"),
            Self::InvalidId(id) => write!(f, "invalid session id: {id}"),
            Self::AlreadyExists(id) => write!(f, "session already exists: {id}"),
            Self::InvalidFork(message) => write!(f, "invalid fork: {message}"),
            Self::InvalidBookmark(message) => write!(f, "invalid bookmark: {message}"),
        }
    }
}

impl std::error::Error for SessionError {}
