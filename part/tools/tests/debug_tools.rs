use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_tools::builtins::debug::{
    DebugBreakpointTool, DebugInspectTool, DebugLaunchTool, DebugStepTool, DebugStopTool,
};
use tipple_tools::dap::DebugManager;
use tipple_tools::{Execution, Tool, ToolContext, ToolError, ToolOutput, ToolRegistry};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tipple-debug-tools-{label}-{}-{}",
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

fn manager() -> Arc<tokio::sync::Mutex<DebugManager>> {
    Arc::new(tokio::sync::Mutex::new(DebugManager::new()))
}

async fn call(tool: &dyn Tool, dir: &Path, input: Value) -> ToolOutput {
    tool.execute(input, &ToolContext::new(dir.to_path_buf()))
        .await
        .unwrap_or_else(|err| panic!("unexpected tool error: {err}"))
}

#[tokio::test]
async fn launch_rejects_missing_and_outside_programs() {
    let dir = temp_dir("launch-path");
    let tool = DebugLaunchTool::new(manager());
    let ctx = ToolContext::new(dir.clone());
    for input in [
        json!({}),
        json!({"program": ""}),
        json!({"program": "../escape.py"}),
        json!({"program": "/etc/passwd"}),
        json!({"program": "-f"}),
    ] {
        let err = tool
            .execute(input.clone(), &ctx)
            .await
            .expect_err("invalid program must be rejected");
        assert!(
            matches!(err, ToolError::InvalidArgs(_)),
            "input {input} gave {err:?}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn launch_reports_missing_program_file() {
    let dir = temp_dir("launch-missing");
    let tool = DebugLaunchTool::new(manager());
    let output = call(&tool, &dir, json!({"program": "absent.py"})).await;
    assert!(output.is_error);
    assert!(output.content.contains("program not found"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn launch_reports_adapter_start_failure() {
    let dir = temp_dir("launch-adapter");
    std::fs::write(dir.join("main.py"), "print('hi')\n").unwrap();
    let tool = DebugLaunchTool::new(manager());
    let output = call(
        &tool,
        &dir,
        json!({
            "program": "main.py",
            "args": ["--verbose", 7],
            "adapter": "tipple-no-such-debug-adapter",
            "stop_on_entry": true
        }),
    )
    .await;
    assert!(output.is_error);
    assert!(!output.content.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn breakpoint_actions_validate_inputs_and_need_a_session() {
    let dir = temp_dir("breakpoints");
    let tool = DebugBreakpointTool::new(manager());
    let ctx = ToolContext::new(dir.clone());
    let err = tool
        .execute(json!({"action": "set"}), &ctx)
        .await
        .expect_err("set without a path must be rejected");
    assert!(matches!(err, ToolError::InvalidArgs(_)));
    let err = tool
        .execute(json!({"action": "set", "path": "../outside.rs"}), &ctx)
        .await
        .expect_err("paths outside the workspace must be rejected");
    assert!(matches!(err, ToolError::InvalidArgs(_)));

    let no_lines = call(&tool, &dir, json!({"action": "set", "path": "main.rs"})).await;
    assert!(no_lines.is_error);
    assert!(no_lines.content.contains("line or lines is required"));

    let listed = call(&tool, &dir, json!({"action": "list"})).await;
    assert!(listed.is_error);
    assert!(listed.content.contains("no active debug session"));

    let cleared = call(
        &tool,
        &dir,
        json!({"action": "clear", "path": "main.rs", "session": "ghost"}),
    )
    .await;
    assert!(cleared.is_error);
    assert!(cleared.content.contains("unknown debug session"));

    let bogus = call(&tool, &dir, json!({"action": "toggle"})).await;
    assert!(bogus.is_error);
    assert!(bogus
        .content
        .contains("unknown debug_breakpoint action `toggle`"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn step_validates_action_and_reports_missing_session() {
    let dir = temp_dir("step");
    let tool = DebugStepTool::new(manager());
    let output = call(&tool, &dir, json!({"action": "next"})).await;
    assert!(output.is_error);
    assert!(output.content.contains("no active debug session"));
    let ghost = call(
        &tool,
        &dir,
        json!({"action": "continue", "session": "ghost"}),
    )
    .await;
    assert!(ghost.is_error);
    assert!(ghost.content.contains("session"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn step_requires_an_action_field() {
    let dir = temp_dir("step-action");
    let tool = DebugStepTool::new(manager());
    let ctx = ToolContext::new(dir.clone());
    let err = tool
        .execute(json!({}), &ctx)
        .await
        .expect_err("missing action must be rejected");
    assert!(matches!(err, ToolError::InvalidArgs(_)));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn inspect_actions_validate_expressions_and_list_sessions() {
    let dir = temp_dir("inspect");
    let tool = DebugInspectTool::new(manager());
    let evaluate = call(&tool, &dir, json!({"action": "evaluate"})).await;
    assert!(evaluate.is_error);
    assert!(evaluate
        .content
        .contains("expression is required for evaluate"));
    let watch = call(&tool, &dir, json!({"action": "watch"})).await;
    assert!(watch.is_error);
    assert!(watch.content.contains("expression is required for watch"));
    let unwatch = call(&tool, &dir, json!({"action": "unwatch"})).await;
    assert!(unwatch.is_error);
    assert!(unwatch
        .content
        .contains("expression is required for unwatch"));
    let stack = call(&tool, &dir, json!({"action": "stack"})).await;
    assert!(stack.is_error);
    assert!(stack.content.contains("no active debug session"));
    let locals = call(&tool, &dir, json!({"action": "locals", "session": "ghost"})).await;
    assert!(locals.is_error);
    assert!(locals.content.contains("unknown debug session"));
    let bogus = call(&tool, &dir, json!({"action": "profile"})).await;
    assert!(bogus.is_error);
    assert!(bogus
        .content
        .contains("unknown debug_inspect action `profile`"));

    let sessions = call(&tool, &dir, json!({"action": "list"})).await;
    assert!(!sessions.is_error);
    let parsed: Value = serde_json::from_str(&sessions.content).expect("list output is json");
    assert!(parsed.is_object());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn stop_without_session_reports_an_error() {
    let dir = temp_dir("stop");
    let tool = DebugStopTool::new(manager());
    let output = call(&tool, &dir, json!({})).await;
    assert!(output.is_error);
    assert!(output.content.contains("no active debug session"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn debug_tools_are_registered_and_allowed_by_default() {
    let dir = temp_dir("registry");
    let shared = manager();
    let tools: Vec<(&str, Arc<dyn Tool>)> = vec![
        (
            "debug_launch",
            Arc::new(DebugLaunchTool::new(shared.clone())),
        ),
        (
            "debug_breakpoint",
            Arc::new(DebugBreakpointTool::new(shared.clone())),
        ),
        ("debug_step", Arc::new(DebugStepTool::new(shared.clone()))),
        (
            "debug_inspect",
            Arc::new(DebugInspectTool::new(shared.clone())),
        ),
        ("debug_stop", Arc::new(DebugStopTool::new(shared))),
    ];
    for (name, tool) in &tools {
        assert_eq!(tool.name(), *name);
        let expected = if *name == "debug_launch" {
            None
        } else {
            Some(Permission::Allow)
        };
        assert_eq!(
            tool.default_permission(),
            expected,
            "{name} default permission"
        );
        let schema = tool.input_schema();
        assert_eq!(schema["type"], "object", "{name} schema is not an object");
    }
    let config = tipple_config::Config::default();
    let registry = ToolRegistry::from_config_in(&config, &dir);
    for (name, _) in &tools {
        assert!(
            registry.get(name).is_some(),
            "{name} is not registered by the default config"
        );
    }
    let ctx = ToolContext::new(dir.clone());
    match registry
        .execute("debug_inspect", json!({"action": "list"}), &ctx)
        .await
    {
        Execution::Completed(output) => {
            assert!(!output.is_error, "listing sessions should succeed");
            let parsed: Value = serde_json::from_str(&output.content).expect("json output");
            assert!(parsed.is_object());
        }
        other => panic!("unexpected execution outcome: {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
