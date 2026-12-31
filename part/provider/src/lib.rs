pub mod anthropic;
pub mod catalog;
pub mod openai;
pub mod provider;
pub mod registry;
pub mod sse;
pub mod types;

pub use anthropic::{AnthropicDecoder, AnthropicProvider};
pub use catalog::{
    curated_models, curated_models_for, enrich_model, model_with_fallback, static_catalog,
};
pub use openai::{preset_base_url, OpenAiAuth, OpenAiDecoder, OpenAiProvider};
pub use provider::{sse_response_stream, ChatStream, Provider, StreamDecoder};
pub use registry::{
    known_providers, ProviderCatalog, ProviderRegistry, KNOWN_PROVIDERS,
};
pub use sse::{SseEvent, SseParser};
pub use types::{
    ChatRequest, Content, Message, ModelInfo, ProviderError, Role, StopReason, StreamEvent,
    TokenUsage, ToolDef,
};
