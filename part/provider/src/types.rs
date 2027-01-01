use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Content {
    Text {
        text: String,
    },
    Thinking {
        thinking: String,
        signature: Option<String>,
    },
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    ToolResult {
        tool_use_id: String,
        content: String,
        is_error: bool,
    },
    Image(crate::image::ImageContent),
}

impl Content {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    pub fn thinking(thinking: impl Into<String>) -> Self {
        Self::Thinking {
            thinking: thinking.into(),
            signature: None,
        }
    }

    pub fn tool_use(
        id: impl Into<String>,
        name: impl Into<String>,
        input: serde_json::Value,
    ) -> Self {
        Self::ToolUse {
            id: id.into(),
            name: name.into(),
            input,
        }
    }

    pub fn tool_result(
        tool_use_id: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self::ToolResult {
            tool_use_id: tool_use_id.into(),
            content: content.into(),
            is_error,
        }
    }

    pub fn image(image: crate::image::ImageContent) -> Self {
        Self::Image(image)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<Content>,
}

impl Message {
    pub fn new(role: Role, content: Vec<Content>) -> Self {
        Self { role, content }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: vec![Content::text(text)],
        }
    }

    pub fn user_with_images(
        text: impl Into<String>,
        images: Vec<crate::image::ImageContent>,
    ) -> Self {
        let mut content = Vec::with_capacity(images.len() + 1);
        let text = text.into();
        if !text.is_empty() {
            content.push(Content::text(text));
        }
        for image in images {
            content.push(Content::image(image));
        }
        Self {
            role: Role::User,
            content,
        }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: vec![Content::text(text)],
        }
    }

    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|block| match block {
                Content::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_creation_input_tokens: u32,
    pub cache_read_input_tokens: u32,
}

impl TokenUsage {
    pub fn total(&self) -> u32 {
        self.input_tokens + self.output_tokens
    }

    pub fn merge(&mut self, other: &TokenUsage) {
        self.input_tokens = other.input_tokens;
        self.output_tokens = other.output_tokens;
        if other.cache_creation_input_tokens > 0 {
            self.cache_creation_input_tokens = other.cache_creation_input_tokens;
        }
        if other.cache_read_input_tokens > 0 {
            self.cache_read_input_tokens = other.cache_read_input_tokens;
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    EndTurn,
    MaxTokens,
    StopSequence,
    ToolUse,
    ContentFilter,
    PauseTurn,
    MaxTurns,
    Cancelled,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub provider: String,
    pub context_window: u32,
    pub max_output_tokens: Option<u32>,
    pub input_cost_per_million: Option<f64>,
    pub output_cost_per_million: Option<f64>,
}

impl ModelInfo {
    pub fn new(id: impl Into<String>, provider: impl Into<String>, context_window: u32) -> Self {
        Self {
            id: id.into(),
            provider: provider.into(),
            context_window,
            max_output_tokens: None,
            input_cost_per_million: None,
            output_cost_per_million: None,
        }
    }

    pub fn with_pricing(
        mut self,
        input_cost_per_million: f64,
        output_cost_per_million: f64,
    ) -> Self {
        self.input_cost_per_million = Some(input_cost_per_million);
        self.output_cost_per_million = Some(output_cost_per_million);
        self
    }

    pub fn with_max_output(mut self, max_output_tokens: u32) -> Self {
        self.max_output_tokens = Some(max_output_tokens);
        self
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub system: Option<String>,
    pub tools: Vec<ToolDef>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub stop_sequences: Vec<String>,
    pub thinking_budget_tokens: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderWaitNotice {
    pub provider: String,
    pub reason: String,
    pub delay_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StreamEvent {
    TextDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    ToolCallStart {
        id: String,
        name: String,
    },
    ToolCallDelta {
        id: String,
        arguments_delta: String,
    },
    ToolCallDone {
        id: String,
        name: String,
        arguments: serde_json::Value,
    },
    Usage(TokenUsage),
    Done {
        stop_reason: StopReason,
    },
    Error {
        message: String,
        retryable: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    Auth(String),
    RateLimit {
        message: String,
        retry_after_ms: Option<u64>,
    },
    ContextOverflow(String),
    Network(String),
    Protocol {
        status: Option<u16>,
        message: String,
    },
    Http(String),
    Status { status: u16, body: String },
    Parse(String),
    Config(String),
    Unsupported(String),
}

pub fn is_context_overflow_text(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    [
        "context_length_exceeded",
        "context length",
        "maximum context length",
        "context window",
        "prompt is too long",
        "input is too long",
        "too many tokens",
        "token limit",
        "max_tokens too large",
        "request too large",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

impl ProviderError {
    pub fn retryable(&self) -> bool {
        match self {
            Self::Auth(_) | Self::ContextOverflow(_) => false,
            Self::RateLimit { .. } | Self::Network(_) => true,
            Self::Protocol { status, .. } => match status {
                Some(status) => *status == 408 || *status == 429 || *status >= 500,
                None => false,
            },
            Self::Status { status, .. } => {
                *status == 408 || *status == 429 || *status >= 500
            }
            Self::Http(_) => true,
            Self::Parse(_) | Self::Config(_) | Self::Unsupported(_) => false,
        }
    }

    pub fn is_auth(&self) -> bool {
        matches!(self, Self::Auth(_))
    }

    pub fn is_rate_limit(&self) -> bool {
        matches!(self, Self::RateLimit { .. })
    }

    pub fn is_context_overflow(&self) -> bool {
        match self {
            Self::ContextOverflow(_) => true,
            Self::Status { body, .. } => is_context_overflow_text(body),
            Self::Protocol { message, .. } => is_context_overflow_text(message),
            _ => false,
        }
    }

    pub fn retry_after_ms(&self) -> Option<u64> {
        match self {
            Self::RateLimit { retry_after_ms, .. } => *retry_after_ms,
            _ => None,
        }
    }
}

impl fmt::Display for ProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auth(message) => write!(f, "provider authentication error: {message}"),
            Self::RateLimit { message, .. } => write!(f, "provider rate limit: {message}"),
            Self::ContextOverflow(message) => {
                write!(f, "provider context overflow: {message}")
            }
            Self::Network(message) => write!(f, "provider network error: {message}"),
            Self::Protocol { status, message } => match status {
                Some(status) => write!(f, "provider protocol error (status {status}): {message}"),
                None => write!(f, "provider protocol error: {message}"),
            },
            Self::Http(message) => write!(f, "provider request failed: {message}"),
            Self::Status { status, body } => {
                write!(f, "provider returned status {status}: {body}")
            }
            Self::Parse(message) => write!(f, "provider response parse error: {message}"),
            Self::Config(message) => write!(f, "provider configuration error: {message}"),
            Self::Unsupported(message) => write!(f, "provider unsupported: {message}"),
        }
    }
}

impl std::error::Error for ProviderError {}
