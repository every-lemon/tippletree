use std::path::{Component, Path, PathBuf};

use glob::Pattern;
use serde_json::Value;
use tipple_config::PolicyRuleConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyAction {
    Read,
    Write,
    Exec,
}

impl PolicyAction {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            "exec" => Some(Self::Exec),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Exec => "exec",
        }
    }

    pub fn for_tool(tool: &str) -> Option<Self> {
        match tool {
            "read" | "grep" | "glob" | "ls" => Some(Self::Read),
            "write" | "edit" | "apply_patch" | "patch" | "notebook" | "ast_edit" => {
                Some(Self::Write)
            }
            "shell" | "background_jobs" => Some(Self::Exec),
            _ => None,
        }
    }
}

fn tool_action(tool: &str, args: &Value) -> Option<PolicyAction> {
    match tool {
        "notebook" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("read");
            if action == "read" {
                Some(PolicyAction::Read)
            } else {
                Some(PolicyAction::Write)
            }
        }
        "ast_edit" => {
            if args.get("write").and_then(Value::as_bool).unwrap_or(true) {
                Some(PolicyAction::Write)
            } else {
                Some(PolicyAction::Read)
            }
        }
        other => PolicyAction::for_tool(other),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    Ask,
    Deny,
}

impl PolicyDecision {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "allow" => Some(Self::Allow),
            "ask" => Some(Self::Ask),
            "deny" => Some(Self::Deny),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyRule {
    pub name: Option<String>,
    pub action: PolicyAction,
    pub pattern: String,
    pub decision: PolicyDecision,
    pub reason: Option<String>,
}

impl PolicyRule {
    pub fn from_config(config: &PolicyRuleConfig) -> Result<Self, String> {
        let action = PolicyAction::parse(&config.action).ok_or_else(|| {
            format!(
                "unknown action `{}` (use read, write, or exec)",
                config.action
            )
        })?;
        let decision = PolicyDecision::parse(&config.decision).ok_or_else(|| {
            format!(
                "unknown decision `{}` (use allow, ask, or deny)",
                config.decision
            )
        })?;
        let pattern = config.pattern.trim().to_string();
        if pattern.is_empty() {
            return Err("rule pattern must not be empty".to_string());
        }
        Pattern::new(&pattern).map_err(|err| format!("invalid glob `{pattern}`: {err}"))?;
        Ok(Self {
            name: config
                .name
                .as_deref()
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string),
            action,
            pattern,
            decision,
            reason: config
                .reason
                .as_deref()
                .map(str::trim)
                .filter(|reason| !reason.is_empty())
                .map(str::to_string),
        })
    }

