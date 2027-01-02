use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value};
use tipple_sandbox::WebPolicy;

use crate::http_client::{
    format_response, resolve_saved_request, response_json, send_with_policy, HttpAuth,
    HttpRequestSpec, SavedRequestLoader, DEFAULT_TIMEOUT_SECS, MAX_TIMEOUT_SECS,
};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

pub struct HttpRequestTool;

fn apply_runtime_overrides(spec: &mut HttpRequestSpec, input: &Value) -> Result<(), ToolError> {
    if let Some(method) = input
        .get("method")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        spec.method = method.to_string();
    }
    if let Some(url) = input
        .get("url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        spec.url = url.to_string();
    }
    for (name, value) in string_map(input.get("headers"), "headers")? {
        spec.headers
            .retain(|key, _| !key.eq_ignore_ascii_case(&name));
        spec.headers.insert(name, value);
    }
    for (name, value) in string_map(input.get("query"), "query")? {
        spec.query.insert(name, value);
    }
    let body = input.get("body").and_then(Value::as_str);
    let json = input.get("json").filter(|value| !value.is_null());
    let form = string_map(input.get("form"), "form")?;
    let runtime_kinds = [body.is_some(), json.is_some(), !form.is_empty()]
        .into_iter()
        .filter(|present| *present)
        .count();
    if let Some(body) = body {
        spec.body = Some(body.to_string());
    }
    if let Some(json) = json {
        spec.json = Some(json.clone());
    }
    if !form.is_empty() {
        spec.form = form;
    }
    if runtime_kinds == 1 {
        if body.is_some() {
            spec.json = None;
            spec.form.clear();
        }
        if json.is_some() {
            spec.body = None;
            spec.form.clear();
        }
        if !spec.form.is_empty() {
            spec.body = None;
            spec.json = None;
        }
    }
    if let Some(auth) = parse_auth(input.get("auth"))? {
        spec.auth = Some(auth);
    }
    if let Some(timeout) = input.get("timeout_secs").and_then(Value::as_u64) {
        spec.timeout_secs = Some(timeout.min(MAX_TIMEOUT_SECS));
    }
    if let Some(follow) = input.get("follow_redirects").and_then(Value::as_bool) {
        spec.follow_redirects = Some(follow);
    }
    if let Some(cap) = input.get("max_body_bytes").and_then(Value::as_u64) {
        spec.max_body_bytes = Some(cap as usize);
    }
    Ok(())
}

