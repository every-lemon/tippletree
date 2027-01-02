use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use serde_json::Value;
use tipple_config::{Config, Permission};
use tipple_sandbox::{Decision, Sandbox};

use crate::builtins::all_builtin_tools_with_todo;
use crate::builtins::todo::TodoList;
use crate::types::{ToolContext, ToolDefinition, ToolError, ToolOutput, ToolSource};

#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;

    fn description(&self) -> &str;

    fn input_schema(&self) -> Value;

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError>;

    fn is_available(&self) -> bool {
        true
    }

    fn default_permission(&self) -> Option<Permission> {
        None
    }

    fn source(&self) -> ToolSource {
        ToolSource::Builtin
    }

    fn is_read_only(&self) -> bool {
        matches!(
            self.name(),
            "read"
                | "read_image"
                | "glob"
                | "grep"
                | "semantic_search"
                | "code_search"
                | "ast_search"
                | "web_fetch"
                | "web_search"
                | "repo_map"
                | "hotspots"
                | "repo_health"
                | "diagnostics"
                | "git_status"
                | "git_diff"
                | "git_log"
                | "git_blame"
                | "issue_list"
                | "issue_show"
                | "docs_lookup"
                | "test_impact"
                | "tool_output"
                | "probe_capabilities"
                | "triage_failure"
                | "package_projects"
        )
    }
}

#[async_trait::async_trait]
pub trait McpConnection: Send + Sync {
    fn is_alive(&self) -> bool;

    async fn shutdown(&self);
}

