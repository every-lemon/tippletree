use std::path::PathBuf;

use tipple_config::{AgentDefinition, AgentLoader, AgentMode};

use crate::{AgentAction, AgentArgs, Output};

pub fn format_agent_list(agents: &[AgentDefinition]) -> String {
    let mut out = String::new();
    for agent in agents {
        if agent.is_builtin() {
            out.push_str(&format!(
                "{}\tbuiltin\t{}\t{}\n",
                agent.name,
                agent.mode.as_str(),
                agent
                    .description
                    .trim()
                    .is_empty()
                    .then_some("(no description)")
                    .unwrap_or(agent.description.as_str())
            ));
            continue;
        }
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            agent.name,
            agent.mode.as_str(),
            if agent.description.trim().is_empty() {
                "(no description)"
            } else {
                agent.description.as_str()
            },
            if agent.model.is_some() || agent.provider.is_some() {
                format!(
                    "model={} provider={}",
                    agent.model.as_deref().unwrap_or("-"),
                    agent.provider.as_deref().unwrap_or("-")
                )
            } else {
                "model=- provider=-".to_string()
            },
            agent.source.display()
        ));
    }
    out
}

pub fn format_agent_show(agent: &AgentDefinition) -> String {
    let mut out = String::new();
    out.push_str(&format!("name: {}\n", agent.name));
    out.push_str(&format!(
        "description: {}\n",
        if agent.description.trim().is_empty() {
            "(none)"
        } else {
            agent.description.trim()
        }
    ));
    out.push_str(&format!(
        "mode: {} ({})\n",
        agent.mode.as_str(),
        match agent.mode {
            AgentMode::Primary => "selectable as a main agent",
            AgentMode::Subagent => "available to subagents",
        }
    ));
    out.push_str(&format!(
        "model: {}\n",
        agent.model.as_deref().unwrap_or("(default)")
    ));
    out.push_str(&format!(
        "provider: {}\n",
        agent.provider.as_deref().unwrap_or("(default)")
    ));
    if let Some(role) = &agent.role {
        out.push_str(&format!("role: {role}\n"));
    }
    out.push_str(&format!(
        "tools: {}\n",
        match &agent.tools {
            Some(tools) if !tools.is_empty() => tools.join(", "),
            Some(_) => "(none)".to_string(),
            None => "(all allowed by policy)".to_string(),
        }
    ));
    if agent.permissions.is_empty() {
        out.push_str("permissions: (none)\n");
    } else {
        let entries: Vec<String> = agent
            .permissions
            .iter()
            .map(|(tool, permission)| {
                format!(
                    "{tool}: {}",
                    match permission {
                        tipple_config::Permission::Allow => "allow",
                        tipple_config::Permission::Ask => "ask",
                        tipple_config::Permission::Deny => "deny",
                    }
                )
            })
            .collect();
        out.push_str(&format!("permissions: {}\n", entries.join(", ")));
    }
    out.push_str(&format!("source: {}\n", agent.source.display()));
    out.push_str("prompt:\n");
    if agent.prompt.trim().is_empty() {
        out.push_str("  (empty)\n");
    } else {
        for line in agent.prompt.lines() {
            out.push_str(&format!("  {line}\n"));
        }
    }
    out
}

