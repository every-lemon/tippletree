use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{json, Value};
use tipple_config::{Config, Permission};
use tipple_sandbox::{Sandbox, WebPolicy};
use tipple_tools::builtins::docs_lookup::DocsLookupTool;
use tipple_tools::{Execution, Tool, ToolContext, ToolOutput, ToolRegistry};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tipple-docs-e2e-{label}-{}-{}",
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

fn completed(result: Execution) -> ToolOutput {
    match result {
        Execution::Completed(output) => output,
        Execution::PermissionRequired { tool, .. } => {
            panic!("unexpected permission request for {tool}")
        }
        Execution::Denied { tool, reason } => panic!("unexpected denial for {tool}: {reason}"),
    }
}

fn registry_for(dir: &Path) -> ToolRegistry {
    let mut config = Config::default();
    config.tools.default = Permission::Allow;
    ToolRegistry::from_config_in(&config, dir)
}

fn start_server(routes: HashMap<String, String>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_clone = seen.clone();
    thread::spawn(move || {
        for _ in 0..60 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buffer = Vec::new();
            let mut chunk = [0u8; 1024];
            loop {
                let Ok(read) = stream.read(&mut chunk) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                buffer.extend_from_slice(&chunk[..read]);
                if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let head = String::from_utf8_lossy(&buffer).to_string();
            let path = head
                .lines()
                .next()
                .unwrap_or("")
                .split_whitespace()
                .nth(1)
                .unwrap_or("/")
                .to_string();
            if let Ok(mut seen) = seen_clone.lock() {
                seen.push(path.clone());
            }
            let (status, reason, body) = match routes.get(&path) {
                Some(body) => (200, "OK", body.clone()),
                None => (404, "Not Found", "not found".to_string()),
            };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    (format!("http://{address}"), seen)
}

fn doc_page(title: &str, heading: &str, body: &str) -> String {
    format!(
        "<html><head><title>{title}</title></head><body><nav>menu</nav><main><h1>{heading}</h1><p>{body}</p></main></body></html>"
    )
}

fn local_registry(dir: &Path) -> (ToolRegistry, ToolContext) {
    let sandbox = Arc::new(Sandbox::new(dir).with_web_policy(WebPolicy::new().allow_private(true)));
    let mut registry = ToolRegistry::with_sandbox(sandbox.clone());
    registry.set_default_permission(Permission::Allow);
    registry.register(Arc::new(DocsLookupTool));
    (registry, ToolContext::new(dir).with_sandbox(sandbox))
}

#[tokio::test]
async fn docs_lookup_probes_std_and_crate_pages_on_a_local_server() {
    let dir = temp_dir("remote-probe");
    let mut routes = HashMap::new();
    routes.insert(
        "/std/option/enum.Option.html".to_string(),
        doc_page(
            "Option in std::option - Rust",
            "Enum Option",
            "An optional value.",
        ),
    );
    routes.insert(
        "/std/collections/struct.HashMap.html".to_string(),
        doc_page(
            "HashMap in std::collections - Rust",
            "Struct HashMap",
            "A hash map.",
        ),
    );
    routes.insert(
        "/serde/latest/serde/trait.Serialize.html".to_string(),
        doc_page(
            "Serialize in serde - Rust",
            "Trait Serialize",
            "A data format.",
        ),
    );
    let (base, seen) = start_server(routes);
    let (registry, ctx) = local_registry(&dir);

    let std_output = completed(
        registry
            .execute(
                "docs_lookup",
                json!({
                    "query": "std::option::Option",
                    "source": "std",
                    "base_url": base
                }),
                &ctx,
            )
            .await
            .unwrap(),
    );
    assert!(!std_output.is_error, "{}", std_output.content);
    assert!(std_output
        .content
        .contains(&format!("source: {base}/std/option/enum.Option.html")));
    assert!(std_output
        .content
        .contains("title: Option in std::option - Rust"));
    assert!(std_output.content.contains("An optional value."));
    assert!(!std_output.content.contains("menu"));
    let probed = seen.lock().unwrap().clone();
    assert_eq!(
        probed.first().map(String::as_str),
        Some("/std/option/struct.Option.html")
    );
    assert!(probed.contains(&"/std/option/enum.Option.html".to_string()));

    let auto_std = completed(
        registry
            .execute(
                "docs_lookup",
                json!({"query": "HashMap", "base_url": base}),
                &ctx,
            )
            .await
            .unwrap(),
    );
    assert!(!auto_std.is_error, "{}", auto_std.content);
    assert!(auto_std.content.contains(&format!(
        "source: {base}/std/collections/struct.HashMap.html"
    )));
    assert!(auto_std.content.contains("A hash map."));

    let crate_output = completed(
        registry
            .execute(
                "docs_lookup",
                json!({
                    "query": "serde::Serialize",
                    "source": "crate",
                    "base_url": base
                }),
                &ctx,
            )
            .await
            .unwrap(),
    );
    assert!(!crate_output.is_error, "{}", crate_output.content);
    assert!(crate_output.content.contains(&format!(
        "source: {base}/serde/latest/serde/trait.Serialize.html"
    )));
    assert!(crate_output.content.contains("A data format."));

    let missing = completed(
        registry
            .execute(
                "docs_lookup",
                json!({
                    "query": "std::missing::Thing",
                    "source": "std",
                    "base_url": base
                }),
                &ctx,
            )
            .await
            .unwrap(),
    );
    assert!(missing.is_error);
    assert!(missing.content.contains("no documentation page found"));
    assert!(missing.content.contains("404"));

    let bad_base = registry
        .execute(
            "docs_lookup",
            json!({"query": "std::option::Option", "source": "std", "base_url": "ftp://x"}),
            &ctx,
        )
        .await;
    assert!(bad_base.is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn docs_lookup_searches_project_docs_and_error_paths() {
    let dir = temp_dir("project");
    std::fs::create_dir_all(dir.join("docs")).unwrap();
    std::fs::write(
        dir.join("docs/data.md"),
        "# Data tools\n\nRun SQL queries against a database.\n\n## CSV\n\nSummarize columns.\n",
    )
    .unwrap();
    std::fs::write(dir.join("README.md"), "# Demo\n\nSee the data tools.\n").unwrap();
    let registry = registry_for(&dir);
    let ctx = ToolContext::new(dir.clone());

    let project = completed(
        registry
            .execute(
                "docs_lookup",
                json!({"query": "summarize columns", "source": "project"}),
                &ctx,
            )
            .await
            .unwrap(),
    );
    assert!(!project.is_error);
    assert!(project.content.contains("project docs: 1 match(es)"));
    assert!(project.content.contains("docs/data.md:7 (## CSV)"));
    assert!(project.content.contains("  Summarize columns."));

    let auto = completed(
        registry
            .execute("docs_lookup", json!({"query": "install guide"}), &ctx)
            .await
            .unwrap(),
    );
    assert!(!auto.is_error);
    assert!(auto
        .content
        .contains("no project documentation matched: install guide"));

    let limited = completed(
        registry
            .execute(
                "docs_lookup",
                json!({"query": "data tools", "source": "project", "limit": 1}),
                &ctx,
            )
            .await
            .unwrap(),
    );
    assert!(!limited.is_error);
    assert!(limited.content.contains("project docs: 1 match(es)"));

    let missing_query = registry
        .execute("docs_lookup", json!({"query": "  "}), &ctx)
        .await;
    assert!(missing_query.is_err());

    let unknown_source = registry
        .execute("docs_lookup", json!({"query": "x", "source": "wiki"}), &ctx)
        .await;
    assert!(unknown_source.is_err());

    let bad_crate = registry
        .execute(
            "docs_lookup",
            json!({"query": "bad", "source": "crate", "crate": "bad/name"}),
            &ctx,
        )
        .await;
    assert!(bad_crate.is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn docs_lookup_returns_project_json_style_citations() {
    let dir = temp_dir("citations");
    std::fs::write(
        dir.join("TIPPLE.md"),
        "## Commit style\n\nUse short subjects.\n",
    )
    .unwrap();
    let registry = registry_for(&dir);
    let ctx = ToolContext::new(dir.clone());
    let output = completed(
        registry
            .execute(
                "docs_lookup",
                json!({"query": "short subjects", "source": "project"}),
                &ctx,
            )
            .await
            .unwrap(),
    );
    assert!(!output.is_error);
    let lines: Vec<&str> = output.content.lines().collect();
    assert!(lines
        .iter()
        .any(|line| line.starts_with("TIPPLE.md:3 (## Commit style)")));
    let definition = DocsLookupTool.definition();
    assert_eq!(definition.name, "docs_lookup");
    let schema: Value = definition.input_schema;
    let sources = schema["properties"]["source"]["enum"].as_array().unwrap();
    assert!(sources.contains(&json!("project")));
    assert!(sources.contains(&json!("std")));
    assert_eq!(schema["properties"]["base_url"]["type"], json!("string"));
    assert_eq!(schema["required"], json!(["query"]));
    let _ = std::fs::remove_dir_all(&dir);
}