impl dyn Tool {
    pub fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: self.description().to_string(),
            input_schema: self.input_schema(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Execution {
    Completed(ToolOutput),
    PermissionRequired {
        tool: String,
        input: Value,
        reason: String,
    },
    Denied {
        tool: String,
        reason: String,
    },
}

pub fn permission_for_config(config: &Config, tool: &str) -> Permission {
    if let Some(permission) = config.tools.permissions.get(tool) {
        return *permission;
    }
    if config.tools.default == Permission::Ask
        && matches!(tool, "read" | "glob" | "grep" | "semantic_search")
    {
        return Permission::Allow;
    }
    config.tools.default
}

pub struct ToolRegistry {
    tools: RwLock<BTreeMap<String, Arc<dyn Tool>>>,
    sandbox: Arc<Sandbox>,
    mcp_clients: RwLock<Vec<Arc<dyn McpConnection>>>,
    todo: TodoList,
    custom_warnings: Vec<String>,
    auto_diagnostics: bool,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry {
    pub fn new() -> Self {
        let workspace = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        Self {
            tools: RwLock::new(BTreeMap::new()),
            sandbox: Arc::new(Sandbox::new(workspace)),
            mcp_clients: RwLock::new(Vec::new()),
            todo: TodoList::new(),
            custom_warnings: Vec::new(),
            auto_diagnostics: false,
        }
    }

    pub fn with_sandbox(sandbox: Arc<Sandbox>) -> Self {
        Self {
            tools: RwLock::new(BTreeMap::new()),
            sandbox,
            mcp_clients: RwLock::new(Vec::new()),
            todo: TodoList::new(),
            custom_warnings: Vec::new(),
            auto_diagnostics: false,
        }
    }

    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        let todo = registry.todo.clone();
        for tool in all_builtin_tools_with_todo(&todo) {
            registry.register(tool);
        }
        let diagnostics = tipple_config::DiagnosticsConfig::default();
        registry.register(Arc::new(
            crate::builtins::diagnostics::DiagnosticsTool::new(
                diagnostics,
                registry.sandbox.clone(),
            ),
        ));
        registry.register(Arc::new(crate::builtins::memory::MemoryTool::new(
            tipple_config::MemoryStore::from_project_root(registry.sandbox.workspace_root()),
        )));
        registry.register(Arc::new(crate::builtins::knowledge::KnowledgeTool::new(
            tipple_config::KnowledgeStore::from_project_root(registry.sandbox.workspace_root()),
        )));
        registry.register(Arc::new(crate::preview::PreviewTool::new()));
        registry.register_plugin_tools();
        registry
    }

    pub fn from_config(config: &Config) -> Self {
        let workspace = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
        Self::from_config_in(config, workspace)
    }

    pub fn from_config_in(config: &Config, workspace_root: impl Into<std::path::PathBuf>) -> Self {
        let workspace_root = workspace_root.into();
        let sandbox = Arc::new(Sandbox::from_config(config, workspace_root.clone()));
        let mut registry = Self::with_sandbox(sandbox);
        let todo = registry.todo.clone();
        for tool in all_builtin_tools_with_todo(&todo) {
            registry.register(tool);
        }
        registry.register(Arc::new(crate::builtins::web_search::WebSearchTool::new(
            config.tools.web_search.clone(),
        )));
        registry.register(Arc::new(
            crate::builtins::diagnostics::DiagnosticsTool::new(
                config.tools.diagnostics.clone(),
                registry.sandbox.clone(),
            ),
        ));
        registry.register(Arc::new(crate::builtins::memory::MemoryTool::new(
            tipple_config::MemoryStore::from_project_root(&workspace_root),
        )));
        registry.register(Arc::new(crate::builtins::knowledge::KnowledgeTool::new(
            tipple_config::KnowledgeStore::from_project_root(&workspace_root),
        )));
        registry.register(Arc::new(crate::preview::PreviewTool::with_config(
            config.tools.preview.clone(),
        )));
        registry.register_plugin_tools();
        registry.auto_diagnostics = config.tools.diagnostics.auto_after_edit;
        let (tools, warnings) = crate::custom::load_custom_tools(config);
        for tool in tools {
            registry.register(tool);
        }
        registry.custom_warnings = warnings;
        registry
    }

    fn register_plugin_tools(&mut self) {
        for spec in tipple_config::plugin_tool_specs(&tipple_config::paths().config_dir) {
            let exists = self
                .tools
                .read()
                .map(|tools| tools.contains_key(&spec.name))
                .unwrap_or(true);
            if !exists {
                self.register(Arc::new(crate::wasm_plugin::WasmPluginTool::from_spec(
                    &spec,
                )));
            }
        }
    }

    pub fn custom_warnings(&self) -> Vec<String> {
        self.custom_warnings.clone()
    }

    pub fn auto_diagnostics(&self) -> bool {
        self.auto_diagnostics
    }

    pub fn sandbox(&self) -> &Arc<Sandbox> {
        &self.sandbox
    }

    pub fn todo_list(&self) -> TodoList {
        self.todo.clone()
    }

    pub fn snapshot(&self) -> Self {
        let tools = self.tools.read().unwrap().clone();
        Self {
            tools: RwLock::new(tools),
            sandbox: self.sandbox.clone(),
            mcp_clients: RwLock::new(Vec::new()),
            todo: self.todo.clone(),
            custom_warnings: self.custom_warnings.clone(),
            auto_diagnostics: self.auto_diagnostics,
        }
    }

    pub fn subset(
        &self,
        include: Option<&[&str]>,
        exclude: &[&str],
        sandbox: Arc<Sandbox>,
    ) -> Self {
        let mut tools = BTreeMap::new();
        for (name, tool) in self.tools.read().unwrap().iter() {
            if exclude.iter().any(|blocked| *blocked == name) {
                continue;
            }
            if let Some(include) = include {
                if !include.iter().any(|allowed| *allowed == name) {
                    continue;
                }
            }
            tools.insert(name.clone(), tool.clone());
        }
        Self {
            tools: RwLock::new(tools),
            sandbox,
            mcp_clients: RwLock::new(Vec::new()),
            todo: self.todo.clone(),
            custom_warnings: self.custom_warnings.clone(),
            auto_diagnostics: self.auto_diagnostics,
        }
    }

    pub fn register(&mut self, tool: Arc<dyn Tool>) -> &mut Self {
        self.register_dynamic(tool);
        self
    }

    pub fn register_dynamic(&self, tool: Arc<dyn Tool>) {
        self.tools
            .write()
            .unwrap()
            .insert(tool.name().to_string(), tool);
    }

    pub fn register_mcp_client(&self, connection: Arc<dyn McpConnection>) {
        self.mcp_clients.write().unwrap().push(connection);
    }

    pub async fn shutdown_mcp(&self) {
        let clients = self.mcp_clients.read().unwrap().clone();
        for client in clients {
            client.shutdown().await;
        }
        self.mcp_clients.write().unwrap().clear();
    }

    pub fn prune_unavailable(&self) -> Vec<String> {
        let mut tools = self.tools.write().unwrap();
        let mut removed = Vec::new();
        tools.retain(|name, tool| {
            if tool.is_available() {
                true
            } else {
                removed.push(name.clone());
                false
            }
        });
        removed
    }

    pub fn has_live_mcp_connections(&self) -> bool {
        self.mcp_clients
            .read()
            .unwrap()
            .iter()
            .any(|client| client.is_alive())
    }

    pub fn with_permission_overrides(&self, overrides: &BTreeMap<String, Permission>) -> Self {
        let sandbox = Arc::new(self.sandbox.with_permission_overrides(overrides));
        self.subset(None, &[], sandbox)
    }

    pub fn set_permission(&mut self, tool: impl Into<String>, permission: Permission) -> &mut Self {
        self.sandbox.set_permission(tool, permission);
        self
    }

    pub fn set_default_permission(&mut self, permission: Permission) -> &mut Self {
        self.sandbox.set_default_permission(permission);
        self
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.read().unwrap().contains_key(name)
    }

    pub fn is_read_only(&self, name: &str) -> bool {
        self.tools
            .read()
            .unwrap()
            .get(name)
            .map(|tool| tool.is_read_only())
            .unwrap_or(false)
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.read().unwrap().get(name).cloned()
    }

    pub fn names(&self) -> Vec<String> {
        self.tools.read().unwrap().keys().cloned().collect()
    }

    pub fn wrap_review_tools(&self, reviewer: Arc<dyn crate::review::ChangeReviewer>) {
        for name in ["write", "edit"] {
            if let Some(tool) = self.get(name) {
                self.register_dynamic(crate::review::ReviewTool::wrap(tool, reviewer.clone()));
            }
        }
    }

    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools
            .read()
            .unwrap()
            .values()
            .map(|tool| ToolDefinition {
                name: tool.name().to_string(),
                description: tool.description().to_string(),
                input_schema: tool.input_schema(),
            })
            .collect()
    }

    pub fn permission_for(&self, tool: &str) -> Permission {
        self.sandbox.permission_for(tool)
    }

    pub fn permission_decision(&self, tool: &str, input: &Value) -> Decision {
        let fallback = self
            .get(tool)
            .and_then(|tool| tool.default_permission())
            .unwrap_or_else(|| self.sandbox.permission_for(tool));
        self.sandbox.resolve_with_default(tool, input, fallback)
    }

    pub async fn execute(&self, name: &str, input: Value, ctx: &ToolContext) -> Execution {
        let tool = match self.tools.read().unwrap().get(name) {
            Some(tool) => tool.clone(),
            None => {
                return Execution::Completed(ToolOutput::error(
                    crate::types::ToolKind::Other,
                    name.to_string(),
                    format!("unknown tool: {name}"),
                ));
            }
        };
        if let Err(err) = crate::validation::validate_arguments(&tool.input_schema(), &input) {
            return Execution::Completed(ToolOutput::error(
                crate::types::ToolKind::Other,
                name.to_string(),
                format!("invalid arguments for {name}: {err}"),
            ));
        }
        let fallback = tool
            .default_permission()
            .unwrap_or_else(|| self.sandbox.permission_for(name));
        match self.sandbox.resolve_with_default(name, &input, fallback) {
            Decision::Allow => {}
            Decision::Ask if ctx.hook_allow => {}
            Decision::Ask => {
                return Execution::PermissionRequired {
                    tool: name.to_string(),
                    input,
                    reason: format!("tool {name} requires permission"),
                };
            }
            Decision::Deny => {
                let reason = self
                    .sandbox
                    .denial_reason(name, &input)
                    .unwrap_or_else(|| format!("tool {name} is denied by sandbox rules"));
                return Execution::Denied {
                    tool: name.to_string(),
                    reason,
                };
            }
        }
        let context = ctx.clone().with_sandbox(self.sandbox.clone());
        match tool.execute(input, &context).await {
            Ok(output) => Execution::Completed(output),
            Err(ToolError::Denied(reason)) => Execution::Denied {
                tool: name.to_string(),
                reason,
            },
            Err(err) => Execution::Completed(ToolOutput::error(
                crate::types::ToolKind::Other,
                name.to_string(),
                err.to_string(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{ToolDisplay, ToolKind};
    use serde_json::json;

    struct MockTool {
        name: &'static str,
    }

    #[async_trait::async_trait]
    impl Tool for MockTool {
        fn name(&self) -> &str {
            self.name
        }

        fn description(&self) -> &str {
            "mock tool"
        }

        fn input_schema(&self) -> Value {
            json!({"type": "object"})
        }

        async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput::new(
                format!("mock:{}", input),
                ToolDisplay::new(ToolKind::Other, self.name),
            ))
        }
    }

    fn registry_with(permission: Permission) -> ToolRegistry {
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(MockTool { name: "mock" }));
        registry.set_permission("mock", permission);
        registry
    }

    #[tokio::test]
    async fn allows_configured_tool() {
        let registry = registry_with(Permission::Allow);
        let ctx = ToolContext::new(".");
        let execution = registry.execute("mock", json!({"a": 1}), &ctx).await;
        match execution {
            Execution::Completed(output) => {
                assert!(!output.is_error);
                assert!(output.content.contains("\"a\":1"));
            }
            other => panic!("unexpected execution: {other:?}"),
        }
    }

    #[tokio::test]
    async fn asks_before_executing() {
        let registry = registry_with(Permission::Ask);
        let ctx = ToolContext::new(".");
        let execution = registry.execute("mock", json!({"a": 1}), &ctx).await;
        match execution {
            Execution::PermissionRequired {
                tool,
                input,
                reason,
            } => {
                assert_eq!(tool, "mock");
                assert_eq!(input, json!({"a": 1}));
                assert!(reason.contains("mock"));
            }
            other => panic!("unexpected execution: {other:?}"),
        }
    }

    #[tokio::test]
    async fn denies_denied_tool() {
        let registry = registry_with(Permission::Deny);
        let ctx = ToolContext::new(".");
        let execution = registry.execute("mock", json!({}), &ctx).await;
        match execution {
            Execution::Denied { tool, reason } => {
                assert_eq!(tool, "mock");
                assert!(reason.contains("denied"));
            }
            other => panic!("unexpected execution: {other:?}"),
        }
    }

    #[tokio::test]
    async fn plugin_tools_follow_configured_permission_default() {
        let mut registry = ToolRegistry::new();
        registry.register(Arc::new(crate::wasm_plugin::WasmPluginTool::from_spec(
            &tipple_config::PluginToolSpec {
                plugin: "demo".to_string(),
                name: "plugin_echo".to_string(),
                description: "echo".to_string(),
                wasm_path: std::path::PathBuf::from("missing.wasm"),
                input_schema: None,
                timeout_ms: 1_000,
            },
        )));
        let ctx = ToolContext::new(".");
        let execution = registry.execute("plugin_echo", json!({}), &ctx).await;
        assert!(matches!(execution, Execution::PermissionRequired { .. }));

        registry.set_permission("plugin_echo", Permission::Allow);
        let execution = registry.execute("plugin_echo", json!({}), &ctx).await;
        assert!(matches!(execution, Execution::Completed(_)));
    }

    #[tokio::test]
    async fn unknown_tool_returns_error_output() {
        let registry = ToolRegistry::new();
        let ctx = ToolContext::new(".");
        let execution = registry.execute("missing", json!({}), &ctx).await;
        match execution {
            Execution::Completed(output) => {
                assert!(output.is_error);
                assert!(output.content.contains("unknown tool"));
            }
            other => panic!("unexpected execution: {other:?}"),
        }
    }

    #[tokio::test]
    async fn read_only_tools_default_to_allow_under_ask_policy() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-registry-read-default-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sample.txt"), "hello\n").unwrap();
        let config = Config::default();
        assert_eq!(config.tools.default, Permission::Ask);
        let registry = ToolRegistry::from_config_in(&config, &dir);
        let ctx = ToolContext::new(&dir);
        let execution = registry
            .execute("read", json!({"path": "sample.txt"}), &ctx)
            .await;
        assert!(matches!(execution, Execution::Completed(output) if !output.is_error));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_ask_policy_allows_read_only_tools() {
        let config = Config::default();
        assert_eq!(permission_for_config(&config, "read"), Permission::Allow);
        assert_eq!(permission_for_config(&config, "glob"), Permission::Allow);
        assert_eq!(permission_for_config(&config, "grep"), Permission::Allow);
        assert_eq!(permission_for_config(&config, "write"), Permission::Ask);
        let mut denied = Config::default();
        denied
            .tools
            .permissions
            .insert("read".to_string(), Permission::Deny);
        assert_eq!(permission_for_config(&denied, "read"), Permission::Deny);
    }

    #[test]
    fn registry_from_config_reads_rules() {
        let mut config = Config::default();
        config
            .tools
            .permissions
            .insert("shell".to_string(), Permission::Allow);
        config.tools.default = Permission::Deny;
        let registry = ToolRegistry::from_config(&config);
        assert_eq!(registry.permission_for("shell"), Permission::Allow);
        assert_eq!(registry.permission_for("read"), Permission::Deny);
        assert!(registry.contains("shell"));
        assert!(registry.contains("read"));
        assert!(registry
            .definitions()
            .iter()
            .any(|definition| definition.name == "grep"));
    }

    #[test]
    fn definitions_expose_metadata() {
        let registry = registry_with(Permission::Allow);
        let definition = registry.get("mock").unwrap().definition();
        assert_eq!(definition.name, "mock");
        assert_eq!(definition.description, "mock tool");
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tipple-tools-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[tokio::test]
    async fn sandbox_blocks_path_escape_in_read() {
        let root = temp_dir("escape-root");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(root.join("outside.txt"), "secret").unwrap();
        let mut config = Config::default();
        config.tools.default = Permission::Allow;
        let registry = ToolRegistry::from_config_in(&config, &workspace);
        let ctx = ToolContext::new(&workspace);
        let inside = registry
            .execute("read", json!({"path": "inside.txt"}), &ctx)
            .await;
        let outside = registry
            .execute("read", json!({"path": "../outside.txt"}), &ctx)
            .await;
        assert!(matches!(outside, Execution::Denied { .. }));
        assert!(matches!(inside, Execution::Completed(_)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn sandbox_blocks_sensitive_writes() {
        let root = temp_dir("sensitive");
        let workspace = root.join("workspace");
        let home = root.join("home");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(home.join(".ssh")).unwrap();
        let sandbox = Arc::new(
            Sandbox::new(&workspace)
                .with_home_dir(&home)
                .allow_path(&home),
        );
        let mut registry = ToolRegistry::with_sandbox(sandbox);
        registry.register(Arc::new(crate::builtins::write::WriteTool));
        registry.set_permission("write", Permission::Allow);
        let ctx = ToolContext::new(&workspace);
        let target = home.join(".ssh/authorized_keys");
        let execution = registry
            .execute(
                "write",
                json!({"path": target.to_str().unwrap(), "content": "x"}),
                &ctx,
            )
            .await;
        match execution {
            Execution::Denied { reason, .. } => assert!(reason.contains("protected")),
            other => panic!("unexpected execution: {other:?}"),
        }
        assert!(!target.exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn shell_tool_scrubs_environment_and_pins_cwd() {
        let workspace = temp_dir("shell");
        let mut config = Config::default();
        config.tools.default = Permission::Allow;
        let registry = ToolRegistry::from_config_in(&config, &workspace);
        let ctx = ToolContext::new(&workspace);
        let execution = registry
            .execute("shell", json!({"command": "env"}), &ctx)
            .await;
        match execution {
            Execution::Completed(output) => {
                assert!(!output.is_error);
                assert!(!output.content.contains("API_KEY"));
                assert!(!output.content.contains("TOKEN="));
                assert!(output.content.contains("PATH="));
            }
            other => panic!("unexpected execution: {other:?}"),
        }
        let escape = registry
            .execute("shell", json!({"command": "pwd", "cwd": ".."}), &ctx)
            .await;
        assert!(matches!(escape, Execution::Denied { .. }));
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[tokio::test]
    async fn pattern_rules_gate_shell_commands() {
        let workspace = temp_dir("rules");
        let mut config = Config::default();
        config.tools.default = Permission::Ask;
        config
            .tools
            .rules
            .entry("shell".to_string())
            .or_default()
            .insert("echo *".to_string(), Permission::Allow);
        let registry = ToolRegistry::from_config_in(&config, &workspace);
        let ctx = ToolContext::new(&workspace);
        let allowed = registry
            .execute("shell", json!({"command": "echo hi"}), &ctx)
            .await;
        assert!(matches!(allowed, Execution::Completed(_)));
        let asked = registry
            .execute("shell", json!({"command": "rm -rf x"}), &ctx)
            .await;
        assert!(matches!(asked, Execution::PermissionRequired { .. }));
        registry.sandbox().grant("shell", "rm -rf x");
        let granted = registry
            .execute("shell", json!({"command": "rm -rf x"}), &ctx)
            .await;
        assert!(matches!(granted, Execution::Completed(output) if !output.is_error));
        let _ = std::fs::remove_dir_all(&workspace);
    }
}