pub fn agent_command(args: AgentArgs) -> Output {
    let action = args.action.unwrap_or(AgentAction::List);
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let report = AgentLoader::from_env(&cwd).load();
    let warning_text = if report.warnings.is_empty() {
        String::new()
    } else {
        format!("{}\n", report.warnings.join("\n"))
    };
    match action {
        AgentAction::List => {
            let mut output = Output::ok(format_agent_list(&report.agents));
            output.stderr = warning_text;
            output
        }
        AgentAction::Show { name } => {
            let name = name.trim();
            if let Some(agent) = report.get(name) {
                let mut output = Output::ok(format_agent_show(agent));
                output.stderr = warning_text;
                return output;
            }
            let available: Vec<String> = report.names();
            let message = format!(
                "tipple agent: no agent named `{name}` (available: {})",
                available.join(", ")
            );
            if warning_text.is_empty() {
                Output::error(message)
            } else {
                Output {
                    stdout: String::new(),
                    stderr: format!("{warning_text}{message}\n"),
                    code: 1,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn agent(name: &str, source: &str) -> AgentDefinition {
        AgentDefinition {
            name: name.to_string(),
            description: String::new(),
            model: None,
            provider: None,
            role: None,
            tools: None,
            permissions: BTreeMap::new(),
            mode: AgentMode::Subagent,
            prompt: String::new(),
            source: PathBuf::from(source),
        }
    }

    #[test]
    fn list_formats_builtin_and_custom_agents() {
        let builtin = agent("planner", "builtin");
        let mut described = agent("reviewer", "/agents/reviewer.toml");
        described.description = "Reviews diffs".to_string();
        described.model = Some("gpt-5".to_string());
        described.provider = Some("openai".to_string());
        let custom = agent("helper", "/agents/helper.toml");
        let text = format_agent_list(&[builtin, described, custom]);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "planner\tbuiltin\tsubagent\t(no description)");
        assert_eq!(
            lines[1],
            "reviewer\tsubagent\tReviews diffs\tmodel=gpt-5 provider=openai\t/agents/reviewer.toml"
        );
        assert_eq!(
            lines[2],
            "helper\tsubagent\t(no description)\tmodel=- provider=-\t/agents/helper.toml"
        );
    }

    #[test]
    fn show_renders_defaults_for_a_minimal_agent() {
        let item = agent("helper", "/agents/helper.toml");
        let text = format_agent_show(&item);
        assert!(text.contains("name: helper\n"));
        assert!(text.contains("description: (none)\n"));
        assert!(text.contains("mode: subagent (available to subagents)\n"));
        assert!(text.contains("model: (default)\n"));
        assert!(text.contains("provider: (default)\n"));
        assert!(!text.contains("role:"));
        assert!(text.contains("tools: (all allowed by policy)\n"));
        assert!(text.contains("permissions: (none)\n"));
        assert!(text.contains("source: /agents/helper.toml\n"));
        assert!(text.ends_with("prompt:\n  (empty)\n"));
    }

    #[test]
    fn show_renders_role_tools_permissions_and_prompt() {
        let mut item = agent("primary", "/agents/primary.toml");
        item.description = "  Main agent  ".to_string();
        item.mode = AgentMode::Primary;
        item.model = Some("claude".to_string());
        item.provider = Some("anthropic".to_string());
        item.role = Some("lead".to_string());
        item.tools = Some(vec!["read".to_string(), "bash".to_string()]);
        item.permissions
            .insert("bash".to_string(), tipple_config::Permission::Ask);
        item.permissions
            .insert("write".to_string(), tipple_config::Permission::Deny);
        item.prompt = "first line\nsecond line".to_string();
        let text = format_agent_show(&item);
        assert!(text.contains("description: Main agent\n"));
        assert!(text.contains("mode: primary (selectable as a main agent)\n"));
        assert!(text.contains("model: claude\n"));
        assert!(text.contains("provider: anthropic\n"));
        assert!(text.contains("role: lead\n"));
        assert!(text.contains("tools: read, bash\n"));
        assert!(text.contains("permissions: bash: ask, write: deny\n"));
        assert!(text.ends_with("prompt:\n  first line\n  second line\n"));
    }

    #[test]
    fn show_marks_explicit_empty_tools_and_allow_permissions() {
        let mut item = agent("reader", "/agents/reader.toml");
        item.tools = Some(Vec::new());
        item.permissions
            .insert("read".to_string(), tipple_config::Permission::Allow);
        let text = format_agent_show(&item);
        assert!(text.contains("tools: (none)\n"));
        assert!(text.contains("permissions: read: allow\n"));
    }
}
