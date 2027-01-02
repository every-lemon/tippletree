#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorClass {
    Unknown,
    MissingKey,
    Auth,
    RateLimit,
    ContextOverflow,
    Network,
    ModelNotFound,
    Quota,
}

impl ErrorClass {
    pub fn exit_code(self) -> i32 {
        match self {
            Self::Unknown => 1,
            Self::MissingKey => 2,
            Self::Auth => 3,
            Self::RateLimit => 4,
            Self::ContextOverflow => 5,
            Self::Network => 6,
            Self::ModelNotFound => 7,
            Self::Quota => 8,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "error",
            Self::MissingKey => "missing API key",
            Self::Auth => "authentication rejected",
            Self::RateLimit => "rate limited",
            Self::ContextOverflow => "context overflow",
            Self::Network => "network error",
            Self::ModelNotFound => "model not found",
            Self::Quota => "quota or billing",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FriendlyError {
    pub class: ErrorClass,
    pub headline: String,
    pub action: String,
    pub raw: String,
    pub action_key: Option<char>,
    pub action_label: Option<String>,
}

impl FriendlyError {
    pub fn one_line(&self) -> String {
        if self.action.trim().is_empty() {
            self.headline.clone()
        } else {
            format!("{} — {}", self.headline, self.action)
        }
    }

    pub fn detail_lines(&self, verbose: bool) -> Vec<String> {
        let mut lines = vec![self.headline.clone()];
        if !self.action.trim().is_empty() {
            lines.push(self.action.clone());
        }
        if let (Some(key), Some(label)) = (self.action_key, &self.action_label) {
            lines.push(format!("press {key} for {label}"));
        }
        if verbose && !self.raw.trim().is_empty() {
            lines.push(format!("detail: {}", self.raw.trim()));
        }
        lines
    }
}

fn has_any(lower: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| lower.contains(needle))
}

pub fn classify_error(message: &str, provider: Option<&str>) -> FriendlyError {
    let raw = message.trim().to_string();
    let lower = raw.to_ascii_lowercase();
    let provider_name = provider
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("the selected provider")
        .to_string();
    let env_name = provider
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(tipple_config::env_var_for_provider)
        .unwrap_or_else(|| "PROVIDER_API_KEY".to_string());

    if has_any(
        &lower,
        &[
            "insufficient_quota",
            "insufficient quota",
            "quota exceeded",
            "exceeded your current quota",
            "billing",
            "credit balance",
            "payment required",
            "out of credits",
            "not enough credits",
        ],
    ) {
        return FriendlyError {
            class: ErrorClass::Quota,
            headline: format!("{provider_name} quota or billing limit reached"),
            action: "check your plan and billing with the provider, then retry".to_string(),
            raw,
            action_key: None,
            action_label: None,
        };
    }
    if has_any(
        &lower,
        &[
            "rate limit",
            "rate-limit",
            "rate_limit",
            "429",
            "too many requests",
        ],
    ) {
        return FriendlyError {
            class: ErrorClass::RateLimit,
            headline: format!("{provider_name} is rate limiting requests"),
            action: "wait a moment and retry; lower concurrency or check your plan limits"
                .to_string(),
            raw,
            action_key: None,
            action_label: None,
        };
    }
    if has_any(
        &lower,
        &[
            "context overflow",
            "context_length_exceeded",
            "context length",
            "maximum context",
            "context window",
            "prompt is too long",
            "input is too long",
            "too many tokens",
            "token limit",
            "request too large",
            "max_tokens too large",
        ],
    ) {
        return FriendlyError {
            class: ErrorClass::ContextOverflow,
            headline: "conversation exceeds the model context window".to_string(),
            action: "compact the conversation with /compact or start a new session".to_string(),
            raw,
            action_key: None,
            action_label: None,
        };
    }
    if has_any(
        &lower,
        &[
            "network error",
            "dns",
            "failed to lookup",
            "connection refused",
            "connection reset",
            "timed out",
            "timeout",
            "unreachable",
            "error sending request",
            "connect error",
        ],
    ) {
        return FriendlyError {
            class: ErrorClass::Network,
            headline: format!("cannot reach {provider_name}"),
            action: "check your network connection or proxy and retry".to_string(),
            raw,
            action_key: None,
            action_label: None,
        };
    }
    if has_any(
        &lower,
        &[
            "model not found",
            "model_not_found",
            "unknown model",
            "does not exist",
            "no such model",
            "invalid model",
            "model is not available",
        ],
    ) || lower.contains("404")
    {
        return FriendlyError {
            class: ErrorClass::ModelNotFound,
            headline: "the requested model was not found".to_string(),
            action:
                "run `tipple models` to list available models, then switch with /model or --model"
                    .to_string(),
            raw,
            action_key: None,
            action_label: None,
        };
    }
    if has_any(
        &lower,
        &[
            "authentication error",
            "authentication failed",
            "authentication_error",
            "unauthorized",
            "invalid api key",
            "invalid x-api-key",
            "incorrect api key",
            "401",
            "permission denied: invalid",
            "auth rejected",
        ],
    ) && !has_any(
        &lower,
        &["missing api key", "api key not set", "no api key"],
    ) {
        return FriendlyError {
            class: ErrorClass::Auth,
            headline: format!("{provider_name} rejected the API key"),
            action: format!("run `tipple auth set {provider_name} <key>` or set {env_name}"),
            raw,
            action_key: Some('a'),
            action_label: Some("auth help".to_string()),
        };
    }
    if has_any(
        &lower,
        &[
            "missing api key",
            "api key not set",
            "no api key",
            "api key is not set",
            "api key missing",
            "missing key",
            "configuration error",
            "not configured",
            "no credentials",
            "credentials not found",
        ],
    ) {
        return FriendlyError {
            class: ErrorClass::MissingKey,
            headline: format!("no API key configured for {provider_name}"),
            action: format!("run `tipple auth set {provider_name} <key>` or set {env_name}"),
            raw,
            action_key: Some('a'),
            action_label: Some("auth help".to_string()),
        };
    }
    FriendlyError {
        class: ErrorClass::Unknown,
        headline: if raw.is_empty() {
            "unexpected error".to_string()
        } else {
            raw.clone()
        },
        action: "rerun with --verbose or check `tipple doctor` for details".to_string(),
        raw,
        action_key: None,
        action_label: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_missing_key_and_auth_errors() {
        let error = classify_error(
            "provider configuration error: OPENAI_API_KEY is not set",
            Some("openai"),
        );
        assert_eq!(error.class, ErrorClass::MissingKey);
        assert_eq!(error.class.exit_code(), 2);
        assert!(error.action.contains("tipple auth set openai"));
        assert!(error.action.contains("OPENAI_API_KEY"));
        assert_eq!(error.action_key, Some('a'));

        let error = classify_error(
            "provider authentication error: 401 Unauthorized",
            Some("anthropic"),
        );
        assert_eq!(error.class, ErrorClass::Auth);
        assert_eq!(error.class.exit_code(), 3);
        assert!(error.action.contains("tipple auth set anthropic"));
        assert!(error.action.contains("ANTHROPIC_API_KEY"));
        assert_eq!(
            error.action,
            "run `tipple auth set anthropic <key>` or set ANTHROPIC_API_KEY"
        );
        assert!(!error.action.contains("tipple keys"));
        assert_eq!(error.action_key, Some('a'));
    }

    #[test]
    fn classifies_rate_limit_context_network_model_and_quota() {
        let rate = classify_error("provider rate limit: too many requests", Some("openai"));
        assert_eq!(rate.class, ErrorClass::RateLimit);
        assert_eq!(rate.class.exit_code(), 4);
        assert!(rate.action.to_lowercase().contains("retry"));

        let context = classify_error(
            "provider context overflow: maximum context length exceeded",
            Some("openai"),
        );
        assert_eq!(context.class, ErrorClass::ContextOverflow);
        assert_eq!(context.class.exit_code(), 5);
        assert!(context.action.contains("compact"));

        let network = classify_error("provider network error: dns lookup failed", Some("openai"));
        assert_eq!(network.class, ErrorClass::Network);
        assert_eq!(network.class.exit_code(), 6);
        assert!(network.action.to_lowercase().contains("network"));

        let model = classify_error(
            "provider returned status 404: model_not_found",
            Some("openai"),
        );
        assert_eq!(model.class, ErrorClass::ModelNotFound);
        assert_eq!(model.class.exit_code(), 7);
        assert!(model.action.contains("tipple models"));

        let quota = classify_error("insufficient_quota: billing limit reached", Some("openai"));
        assert_eq!(quota.class, ErrorClass::Quota);
        assert_eq!(quota.class.exit_code(), 8);
        assert!(quota.action.to_lowercase().contains("billing"));
    }

    #[test]
    fn unknown_errors_keep_raw_and_one_line_formatting() {
        let error = classify_error("something odd happened", None);
        assert_eq!(error.class, ErrorClass::Unknown);
        assert_eq!(error.class.exit_code(), 1);
        assert!(error.one_line().contains("something odd happened"));
        let lines = error.detail_lines(true);
        assert!(lines
            .iter()
            .any(|line| line.contains("detail: something odd happened")));
        let lines = error.detail_lines(false);
        assert!(!lines.iter().any(|line| line.starts_with("detail:")));
    }
}
