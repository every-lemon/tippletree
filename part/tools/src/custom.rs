use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use tipple_config::{split_arguments, Config, CustomCommand, CustomToolConfig, Permission};
use tipple_sandbox::{kill_process_group, Sandbox};

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput, ToolSource};
use crate::util::{first_lines, truncate_output};
use tokio::io::AsyncWriteExt;

const MAX_OUTPUT_CHARS: usize = 100_000;

pub struct CustomTool {
    name: String,
    description: String,
    argv: Vec<String>,
    parameters: Value,
    timeout: u64,
    permission: Permission,
    env_allowlist: Vec<String>,
    sandbox: Arc<Sandbox>,
}

impl CustomTool {
    pub fn from_config(
        key: &str,
        config: &CustomToolConfig,
        sandbox: Arc<Sandbox>,
    ) -> Result<Self, String> {
        if key.is_empty()
            || !key.chars().all(|character| {
                character.is_ascii_alphanumeric() || character == '-' || character == '_'
            })
        {
            return Err(format!("invalid custom tool name: {key}"));
        }
        if config.description.trim().is_empty() {
            return Err("custom tool needs a description".to_string());
        }
        let argv = match &config.command {
            CustomCommand::Argv(argv) => argv.clone(),
            CustomCommand::Shell(command) => split_arguments(command),
        };
        if argv.is_empty() || argv[0].trim().is_empty() {
            return Err("custom tool needs a command".to_string());
        }
        if !config.parameters.is_object() {
            return Err("custom tool parameters must be a JSON object schema".to_string());
        }
        if config.timeout == 0 {
            return Err("custom tool timeout must be greater than zero".to_string());
        }
        Ok(Self {
            name: format!("custom__{key}"),
            description: config.description.trim().to_string(),
            argv,
            parameters: config.parameters.clone(),
            timeout: config.timeout,
            permission: config.permission,
            env_allowlist: config.env_allowlist.clone(),
            sandbox,
        })
    }

