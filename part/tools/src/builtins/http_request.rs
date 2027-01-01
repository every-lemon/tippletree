use std::collections::BTreeMap;

use serde_json::{json, Value};
use tipple_sandbox::WebPolicy;

use crate::http_client::{
    format_response, response_json, send_with_policy, HttpAuth, HttpRequestSpec,
    DEFAULT_TIMEOUT_SECS, MAX_TIMEOUT_SECS,
};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

pub struct HttpRequestTool;

fn string_map(value: Option<&Value>, field: &str) -> Result<BTreeMap<String, String>, ToolError> {
    let mut map = BTreeMap::new();
    let entries = match value {
        None | Some(Value::Null) => return Ok(map),
        Some(Value::Object(entries)) => entries,
        Some(_) => {
            return Err(ToolError::InvalidArgs(format!(
                "{field} must be an object of string values"
            )));
        }
    };
    for (key, entry) in entries {
        let text = match entry {
            Value::String(text) => text.clone(),
            Value::Number(number) => number.to_string(),
            Value::Bool(flag) => flag.to_string(),
            _ => {
                return Err(ToolError::InvalidArgs(format!(
                    "{field}.{key} must be a string"
                )));
            }
        };
        map.insert(key.clone(), text);
    }
    Ok(map)
}

fn parse_auth(value: Option<&Value>) -> Result<Option<HttpAuth>, ToolError> {
    let auth = match value {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(_)) => value.unwrap_or(&Value::Null),
        Some(_) => return Err(ToolError::InvalidArgs("auth must be an object".to_string())),
    };
    let text = |field: &str| {
        auth.get(field)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    };
    let kind = text("kind").unwrap_or_else(|| "bearer".to_string());
    let secret = text("secret").ok_or_else(|| {
        ToolError::InvalidArgs("auth needs a secret reference such as env:API_TOKEN".to_string())
    })?;
    Ok(Some(HttpAuth {
        kind,
        secret,
        username: text("username"),
        header: text("header"),
    }))
}

fn check_policy(ctx: &ToolContext, url: &str) -> Result<(), ToolError> {
    let result = match &ctx.sandbox {
        Some(sandbox) => sandbox.check_url(url),
        None => WebPolicy::default().check_url(url),
    };
    result.map_err(|err| ToolError::Denied(err.to_string()))
}

#[async_trait::async_trait]
impl Tool for HttpRequestTool {
    fn name(&self) -> &str {
        "http_request"
    }

    fn description(&self) -> &str {
        "Call an HTTP API: method, URL, query, headers, JSON/form/text body, secret-referenced auth, timeout and redirect control, with secret-redacted response output"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "method": {"type": "string", "description": "HTTP method (default GET)"},
                "url": {"type": "string", "description": "HTTP or HTTPS URL"},
                "query": {"type": "object", "description": "Query parameters as name/value strings"},
                "headers": {"type": "object", "description": "Request headers as name/value strings"},
                "json": {"description": "JSON request body"},
                "form": {"type": "object", "description": "Form-encoded body fields"},
                "body": {"type": "string", "description": "Raw text request body"},
                "auth": {
                    "type": "object",
                    "properties": {
                        "kind": {"type": "string", "enum": ["bearer", "basic", "header"]},
                        "secret": {"type": "string", "description": "Secret reference: env:NAME or a [secrets] refs key"},
                        "username": {"type": "string", "description": "Username for basic auth"},
                        "header": {"type": "string", "description": "Header name for kind=header"}
                    },
                    "required": ["secret"]
                },
                "timeout_secs": {"type": "integer", "description": "Request timeout in seconds (default 30, max 300)"},
                "follow_redirects": {"type": "boolean", "description": "Follow up to five redirects (default false)"},
                "max_body_bytes": {"type": "integer", "description": "Cap on response body bytes returned"},
                "format": {"type": "string", "enum": ["text", "json"], "description": "Output format (default text)"}
            },
            "required": ["url"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "http_request",
                "offline mode: network access is disabled",
            ));
        }
        let url = input
            .get("url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArgs("missing url".to_string()))?
            .to_string();
        check_policy(ctx, &url)?;
        let spec = HttpRequestSpec {
            method: input
                .get("method")
                .and_then(Value::as_str)
                .unwrap_or("GET")
                .to_string(),
            url,
            query: string_map(input.get("query"), "query")?,
            headers: string_map(input.get("headers"), "headers")?,
            body: input
                .get("body")
                .and_then(Value::as_str)
                .map(str::to_string),
            json: input.get("json").filter(|value| !value.is_null()).cloned(),
            form: string_map(input.get("form"), "form")?,
            auth: parse_auth(input.get("auth"))?,
            timeout_secs: input
                .get("timeout_secs")
                .and_then(Value::as_u64)
                .or(Some(DEFAULT_TIMEOUT_SECS))
                .map(|value| value.min(MAX_TIMEOUT_SECS)),
            follow_redirects: input.get("follow_redirects").and_then(Value::as_bool),
            max_body_bytes: input
                .get("max_body_bytes")
                .and_then(Value::as_u64)
                .map(|value| value as usize),
        };
        let config = tipple_config::load().unwrap_or_default();
        let web_policy = match &ctx.sandbox {
            Some(sandbox) => sandbox.web_policy().clone(),
            None => WebPolicy::default(),
        };
        match send_with_policy(&spec, &config, &web_policy).await {
            Ok(response) => {
                let content = match input.get("format").and_then(Value::as_str) {
                    Some("json") => serde_json::to_string_pretty(&response_json(&response))
                        .unwrap_or_else(|_| "{}".to_string()),
                    _ => format_response(&response),
                };
                let preview: String = content.chars().take(120).collect();
                let display =
                    ToolDisplay::new(ToolKind::Read, "http_request").with_preview(preview);
                Ok(ToolOutput::new(content, display))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "http_request", message)),
        }
    }
}
