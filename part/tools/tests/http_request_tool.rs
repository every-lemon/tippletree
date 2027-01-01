use std::path::PathBuf;

use serde_json::json;
use tipple_tools::builtins::http_request::HttpRequestTool;
use tipple_tools::{Tool, ToolContext, ToolError};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tipple-http-request-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn ctx(dir: &PathBuf) -> ToolContext {
    ToolContext::new(dir.clone())
}

#[test]
fn declares_its_schema_and_name() {
    let tool = HttpRequestTool;
    assert_eq!(tool.name(), "http_request");
    let schema = tool.input_schema();
    assert_eq!(schema["type"], "object");
    assert!(schema["properties"]["url"].is_object());
    assert!(schema["properties"]["auth"].is_object());
    assert!(!tool.description().is_empty());
}

#[tokio::test]
async fn offline_mode_refuses_before_any_request() {
    let dir = temp_dir("offline");
    let tool = HttpRequestTool;
    let mut context = ctx(&dir);
    context.offline = true;
    let output = tool
        .execute(json!({"url": "https://example.com"}), &context)
        .await
        .expect("offline mode returns an error output");
    assert!(output.is_error);
    assert!(output.content.contains("offline mode"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rejects_missing_url_and_malformed_fields() {
    let dir = temp_dir("args");
    let tool = HttpRequestTool;
    let context = ctx(&dir);
    for (input, expected) in [
        (json!({}), "missing url"),
        (json!({"url": "   "}), "missing url"),
        (
            json!({"url": "https://example.com", "headers": "no"}),
            "headers",
        ),
        (
            json!({"url": "https://example.com", "query": ["a"]}),
            "query",
        ),
        (
            json!({"url": "https://example.com", "headers": {"x": [1]}}),
            "headers.x",
        ),
        (
            json!({"url": "https://example.com", "auth": "bearer"}),
            "auth must be an object",
        ),
        (
            json!({"url": "https://example.com", "auth": {"kind": "bearer"}}),
            "secret",
        ),
    ] {
        let err = tool
            .execute(input.clone(), &context)
            .await
            .expect_err("invalid input must be rejected");
        assert!(
            matches!(err, ToolError::InvalidArgs(_)),
            "input {input} gave {err:?}"
        );
        assert!(
            err.to_string().contains(expected),
            "input {input} gave {err}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn policy_denies_unsupported_schemes_and_private_hosts() {
    let dir = temp_dir("policy");
    let tool = HttpRequestTool;
    let context = ctx(&dir);
    for url in [
        "ftp://example.com/file",
        "http://169.254.169.254/latest/meta-data",
        "http://localhost:8080/admin",
        "http://metadata.google.internal/computeMetadata/v1/",
        "https://[::1]/",
    ] {
        let err = tool
            .execute(json!({"url": url}), &context)
            .await
            .expect_err("policy must deny the url");
        assert!(
            matches!(err, ToolError::Denied(_)),
            "url {url} gave {err:?}"
        );
    }
    let err = tool
        .execute(json!({"url": "not-a-url"}), &context)
        .await
        .expect_err("url without a scheme must be denied");
    assert!(matches!(err, ToolError::Denied(_)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn saved_request_names_are_resolved_from_the_workspace() {
    let dir = temp_dir("saved");
    let tool = HttpRequestTool;
    let context = ctx(&dir);
    let missing = tool
        .execute(json!({"request": "no-such-request"}), &context)
        .await
        .expect_err("unknown saved requests must be rejected");
    assert!(matches!(missing, ToolError::InvalidArgs(_)));
    let bad_params = tool
        .execute(
            json!({"request": "no-such-request", "params": {"id": {"nested": true}}}),
            &context,
        )
        .await
        .expect_err("non-scalar params must be rejected");
    assert!(matches!(bad_params, ToolError::InvalidArgs(_)));
    assert!(!missing.to_string().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
