use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

use crate::packages::{self, PackageAction, PackageProject};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, truncate_output};

const MAX_OUTPUT_CHARS: usize = 20_000;

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn error_output(title: &str, message: impl Into<String>) -> ToolOutput {
    ToolOutput::error(ToolKind::Other, title, message)
}

fn check_dir(ctx: &ToolContext, dir: &Path, mode: PathMode) -> Result<(), String> {
    match &ctx.sandbox {
        Some(sandbox) => sandbox
            .check_path(&dir.to_string_lossy(), mode)
            .map(|_| ())
            .map_err(|err| err.to_string()),
        None => Ok(()),
    }
}

fn normalize_dir(value: &str) -> String {
    let trimmed = value.trim().trim_start_matches("./").trim_end_matches('/');
    if trimmed.is_empty() {
        ".".to_string()
    } else {
        trimmed.to_string()
    }
}

fn candidate_list(projects: &[PackageProject]) -> String {
    projects
        .iter()
        .map(|project| {
            format!(
                "{} ({}, {})",
                project.dir,
                project.manager.label(),
                project.manifest
            )
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn select_project(ctx: &ToolContext, input: &Value) -> Result<(PathBuf, PackageProject), String> {
    let root = workspace_root(ctx).to_path_buf();
    let selector = match input.get("ecosystem").and_then(Value::as_str) {
        Some(value) if !value.trim().is_empty() => {
            Some(packages::PackageManager::parse(value).ok_or_else(|| {
                format!("unsupported ecosystem `{value}`; use cargo, npm, pnpm, yarn, uv, or pip")
            })?)
        }
        _ => None,
    };
    let requested = input
        .get("project")
        .and_then(Value::as_str)
        .map(normalize_dir);
    let projects = packages::detect_projects(&root);
    if projects.is_empty() {
        return Err(format!(
            "no package manifests found under {} (looked for Cargo.toml, package.json, pyproject.toml, uv.lock, requirements.txt)",
            root.display()
        ));
    }
    let matching: Vec<PackageProject> = projects
        .into_iter()
        .filter(|project| {
            let dir_ok = requested
                .as_ref()
                .map(|dir| dir == &project.dir)
                .unwrap_or(true);
            let manager_ok = selector
                .map(|manager| {
                    project.manager == manager || project.ecosystem == manager.ecosystem()
                })
                .unwrap_or(true);
            dir_ok && manager_ok
        })
        .collect();
    match matching.len() {
        0 => Err(format!(
            "no matching project; detected: {}",
            candidate_list(&packages::detect_projects(&root))
        )),
        1 => {
            let project = matching
                .into_iter()
                .next()
                .ok_or_else(|| "no matching project".to_string())?;
            Ok((root, project))
        }
        _ => Err(format!(
            "multiple matching projects; pass project to pick one: {}",
            candidate_list(&matching)
        )),
    }
}

pub struct PackageProjectsTool;

#[async_trait::async_trait]
impl Tool for PackageProjectsTool {
    fn name(&self) -> &str {
        "package_projects"
    }

    fn description(&self) -> &str {
        "Detect package manifests (Cargo.toml, package.json, pyproject.toml, requirements.txt), their package manager and lockfile, and list declared dependencies"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "project": {"type": "string", "description": "Optional project directory relative to the workspace root"},
                "ecosystem": {"type": "string", "description": "Optional filter: cargo, npm, pnpm, yarn, uv, or pip"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let root = workspace_root(ctx).to_path_buf();
        let requested = input
            .get("project")
            .and_then(Value::as_str)
            .map(normalize_dir);
        let selector = match input.get("ecosystem").and_then(Value::as_str) {
            Some(value) if !value.trim().is_empty() => {
                match packages::PackageManager::parse(value) {
                    Some(manager) => Some(manager),
                    None => {
                        return Ok(error_output(
                            "package projects",
                            format!("unsupported ecosystem `{value}`; use cargo, npm, pnpm, yarn, uv, or pip"),
                        ))
                    }
                }
            }
            _ => None,
        };
        let projects: Vec<Value> = packages::detect_projects(&root)
            .into_iter()
            .filter(|project| {
                requested
                    .as_ref()
                    .map(|dir| dir == &project.dir)
                    .unwrap_or(true)
                    && selector
                        .map(|manager| {
                            project.manager == manager || project.ecosystem == manager.ecosystem()
                        })
                        .unwrap_or(true)
            })
            .map(|project| {
                let dependencies = packages::list_dependencies(&root, &project).unwrap_or_default();
                json!({
                    "manager": project.manager,
                    "ecosystem": project.ecosystem,
                    "dir": project.dir,
                    "manifest": project.manifest,
                    "lockfile": project.lockfile,
                    "dependencies": dependencies,
                })
            })
            .collect();
        let content = serde_json::to_string_pretty(
            &json!({ "root": root.to_string_lossy(), "projects": projects }),
        )
        .unwrap_or_else(|_| "{}".to_string());
        Ok(ToolOutput::new(
            content.clone(),
            ToolDisplay::new(ToolKind::Other, "package projects")
                .with_preview(first_lines(&content, 6)),
        ))
    }
}

async fn run_package_change(
    title: &str,
    action: PackageAction,
    input: Value,
    ctx: &ToolContext,
) -> Result<ToolOutput, ToolError> {
    let raw_package = input.get("package").and_then(Value::as_str).unwrap_or("");
    let package = match packages::validate_package_spec(raw_package) {
        Ok(package) => package,
        Err(message) => return Ok(error_output(title, message)),
    };
    let (root, project) = match select_project(ctx, &input) {
        Ok(selected) => selected,
        Err(message) => return Ok(error_output(title, message)),
    };
    let project_dir = if project.dir == "." {
        root.clone()
    } else {
        root.join(&project.dir)
    };
    if let Err(message) = check_dir(ctx, &project_dir, PathMode::Write) {
        return Ok(error_output(title, message));
    }
    let dev = input.get("dev").and_then(Value::as_bool).unwrap_or(false);
    let dry_run = input
        .get("dry_run")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let confirm = input
        .get("confirm")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let plan = packages::plan_change(&root, &project, action, &package, dev);
    if dry_run || !confirm {
        let content = serde_json::to_string_pretty(&json!({
            "needs_confirmation": !confirm,
            "dry_run": dry_run,
            "manager": plan.manager,
            "action": plan.action,
            "package": plan.package,
            "dir": plan.dir,
            "command": plan.command,
            "files": plan.files,
            "hint": if confirm {
                "dry run only; call again with confirm: true to execute"
            } else {
                "confirm the change with confirm: true after the user approves the permission prompt"
            },
        }))
        .unwrap_or_else(|_| "{}".to_string());
        return Ok(ToolOutput::new(
            content.clone(),
            ToolDisplay::new(ToolKind::Other, plan.command.clone())
                .with_preview(first_lines(&content, 8)),
        ));
    }
    let timeout_ms = input.get("timeout_ms").and_then(Value::as_u64);
    match packages::run_change(&root, &project, action, &package, dev, timeout_ms).await {
        Ok(report) => {
            let output = truncate_output(&report.output, MAX_OUTPUT_CHARS);
            let content = serde_json::to_string_pretty(&json!({
                "manager": report.manager,
                "action": report.action,
                "package": report.package,
                "dir": report.dir,
                "command": report.command,
                "success": report.success,
                "exit_code": report.exit_code,
                "changed_files": report.changed_files,
                "created_files": report.created_files,
                "lockfile_updated": report.lockfile_updated,
                "rolled_back": report.rolled_back,
                "output": output,
            }))
            .unwrap_or_else(|_| "{}".to_string());
            let display = ToolDisplay::new(ToolKind::Other, report.command.clone())
                .with_preview(first_lines(&content, 10));
            if report.success {
                Ok(ToolOutput::new(content, display))
            } else {
                Ok(ToolOutput {
                    content,
                    is_error: true,
                    display,
                    images: Vec::new(),
                    usage: None,
                    cost_usd: None,
                })
            }
        }
        Err(message) => Ok(error_output(title, message)),
    }
}

pub struct PackageAddTool;

#[async_trait::async_trait]
impl Tool for PackageAddTool {
    fn name(&self) -> &str {
        "package_add"
    }

    fn description(&self) -> &str {
        "Add a dependency with the project's package manager (cargo add, npm install, pnpm/yarn add, uv add, pip install plus requirements.txt), snapshotting the manifest and lockfile and rolling back on failure; needs confirm: true and an allowed permission prompt"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "package": {"type": "string", "description": "Package spec such as serde, serde@1, react, or httpx==0.27.0"},
                "project": {"type": "string", "description": "Project directory relative to the workspace root"},
                "ecosystem": {"type": "string", "description": "Pick a manager: cargo, npm, pnpm, yarn, uv, or pip"},
                "dev": {"type": "boolean", "description": "Add as a development dependency"},
                "dry_run": {"type": "boolean", "description": "Return the planned command and touched files without running it"},
                "confirm": {"type": "boolean", "description": "Must be true to execute the change"},
                "timeout_ms": {"type": "integer", "description": "Install timeout in milliseconds"}
            },
            "required": ["package"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        run_package_change("package add", PackageAction::Add, input, ctx).await
    }
}

pub struct PackageRemoveTool;

#[async_trait::async_trait]
impl Tool for PackageRemoveTool {
    fn name(&self) -> &str {
        "package_remove"
    }

    fn description(&self) -> &str {
        "Remove a dependency with the project's package manager (cargo remove, npm uninstall, pnpm/yarn remove, uv remove, pip uninstall plus requirements.txt), snapshotting the manifest and lockfile and rolling back on failure; needs confirm: true and an allowed permission prompt"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "package": {"type": "string", "description": "Package name to remove"},
                "project": {"type": "string", "description": "Project directory relative to the workspace root"},
                "ecosystem": {"type": "string", "description": "Pick a manager: cargo, npm, pnpm, yarn, uv, or pip"},
                "dry_run": {"type": "boolean", "description": "Return the planned command and touched files without running it"},
                "confirm": {"type": "boolean", "description": "Must be true to execute the change"},
                "timeout_ms": {"type": "integer", "description": "Uninstall timeout in milliseconds"}
            },
            "required": ["package"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        run_package_change("package remove", PackageAction::Remove, input, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_sandbox::Sandbox;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-packages-tool-{label}-{}-{}",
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

    fn ctx_for(dir: &Path) -> ToolContext {
        let sandbox = Arc::new(Sandbox::new(dir));
        ToolContext::new(dir.to_path_buf()).with_sandbox(sandbox)
    }

    use std::sync::Arc;

    #[tokio::test]
    async fn lists_projects_and_dependencies() {
        let root = temp_dir("list");
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\n",
        )
        .unwrap();
        let ctx = ctx_for(&root);
        let output = PackageProjectsTool.execute(json!({}), &ctx).await.unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("\"serde\""));
        assert!(output.content.contains("\"cargo\""));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn dry_run_and_unconfirmed_calls_do_not_execute() {
        let root = temp_dir("dryrun");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let ctx = ctx_for(&root);
        let dry = PackageAddTool
            .execute(json!({"package": "serde", "dry_run": true}), &ctx)
            .await
            .unwrap();
        assert!(!dry.is_error);
        assert!(dry.content.contains("cargo add serde"));
        assert!(dry.content.contains("\"needs_confirmation\": true"));
        let unconfirmed = PackageAddTool
            .execute(json!({"package": "serde"}), &ctx)
            .await
            .unwrap();
        assert!(unconfirmed.content.contains("needs_confirmation"));
        assert_eq!(
            std::fs::read_to_string(root.join("Cargo.toml")).unwrap(),
            "[package]\nname = \"demo\"\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_bad_specs_and_unknown_ecosystems() {
        let root = temp_dir("reject");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let ctx = ctx_for(&root);
        let bad = PackageAddTool
            .execute(json!({"package": "--registry", "confirm": true}), &ctx)
            .await
            .unwrap();
        assert!(bad.is_error);
        let unknown = PackageAddTool
            .execute(
                json!({"package": "serde", "ecosystem": "hex", "confirm": true}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(unknown.is_error);
        assert!(unknown.content.contains("unsupported ecosystem"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn asks_for_project_when_multiple_match_and_filters_by_ecosystem() {
        let root = temp_dir("multi");
        let web = root.join("web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(web.join("package.json"), "{\"name\":\"web\"}").unwrap();
        let ctx = ctx_for(&root);
        let ambiguous = PackageAddTool
            .execute(json!({"package": "zod", "dry_run": true}), &ctx)
            .await
            .unwrap();
        assert!(ambiguous.is_error);
        assert!(ambiguous.content.contains("multiple matching projects"));
        let selected = PackageAddTool
            .execute(
                json!({"package": "zod", "ecosystem": "npm", "dry_run": true}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!selected.is_error);
        assert!(selected.content.contains("npm install zod"));
        assert!(selected.content.contains("web/package.json"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn executes_confirmed_add_with_a_fake_manager() {
        let root = temp_dir("execute");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let bin = root.join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("cargo");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf 'serde = \"1\"\\n' >> Cargo.toml\nprintf 'version = 3\\n' > Cargo.lock\necho \"added $2\"\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let ctx = ctx_for(&root);
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let previous = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{previous}", bin.display()));
        let output = rt
            .block_on(PackageAddTool.execute(
                json!({"package": "serde", "confirm": true, "timeout_ms": 10_000}),
                &ctx,
            ))
            .unwrap();
        std::env::set_var("PATH", previous);
        assert!(!output.is_error, "{}", output.content);
        assert!(output.content.contains("\"success\": true"));
        assert!(output.content.contains("Cargo.lock"));
        assert!(std::fs::read_to_string(root.join("Cargo.toml"))
            .unwrap()
            .contains("serde"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
