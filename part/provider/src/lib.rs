pub mod anthropic;
pub mod bedrock;
pub mod catalog;
pub mod coordination;
pub mod copilot;
pub mod eventstream;
pub mod gemini;
pub mod image;
pub mod local;
pub mod openai;
pub mod provider;
pub mod registry;
pub mod responses;
pub mod retry;
pub mod sigv4;
pub mod sse;
pub mod types;
pub mod vertex;

pub use anthropic::{AnthropicDecoder, AnthropicProvider};
pub use bedrock::{BedrockDecoder, BedrockProvider};
pub use catalog::{
    curated_models, curated_models_for, enrich_model, model_with_fallback, static_catalog,
};
pub use coordination::{shared_coordinator, ProviderCoordinator};
pub use copilot::CopilotProvider;
pub use eventstream::EventStreamDecoder;
pub use gemini::{GeminiDecoder, GeminiProvider};
pub use image::{
    clipboard_image, content_hash, image_dimensions, image_from_base64, save_attachment,
    supports_images, ImageContent, ImageMediaType, ImageSource, MAX_IMAGE_BYTES,
    MAX_SESSION_INLINE_BYTES,
};
pub use local::{
    format_bytes, host_port, local_launch_plan, local_provider_base_url, local_root_url,
    probe_local, resolve_runtime, root_of, supports_gpu_layers, LocalLaunchPlan, LocalLoadedModel,
    LocalModelInfo, LocalRuntime, LocalServerStatus, LLAMACPP_DEFAULT_PORT, LLAMACPP_DEFAULT_URL,
    OLLAMA_DEFAULT_PORT, OLLAMA_DEFAULT_URL,
};
pub use openai::{preset_base_url, OpenAiApiMode, OpenAiAuth, OpenAiDecoder, OpenAiProvider};
pub use provider::{
    normalize_error, parse_retry_after, sse_response_stream, status_error, ChatStream, Provider,
    StreamDecoder,
};
pub use registry::{
    known_providers, validate_base_url, ProviderCatalog, ProviderRegistry, KNOWN_PROVIDERS,
};
pub use responses::ResponsesDecoder;
pub use retry::{RetryPolicy, RetryingProvider};
pub use sigv4::{sign_headers, AwsCredentials};
pub use sse::{SseEvent, SseParser};
pub use types::{
    ChatRequest, Content, Message, ModelInfo, ProviderError, ProviderProbe, ProviderQuota,
    ProviderWaitNotice, Role, StopReason, StreamEvent, TokenUsage, ToolDef,
};
pub use vertex::{service_account_jwt, VertexProvider};
