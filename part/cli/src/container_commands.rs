use std::path::PathBuf;

use tipple_config::discover_environment;
use tipple_tools::container::{self, TaskContainer};

use crate::{resolve_cli_cwd, ContainerAction, ContainerArgs, Output};

pub async fn container_command(args: ContainerArgs) -> Output {
    let current = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match args.action.unwrap_or(ContainerAction::Status {
        cwd: None,
        json: false,
    }) {
        ContainerAction::Status { cwd, json } => {
            let root = cwd
                .as_deref()
                .map(resolve_cli_cwd)
                .unwrap_or_else(|| current.clone());
            match container::status(&root).await {
                Ok(status) => {
                    if json {
                        Output::ok(status_json(&status))
                    } else {
                        Output::ok(container::format_status(&status))
                    }
                }
                Err(err) => Output::error(format!("tipple container status: {err}")),
            }
        }
        ContainerAction::Run {
            cwd,
            timeout_ms,
            json,
            command,
        } => {
            let text = command.join(" ");
            if text.trim().is_empty() {
                return Output::usage(
                    "tipple container run: command must not be empty".to_string(),
                );
            }
            let root = cwd
                .as_deref()
                .map(resolve_cli_cwd)
                .unwrap_or_else(|| current.clone());
            let file = match discover_environment(&root) {
                Ok(Some(file)) => file,
                Ok(None) => {
                    return Output::error(
                        "tipple container run: no container environment found (create .tippletree/environment.toml)"
                            .to_string(),
                    );
                }
                Err(err) => {
                    return Output::error(format!(
                        "tipple container run: container sandbox: {err}"
                    ));
                }
            };
            let task = match TaskContainer::start(&file, &root, "cli").await {
                Ok(task) => task,
                Err(err) => return Output::error(format!("tipple container run: {err}")),
            };
            let run = match task.exec(&text, Some(&root), timeout_ms).await {
                Ok(run) => run,
                Err(err) => return Output::error(format!("tipple container run: {err}")),
            };
            drop(task);
            if json {
                let value = serde_json::json!({
                    "container": run.container,
                    "output": run.output,
                    "exit_code": run.exit_code,
                    "timed_out": run.timed_out,
                });
                Output {
                    stdout: format!(
                        "{}\n",
                        serde_json::to_string_pretty(&value).unwrap_or_default()
                    ),
                    stderr: String::new(),
                    code: run.exit_code,
                }
            } else {
                let mut stdout = run.output;
                if !stdout.is_empty() && !stdout.ends_with('\n') {
                    stdout.push('\n');
                }
                Output {
                    stdout,
                    stderr: String::new(),
                    code: run.exit_code,
                }
            }
        }
    }
}

fn status_json(status: &container::ContainerStatus) -> String {
    let value = serde_json::json!({
        "workspace": status.workspace.display().to_string(),
        "environment": status.environment.as_ref().map(|path| path.display().to_string()),
        "kind": status.kind,
        "image": status.image,
        "dockerfile": status.dockerfile,
        "compose": status.compose,
        "service": status.service,
        "container": status.container,
        "workdir": status.workdir,
        "timeout_ms": status.timeout_ms,
        "docker": status.docker,
        "daemon": status.daemon,
        "runtime_error": status.runtime_error,
    });
    serde_json::to_string_pretty(&value).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-container-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn args(action: ContainerAction) -> ContainerArgs {
        ContainerArgs {
            action: Some(action),
        }
    }

    #[test]
    fn status_json_renders_every_status_field() {
        let status = container::ContainerStatus {
            workspace: PathBuf::from("/repo"),
            environment: Some(PathBuf::from("/repo/.tippletree/environment.toml")),
            kind: Some("compose".to_string()),
            image: Some("rust:1.85".to_string()),
            dockerfile: Some("Dockerfile".to_string()),
            compose: Some("compose.yml".to_string()),
            service: Some("app".to_string()),
            container: Some("tt-app".to_string()),
            workdir: "/workspace".to_string(),
            timeout_ms: 9000,
            docker: Some("/usr/bin/docker".to_string()),
            daemon: true,
            runtime_error: Some("daemon unreachable".to_string()),
        };
        let value: Value = serde_json::from_str(&status_json(&status)).unwrap();
        assert_eq!(value["workspace"], "/repo");
        assert_eq!(value["environment"], "/repo/.tippletree/environment.toml");
        assert_eq!(value["kind"], "compose");
        assert_eq!(value["image"], "rust:1.85");
        assert_eq!(value["dockerfile"], "Dockerfile");
        assert_eq!(value["compose"], "compose.yml");
        assert_eq!(value["service"], "app");
        assert_eq!(value["container"], "tt-app");
        assert_eq!(value["workdir"], "/workspace");
        assert_eq!(value["timeout_ms"], 9000);
        assert_eq!(value["docker"], "/usr/bin/docker");
        assert_eq!(value["daemon"], true);
        assert_eq!(value["runtime_error"], "daemon unreachable");
    }

    #[test]
    fn status_json_keeps_absent_fields_null() {
        let status = container::ContainerStatus {
            workspace: PathBuf::from("/repo"),
            environment: None,
            kind: None,
            image: None,
            dockerfile: None,
            compose: None,
            service: None,
            container: None,
            workdir: "/workspace".to_string(),
            timeout_ms: 1000,
            docker: None,
            daemon: false,
            runtime_error: None,
        };
        let value: Value = serde_json::from_str(&status_json(&status)).unwrap();
        assert!(value["environment"].is_null());
        assert!(value["kind"].is_null());
        assert!(value["docker"].is_null());
        assert!(value["runtime_error"].is_null());
        assert_eq!(value["daemon"], false);
    }

    #[tokio::test]
    async fn run_without_command_reports_usage_exit_code() {
        let output = container_command(args(ContainerAction::Run {
            cwd: None,
            timeout_ms: None,
            json: false,
            command: Vec::new(),
        }))
        .await;
        assert_eq!(output.code, 2);
        assert!(output.stderr.contains("command must not be empty"));
        assert!(output.stdout.is_empty());
    }

    #[tokio::test]
    async fn run_without_environment_reports_an_error() {
        let dir = temp_dir("no-env");
        let output = container_command(args(ContainerAction::Run {
            cwd: Some(dir.clone()),
            timeout_ms: Some(1000),
            json: false,
            command: vec!["true".to_string()],
        }))
        .await;
        assert_eq!(output.code, 1);
        assert!(output
            .stderr
            .contains("no container environment found (create .tippletree/environment.toml)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn status_json_reports_workspace_and_defaults() {
        let dir = temp_dir("status");
        let output = container_command(args(ContainerAction::Status {
            cwd: Some(dir.clone()),
            json: true,
        }))
        .await;
        assert_eq!(output.code, 0, "{}", output.stderr);
        let value: Value = serde_json::from_str(&output.stdout).unwrap();
        assert_eq!(value["workspace"], dir.display().to_string());
        assert!(value["environment"].is_null());
        assert!(value["timeout_ms"].is_u64());
        assert!(value["daemon"].is_boolean());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn status_text_names_the_workspace() {
        let dir = temp_dir("status-text");
        let output = container_command(args(ContainerAction::Status {
            cwd: Some(dir.clone()),
            json: false,
        }))
        .await;
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(output.stdout.contains(&dir.display().to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
