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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderQuota {
    pub requests_limit: Option<u64>,
    pub requests_remaining: Option<u64>,
    pub tokens_limit: Option<u64>,
    pub tokens_remaining: Option<u64>,
}

impl ProviderQuota {
    pub fn is_empty(&self) -> bool {
        self.requests_limit.is_none()
            && self.requests_remaining.is_none()
            && self.tokens_limit.is_none()
            && self.tokens_remaining.is_none()
    }

    pub fn summary(&self) -> String {
        fn pair(label: &str, remaining: Option<u64>, limit: Option<u64>) -> Option<String> {
            if remaining.is_none() && limit.is_none() {
                return None;
            }
            let show = |value: Option<u64>| {
                value
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| "?".to_string())
            };
            Some(format!("{label} {}/{}", show(remaining), show(limit)))
        }

        [
            pair("requests", self.requests_remaining, self.requests_limit),
            pair("tokens", self.tokens_remaining, self.tokens_limit),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProviderProbe {
    pub models: Vec<ModelInfo>,
    pub quota: Option<ProviderQuota>,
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
    Status {
        status: u16,
        body: String,
    },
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
            Self::Status { status, .. } => *status == 408 || *status == 429 || *status >= 500,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::{ImageContent, ImageSource};
    use serde_json::json;

    fn sample_image() -> ImageContent {
        ImageContent {
            media_type: "image/png".to_string(),
            source: ImageSource::Path {
                path: "diagram.png".to_string(),
            },
            hash: None,
            size_bytes: None,
        }
    }

    #[test]
    fn message_helpers_build_roles_and_join_text_blocks() {
        let user = Message::user("hello");
        assert_eq!(user.role, Role::User);
        assert_eq!(user.text(), "hello");
        let assistant = Message::assistant("hi");
        assert_eq!(assistant.role, Role::Assistant);
        let mixed = Message::new(
            Role::Assistant,
            vec![
                Content::text("first"),
                Content::thinking("hidden"),
                Content::tool_use("call_1", "shell", json!({"command": "ls"})),
                Content::text("second"),
            ],
        );
        assert_eq!(mixed.text(), "first\nsecond");
        let tool_only = Message::new(
            Role::User,
            vec![Content::tool_result("call_1", "output", true)],
        );
        assert_eq!(tool_only.text(), "");
    }

    #[test]
    fn user_with_images_skips_empty_text_and_keeps_images() {
        let image = sample_image();
        let with_text = Message::user_with_images("look", vec![image.clone()]);
        assert_eq!(with_text.role, Role::User);
        assert_eq!(with_text.content.len(), 2);
        assert_eq!(with_text.content[0], Content::text("look"));
        assert_eq!(with_text.content[1], Content::image(image.clone()));
        let only_images = Message::user_with_images("", vec![image.clone()]);
        assert_eq!(only_images.content, vec![Content::image(image.clone())]);
        assert!(Message::user_with_images("", Vec::new()).content.is_empty());
    }

    #[test]
    fn token_usage_totals_and_merge_keep_cache_counts() {
        let mut usage = TokenUsage {
            input_tokens: 10,
            output_tokens: 5,
            cache_creation_input_tokens: 100,
            cache_read_input_tokens: 50,
        };
        assert_eq!(usage.total(), 15);
        usage.merge(&TokenUsage {
            input_tokens: 7,
            output_tokens: 3,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 20,
        });
        assert_eq!(
            usage,
            TokenUsage {
                input_tokens: 7,
                output_tokens: 3,
                cache_creation_input_tokens: 100,
                cache_read_input_tokens: 20,
            }
        );
        assert_eq!(TokenUsage::default().total(), 0);
    }

    #[test]
    fn model_info_builders_attach_limits_and_pricing() {
        let info = ModelInfo::new("claude-sonnet-4", "anthropic", 200_000)
            .with_max_output(8192)
            .with_pricing(3.0, 15.0);
        assert_eq!(info.id, "claude-sonnet-4");
        assert_eq!(info.provider, "anthropic");
        assert_eq!(info.context_window, 200_000);
        assert_eq!(info.max_output_tokens, Some(8192));
        assert_eq!(info.input_cost_per_million, Some(3.0));
        assert_eq!(info.output_cost_per_million, Some(15.0));
    }

    #[test]
    fn content_and_roles_round_trip_through_json() {
        let message = Message::new(
            Role::Tool,
            vec![
                Content::text("hello"),
                Content::thinking("plan"),
                Content::tool_use("call_1", "edit", json!({"path": "a.txt"})),
                Content::tool_result("call_1", "ok", false),
                Content::image(sample_image()),
            ],
        );
        let encoded = serde_json::to_value(&message).unwrap();
        assert_eq!(encoded["role"], "tool");
        assert_eq!(encoded["content"][0]["type"], "text");
        assert_eq!(encoded["content"][1]["type"], "thinking");
        assert_eq!(encoded["content"][2]["type"], "tool_use");
        assert_eq!(encoded["content"][2]["name"], "edit");
        assert_eq!(encoded["content"][3]["type"], "tool_result");
        assert_eq!(encoded["content"][3]["is_error"], false);
        assert_eq!(encoded["content"][4]["type"], "image");
        let decoded: Message = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded, message);
        assert_eq!(
            serde_json::to_string(&StopReason::EndTurn).unwrap(),
            "\"end_turn\""
        );
        assert_eq!(
            serde_json::to_string(&StopReason::Cancelled).unwrap(),
            "\"cancelled\""
        );
        assert_eq!(
            serde_json::to_string(&Role::Assistant).unwrap(),
            "\"assistant\""
        );
    }

    #[test]
    fn context_overflow_text_detects_known_markers_case_insensitively() {
        assert!(is_context_overflow_text("Error: Context_Length_Exceeded"));
        assert!(is_context_overflow_text(
            "This model's maximum context length is 8192 tokens"
        ));
        assert!(is_context_overflow_text(
            "prompt is too long: 200000 tokens"
        ));
        assert!(is_context_overflow_text("input is too long for this model"));
        assert!(is_context_overflow_text("too many tokens in the request"));
        assert!(is_context_overflow_text("token limit reached"));
        assert!(is_context_overflow_text("max_tokens too large"));
        assert!(is_context_overflow_text("request too large"));
        assert!(is_context_overflow_text("exceeds the context window"));
        assert!(!is_context_overflow_text("invalid api key"));
        assert!(!is_context_overflow_text(""));
    }

    #[test]
    fn provider_error_classification_controls_retry_and_categories() {
        let auth = ProviderError::Auth("bad key".to_string());
        assert!(!auth.retryable());
        assert!(auth.is_auth());
        let rate = ProviderError::RateLimit {
            message: "slow down".to_string(),
            retry_after_ms: Some(1500),
        };
        assert!(rate.retryable());
        assert!(rate.is_rate_limit());
        assert_eq!(rate.retry_after_ms(), Some(1500));
        assert!(!rate.is_auth());
        assert!(!rate.is_context_overflow());
        let overflow = ProviderError::ContextOverflow("too big".to_string());
        assert!(!overflow.retryable());
        assert!(overflow.is_context_overflow());
        assert_eq!(overflow.retry_after_ms(), None);
        assert!(ProviderError::Network("reset".to_string()).retryable());
        assert!(ProviderError::Http("timeout".to_string()).retryable());
        assert!(!ProviderError::Parse("bad json".to_string()).retryable());
        assert!(!ProviderError::Config("missing".to_string()).retryable());
        assert!(!ProviderError::Unsupported("nope".to_string()).retryable());
        for status in [408, 429, 500, 503] {
            assert!(
                ProviderError::Status {
                    status,
                    body: "err".to_string(),
                }
                .retryable(),
                "status {status}"
            );
            assert!(
                ProviderError::Protocol {
                    status: Some(status),
                    message: "err".to_string(),
                }
                .retryable(),
                "protocol status {status}"
            );
        }
        assert!(!ProviderError::Status {
            status: 400,
            body: "err".to_string(),
        }
        .retryable());
        assert!(!ProviderError::Status {
            status: 404,
            body: "missing".to_string(),
        }
        .retryable());
        assert!(!ProviderError::Protocol {
            status: None,
            message: "err".to_string(),
        }
        .retryable());
        assert!(!ProviderError::Protocol {
            status: Some(401),
            message: "err".to_string(),
        }
        .retryable());
        assert!(ProviderError::Status {
            status: 400,
            body: "maximum context length exceeded".to_string(),
        }
        .is_context_overflow());
        assert!(ProviderError::Protocol {
            status: None,
            message: "prompt is too long".to_string(),
        }
        .is_context_overflow());
        assert!(!ProviderError::Status {
            status: 400,
            body: "bad request".to_string(),
        }
        .is_context_overflow());
        assert!(!ProviderError::Network("context window".to_string()).is_context_overflow());
    }

    #[test]
    fn provider_error_display_includes_status_when_present() {
        assert_eq!(
            ProviderError::Auth("bad key".to_string()).to_string(),
            "provider authentication error: bad key"
        );
        assert_eq!(
            ProviderError::RateLimit {
                message: "slow down".to_string(),
                retry_after_ms: None,
            }
            .to_string(),
            "provider rate limit: slow down"
        );
        assert_eq!(
            ProviderError::ContextOverflow("c".to_string()).to_string(),
            "provider context overflow: c"
        );
        assert_eq!(
            ProviderError::Network("n".to_string()).to_string(),
            "provider network error: n"
        );
        assert_eq!(
            ProviderError::Protocol {
                status: Some(502),
                message: "bad gateway".to_string(),
            }
            .to_string(),
            "provider protocol error (status 502): bad gateway"
        );
        assert_eq!(
            ProviderError::Protocol {
                status: None,
                message: "closed".to_string(),
            }
            .to_string(),
            "provider protocol error: closed"
        );
        assert_eq!(
            ProviderError::Status {
                status: 429,
                body: "rate".to_string(),
            }
            .to_string(),
            "provider returned status 429: rate"
        );
        assert_eq!(
            ProviderError::Http("io".to_string()).to_string(),
            "provider request failed: io"
        );
        assert_eq!(
            ProviderError::Parse("x".to_string()).to_string(),
            "provider response parse error: x"
        );
        assert_eq!(
            ProviderError::Config("y".to_string()).to_string(),
            "provider configuration error: y"
        );
        assert_eq!(
            ProviderError::Unsupported("z".to_string()).to_string(),
            "provider unsupported: z"
        );
    }
}
