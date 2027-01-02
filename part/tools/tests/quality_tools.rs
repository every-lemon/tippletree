use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_tools::builtins::quality::{CoverageTool, DependencyAuditTool, LintTool};
use tipple_tools::{audit, quality, Tool, ToolContext, ToolOutput};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tipple-quality-tools-{label}-{}-{}",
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

async fn call(tool: &dyn Tool, dir: &Path, input: Value) -> ToolOutput {
    tool.execute(input, &ToolContext::new(dir.to_path_buf()))
        .await
        .unwrap_or_else(|err| panic!("unexpected tool error: {err}"))
}

#[test]
fn quality_tools_declare_their_names_and_permissions() {
    let tools: Vec<(&str, Arc<dyn Tool>)> = vec![
        ("lint", Arc::new(LintTool)),
        ("coverage", Arc::new(CoverageTool)),
        ("dependency_audit", Arc::new(DependencyAuditTool)),
    ];
    for (name, tool) in &tools {
        assert_eq!(tool.name(), *name);
        assert_eq!(tool.default_permission(), Some(Permission::Allow));
        let schema = tool.input_schema();
        assert_eq!(schema["type"], "object");
        assert!(
            schema["properties"].get("command").is_none(),
            "{name} schema must not accept a model command override"
        );
        assert!(!tool.description().is_empty());
    }
}

#[tokio::test]
async fn quality_runners_report_missing_tools_in_an_empty_workspace() {
    let dir = temp_dir("empty");
    let lint = quality::run_lint(&dir, None, 5_000).await;
    assert!(lint
        .err()
        .unwrap_or_default()
        .contains("no lint tool detected"));
    let coverage = quality::run_coverage(&dir, None, 5_000).await;
    assert!(coverage
        .err()
        .unwrap_or_default()
        .contains("no coverage tool detected"));
    let audit = audit::run_audit(&dir, None, 5_000).await;
    assert!(audit
        .err()
        .unwrap_or_default()
        .contains("no dependency audit tool detected"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn lint_tool_ignores_model_supplied_command() {
    let dir = temp_dir("lint-override");
    let tool = LintTool;
    let output = call(
        &tool,
        &dir,
        json!({"command": "printf 'src/a.rs:3:1: warning: unused variable\n'"}),
    )
    .await;
    assert!(output.is_error);
    assert!(
        output.content.contains("no lint tool detected"),
        "{}",
        output.content
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn lint_runner_still_supports_configured_command_override() {
    let dir = temp_dir("lint-configured");
    let parsed = quality::run_lint(
        &dir,
        Some("printf 'src/a.rs:3:1: warning: unused variable\n'"),
        5_000,
    )
    .await
    .expect("configured lint command runs");
    assert_eq!(parsed["tool"], "custom lint");
    assert!(parsed["issues"].is_array());
    assert!(parsed["ok"].is_boolean());
    assert!(parsed["count"].is_number());
    assert!(parsed["stderr"].is_string());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn lint_tool_reports_the_runner_error() {
    let dir = temp_dir("lint-error");
    let tool = LintTool;
    let output = call(
        &tool,
        &dir,
        json!({"command": "tipple-no-such-linter-binary"}),
    )
    .await;
    assert!(output.is_error);
    assert!(!output.content.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}
