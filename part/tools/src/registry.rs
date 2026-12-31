use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;
use tipple_config::{Config, Permission};

use crate::builtins::all_builtin_tools;
use crate::types::{ToolContext, ToolDefinition, ToolError, ToolOutput};

#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;

    fn description(&self) -> &str;

    fn input_schema(&self) -> Value;

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError>;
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
    PermissionRequired { tool: String, input: Value },
    Denied { tool: String },
}

pub fn permission_for_config(config: &Config, tool: &str) -> Permission {
    config
        .tools
        .permissions
        .get(tool)
        .copied()
        .unwrap_or(config.tools.default)
}

pub struct ToolRegistry {
    tools: BTreeMap<String, Arc<dyn Tool>>,
    permissions: BTreeMap<String, Permission>,
    default_permission: Permission,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: BTreeMap::new(),
            permissions: BTreeMap::new(),
            default_permission: Permission::Ask,
        }
    }

    pub fn with_builtins() -> Self {
        let mut registry = Self::new();
        for tool in all_builtin_tools() {
            registry.register(tool);
        }
        registry
    }

    pub fn from_config(config: &Config) -> Self {
        let mut registry = Self::with_builtins();
        registry.default_permission = config.tools.default;
        registry.permissions = config.tools.permissions.clone();
        registry
    }

    pub fn register(&mut self, tool: Arc<dyn Tool>) -> &mut Self {
        self.tools.insert(tool.name().to_string(), tool);
        self
    }

    pub fn set_permission(&mut self, tool: impl Into<String>, permission: Permission) -> &mut Self {
        self.permissions.insert(tool.into(), permission);
        self
    }

    pub fn set_default_permission(&mut self, permission: Permission) -> &mut Self {
        self.default_permission = permission;
        self
    }

    pub fn contains(&self, name: &str) -> bool {
        self.tools.contains_key(name)
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools.get(name).cloned()
    }

    pub fn names(&self) -> Vec<String> {
        self.tools.keys().cloned().collect()
    }

    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools
            .values()
            .map(|tool| ToolDefinition {
                name: tool.name().to_string(),
                description: tool.description().to_string(),
                input_schema: tool.input_schema(),
            })
            .collect()
    }

    pub fn permission_for(&self, tool: &str) -> Permission {
        self.permissions
            .get(tool)
            .copied()
            .unwrap_or(self.default_permission)
    }

    pub async fn execute(&self, name: &str, input: Value, ctx: &ToolContext) -> Execution {
        let tool = match self.tools.get(name) {
            Some(tool) => tool.clone(),
            None => {
                return Execution::Completed(ToolOutput::error(
                    crate::types::ToolKind::Other,
                    name.to_string(),
                    format!("unknown tool: {name}"),
                ));
            }
        };
        match self.permission_for(name) {
            Permission::Allow => {}
            Permission::Ask => {
                return Execution::PermissionRequired {
                    tool: name.to_string(),
                    input,
                };
            }
            Permission::Deny => {
                return Execution::Denied {
                    tool: name.to_string(),
                };
            }
        }
        match tool.execute(input, ctx).await {
            Ok(output) => Execution::Completed(output),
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
        assert_eq!(
            execution,
            Execution::PermissionRequired {
                tool: "mock".to_string(),
                input: json!({"a": 1})
            }
        );
    }

    #[tokio::test]
    async fn denies_denied_tool() {
        let registry = registry_with(Permission::Deny);
        let ctx = ToolContext::new(".");
        let execution = registry.execute("mock", json!({}), &ctx).await;
        assert_eq!(
            execution,
            Execution::Denied {
                tool: "mock".to_string()
            }
        );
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

    #[test]
    fn registry_from_config_reads_rules() {
        let mut config = Config::default();
        config.tools.permissions.insert("shell".to_string(), Permission::Allow);
        config.tools.default = Permission::Deny;
        let registry = ToolRegistry::from_config(&config);
        assert_eq!(registry.permission_for("shell"), Permission::Allow);
        assert_eq!(registry.permission_for("read"), Permission::Deny);
        assert!(registry.contains("shell"));
        assert!(registry.contains("read"));
        assert!(registry.definitions().iter().any(|definition| definition.name == "grep"));
    }

    #[test]
    fn definitions_expose_metadata() {
        let registry = registry_with(Permission::Allow);
        let definition = registry.get("mock").unwrap().definition();
        assert_eq!(definition.name, "mock");
        assert_eq!(definition.description, "mock tool");
    }
}
