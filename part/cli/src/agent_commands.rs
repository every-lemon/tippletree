use std::path::PathBuf;

use tipple_config::{AgentDefinition, AgentLoader, AgentMode};

use crate::{AgentAction, AgentArgs, Output};

const BUILTINS: [(&str, &str, &str); 3] = [
    ("general", "Full read/write agent", "primary"),
    ("plan", "Read-only planning agent", "subagent"),
    ("explore", "Read-only exploration agent", "subagent"),
];

pub fn format_agent_list(agents: &[AgentDefinition]) -> String {
    let mut out = String::new();
    for (name, description, mode) in BUILTINS {
        out.push_str(&format!("{name}\tbuiltin\t{mode}\t{description}\n"));
    }
    for agent in agents {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\n",
            agent.name,
            agent.mode.as_str(),
            agent
                .description
                .trim()
                .is_empty()
                .then_some("(no description)")
                .unwrap_or(agent.description.as_str()),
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

fn builtin_show(name: &str) -> Option<String> {
    for (builtin, description, mode) in BUILTINS {
        if builtin != name {
            continue;
        }
        let prompt = match name {
            "plan" => "Plan mode: inspect the workspace with read-only tools and return a concrete plan without modifying files or running commands that change the workspace.",
            "explore" => "Explore mode: search and read the workspace with read-only tools and report findings without modifying files or running commands that change the workspace.",
            _ => "General mode: complete the task using all tools allowed by policy.",
        };
        return Some(format!(
            "name: {builtin}\ndescription: {description}\nmode: {mode} (builtin)\nmodel: (default)\nprovider: (default)\ntools: {}\nsource: built in\nprompt:\n  {prompt}\n",
            if name == "general" { "(all allowed by policy)" } else { "read, glob, grep" }
        ));
    }
    None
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
            if let Some(text) = builtin_show(name) {
                let mut output = Output::ok(text);
                output.stderr = warning_text;
                return output;
            }
            if let Some(agent) = report.get(name) {
                let mut output = Output::ok(format_agent_show(agent));
                output.stderr = warning_text;
                return output;
            }
            let mut available: Vec<String> = BUILTINS
                .iter()
                .map(|(name, _, _)| name.to_string())
                .collect();
            available.extend(report.names());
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
