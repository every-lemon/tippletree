use serde::{Deserialize, Serialize};

pub const HOOK_EVENTS: [&str; 6] = [
    "session_start",
    "user_prompt_submit",
    "pre_tool_use",
    "post_tool_use",
    "permission_decision",
    "agent_stop",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    PermissionDecision,
    AgentStop,
}

impl HookEvent {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().replace('-', "_").as_str() {
            "session_start" => Some(Self::SessionStart),
            "user_prompt_submit" => Some(Self::UserPromptSubmit),
            "pre_tool_use" => Some(Self::PreToolUse),
            "post_tool_use" => Some(Self::PostToolUse),
            "permission_decision" => Some(Self::PermissionDecision),
            "agent_stop" => Some(Self::AgentStop),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::SessionStart => "session_start",
            Self::UserPromptSubmit => "user_prompt_submit",
            Self::PreToolUse => "pre_tool_use",
            Self::PostToolUse => "post_tool_use",
            Self::PermissionDecision => "permission_decision",
            Self::AgentStop => "agent_stop",
        }
    }
}

pub fn default_hook_timeout() -> u64 {
    10_000
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HookEntry {
    pub event: HookEvent,
    pub matcher: String,
    pub command: String,
    pub timeout: u64,
}

impl Default for HookEntry {
    fn default() -> Self {
        Self {
            event: HookEvent::SessionStart,
            matcher: String::new(),
            command: String::new(),
            timeout: default_hook_timeout(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HooksConfig {
    pub entries: Vec<HookEntry>,
}

impl HooksConfig {
    pub fn entries_for(&self, event: HookEvent) -> Vec<&HookEntry> {
        self.entries
            .iter()
            .filter(|entry| entry.event == event)
            .collect()
    }

    pub fn list(&self) -> Vec<HookEntry> {
        self.entries.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{parse, Config};

    #[test]
    fn hooks_config_parses_toml_entries() {
        let text = "[[hooks.entries]]\nevent = \"pre_tool_use\"\nmatcher = \"write*\"\ncommand = \"echo hi\"\ntimeout = 250\n\n[[hooks.entries]]\nevent = \"agent_stop\"\ncommand = \"true\"\n";
        let config: Config = parse(text, std::path::Path::new("config.toml")).unwrap();
        assert_eq!(config.hooks.entries.len(), 2);
        let first = &config.hooks.entries[0];
        assert_eq!(first.event, HookEvent::PreToolUse);
        assert_eq!(first.matcher, "write*");
        assert_eq!(first.command, "echo hi");
        assert_eq!(first.timeout, 250);
        let second = &config.hooks.entries[1];
        assert_eq!(second.event, HookEvent::AgentStop);
        assert_eq!(second.timeout, default_hook_timeout());
    }

    #[test]
    fn permission_decision_event_parses() {
        let text = "[[hooks.entries]]\nevent = \"permission_decision\"\nmatcher = \"write\"\ncommand = \"true\"\n";
        let config: Config = parse(text, std::path::Path::new("config.toml")).unwrap();
        assert_eq!(config.hooks.entries[0].event, HookEvent::PermissionDecision);
        assert_eq!(
            HookEvent::parse("permission_decision"),
            Some(HookEvent::PermissionDecision)
        );
    }

    #[test]
    fn invalid_hook_event_fails_config_parse() {
        let text = "[[hooks.entries]]\nevent = \"nope\"\ncommand = \"true\"\n";
        assert!(parse(text, std::path::Path::new("config.toml")).is_err());
    }
}
