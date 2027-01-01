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
                return Output::error(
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
