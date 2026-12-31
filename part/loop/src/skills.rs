use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{json, Value};
use tipple_config::{Permission, SkillDefinition};
use tipple_tools::{Tool, ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

pub struct SkillTool {
    skills: BTreeMap<String, SkillDefinition>,
    description: String,
}

impl SkillTool {
    pub fn new(skills: Vec<SkillDefinition>) -> Self {
        let mut map = BTreeMap::new();
        for skill in skills {
            map.insert(skill.name.clone(), skill);
        }
        let names: Vec<String> = map.keys().cloned().collect();
        let description = format!(
            "Load a named skill's full instructions into the conversation. Available skills: {}.",
            if names.is_empty() {
                "none".to_string()
            } else {
                names.join(", ")
            }
        );
        Self {
            skills: map,
            description,
        }
    }

    pub fn names(&self) -> Vec<String> {
        self.skills.keys().cloned().collect()
    }
}

#[async_trait::async_trait]
impl Tool for SkillTool {
    fn name(&self) -> &str {
        "skill"
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "Skill name to load"}
            },
            "required": ["name"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, _ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let name = input
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing name".to_string()))?;
        let Some(skill) = self.skills.get(name) else {
            return Ok(ToolOutput::error(
                ToolKind::Read,
                format!("skill:{name}"),
                format!("unknown skill: {name}"),
            ));
        };
        let content = format!(
            "# Skill: {}\n\n{}\n\n{}",
            skill.name, skill.description, skill.instructions
        );
        let preview: String = skill.description.chars().take(100).collect();
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Read, format!("skill:{}", skill.name)).with_preview(preview),
        ))
    }
}

pub fn register_skill_tool(
    registry: &tipple_tools::ToolRegistry,
    skills: Vec<SkillDefinition>,
) -> Arc<SkillTool> {
    let tool = Arc::new(SkillTool::new(skills));
    registry.register_dynamic(tool.clone());
    tool
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn skill(name: &str, description: &str, instructions: &str) -> SkillDefinition {
        SkillDefinition {
            name: name.to_string(),
            description: description.to_string(),
            instructions: instructions.to_string(),
            source: PathBuf::from("test"),
        }
    }

    #[tokio::test]
    async fn loads_skill_instructions_by_name() {
        let tool = SkillTool::new(vec![skill("deploy", "deploy app", "run deploy steps")]);
        assert!(tool.description().contains("deploy"));
        let ctx = ToolContext::new(".");
        let output = tool
            .execute(json!({"name": "deploy"}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("# Skill: deploy"));
        assert!(output.content.contains("run deploy steps"));
        let missing = tool
            .execute(json!({"name": "missing"}), &ctx)
            .await
            .unwrap();
        assert!(missing.is_error);
        assert!(missing.content.contains("unknown skill"));
    }

    #[test]
    fn default_permission_is_allow() {
        let tool = SkillTool::new(Vec::new());
        assert_eq!(tool.default_permission(), Some(Permission::Allow));
        assert_eq!(tool.names(), Vec::<String>::new());
    }
}