fn saved_request_name(input: &Value) -> Option<String> {
    input
        .get("request")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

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
        "Call an HTTP API: method, URL, query, headers, JSON/form/text body, secret-referenced auth, timeout and redirect control, with secret-redacted response output; run a saved request by name from .tippletree/http-requests/ with parameter overrides"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "request": {"type": "string", "description": "Saved request name from .tippletree/http-requests/; other fields given at run time (headers, query, timeout_secs, and so on) override the saved values"},
                "params": {"type": "object", "description": "Values for {{placeholder}} parameters in a saved request"},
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
            "required": []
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
        let config = tipple_config::load().unwrap_or_default();
        let spec = match saved_request_name(&input) {
            Some(name) => {
                let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                let report = SavedRequestLoader::from_env(&cwd).load();
                let overrides = string_map(input.get("params"), "params")?;
                let mut spec = resolve_saved_request(&report, &name, &overrides)
                    .map_err(ToolError::InvalidArgs)?;
                apply_runtime_overrides(&mut spec, &input)?;
                spec
            }
            None => {
                let url = input
                    .get("url")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        ToolError::InvalidArgs(
                            "missing url (or a saved request name under `request`)".to_string(),
                        )
                    })?
                    .to_string();
                HttpRequestSpec {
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
                }
            }
        };
        check_policy(ctx, &spec.url)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn invalid_message(error: ToolError) -> String {
        match error {
            ToolError::InvalidArgs(message) => message,
            other => panic!("expected an invalid-arguments error, got {other}"),
        }
    }

    #[test]
    fn saved_request_name_ignores_blank_and_missing_values() {
        assert_eq!(
            saved_request_name(&json!({"request": "  list-users  "})),
            Some("list-users".to_string())
        );
        assert_eq!(saved_request_name(&json!({"request": "   "})), None);
        assert_eq!(saved_request_name(&json!({"request": 7})), None);
        assert_eq!(saved_request_name(&json!({})), None);
    }

    #[test]
    fn string_map_accepts_scalars_and_rejects_containers() {
        let map = string_map(
            Some(&json!({"Accept": "text/plain", "X-Count": 3, "X-Flag": true})),
            "headers",
        )
        .expect("scalar entries are accepted");
        assert_eq!(map.get("Accept").map(String::as_str), Some("text/plain"));
        assert_eq!(map.get("X-Count").map(String::as_str), Some("3"));
        assert_eq!(map.get("X-Flag").map(String::as_str), Some("true"));

        assert!(string_map(None, "headers")
            .expect("missing map is empty")
            .is_empty());
        assert!(string_map(Some(&Value::Null), "query")
            .expect("null map is empty")
            .is_empty());

        let nested = string_map(Some(&json!({"X-Tags": ["a"]})), "headers");
        assert_eq!(
            invalid_message(nested.err().expect("nested value is refused")),
            "headers.X-Tags must be a string"
        );
        let wrong_shape = string_map(Some(&json!(["a"])), "query");
        assert_eq!(
            invalid_message(wrong_shape.err().expect("array is refused")),
            "query must be an object of string values"
        );
    }

    #[test]
    fn parse_auth_defaults_to_bearer_and_requires_a_secret() {
        assert!(parse_auth(None).expect("no auth").is_none());
        assert!(parse_auth(Some(&Value::Null)).expect("null auth").is_none());

        let auth = parse_auth(Some(&json!({"secret": " env:API_TOKEN "})))
            .expect("secret alone is enough")
            .expect("auth is present");
        assert_eq!(auth.kind, "bearer");
        assert_eq!(auth.secret, "env:API_TOKEN");
        assert!(auth.username.is_none());
        assert!(auth.header.is_none());

        let basic = parse_auth(Some(&json!({
            "kind": "basic",
            "secret": "env:PASS",
            "username": "svc",
            "header": "  "
        })))
        .expect("basic auth parses")
        .expect("auth is present");
        assert_eq!(basic.kind, "basic");
        assert_eq!(basic.username.as_deref(), Some("svc"));
        assert!(basic.header.is_none());

        let missing = parse_auth(Some(&json!({"kind": "bearer"})));
        assert_eq!(
            invalid_message(missing.err().expect("secret is required")),
            "auth needs a secret reference such as env:API_TOKEN"
        );
        let wrong_shape = parse_auth(Some(&json!("token")));
        assert_eq!(
            invalid_message(wrong_shape.err().expect("string auth is refused")),
            "auth must be an object"
        );
    }

    #[tokio::test]
    async fn offline_mode_refuses_before_touching_the_network() {
        let ctx = ToolContext::new(".").with_offline(true);
        let output = HttpRequestTool
            .execute(json!({"url": "https://example.com/api"}), &ctx)
            .await
            .expect("offline refusal is a tool result");
        assert!(output.is_error);
        assert!(output
            .content
            .contains("offline mode: network access is disabled"));
    }

    #[tokio::test]
    async fn missing_url_without_a_saved_request_is_invalid_arguments() {
        let ctx = ToolContext::new(".");
        let error = HttpRequestTool
            .execute(json!({"method": "POST"}), &ctx)
            .await
            .expect_err("a request needs a url or a saved request name");
        assert_eq!(
            invalid_message(error),
            "missing url (or a saved request name under `request`)"
        );
    }

    #[test]
    fn runtime_fields_override_a_saved_request_without_dropping_the_rest() {
        let mut spec = HttpRequestSpec {
            method: "GET".to_string(),
            url: "https://api.example.test/users".to_string(),
            query: BTreeMap::from([
                ("page".to_string(), "1".to_string()),
                ("sort".to_string(), "name".to_string()),
            ]),
            headers: BTreeMap::from([
                ("Accept".to_string(), "application/json".to_string()),
                ("X-Base".to_string(), "saved".to_string()),
            ]),
            timeout_secs: Some(10),
            ..HttpRequestSpec::default()
        };
        apply_runtime_overrides(
            &mut spec,
            &json!({
                "headers": {"accept": "text/plain", "X-Trace": "abc"},
                "query": {"page": "2"},
                "timeout_secs": 999,
                "format": "json"
            }),
        )
        .expect("overrides apply");

        assert_eq!(spec.method, "GET");
        assert_eq!(spec.url, "https://api.example.test/users");
        assert_eq!(spec.headers.len(), 3, "{:?}", spec.headers);
        assert_eq!(
            spec.headers.get("accept").map(String::as_str),
            Some("text/plain")
        );
        assert!(spec.headers.keys().all(|key| key != "Accept"));
        assert_eq!(
            spec.headers.get("X-Base").map(String::as_str),
            Some("saved")
        );
        assert_eq!(spec.headers.get("X-Trace").map(String::as_str), Some("abc"));
        assert_eq!(spec.query.get("page").map(String::as_str), Some("2"));
        assert_eq!(spec.query.get("sort").map(String::as_str), Some("name"));
        assert_eq!(spec.timeout_secs, Some(MAX_TIMEOUT_SECS));
    }

    #[test]
    fn runtime_overrides_leave_an_untouched_saved_request_alone() {
        let mut spec = HttpRequestSpec {
            method: "POST".to_string(),
            url: "https://api.example.test/users".to_string(),
            headers: BTreeMap::from([("Accept".to_string(), "application/json".to_string())]),
            ..HttpRequestSpec::default()
        };
        let before = spec.clone();
        apply_runtime_overrides(&mut spec, &json!({"params": {"id": "7"}}))
            .expect("nothing to override");
        assert_eq!(spec, before);
    }

    #[test]
    fn runtime_body_overrides_replace_the_saved_body_kind() {
        let mut spec = HttpRequestSpec {
            method: "POST".to_string(),
            url: "https://api.example.test/users".to_string(),
            json: Some(json!({"saved": true})),
            ..HttpRequestSpec::default()
        };
        apply_runtime_overrides(&mut spec, &json!({"body": "raw text"}))
            .expect("body override applies");
        assert_eq!(spec.body.as_deref(), Some("raw text"));
        assert!(spec.json.is_none());
        assert!(spec.form.is_empty());

        let mut spec = HttpRequestSpec {
            method: "POST".to_string(),
            url: "https://api.example.test/users".to_string(),
            body: Some("saved text".to_string()),
            ..HttpRequestSpec::default()
        };
        apply_runtime_overrides(&mut spec, &json!({"json": {"fresh": 1}}))
            .expect("json override applies");
        assert_eq!(spec.json, Some(json!({"fresh": 1})));
        assert!(spec.body.is_none());

        let mut spec = HttpRequestSpec {
            method: "POST".to_string(),
            url: "https://api.example.test/users".to_string(),
            json: Some(json!({"saved": true})),
            ..HttpRequestSpec::default()
        };
        apply_runtime_overrides(&mut spec, &json!({"form": {"field": "value"}}))
            .expect("form override applies");
        assert_eq!(spec.form.get("field").map(String::as_str), Some("value"));
        assert!(spec.json.is_none());
        assert!(spec.body.is_none());
    }

    #[test]
    fn input_schema_exposes_the_documented_fields() {
        let schema = HttpRequestTool.input_schema();
        let properties = schema["properties"].as_object().expect("properties object");
        for field in [
            "request",
            "params",
            "method",
            "url",
            "query",
            "headers",
            "json",
            "form",
            "body",
            "auth",
            "timeout_secs",
            "follow_redirects",
            "max_body_bytes",
            "format",
        ] {
            assert!(properties.contains_key(field), "schema is missing {field}");
        }
        assert!(schema["required"]
            .as_array()
            .expect("required array")
            .is_empty());
        assert_eq!(HttpRequestTool.name(), "http_request");
    }
}