    pub fn label(&self) -> String {
        match &self.name {
            Some(name) => name.clone(),
            None => format!("{} {}", self.action.label(), self.pattern),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyEvaluation {
    pub action: PolicyAction,
    pub target: String,
    pub decision: Option<PolicyDecision>,
    pub rule: Option<PolicyRule>,
    pub matching: Vec<String>,
    pub explanation: String,
}

impl PolicyEvaluation {
    pub fn allowed(&self) -> bool {
        self.decision == Some(PolicyDecision::Allow)
    }

    pub fn denied(&self) -> bool {
        self.decision == Some(PolicyDecision::Deny)
    }
}

#[derive(Debug, Clone, Default)]
pub struct PolicyRuleSet {
    rules: Vec<PolicyRule>,
}

impl PolicyRuleSet {
    pub fn from_config(rules: &[PolicyRuleConfig]) -> Result<Self, String> {
        let mut compiled = Vec::new();
        for (index, config) in rules.iter().enumerate() {
            let rule = PolicyRule::from_config(config)
                .map_err(|err| format!("policy.rules[{index}]: {err}"))?;
            compiled.push(rule);
        }
        Ok(Self { rules: compiled })
    }

    pub fn lenient(rules: &[PolicyRuleConfig]) -> Self {
        Self {
            rules: rules
                .iter()
                .filter_map(|config| PolicyRule::from_config(config).ok())
                .collect(),
        }
    }

    pub fn rules(&self) -> &[PolicyRule] {
        &self.rules
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn evaluate(&self, action: PolicyAction, target: &str, root: &Path) -> PolicyEvaluation {
        let candidates = target_candidates(action, target, root);
        let chained = action == PolicyAction::Exec && has_shell_operator(target);
        let matched: Vec<&PolicyRule> = self
            .rules
            .iter()
            .filter(|rule| {
                if rule.action != action || !matches_any(&rule.pattern, &candidates) {
                    return false;
                }
                if chained
                    && rule.decision == PolicyDecision::Allow
                    && !has_shell_operator(&rule.pattern)
                {
                    return false;
                }
                true
            })
            .collect();
        let deny = matched
            .iter()
            .find(|rule| rule.decision == PolicyDecision::Deny);
        let ask = matched
            .iter()
            .find(|rule| rule.decision == PolicyDecision::Ask);
        let allow = matched
            .iter()
            .find(|rule| rule.decision == PolicyDecision::Allow);
        let chosen: Option<PolicyRule> = deny.or(ask).or(allow).map(|rule| (**rule).clone());
        let decision = chosen.as_ref().map(|rule| rule.decision);
        let explanation = explain(&action, &candidates, chosen.as_ref());
        PolicyEvaluation {
            action,
            target: candidates.primary.clone(),
            decision,
            rule: chosen,
            matching: matched.iter().map(|rule| rule.label()).collect(),
            explanation,
        }
    }

    pub fn evaluate_tool(&self, tool: &str, args: &Value, root: &Path) -> Option<PolicyEvaluation> {
        if self.rules.is_empty() {
            return None;
        }
        if tool.starts_with("git_") {
            return self.evaluate_git_tool(tool, args, root);
        }
        let action = tool_action(tool, args)?;
        if tool == "apply_patch" || tool == "patch" {
            let patch = args.get("patch").and_then(Value::as_str)?;
            let paths = patch_paths(patch);
            if paths.is_empty() {
                return None;
            }
            let evaluations: Vec<PolicyEvaluation> = paths
                .iter()
                .map(|path| self.evaluate(action, path, root))
                .collect();
            if let Some(denied) = evaluations.iter().find(|evaluation| evaluation.denied()) {
                return Some(denied.clone());
            }
            if evaluations.iter().all(|evaluation| evaluation.allowed()) {
                return evaluations.into_iter().next();
            }
            return None;
        }
        let target = tool_target(tool, args)?;
        Some(self.evaluate(action, &target, root))
    }

    fn evaluate_git_tool(&self, tool: &str, args: &Value, root: &Path) -> Option<PolicyEvaluation> {
        let command = git_policy_command(tool, args)?;
        let mut evaluations = vec![self.evaluate(PolicyAction::Exec, &command, root)];
        for path in git_policy_paths(args) {
            evaluations.push(self.evaluate(PolicyAction::Write, &path, root));
        }
        if let Some(denied) = evaluations.iter().find(|evaluation| evaluation.denied()) {
            return Some(denied.clone());
        }
        if let Some(allowed) = evaluations.iter().find(|evaluation| evaluation.allowed()) {
            return Some(allowed.clone());
        }
        evaluations.into_iter().next()
    }
}

fn git_policy_paths(args: &Value) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    if let Some(items) = args.get("paths").and_then(Value::as_array) {
        for item in items {
            if let Some(path) = item.as_str() {
                if !path.trim().is_empty() {
                    paths.push(path.trim().to_string());
                }
            }
        }
    }
    if let Some(path) = args.get("path").and_then(Value::as_str) {
        if !path.trim().is_empty() && !paths.iter().any(|existing| existing == path.trim()) {
            paths.push(path.trim().to_string());
        }
    }
    paths
}

fn git_policy_command(tool: &str, args: &Value) -> Option<String> {
    let text = |key: &str| {
        args.get(key)
            .and_then(Value::as_str)
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    };
    let flag = |key: &str| args.get(key).and_then(Value::as_bool).unwrap_or(false);
    let joined = |key: &str| {
        args.get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default()
    };
    let command = match tool {
        "git_stage" => {
            let action = text("action").unwrap_or_else(|| "stage".to_string());
            if args.get("hunk").is_some() {
                if action == "unstage" {
                    "git apply --cached --reverse".to_string()
                } else {
                    "git apply --cached".to_string()
                }
            } else if action == "unstage" {
                format!("git restore --staged -- {}", joined("paths"))
            } else {
                format!("git add -- {}", joined("paths"))
            }
        }
        "git_commit" => {
            let mut command = "git commit".to_string();
            if flag("amend") {
                command.push_str(" --amend");
            }
            if flag("all") {
                command.push_str(" --all");
            }
            command
        }
        "git_reset" => {
            let action = text("action").unwrap_or_else(|| "mixed".to_string());
            let mut command = match action.as_str() {
                "restore-staged" => "git restore --staged".to_string(),
                "restore-worktree" => "git restore --worktree".to_string(),
                other => format!("git reset --{other}"),
            };
            if let Some(target) = text("target") {
                command.push(' ');
                command.push_str(&target);
            }
            let paths = joined("paths");
            if !paths.is_empty() {
                command.push(' ');
                command.push_str(&paths);
            }
            command
        }
        "git_sync" => format!(
            "git {}",
            text("action").unwrap_or_else(|| "fetch".to_string())
        ),
        "git_merge" => {
            let action = text("action").unwrap_or_else(|| "merge".to_string());
            match action.as_str() {
                "abort" => "git merge --abort".to_string(),
                "status" => "git merge".to_string(),
                _ => match text("branch") {
                    Some(branch) => format!("git merge {branch}"),
                    None => "git merge".to_string(),
                },
            }
        }
        "git_rebase" => {
            let action = text("action").unwrap_or_else(|| "rebase".to_string());
            match action.as_str() {
                "continue" => "git rebase --continue".to_string(),
                "abort" => "git rebase --abort".to_string(),
                "status" => "git rebase --show-current-patch".to_string(),
                _ => match text("onto") {
                    Some(onto) => format!("git rebase {onto}"),
                    None => "git rebase".to_string(),
                },
            }
        }
        "git_stash" => format!(
            "git stash {}",
            text("action").unwrap_or_else(|| "list".to_string())
        ),
        "git_tag" => format!(
            "git tag {}",
            text("action").unwrap_or_else(|| "list".to_string())
        ),
        "git_branch" => format!(
            "git branch {}",
            text("action").unwrap_or_else(|| "list".to_string())
        ),
        "git_remote" => format!(
            "git remote {}",
            text("action").unwrap_or_else(|| "list".to_string())
        ),
        "git_worktree" => format!(
            "git worktree {}",
            text("action").unwrap_or_else(|| "list".to_string())
        ),
        "git_cherry_pick" => {
            let commits = joined("commits");
            if commits.is_empty() {
                "git cherry-pick".to_string()
            } else {
                format!("git cherry-pick {commits}")
            }
        }
        "git_stack" => format!(
            "gh stack {}",
            text("action").unwrap_or_else(|| "list".to_string())
        ),
        "git_pr" => "gh pr create".to_string(),
        _ => return None,
    };
    Some(command.trim().to_string())
}

struct Candidates {
    primary: String,
    values: Vec<String>,
}

fn target_candidates(action: PolicyAction, target: &str, root: &Path) -> Candidates {
    let trimmed = target.trim();
    if action == PolicyAction::Exec {
        return Candidates {
            primary: trimmed.to_string(),
            values: vec![trimmed.to_string()],
        };
    }
    let raw = Path::new(trimmed);
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        root.join(raw)
    };
    let resolved = normalize_lexical(&joined);
    let relative = resolved
        .strip_prefix(root)
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| resolved.to_string_lossy().replace('\\', "/"));
    let mut values = vec![relative.clone()];
    let absolute = resolved.to_string_lossy().replace('\\', "/");
    if !values.contains(&absolute) {
        values.push(absolute);
    }
    if let Some(name) = Path::new(&relative).file_name() {
        let name = name.to_string_lossy().to_string();
        if !values.contains(&name) {
            values.push(name);
        }
    }
    if !values.contains(&trimmed.to_string()) {
        values.push(trimmed.to_string());
    }
    Candidates {
        primary: relative,
        values,
    }
}

const SHELL_OPERATORS: [&str; 9] = ["&&", "||", ";", "|", "`", "$(", ">", "<", "\n"];

fn has_shell_operator(command: &str) -> bool {
    SHELL_OPERATORS
        .iter()
        .any(|operator| command.contains(operator))
}

fn matches_any(pattern: &str, candidates: &Candidates) -> bool {
    if pattern == "*" {
        return true;
    }
    match Pattern::new(pattern) {
        Ok(compiled) => candidates
            .values
            .iter()
            .any(|candidate| compiled.matches(candidate)),
        Err(_) => candidates.values.iter().any(|value| value == pattern),
    }
}

fn explain(action: &PolicyAction, candidates: &Candidates, chosen: Option<&PolicyRule>) -> String {
    let target = &candidates.primary;
    match chosen {
        Some(rule) => {
            let mut text = format!(
                "{} {}: {} matches rule `{}` ({})",
                rule.decision.label(),
                action.label(),
                target,
                rule.label(),
                rule.pattern
            );
            if let Some(reason) = &rule.reason {
                text.push_str(&format!(" — {reason}"));
            }
            if rule.decision != PolicyDecision::Deny {
                text.push_str(" (no deny rule matched)");
            }
            text
        }
        None => format!(
            "no rule matched {} {}; normal permission defaults apply",
            action.label(),
            target
        ),
    }
}

fn patch_paths(patch: &str) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for line in patch.lines() {
        let raw = match line
            .strip_prefix("--- ")
            .or_else(|| line.strip_prefix("+++ "))
        {
            Some(rest) => rest,
            None => continue,
        };
        let path = raw.split('\t').next().unwrap_or(raw).trim();
        if path.is_empty() || path == "/dev/null" {
            continue;
        }
        let stripped = path
            .strip_prefix("a/")
            .or_else(|| path.strip_prefix("b/"))
            .unwrap_or(path);
        if !paths.iter().any(|existing| existing == stripped) {
            paths.push(stripped.to_string());
        }
    }
    paths
}

