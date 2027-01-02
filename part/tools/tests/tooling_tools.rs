use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::{Config, Permission};
use tipple_tools::{Execution, ToolContext, ToolOutput, ToolRegistry};

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "tipple-tooling-e2e-{label}-{}-{}",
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

fn registry_for(dir: &Path) -> ToolRegistry {
    let mut config = Config::default();
    config.tools.default = Permission::Allow;
    for tool in [
        "package_add",
        "package_remove",
        "fix_build",
        "toolchain_bootstrap",
    ] {
        config
            .tools
            .permissions
            .insert(tool.to_string(), Permission::Allow);
    }
    ToolRegistry::from_config_in(&config, dir)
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

async fn run_tool(registry: &ToolRegistry, dir: &Path, name: &str, input: Value) -> ToolOutput {
    completed(
        registry
            .execute(name, input, &ToolContext::new(dir.to_path_buf()))
            .await,
    )
}

fn parse_out(output: &ToolOutput) -> Value {
    serde_json::from_str(&output.content)
        .unwrap_or_else(|err| panic!("output was not json: {err}\n{}", output.content))
}

#[tokio::test]
async fn package_projects_lists_manifests_end_to_end() {
    let dir = temp_dir("package-projects");
    std::fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n",
    )
    .unwrap();
    let web = dir.join("web");
    std::fs::create_dir_all(&web).unwrap();
    std::fs::write(
        web.join("package.json"),
        "{\"name\":\"web\",\"dependencies\":{\"react\":\"^18\"}}",
    )
    .unwrap();
    let registry = registry_for(&dir);
    let output = run_tool(&registry, &dir, "package_projects", json!({})).await;
    assert!(!output.is_error, "{}", output.content);
    let value = parse_out(&output);
    let projects = value["projects"].as_array().unwrap();
    assert!(projects.iter().any(|project| {
        project["manager"] == "cargo"
            && project["manifest"] == "Cargo.toml"
            && project["dependencies"]
                .as_array()
                .unwrap()
                .iter()
                .any(|dependency| dependency["name"] == "serde")
    }));
    assert!(projects.iter().any(|project| {
        project["manager"] == "npm"
            && project["dir"] == "web"
            && project["dependencies"][0]["name"] == "react"
    }));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn package_add_gates_permission_and_confirmation_before_running() {
    let dir = temp_dir("package-add-gate");
    std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    let ask_registry = ToolRegistry::from_config_in(&Config::default(), &dir);
    let gated = ask_registry
        .execute(
            "package_add",
            json!({"package": "serde", "confirm": true}),
            &ToolContext::new(dir.clone()),
        )
        .await;
    match gated {
        Execution::PermissionRequired { tool, .. } => assert_eq!(tool, "package_add"),
        other => panic!("expected a permission request, got {other:?}"),
    }
    let registry = registry_for(&dir);
    let planned = run_tool(&registry, &dir, "package_add", json!({"package": "serde"})).await;
    let value = parse_out(&planned);
    assert_eq!(value["needs_confirmation"], json!(true));
    assert_eq!(value["command"], json!("cargo add serde"));
    assert_eq!(
        std::fs::read_to_string(dir.join("Cargo.toml")).unwrap(),
        "[package]\nname = \"demo\"\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
mod with_stub_managers {
    use super::*;
    use std::sync::Mutex;

    static PATH_LOCK: Mutex<()> = Mutex::new(());

    fn write_script(dir: &Path, name: &str, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn with_path_prefix(dir: &Path) -> String {
        let previous = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{previous}", dir.display()));
        previous
    }

    #[tokio::test]
    async fn package_add_runs_the_manager_and_reports_lockfile_changes() {
        let dir = temp_dir("package-add-run");
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let bin = temp_dir("package-add-bin");
        write_script(
            &bin,
            "cargo",
            "#!/bin/sh\nprintf 'serde = \"1\"\\n' >> Cargo.toml\nprintf 'version = 3\\n' > Cargo.lock\necho \"added serde\"\n",
        );
        let registry = registry_for(&dir);
        let _guard = PATH_LOCK.lock().unwrap();
        let previous = with_path_prefix(&bin);
        let output = run_tool(
            &registry,
            &dir,
            "package_add",
            json!({"package": "serde", "confirm": true, "timeout_ms": 10000}),
        )
        .await;
        std::env::set_var("PATH", previous);
        assert!(!output.is_error, "{}", output.content);
        let value = parse_out(&output);
        assert_eq!(value["success"], json!(true));
        assert_eq!(value["exit_code"], json!(0));
        assert!(value["changed_files"]
            .as_array()
            .unwrap()
            .contains(&json!("Cargo.toml")));
        assert!(value["created_files"]
            .as_array()
            .unwrap()
            .contains(&json!("Cargo.lock")));
        assert_eq!(value["lockfile_updated"], json!(true));
        assert!(std::fs::read_to_string(dir.join("Cargo.toml"))
            .unwrap()
            .contains("serde"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&bin);
    }

    #[tokio::test]
    async fn package_add_rolls_back_when_the_manager_fails() {
        let dir = temp_dir("package-add-fail");
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(dir.join("Cargo.lock"), "version = 3\n").unwrap();
        let bin = temp_dir("package-add-fail-bin");
        write_script(
            &bin,
            "cargo",
            "#!/bin/sh\nprintf 'broken = \"1\"\\n' >> Cargo.toml\nprintf 'mutated\\n' >> Cargo.lock\necho 'network unavailable' >&2\nexit 1\n",
        );
        let registry = registry_for(&dir);
        let _guard = PATH_LOCK.lock().unwrap();
        let previous = with_path_prefix(&bin);
        let output = run_tool(
            &registry,
            &dir,
            "package_add",
            json!({"package": "broken", "confirm": true, "timeout_ms": 10000}),
        )
        .await;
        std::env::set_var("PATH", previous);
        assert!(output.is_error);
        let value = parse_out(&output);
        assert_eq!(value["success"], json!(false));
        assert_eq!(value["exit_code"], json!(1));
        assert!(value["rolled_back"]
            .as_array()
            .unwrap()
            .contains(&json!("Cargo.toml")));
        assert_eq!(
            std::fs::read_to_string(dir.join("Cargo.toml")).unwrap(),
            "[package]\nname = \"demo\"\n"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("Cargo.lock")).unwrap(),
            "version = 3\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&bin);
    }

    #[tokio::test]
    async fn test_run_reports_structured_failures_and_missing_runner() {
        let dir = temp_dir("test-run");
        write_script(
            &dir,
            "check.sh",
            "#!/bin/sh\necho 'test widgets::first ... ok'\necho 'test widgets::second ... FAILED'\necho '---- widgets::second stdout ----'\necho 'thread panicked at src/widgets.rs:17:5:'\necho 'assertion failed'\necho 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'\nexit 101\n",
        );
        let value = tipple_tools::test_runner::run_tests(&dir, None, Some("sh check.sh"), 10000)
            .await
            .expect("configured test runner works");
        assert_eq!(value["ok"], json!(false));
        assert_eq!(value["passed"], json!(1));
        assert_eq!(value["failed"], json!(1));
        assert_eq!(value["failures"][0]["name"], json!("widgets::second"));
        assert_eq!(value["failures"][0]["file"], json!("src/widgets.rs"));
        assert_eq!(value["failures"][0]["line"], json!(17));

        let registry = registry_for(&dir);
        let ignored = run_tool(
            &registry,
            &dir,
            "test_run",
            json!({"command": "sh check.sh", "timeout_ms": 10000}),
        )
        .await;
        assert!(ignored.is_error);
        assert!(
            !ignored.content.contains("widgets::second"),
            "model command override was executed: {}",
            ignored.content
        );

        let empty = temp_dir("test-run-empty");
        let empty_registry = registry_for(&empty);
        let missing = run_tool(&empty_registry, &empty, "test_run", json!({})).await;
        assert!(missing.is_error);
        assert!(missing.content.contains("no test runner detected"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[tokio::test]
    async fn fix_build_runs_the_fixer_loop_and_reports_missing_build() {
        let dir = temp_dir("fix-build");
        write_script(
            &dir,
            "build.sh",
            "#!/bin/sh\nif [ -f fixed.flag ]; then echo 'build ok'; exit 0; fi\nprintf 'error: missing feature\\n' >&2\nexit 1\n",
        );
        write_script(
            &dir,
            "fix.sh",
            "#!/bin/sh\necho 'fixing'\ntouch fixed.flag\n",
        );
        let registry = registry_for(&dir);
        let output = run_tool(
            &registry,
            &dir,
            "fix_build",
            json!({"command": "sh build.sh", "fix_command": "sh fix.sh", "max_attempts": 3, "timeout_ms": 10000}),
        )
        .await;
        assert!(!output.is_error, "{}", output.content);
        let value = parse_out(&output);
        assert_eq!(value["ok"], json!(true));
        assert_eq!(value["stopped"], json!("fixed"));
        assert_eq!(value["attempts"], json!(2));
        assert_eq!(value["fixer_runs"], json!(1));
        assert_eq!(value["error_count"], json!(0));

        let empty = temp_dir("fix-build-empty");
        let empty_registry = registry_for(&empty);
        let missing = run_tool(&empty_registry, &empty, "fix_build", json!({})).await;
        assert!(missing.is_error);
        assert!(missing.content.contains("no build command detected"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&empty);
    }
}

#[tokio::test]
async fn runtime_detect_reports_project_requirements_end_to_end() {
    let dir = temp_dir("runtime-detect");
    std::fs::write(dir.join(".nvmrc"), "22\n").unwrap();
    std::fs::write(
        dir.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.93.1\"\n",
    )
    .unwrap();
    let registry = registry_for(&dir);
    let output = run_tool(&registry, &dir, "runtime_detect", json!({})).await;
    assert!(!output.is_error, "{}", output.content);
    let value = parse_out(&output);
    let requirements = value["requirements"].as_array().unwrap();
    assert!(requirements
        .iter()
        .any(|item| item["source"] == ".nvmrc" && item["runtime"] == "node"));
    assert!(requirements
        .iter()
        .any(|item| item["source"] == "rust-toolchain.toml" && item["runtime"] == "rust"));
    let resolutions = value["resolutions"].as_array().unwrap();
    assert_eq!(resolutions.len(), requirements.len());
    for resolution in resolutions {
        assert!(resolution["resolved"].is_string() || resolution["resolved"].is_null());
        assert!(resolution["reason"].is_string());
    }
    assert!(value.get("path_prepend").is_some());
    let traversal = run_tool(&registry, &dir, "runtime_detect", json!({"path": "../up"})).await;
    assert!(traversal.is_error);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn toolchain_bootstrap_plans_installs_and_reports_unknown_runtimes() {
    let dir = temp_dir("bootstrap");
    let ask_registry = ToolRegistry::from_config_in(&Config::default(), &dir);
    let gated = ask_registry
        .execute(
            "toolchain_bootstrap",
            json!({"runtime": "rust", "dry_run": true}),
            &ToolContext::new(dir.clone()),
        )
        .await;
    match gated {
        Execution::PermissionRequired { tool, .. } => assert_eq!(tool, "toolchain_bootstrap"),
        other => panic!("expected a permission request, got {other:?}"),
    }
    let registry = registry_for(&dir);
    let output = run_tool(
        &registry,
        &dir,
        "toolchain_bootstrap",
        json!({"runtime": "rust", "dry_run": true}),
    )
    .await;
    assert!(!output.is_error, "{}", output.content);
    let value = parse_out(&output);
    assert_eq!(value["needs_confirmation"], json!(true));
    assert_eq!(value["plan"][0]["runtime"], json!("rust"));
    assert!(value["plan"][0]["command"]
        .as_str()
        .unwrap_or("")
        .contains("sh.rustup.rs"));
    assert!(value.get("results").is_none());

    let unknown = run_tool(
        &registry,
        &dir,
        "toolchain_bootstrap",
        json!({"runtime": "java", "dry_run": true}),
    )
    .await;
    assert!(unknown.is_error);
    assert!(unknown.content.contains("unknown runtime"));
    let _ = std::fs::remove_dir_all(&dir);
}