    fn render_argv(&self, input: &Value) -> Vec<String> {
        let mut rendered = Vec::with_capacity(self.argv.len());
        rendered.push(self.argv[0].clone());
        for token in &self.argv[1..] {
            let mut value = token.clone();
            if let Some(object) = input.as_object() {
                for (key, input_value) in object {
                    let replacement = match input_value {
                        Value::String(text) => text.clone(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    value = value.replace(&format!("{{{key}}}"), &replacement);
                }
            }
            rendered.push(value);
        }
        rendered
    }
}

pub fn load_custom_tools(config: &Config) -> (Vec<Arc<dyn Tool>>, Vec<String>) {
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let sandbox = Arc::new(Sandbox::from_config(config, cwd.clone()));
    let mut tools: Vec<Arc<dyn Tool>> = Vec::new();
    let mut warnings = Vec::new();
    for (key, definition) in &config.tools.custom {
        match CustomTool::from_config(key, definition, sandbox.clone()) {
            Ok(tool) => tools.push(Arc::new(tool)),
            Err(message) => warnings.push(format!("custom tool {key}: {message}")),
        }
    }
    let config_dir = tipple_config::paths().config_dir;
    let (files, file_warnings) = tipple_config::load_tool_files(&config_dir, &cwd);
    warnings.extend(file_warnings);
    for file in files {
        if config.tools.custom.contains_key(&file.name) {
            continue;
        }
        match CustomTool::from_config(&file.name, &file.definition, sandbox.clone()) {
            Ok(tool) => tools.push(Arc::new(tool)),
            Err(message) => warnings.push(format!("custom tool {}: {message}", file.name)),
        }
    }
    (tools, warnings)
}

#[async_trait::async_trait]
impl Tool for CustomTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> Value {
        self.parameters.clone()
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(self.permission)
    }

    fn source(&self) -> ToolSource {
        ToolSource::Custom
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let argv = self.render_argv(&input);
        let mut command = tokio::process::Command::new(&argv[0]);
        command
            .args(&argv[1..])
            .current_dir(self.sandbox.workspace_root())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env_clear();
        crate::process::isolate_process_group(&mut command);
        for (key, value) in self.sandbox.scrubbed_env() {
            command.env(key, value);
        }
        for key in &self.env_allowlist {
            if let Ok(value) = std::env::var(key) {
                command.env(key, value);
            }
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                return Ok(ToolOutput::error(
                    ToolKind::Other,
                    self.name.clone(),
                    format!("failed to start custom tool: {err}"),
                ));
            }
        };
        let payload = input.to_string();
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload.as_bytes()).await;
        }
        let pid = child.id();
        let output = match tokio::time::timeout(
            Duration::from_millis(self.timeout),
            child.wait_with_output(),
        )
        .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => {
                return Ok(ToolOutput::error(
                    ToolKind::Other,
                    self.name.clone(),
                    format!("custom tool failed: {err}"),
                ));
            }
            Err(_) => {
                if let Some(pid) = pid {
                    kill_process_group(pid);
                }
                let message = format!("custom tool timed out after {} ms", self.timeout);
                return Ok(ToolOutput::error(
                    ToolKind::Other,
                    self.name.clone(),
                    message,
                ));
            }
        };
        let mut content = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr);
        if !stderr.is_empty() {
            if !content.is_empty() && !content.ends_with('\n') {
                content.push('\n');
            }
            content.push_str(&stderr);
        }
        let is_error = !output.status.success();
        let mut content = truncate_output(&content, MAX_OUTPUT_CHARS);
        if content.is_empty() {
            content = format!("exited with status {}", output.status.code().unwrap_or(-1));
        }
        let preview = first_lines(&content, 12);
        let display = ToolDisplay::new(ToolKind::Other, self.name.clone())
            .with_preview(preview)
            .with_source(ToolSource::Custom);
        let mut output = ToolOutput::new(content, display);
        output.is_error = is_error;
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    use crate::registry::{Execution, ToolRegistry};

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-custom-tool-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn config_with(name: &str, definition: CustomToolConfig) -> Config {
        let mut config = Config::default();
        config.tools.default = Permission::Allow;
        config.tools.custom.insert(name.to_string(), definition);
        config
    }

    fn tool_def(command: CustomCommand, timeout: u64) -> CustomToolConfig {
        CustomToolConfig {
            description: "test tool".to_string(),
            command,
            timeout,
            ..CustomToolConfig::default()
        }
    }

    #[tokio::test]
    async fn substitutes_placeholders_and_sends_json_stdin() {
        let dir = temp_dir("args");
        let mut config = config_with(
            "echo_args",
            tool_def(
                CustomCommand::Argv(vec![
                    "bash".to_string(),
                    "-c".to_string(),
                    "printf '%s|' \"$1\" \"$2\"; cat >/dev/null".to_string(),
                    "_".to_string(),
                    "{name}".to_string(),
                    "{count}".to_string(),
                ]),
                2_000,
            ),
        );
        config
            .tools
            .permissions
            .insert("custom__echo_args".to_string(), Permission::Allow);
        let registry = ToolRegistry::from_config_in(&config, &dir);
        let ctx = ToolContext::new(&dir);
        let execution = registry
            .execute(
                "custom__echo_args",
                serde_json::json!({"name": "world", "count": 2}),
                &ctx,
            )
            .await;
        match execution {
            Execution::Completed(output) => {
                assert!(!output.is_error);
                assert_eq!(output.content, "world|2|");
                assert_eq!(output.display.source, ToolSource::Custom);
            }
            other => panic!("unexpected execution: {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn reads_json_payload_on_stdin() {
        let dir = temp_dir("stdin");
        let mut config = config_with(
            "echo_json",
            tool_def(CustomCommand::Argv(vec!["cat".to_string()]), 2_000),
        );
        config
            .tools
            .permissions
            .insert("custom__echo_json".to_string(), Permission::Allow);
        let registry = ToolRegistry::from_config_in(&config, &dir);
        let ctx = ToolContext::new(&dir);
        let execution = registry
            .execute("custom__echo_json", serde_json::json!({"x": 1}), &ctx)
            .await;
        match execution {
            Execution::Completed(output) => {
                assert!(!output.is_error);
                let payload: Value = serde_json::from_str(output.content.trim()).unwrap();
                assert_eq!(payload["x"], 1);
            }
            other => panic!("unexpected execution: {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn kills_process_on_timeout() {
        let dir = temp_dir("timeout");
        let mut config = config_with(
            "slow",
            tool_def(
                CustomCommand::Argv(vec![
                    "bash".to_string(),
                    "-c".to_string(),
                    "sleep 5".to_string(),
                ]),
                100,
            ),
        );
        config
            .tools
            .permissions
            .insert("custom__slow".to_string(), Permission::Allow);
        let registry = ToolRegistry::from_config_in(&config, &dir);
        let ctx = ToolContext::new(&dir);
        let started = std::time::Instant::now();
        let execution = registry
            .execute("custom__slow", serde_json::json!({}), &ctx)
            .await;
        assert!(started.elapsed() < Duration::from_secs(2));
        match execution {
            Execution::Completed(output) => {
                assert!(output.is_error);
                assert!(output.content.contains("timed out"));
            }
            other => panic!("unexpected execution: {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn default_permission_is_ask_and_malformed_config_is_skipped() {
        let dir = temp_dir("permission");
        let config = config_with(
            "confirm",
            tool_def(CustomCommand::Argv(vec!["true".to_string()]), 1_000),
        );
        let registry = ToolRegistry::from_config_in(&config, &dir);
        assert_eq!(
            registry
                .get("custom__confirm")
                .unwrap()
                .default_permission(),
            Some(Permission::Ask)
        );
        let ctx = ToolContext::new(&dir);
        let execution = registry
            .execute("custom__confirm", serde_json::json!({}), &ctx)
            .await;
        assert!(matches!(execution, Execution::PermissionRequired { .. }));

        let mut broken = Config::default();
        broken.tools.custom.insert(
            "bad".to_string(),
            CustomToolConfig {
                description: "missing command".to_string(),
                ..CustomToolConfig::default()
            },
        );
        broken.tools.custom.insert(
            "bad name".to_string(),
            CustomToolConfig {
                description: "x".to_string(),
                command: CustomCommand::Argv(vec!["true".to_string()]),
                ..CustomToolConfig::default()
            },
        );
        let registry = ToolRegistry::from_config_in(&broken, &dir);
        assert!(!registry.contains("custom__bad"));
        assert_eq!(registry.custom_warnings().len(), 2);
        assert!(registry
            .custom_warnings()
            .iter()
            .any(|warning| warning.contains("command")));
        let _ = fs::remove_dir_all(&dir);
    }
}