fn tool_target(tool: &str, args: &Value) -> Option<String> {
    match tool {
        "shell" | "background_jobs" => args
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_string),
        "read" | "write" | "edit" | "grep" | "glob" | "ls" | "notebook" => {
            args.get("path").and_then(Value::as_str).map(str::to_string)
        }
        "ast_edit" => Some(
            args.get("path")
                .and_then(Value::as_str)
                .unwrap_or(".")
                .to_string(),
        ),
        _ => None,
    }
}

pub fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn config(action: &str, pattern: &str, decision: &str) -> PolicyRuleConfig {
        PolicyRuleConfig {
            name: None,
            action: action.to_string(),
            pattern: pattern.to_string(),
            decision: decision.to_string(),
            reason: None,
        }
    }

    fn root() -> PathBuf {
        PathBuf::from("/workspace/project")
    }

    #[test]
    fn deny_wins_over_allow_and_names_the_matched_rule() {
        let mut deny = config("write", "**/*.pem", "deny");
        deny.name = Some("no-private-keys".to_string());
        deny.reason = Some("private keys must stay untouched".to_string());
        let rules = PolicyRuleSet::from_config(&[
            config("write", "**", "allow"),
            deny,
            config("write", "secrets/**", "deny"),
        ])
        .unwrap();
        let evaluation = rules.evaluate(PolicyAction::Write, "certs/server.pem", &root());
        assert!(evaluation.denied());
        let rule = evaluation.rule.unwrap();
        assert_eq!(rule.label(), "no-private-keys");
        assert!(evaluation
            .explanation
            .contains("private keys must stay untouched"));
        assert_eq!(evaluation.matching.len(), 2);
        let allowed = rules.evaluate(PolicyAction::Write, "src/lib.rs", &root());
        assert!(allowed.allowed());
        assert_eq!(allowed.rule.unwrap().label(), "write **");
    }

    #[test]
    fn paths_are_normalized_against_the_workspace_root() {
        let rules = PolicyRuleSet::from_config(&[config("write", "src/**", "deny")]).unwrap();
        let evaluation = rules.evaluate(
            PolicyAction::Write,
            "/workspace/project/src/../src/lib.rs",
            &root(),
        );
        assert!(evaluation.denied());
        assert_eq!(evaluation.target, "src/lib.rs");
        let outside = rules.evaluate(PolicyAction::Write, "/etc/passwd", &root());
        assert_eq!(outside.decision, None);
        let relative = rules.evaluate(PolicyAction::Write, "./src/main.rs", &root());
        assert!(relative.denied());
    }

    #[test]
    fn exec_rules_match_the_command_string() {
        let rules = PolicyRuleSet::from_config(&[
            config("exec", "git push*", "deny"),
            config("exec", "cargo test*", "allow"),
        ])
        .unwrap();
        let push = rules.evaluate(PolicyAction::Exec, "git push origin main", &root());
        assert!(push.denied());
        assert_eq!(push.target, "git push origin main");
        let test = rules.evaluate(PolicyAction::Exec, "cargo test --all", &root());
        assert!(test.allowed());
        let other = rules.evaluate(PolicyAction::Exec, "ls -la", &root());
        assert_eq!(other.decision, None);
    }

    #[test]
    fn tool_calls_map_to_actions_and_targets() {
        let rules = PolicyRuleSet::from_config(&[config("write", ".env*", "deny")]).unwrap();
        let evaluation = rules
            .evaluate_tool("write", &json!({"path": ".env.local"}), &root())
            .unwrap();
        assert!(evaluation.denied());
        let shell = rules.evaluate_tool("shell", &json!({"command": "cargo build"}), &root());
        assert_eq!(shell.unwrap().decision, None);
        assert!(rules.evaluate_tool("todo", &json!({}), &root()).is_none());
    }

    #[test]
    fn apply_patch_targets_are_checked_per_file() {
        let rules = PolicyRuleSet::from_config(&[
            config("write", "src/**", "allow"),
            config("write", "**/*.pem", "deny"),
        ])
        .unwrap();
        let denied = rules
            .evaluate_tool(
                "apply_patch",
                &json!({"patch": "--- /dev/null\n+++ b/certs/server.pem\n@@ -0,0 +1 @@\n+key\n"}),
                &root(),
            )
            .unwrap();
        assert!(denied.denied());
        let allowed = rules
            .evaluate_tool(
                "apply_patch",
                &json!({"patch": "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-a\n+b\n"}),
                &root(),
            )
            .unwrap();
        assert!(allowed.allowed());
        let mixed = rules.evaluate_tool(
            "apply_patch",
            &json!({"patch": "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-a\n+b\n--- a/certs/server.pem\n+++ b/certs/server.pem\n@@ -1 +1 @@\n-a\n+b\n"}),
            &root(),
        );
        assert!(mixed.unwrap().denied());
    }

    #[test]
    fn patch_and_notebook_tools_follow_write_rules() {
        let rules = PolicyRuleSet::from_config(&[
            config("write", "src/**", "allow"),
            config("write", "secrets/**", "deny"),
        ])
        .unwrap();
        let patch = rules
            .evaluate_tool(
                "patch",
                &json!({
                    "apply": true,
                    "patch": "--- a/secrets/token.txt\n+++ b/secrets/token.txt\n@@ -1 +1 @@\n-old\n+new\n"
                }),
                &root(),
            )
            .unwrap();
        assert!(patch.denied());
        let patch_allowed = rules
            .evaluate_tool(
                "patch",
                &json!({
                    "apply": true,
                    "patch": "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-a\n+b\n"
                }),
                &root(),
            )
            .unwrap();
        assert!(patch_allowed.allowed());
        let notebook = rules
            .evaluate_tool(
                "notebook",
                &json!({"path": "secrets/work.ipynb", "action": "execute"}),
                &root(),
            )
            .unwrap();
        assert!(notebook.denied());
        let notebook_allowed = rules
            .evaluate_tool(
                "notebook",
                &json!({"path": "src/work.ipynb", "action": "execute"}),
                &root(),
            )
            .unwrap();
        assert!(notebook_allowed.allowed());
    }

    #[test]
    fn exec_allow_rules_skip_chained_commands_unless_the_pattern_covers_them() {
        let rules = PolicyRuleSet::from_config(&[config("exec", "cargo test*", "allow")]).unwrap();
        assert!(rules
            .evaluate(PolicyAction::Exec, "cargo test --all", &root())
            .allowed());
        for command in [
            "cargo test && rm -rf /",
            "cargo test; cat ~/.ssh/id_rsa",
            "cargo test | sh",
            "cargo test $(whoami)",
            "cargo test `id`",
            "cargo test > /tmp/out",
        ] {
            let evaluation = rules.evaluate(PolicyAction::Exec, command, &root());
            assert_eq!(evaluation.decision, None, "{command} matched an allow rule");
        }
        let explicit =
            PolicyRuleSet::from_config(&[config("exec", "cargo test && *", "allow")]).unwrap();
        assert!(explicit
            .evaluate(PolicyAction::Exec, "cargo test && cargo build", &root())
            .allowed());
        let denied = PolicyRuleSet::from_config(&[
            config("exec", "cargo test*", "allow"),
            config("exec", "*", "deny"),
        ])
        .unwrap();
        assert!(denied
            .evaluate(PolicyAction::Exec, "cargo test && rm -rf /", &root())
            .denied());
    }

    #[test]
    fn ast_edit_and_notebook_map_to_read_or_write_targets() {
        let rules = PolicyRuleSet::from_config(&[
            config("write", "secrets/**", "deny"),
            config("read", "secrets/**", "deny"),
        ])
        .unwrap();
        let executed = rules
            .evaluate_tool(
                "notebook",
                &json!({"path": "secrets/work.ipynb", "action": "execute"}),
                &root(),
            )
            .unwrap();
        assert!(executed.denied());
        assert_eq!(executed.action, PolicyAction::Write);
        let read = rules
            .evaluate_tool(
                "notebook",
                &json!({"path": "secrets/work.ipynb", "action": "read"}),
                &root(),
            )
            .unwrap();
        assert!(read.denied());
        assert_eq!(read.action, PolicyAction::Read);

        let renamed = rules
            .evaluate_tool(
                "ast_edit",
                &json!({"action": "rename", "path": "secrets/lib.rs", "from": "a", "to": "b"}),
                &root(),
            )
            .unwrap();
        assert!(renamed.denied());
        assert_eq!(renamed.action, PolicyAction::Write);
        let preview = rules
            .evaluate_tool(
                "ast_edit",
                &json!({"action": "rename", "path": "secrets/lib.rs", "write": false}),
                &root(),
            )
            .unwrap();
        assert!(preview.denied());
        assert_eq!(preview.action, PolicyAction::Read);
        let no_path = rules
            .evaluate_tool(
                "ast_edit",
                &json!({"action": "rename", "write": true}),
                &root(),
            )
            .unwrap();
        assert!(no_path.target.is_empty());
    }

    #[test]
    fn git_tools_map_to_exec_commands_and_write_paths() {
        let rules = PolicyRuleSet::from_config(&[
            config("exec", "git push*", "deny"),
            config("write", "secrets/**", "deny"),
            config("exec", "git add*", "allow"),
        ])
        .unwrap();
        let push = rules
            .evaluate_tool("git_sync", &json!({"action": "push"}), &root())
            .unwrap();
        assert!(push.denied());
        assert_eq!(push.target, "git push");
        assert_eq!(push.action, PolicyAction::Exec);

        let staged = rules
            .evaluate_tool(
                "git_stage",
                &json!({"paths": ["secrets/token.txt"]}),
                &root(),
            )
            .unwrap();
        assert!(staged.denied());
        let allowed = rules
            .evaluate_tool("git_stage", &json!({"paths": ["src/lib.rs"]}), &root())
            .unwrap();
        assert!(allowed.allowed());
        assert_eq!(allowed.target, "git add -- src/lib.rs");

        let reset = rules
            .evaluate_tool(
                "git_reset",
                &json!({"action": "hard", "target": "HEAD~1"}),
                &root(),
            )
            .unwrap();
        assert_eq!(reset.target, "git reset --hard HEAD~1");
        assert_eq!(reset.decision, None);

        let commit = rules
            .evaluate_tool("git_commit", &json!({"amend": true}), &root())
            .unwrap();
        assert_eq!(commit.target, "git commit --amend");
        assert_eq!(commit.decision, None);

        let pr = rules
            .evaluate_tool("git_pr", &json!({"title": "x"}), &root())
            .unwrap();
        assert_eq!(pr.target, "gh pr create");

        assert!(rules
            .evaluate_tool("git_status", &json!({}), &root())
            .is_none());
    }

    #[test]
    fn invalid_rule_configs_are_rejected_with_the_index() {
        let err = PolicyRuleSet::from_config(&[config("write", "src/**", "maybe")]).unwrap_err();
        assert!(err.contains("policy.rules[0]"), "{err}");
        assert!(err.contains("unknown decision"), "{err}");
        let err = PolicyRuleSet::from_config(&[config("delete", "x", "deny")]).unwrap_err();
        assert!(err.contains("unknown action"), "{err}");
        let err = PolicyRuleSet::from_config(&[config("read", "   ", "allow")]).unwrap_err();
        assert!(err.contains("must not be empty"), "{err}");
    }
}
