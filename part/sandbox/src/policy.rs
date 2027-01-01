use std::collections::BTreeMap;

use glob::Pattern;
use tipple_config::Permission;

use crate::types::Decision;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Read,
    Write,
    Exec,
}

impl ActionKind {
    pub const ALL: [ActionKind; 3] = [Self::Read, Self::Write, Self::Exec];

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            "exec" => Some(Self::Exec),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Exec => "exec",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyRule {
    pub action: ActionKind,
    pub pattern: String,
    pub decision: Decision,
}

impl PolicyRule {
    pub fn new(action: ActionKind, pattern: impl Into<String>, permission: Permission) -> Self {
        Self {
            action,
            pattern: pattern.into(),
            decision: Decision::from_permission(permission),
        }
    }

    pub fn label(&self) -> String {
        format!(
            "{} \"{}\" -> {}",
            self.action.label(),
            self.pattern,
            decision_label(self.decision)
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionPolicy {
    rules: Vec<PolicyRule>,
}

impl PermissionPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_rules(rules: Vec<PolicyRule>) -> Self {
        Self { rules }
    }

    pub fn from_config(rules: &BTreeMap<String, BTreeMap<String, Permission>>) -> Self {
        let mut parsed = Vec::new();
        for action in ActionKind::ALL {
            let Some(patterns) = rules.get(action.label()) else {
                continue;
            };
            for (pattern, permission) in patterns {
                parsed.push(PolicyRule::new(action, pattern.clone(), *permission));
            }
        }
        Self { rules: parsed }
    }

    pub fn rules(&self) -> &[PolicyRule] {
        &self.rules
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn evaluate(&self, action: ActionKind, candidates: &[String]) -> PolicyEvaluation {
        let mut matched: Vec<(usize, PolicyRule)> = Vec::new();
        for (index, rule) in self.rules.iter().enumerate() {
            if rule.action != action {
                continue;
            }
            if candidates
                .iter()
                .any(|candidate| pattern_matches(&rule.pattern, candidate))
            {
                matched.push((index, rule.clone()));
            }
        }
        if matched.is_empty() {
            return PolicyEvaluation {
                action,
                candidates: candidates.to_vec(),
                decision: None,
                matched: Vec::new(),
                reason: format!("no {} policy rule matched", action.label()),
            };
        }
        matched.sort_by(|(left_index, left), (right_index, right)| {
            priority(right.decision)
                .cmp(&priority(left.decision))
                .then_with(|| specificity(&right.pattern).cmp(&specificity(&left.pattern)))
                .then_with(|| left_index.cmp(right_index))
        });
        let primary = matched[0].1.clone();
        let decision = primary.decision;
        let overridden = matched
            .iter()
            .skip(1)
            .filter(|(_, rule)| rule.decision != decision)
            .count();
        let reason = match decision {
            Decision::Deny if overridden > 0 => format!(
                "blocked by policy rule {}; deny wins over {} other matching rule(s)",
                primary.label(),
                overridden
            ),
            Decision::Deny => format!("blocked by policy rule {}", primary.label()),
            Decision::Ask => format!("requires confirmation by policy rule {}", primary.label()),
            Decision::Allow => format!("allowed by policy rule {}", primary.label()),
        };
        PolicyEvaluation {
            action,
            candidates: candidates.to_vec(),
            decision: Some(decision),
            matched: matched.into_iter().map(|(_, rule)| rule).collect(),
            reason,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyEvaluation {
    pub action: ActionKind,
    pub candidates: Vec<String>,
    pub decision: Option<Decision>,
    pub matched: Vec<PolicyRule>,
    pub reason: String,
}

impl PolicyEvaluation {
    pub fn primary(&self) -> Option<&PolicyRule> {
        self.matched.first()
    }

    pub fn is_denied(&self) -> bool {
        self.decision == Some(Decision::Deny)
    }
}

pub fn action_for_tool(tool: &str) -> Option<ActionKind> {
    match tool {
        "read" | "read_image" | "glob" | "grep" => Some(ActionKind::Read),
        "write" | "edit" | "apply_patch" => Some(ActionKind::Write),
        "shell" => Some(ActionKind::Exec),
        _ => None,
    }
}

pub fn decision_label(decision: Decision) -> &'static str {
    match decision {
        Decision::Allow => "allow",
        Decision::Ask => "ask",
        Decision::Deny => "deny",
    }
}

fn priority(decision: Decision) -> u8 {
    match decision {
        Decision::Deny => 2,
        Decision::Ask => 1,
        Decision::Allow => 0,
    }
}

fn specificity(pattern: &str) -> usize {
    pattern
        .chars()
        .filter(|character| !matches!(character, '*' | '?' | '[' | ']'))
        .count()
}

fn pattern_matches(pattern: &str, candidate: &str) -> bool {
    if pattern == "*" {
        return true;
    }
    let Ok(compiled) = Pattern::new(pattern) else {
        return pattern == candidate;
    };
    if compiled.matches(candidate) {
        return true;
    }
    match pattern.strip_prefix("**/") {
        Some(rest) if !rest.is_empty() => Pattern::new(rest)
            .map(|nested| nested.matches(candidate))
            .unwrap_or(false),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(action: ActionKind, pattern: &str, permission: Permission) -> PolicyRule {
        PolicyRule::new(action, pattern, permission)
    }

    fn candidates(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn parses_configured_rules_for_each_action() {
        let mut config = BTreeMap::new();
        config.insert(
            "read".to_string(),
            BTreeMap::from([("**/.env*".to_string(), Permission::Deny)]),
        );
        config.insert(
            "write".to_string(),
            BTreeMap::from([("src/**".to_string(), Permission::Allow)]),
        );
        config.insert(
            "exec".to_string(),
            BTreeMap::from([("git push *".to_string(), Permission::Deny)]),
        );
        config.insert(
            "network".to_string(),
            BTreeMap::from([("example.com".to_string(), Permission::Deny)]),
        );
        let policy = PermissionPolicy::from_config(&config);
        assert_eq!(policy.rules().len(), 3);
        assert!(policy
            .rules()
            .iter()
            .all(|rule| rule.action != ActionKind::Read || rule.pattern == "**/.env*"));
        assert!(policy.rules().iter().any(|rule| {
            rule.action == ActionKind::Write
                && rule.pattern == "src/**"
                && rule.decision == Decision::Allow
        }));
        assert!(PermissionPolicy::new().is_empty());
        assert_eq!(ActionKind::parse(" READ "), Some(ActionKind::Read));
        assert_eq!(ActionKind::parse("write"), Some(ActionKind::Write));
        assert_eq!(ActionKind::parse("exec"), Some(ActionKind::Exec));
        assert_eq!(ActionKind::parse("delete"), None);
    }

    #[test]
    fn deny_wins_over_more_specific_allow_rule() {
        let policy = PermissionPolicy::from_rules(vec![
            rule(ActionKind::Write, "src/secrets.txt", Permission::Allow),
            rule(ActionKind::Write, "src/**", Permission::Deny),
            rule(ActionKind::Write, "src/**", Permission::Allow),
        ]);
        let evaluation = policy.evaluate(ActionKind::Write, &candidates(&["src/secrets.txt"]));
        assert_eq!(evaluation.decision, Some(Decision::Deny));
        assert!(evaluation.is_denied());
        assert_eq!(evaluation.matched.len(), 3);
        let primary = evaluation.primary().unwrap();
        assert_eq!(primary.pattern, "src/**");
        assert_eq!(primary.decision, Decision::Deny);
        assert!(evaluation.reason.contains("deny wins"));
        assert!(evaluation.primary().unwrap().label().contains("write"));
    }

    #[test]
    fn ask_sits_between_allow_and_deny() {
        let policy = PermissionPolicy::from_rules(vec![
            rule(ActionKind::Exec, "cargo *", Permission::Allow),
            rule(ActionKind::Exec, "cargo publish *", Permission::Ask),
        ]);
        let ask = policy.evaluate(ActionKind::Exec, &candidates(&["cargo publish crate"]));
        assert_eq!(ask.decision, Some(Decision::Ask));
        assert_eq!(ask.primary().unwrap().pattern, "cargo publish *");
        assert!(ask.reason.contains("confirmation"));
        let with_deny = PermissionPolicy::from_rules(vec![
            rule(ActionKind::Exec, "cargo publish *", Permission::Ask),
            rule(ActionKind::Exec, "cargo *", Permission::Deny),
        ]);
        let denied = with_deny.evaluate(ActionKind::Exec, &candidates(&["cargo publish crate"]));
        assert_eq!(denied.decision, Some(Decision::Deny));
    }

    #[test]
    fn same_decision_prefers_the_most_specific_pattern() {
        let policy = PermissionPolicy::from_rules(vec![
            rule(ActionKind::Read, "**/*.md", Permission::Allow),
            rule(ActionKind::Read, "docs/*.md", Permission::Deny),
        ]);
        let evaluation = policy.evaluate(ActionKind::Read, &candidates(&["docs/guide.md"]));
        assert_eq!(evaluation.decision, Some(Decision::Deny));
        assert_eq!(evaluation.primary().unwrap().pattern, "docs/*.md");
        let allowed = policy.evaluate(ActionKind::Read, &candidates(&["readme.md"]));
        assert_eq!(allowed.decision, Some(Decision::Allow));
        assert_eq!(allowed.primary().unwrap().pattern, "**/*.md");
    }

    #[test]
    fn path_rules_match_root_and_nested_dotenv_files() {
        let policy = PermissionPolicy::from_rules(vec![rule(
            ActionKind::Read,
            "**/.env*",
            Permission::Deny,
        )]);
        for candidate in [
            ".env",
            ".env.local",
            "config/.env",
            "apps/api/.env.production",
        ] {
            let evaluation = policy.evaluate(ActionKind::Read, &candidates(&[candidate]));
            assert_eq!(evaluation.decision, Some(Decision::Deny), "{candidate}");
        }
        let allowed = policy.evaluate(ActionKind::Read, &candidates(&["src/env.rs"]));
        assert_eq!(allowed.decision, None);
        assert!(allowed.matched.is_empty());
        assert!(allowed.reason.contains("no read policy rule"));
    }

    #[test]
    fn command_rules_match_shell_strings_and_actions_are_isolated() {
        let policy = PermissionPolicy::from_rules(vec![
            rule(ActionKind::Exec, "git push *", Permission::Deny),
            rule(ActionKind::Exec, "cargo test*", Permission::Allow),
        ]);
        let denied = policy.evaluate(ActionKind::Exec, &candidates(&["git push origin main"]));
        assert_eq!(denied.decision, Some(Decision::Deny));
        let allowed = policy.evaluate(ActionKind::Exec, &candidates(&["cargo test --workspace"]));
        assert_eq!(allowed.decision, Some(Decision::Allow));
        assert!(allowed.reason.contains("allowed by policy rule"));
        let wrong_action =
            policy.evaluate(ActionKind::Read, &candidates(&["git push origin main"]));
        assert_eq!(wrong_action.decision, None);
        let unmatched = policy.evaluate(ActionKind::Exec, &candidates(&["ls -la"]));
        assert_eq!(unmatched.decision, None);
    }

    #[test]
    fn tools_map_to_policy_actions() {
        assert_eq!(action_for_tool("read"), Some(ActionKind::Read));
        assert_eq!(action_for_tool("read_image"), Some(ActionKind::Read));
        assert_eq!(action_for_tool("glob"), Some(ActionKind::Read));
        assert_eq!(action_for_tool("grep"), Some(ActionKind::Read));
        assert_eq!(action_for_tool("write"), Some(ActionKind::Write));
        assert_eq!(action_for_tool("edit"), Some(ActionKind::Write));
        assert_eq!(action_for_tool("apply_patch"), Some(ActionKind::Write));
        assert_eq!(action_for_tool("shell"), Some(ActionKind::Exec));
        assert_eq!(action_for_tool("web_fetch"), None);
    }

    #[test]
    fn wildcard_and_invalid_patterns_behave_predictably() {
        let policy = PermissionPolicy::from_rules(vec![
            rule(ActionKind::Exec, "*", Permission::Deny),
            rule(ActionKind::Read, "[unclosed", Permission::Deny),
        ]);
        assert_eq!(
            policy
                .evaluate(ActionKind::Exec, &candidates(&["anything"]))
                .decision,
            Some(Decision::Deny)
        );
        assert_eq!(
            policy
                .evaluate(ActionKind::Read, &candidates(&["[unclosed"]))
                .decision,
            Some(Decision::Deny)
        );
        assert_eq!(
            policy
                .evaluate(ActionKind::Read, &candidates(&["other"]))
                .decision,
            None
        );
    }
}
