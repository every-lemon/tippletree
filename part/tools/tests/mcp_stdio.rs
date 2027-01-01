use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::json;
use tipple_config::{Config, McpServerConfig, Permission};
use tipple_tools::{load_mcp_servers, Execution, McpClient, McpError, ToolContext, ToolRegistry};

fn mock_server() -> McpServerConfig {
    McpServerConfig {
        command: env!("CARGO_BIN_EXE_tipple-mcp-mock").to_string(),
        args: Vec::new(),
        env: BTreeMap::new(),
        enabled: true,
        ..McpServerConfig::default()
    }
}

#[tokio::test]
async fn client_handles_initialize_list_call_error_timeout() {
    let client = McpClient::connect("mock", &mock_server(), Duration::from_secs(5))
        .await
        .unwrap();
    assert!(!client.protocol_version().is_empty());
    assert!(client.is_alive());

    let tools = client.list_tools().await.unwrap();
    assert_eq!(tools.len(), 3);
    let echo = tools.iter().find(|tool| tool.name == "echo").unwrap();
    assert_eq!(echo.input_schema["properties"]["text"]["type"], "string");

    let mut notifications = client.subscribe();
    let result = client
        .call_tool("echo", json!({"text": "hi"}), Duration::from_secs(5))
        .await
        .unwrap();
    assert!(!result.is_error);
    assert_eq!(result.content, "echo:hi");
    let notification = tokio::time::timeout(Duration::from_secs(2), notifications.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(notification["method"], "notifications/message");

    let failure = client
        .call_tool("fail", json!({}), Duration::from_secs(5))
        .await
        .unwrap();
    assert!(failure.is_error);
    assert_eq!(failure.content, "boom");

    let rpc_error = client
        .call_tool("missing", json!({}), Duration::from_secs(5))
        .await
        .unwrap_err();
    assert!(matches!(rpc_error, McpError::Rpc { code: -32602, .. }));

    let timeout = client
        .call_tool("slow", json!({}), Duration::from_millis(200))
        .await
        .unwrap_err();
    assert_eq!(timeout, McpError::Timeout);

    client.shutdown().await;
    assert!(!client.is_alive());
}

#[tokio::test]
async fn oversized_server_line_is_dropped_and_the_client_keeps_working() {
    let mut server = mock_server();
    server.args = vec!["--flood".to_string()];
    let client = McpClient::connect("flood", &server, Duration::from_secs(10))
        .await
        .unwrap();
    assert!(client.is_alive());
    let tools = client.list_tools().await.unwrap();
    assert_eq!(tools.len(), 3);
    let result = client
        .call_tool(
            "echo",
            json!({"text": "after flood"}),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
    assert_eq!(result.content, "echo:after flood");
    client.shutdown().await;
}

#[tokio::test]
async fn malformed_server_response_surfaces_an_error() {
    let mut server = mock_server();
    server.args = vec!["--malformed".to_string()];
    let error = match McpClient::connect("bad", &server, Duration::from_millis(250)).await {
        Ok(_) => panic!("malformed server should not connect"),
        Err(error) => error,
    };
    assert!(
        matches!(
            error,
            McpError::Timeout | McpError::Protocol(_) | McpError::Closed
        ),
        "unexpected error: {error:?}"
    );
    let mut config = Config::default();
    config.mcp.servers.insert("bad".to_string(), server);
    let registry = ToolRegistry::new();
    let report = load_mcp_servers(&registry, &config, Duration::from_millis(250)).await;
    assert!(report.started.is_empty());
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].0, "bad");
}

#[tokio::test]
async fn registers_prefixed_tools_and_applies_permissions() {
    let mut config = Config::default();
    config.mcp.servers.insert("mock".to_string(), mock_server());
    let mut registry = ToolRegistry::new();
    let report = load_mcp_servers(&registry, &config, Duration::from_secs(5)).await;
    assert_eq!(report.started, vec!["mock".to_string()]);
    assert!(report.errors.is_empty());
    assert!(report.tools.iter().any(|name| name == "mcp__mock__echo"));

    let definition = registry
        .definitions()
        .into_iter()
        .find(|definition| definition.name == "mcp__mock__echo")
        .unwrap();
    assert_eq!(definition.input_schema["required"][0], "text");

    let ctx = ToolContext::new(std::env::temp_dir());
    let asked = registry
        .execute("mcp__mock__echo", json!({"text": "hi"}), &ctx)
        .await;
    assert!(matches!(asked, Execution::PermissionRequired { .. }));

    registry.set_permission("mcp__mock__echo", Permission::Allow);
    registry.set_permission("mcp__mock__fail", Permission::Allow);
    let completed = registry
        .execute("mcp__mock__echo", json!({"text": "hi"}), &ctx)
        .await;
    match completed {
        Execution::Completed(output) => {
            assert!(!output.is_error);
            assert_eq!(output.content, "echo:hi");
        }
        other => panic!("unexpected execution: {other:?}"),
    }
    let failed = registry.execute("mcp__mock__fail", json!({}), &ctx).await;
    match failed {
        Execution::Completed(output) => {
            assert!(output.is_error);
            assert_eq!(output.content, "boom");
        }
        other => panic!("unexpected execution: {other:?}"),
    }

    registry.shutdown_mcp().await;
    let dropped = registry.prune_unavailable();
    assert!(dropped.iter().any(|name| name == "mcp__mock__echo"));
    assert!(registry.get("mcp__mock__echo").is_none());
}

#[tokio::test]
async fn broken_server_is_reported_without_crashing() {
    let mut config = Config::default();
    config.mcp.servers.insert(
        "broken".to_string(),
        McpServerConfig {
            command: "/nonexistent/tipple-mcp-server".to_string(),
            args: Vec::new(),
            env: BTreeMap::new(),
            enabled: true,
            ..McpServerConfig::default()
        },
    );
    config.mcp.servers.insert(
        "disabled".to_string(),
        McpServerConfig {
            command: "/nonexistent/also-disabled".to_string(),
            args: Vec::new(),
            env: BTreeMap::new(),
            enabled: false,
            ..McpServerConfig::default()
        },
    );
    let registry = ToolRegistry::new();
    let report = load_mcp_servers(&registry, &config, Duration::from_secs(2)).await;
    assert!(report.started.is_empty());
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.errors[0].0, "broken");
    assert!(registry.definitions().is_empty());
}
