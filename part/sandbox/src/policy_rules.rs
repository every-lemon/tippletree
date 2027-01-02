use std::path::{Component, Path, PathBuf};

use glob::Pattern;
use serde_json::Value;
use tipple_config::PolicyRuleConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyAction {
    Read,
    Write,
    Exec,
    Net,
}

impl PolicyAction {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read" => Some(Self::Read),
            "write" => Some(Self::Write),
            "exec" => Some(Self::Exec),
            "net" | "network" => Some(Self::Net),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Exec => "exec",
            Self::Net => "net",
        }
    }

    pub fn for_tool(tool: &str) -> Option<Self> {
        match tool {
            "read" | "grep" | "glob" | "ls" => Some(Self::Read),
            "write" | "edit" | "apply_patch" | "patch" | "notebook" | "ast_edit" => {
                Some(Self::Write)
            }
            "shell" | "background_jobs" | "lint" | "coverage" | "dependency_audit" | "test_run"
            | "fix_build" => Some(Self::Exec),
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
        "http_request" | "web_fetch" => Some(PolicyAction::Net),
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
                "unknown action `{}` (use read, write, exec, or net)",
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
        self.evaluate_with_home(action, target, root, default_home().as_deref())
    }

    pub fn evaluate_with_home(
        &self,
        action: PolicyAction,
        target: &str,
        root: &Path,
        home: Option<&Path>,
    ) -> PolicyEvaluation {
        if action == PolicyAction::Exec {
            if let Some(denied) = self.exec_path_denial(target, root, home) {
                return denied;
            }
        }
        let mut evaluation = self.evaluate_rules(action, target, root);
        if action == PolicyAction::Exec && evaluation.allowed() {
            if let Some(reason) = self.exec_path_risks(target, root, home) {
                evaluation.decision = Some(PolicyDecision::Ask);
                evaluation.rule = None;
                evaluation.explanation = format!("ask exec `{}`: {reason}", evaluation.target);
            }
        }
        evaluation
    }

    fn exec_path_denial(
        &self,
        command: &str,
        root: &Path,
        home: Option<&Path>,
    ) -> Option<PolicyEvaluation> {
        for raw in command_paths(command) {
            let Some(expanded) = expand_path_token(&raw, home) else {
                continue;
            };
            for action in [PolicyAction::Read, PolicyAction::Write] {
                let resolution = self.evaluate_rules(action, &expanded.to_string_lossy(), root);
                if !resolution.denied() {
                    continue;
                }
                let rule = resolution.rule.clone();
                let rule_label = rule.as_ref().map(|rule| rule.label()).unwrap_or_default();
                let rule_pattern = rule
                    .as_ref()
                    .map(|rule| rule.pattern.clone())
                    .unwrap_or_default();
                let path_action = action.label();
                let explanation = format!(
                    "deny exec `{}`: path `{raw}` is denied by {path_action} rule `{rule_label}` ({rule_pattern})",
                    command.trim()
                );
                return Some(PolicyEvaluation {
                    action: PolicyAction::Exec,
                    target: command.trim().to_string(),
                    decision: Some(PolicyDecision::Deny),
                    rule,
                    matching: resolution.matching,
                    explanation,
                });
            }
        }
        None
    }

    fn exec_path_risks(&self, command: &str, root: &Path, home: Option<&Path>) -> Option<String> {
        for raw in command_paths(command) {
            let Some(expanded) = expand_path_token(&raw, home) else {
                return Some(format!(
                    "path `{raw}` uses an unresolved variable expansion"
                ));
            };
            let resolved = if expanded.is_absolute() {
                normalize_lexical(&expanded)
            } else {
                normalize_lexical(&root.join(&expanded))
            };
            let read = self.evaluate_rules(PolicyAction::Read, &resolved.to_string_lossy(), root);
            let write = self.evaluate_rules(PolicyAction::Write, &resolved.to_string_lossy(), root);
            if read.denied() || write.denied() {
                continue;
            }
            if resolved.starts_with(root) {
                continue;
            }
            if read.allowed() || write.allowed() {
                continue;
            }
            return Some(format!(
                "path `{raw}` resolves outside the workspace without a path allow rule"
            ));
        }
        None
    }

    fn evaluate_rules(&self, action: PolicyAction, target: &str, root: &Path) -> PolicyEvaluation {
        let candidates = target_candidates(action, target, root);
        let chained = action == PolicyAction::Exec && has_shell_operator(target);
        let matched: Vec<&PolicyRule> = self
            .rules
            .iter()
            .filter(|rule| {
                if rule.action != action || !matches_any(&rule.pattern, &candidates, action) {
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
        self.evaluate_tool_with_home(tool, args, root, default_home().as_deref())
    }

    pub fn evaluate_tool_with_home(
        &self,
        tool: &str,
        args: &Value,
        root: &Path,
        home: Option<&Path>,
    ) -> Option<PolicyEvaluation> {
        if self.rules.is_empty() {
            return None;
        }
        if let Some(evaluations) = self.evaluate_git_tool(tool, args, root) {
            if let Some(denied) = evaluations.iter().find(|evaluation| evaluation.denied()) {
                return Some(denied.clone());
            }
            if let Some(ask) = evaluations
                .iter()
                .find(|evaluation| evaluation.decision == Some(PolicyDecision::Ask))
            {
                return Some(ask.clone());
            }
            if evaluations.iter().all(|evaluation| evaluation.allowed()) {
                return evaluations.into_iter().next();
            }
            return None;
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
            if let Some(ask) = evaluations
                .iter()
                .find(|evaluation| evaluation.decision == Some(PolicyDecision::Ask))
            {
                return Some(ask.clone());
            }
            if evaluations.iter().all(|evaluation| evaluation.allowed()) {
                return evaluations.into_iter().next();
            }
            return None;
        }
        let target = tool_target(tool, args)?;
        Some(self.evaluate_with_home(action, &target, root, home))
    }

    fn evaluate_git_tool(
        &self,
        tool: &str,
        args: &Value,
        root: &Path,
    ) -> Option<Vec<PolicyEvaluation>> {
        if !tool.starts_with("git_") {
            return None;
        }
        if matches!(tool, "git_status" | "git_diff" | "git_log" | "git_blame") {
            return Some(vec![self.evaluate(PolicyAction::Read, ".", root)]);
        }
        let mut evaluations = Vec::new();
        for command in git_exec_targets(tool, args) {
            evaluations.push(self.evaluate(PolicyAction::Exec, &command, root));
        }
        for path in git_write_paths(tool, args) {
            evaluations.push(self.evaluate(PolicyAction::Write, &path, root));
        }
        if evaluations.is_empty() {
            return None;
        }
        Some(evaluations)
    }
}

fn string_arg<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn git_exec_targets(tool: &str, args: &Value) -> Vec<String> {
    let action = string_arg(args, "action").unwrap_or("");
    let command = match tool {
        "git_sync" => match action {
            "fetch" => "git fetch",
            "pull" => "git pull",
            "push" => "git push",
            _ => return Vec::new(),
        },
        "git_merge" => match action {
            "abort" => "git merge --abort",
            "status" => "git merge --status",
            _ => "git merge",
        },
        "git_rebase" => match action {
            "continue" => "git rebase --continue",
            "abort" => "git rebase --abort",
            "status" => "git rebase --status",
            _ => "git rebase",
        },
        "git_stage" => match action {
            "unstage" => "git restore --staged",
            _ => "git add",
        },
        "git_commit" => {
            if args.get("amend").and_then(Value::as_bool).unwrap_or(false) {
                "git commit --amend"
            } else {
                "git commit"
            }
        }
        "git_reset" => match action {
            "restore-staged" => "git restore --staged",
            "restore-worktree" => "git restore",
            _ => "git reset",
        },
        "git_stash" => match action {
            "list" => "git stash list",
            "pop" => "git stash pop",
            "apply" => "git stash apply",
            "drop" => "git stash drop",
            "clear" => "git stash clear",
            _ => "git stash push",
        },
        "git_tag" => match action {
            "list" => "git tag",
            "delete" => "git tag -d",
            _ => "git tag",
        },
        "git_branch" => match action {
            "switch" => "git checkout",
            "delete" => "git branch -d",
            "rename" => "git branch -m",
            _ => "git branch",
        },
        "git_remote" => match action {
            "add" => "git remote add",
            "remove" => "git remote remove",
            "rename" => "git remote rename",
            _ => "git remote",
        },
        "git_worktree" => match action {
            "add" => "git worktree add",
            "remove" => "git worktree remove",
            _ => "git worktree list",
        },
        "git_pr" => "gh pr create",
        "git_cherry_pick" => "git cherry-pick",
        "git_stack" => "git stack",
        _ => return Vec::new(),
    };
    vec![command.to_string()]
}

fn git_write_paths(tool: &str, args: &Value) -> Vec<String> {
    if !matches!(tool, "git_stage" | "git_reset") {
        return Vec::new();
    }
    args.get("paths")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn default_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn command_paths(command: &str) -> Vec<String> {
    let mut paths: Vec<String> = Vec::new();
    for raw in command.split_whitespace() {
        let token = raw.trim_matches(|character: char| {
            matches!(
                character,
                '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}'
            )
        });
        let token = token.trim_start_matches(['>', '<']);
        if token.is_empty() {
            continue;
        }
        let mut variants = vec![token.to_string()];
        if let Some((_, value)) = token.split_once('=') {
            variants.push(value.to_string());
        }
        for candidate in variants {
            if candidate.is_empty()
                || candidate.starts_with('-')
                || candidate.contains("://")
                || !(candidate.starts_with('~')
                    || candidate.starts_with('$')
                    || candidate.contains('/'))
            {
                continue;
            }
            if !paths.contains(&candidate) {
                paths.push(candidate);
            }
        }
    }
    paths
}

fn expand_path_token(raw: &str, home: Option<&Path>) -> Option<PathBuf> {
    let mut value = raw.trim().to_string();
    if value.is_empty() || value.contains('`') || value.contains("$(") {
        return None;
    }
    if value == "~" || value.starts_with("~/") {
        let home = home?;
        let rest = &value[1..];
        let rest = rest.strip_prefix('/').unwrap_or(rest);
        value = if rest.is_empty() {
            home.to_string_lossy().to_string()
        } else {
            home.join(rest).to_string_lossy().to_string()
        };
    }
    if value.contains("$HOME") || value.contains("${HOME}") {
        let home = home?;
        let home = home.to_string_lossy().to_string();
        value = value.replace("${HOME}", &home).replace("$HOME", &home);
    }
    if value.contains('$') {
        return None;
    }
    Some(PathBuf::from(value))
}

struct Candidates {
    primary: String,
    values: Vec<String>,
}

fn strip_leading_env_assignments(command: &str) -> String {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    let mut index = 0;
    while index < tokens.len() {
        let Some((name, _)) = tokens[index].split_once('=') else {
            break;
        };
        let valid = !name.is_empty()
            && name
                .chars()
                .next()
                .map(|ch| ch.is_ascii_alphabetic() || ch == '_')
                .unwrap_or(false)
            && name
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        if !valid {
            break;
        }
        index += 1;
    }
    tokens[index..].join(" ")
}

fn target_candidates(action: PolicyAction, target: &str, root: &Path) -> Candidates {
    let trimmed = target.trim();
    if action == PolicyAction::Net {
        let host = host_from_url(trimmed).unwrap_or_else(|| trimmed.to_ascii_lowercase());
        return Candidates {
            primary: host.clone(),
            values: vec![host],
        };
    }
    if action == PolicyAction::Exec {
        let mut values = vec![trimmed.to_string()];
        let stripped = strip_leading_env_assignments(trimmed);
        if !stripped.is_empty() && stripped != trimmed {
            values.push(stripped);
        }
        return Candidates {
            primary: trimmed.to_string(),
            values,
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
    if let Some(canonical) = resolve_symlinks(&joined) {
        let canonical_root =
            std::fs::canonicalize(root).unwrap_or_else(|_| normalize_lexical(root));
        let canonical_relative = canonical
            .strip_prefix(&canonical_root)
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| canonical.to_string_lossy().replace('\\', "/"));
        if !canonical_relative.is_empty() && !values.contains(&canonical_relative) {
            values.push(canonical_relative);
        }
        let canonical_absolute = canonical.to_string_lossy().replace('\\', "/");
        if !values.contains(&canonical_absolute) {
            values.push(canonical_absolute);
        }
    }
    Candidates {
        primary: relative,
        values,
    }
}

fn resolve_symlinks(path: &Path) -> Option<PathBuf> {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return Some(canonical);
    }
    let mut suffix: Vec<std::ffi::OsString> = Vec::new();
    let mut current = path;
    while let Some(parent) = current.parent() {
        if let Some(name) = current.file_name() {
            suffix.push(name.to_os_string());
        }
        if let Ok(canonical) = std::fs::canonicalize(parent) {
            let mut base = canonical;
            for part in suffix.iter().rev() {
                base.push(part);
            }
            return Some(normalize_lexical(&base));
        }
        current = parent;
    }
    None
}

const SHELL_OPERATORS: [&str; 12] = [
    "&&", "||", ";", "|", "`", "$(", ">", "<", "\n", "&", "(", ")",
];

fn has_shell_operator(command: &str) -> bool {
    SHELL_OPERATORS
        .iter()
        .any(|operator| command.contains(operator))
}

fn matches_any(pattern: &str, candidates: &Candidates, action: PolicyAction) -> bool {
    if pattern == "*" {
        return true;
    }
    let net = action == PolicyAction::Net;
    let compiled = if net {
        Pattern::new(&pattern.to_ascii_lowercase())
    } else {
        Pattern::new(pattern)
    };
    match compiled {
        Ok(compiled) => {
            let options = glob::MatchOptions {
                case_sensitive: !net,
                require_literal_separator: false,
                require_literal_leading_dot: false,
            };
            candidates
                .values
                .iter()
                .any(|candidate| compiled.matches_with(candidate, options))
        }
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

pub fn host_from_url(value: &str) -> Option<String> {
    let trimmed = value.trim();
    let rest = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host);
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

fn tool_target(tool: &str, args: &Value) -> Option<String> {
    match tool {
        "shell" | "background_jobs" | "lint" | "coverage" | "dependency_audit" | "test_run"
        | "fix_build" => args
            .get("command")
            .and_then(Value::as_str)
            .map(str::to_string),
        "read" | "write" | "edit" | "grep" | "glob" | "ls" | "notebook" => {
            args.get("path").and_then(Value::as_str).map(str::to_string)
        }
        "http_request" | "web_fetch" => args
            .get("url")
            .and_then(Value::as_str)
            .and_then(host_from_url),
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
    fn git_tools_are_checked_against_exec_and_write_rules() {
        let rules = PolicyRuleSet::from_config(&[
            config("exec", "git push*", "deny"),
            config("exec", "git commit*", "allow"),
            config("write", "secrets/**", "deny"),
            config("read", "*", "allow"),
        ])
        .unwrap();
        let push = rules
            .evaluate_tool("git_sync", &json!({"action": "push"}), &root())
            .unwrap();
        assert!(push.denied(), "{}", push.explanation);
        assert_eq!(push.action, PolicyAction::Exec);
        let fetch = rules.evaluate_tool("git_sync", &json!({"action": "fetch"}), &root());
        assert!(fetch.map(|evaluation| !evaluation.denied()).unwrap_or(true));

        let staged = rules
            .evaluate_tool(
                "git_stage",
                &json!({"action": "stage", "paths": ["secrets/token.txt", "src/lib.rs"]}),
                &root(),
            )
            .unwrap();
        assert!(staged.denied(), "{}", staged.explanation);
        assert_eq!(staged.action, PolicyAction::Write);

        let commit = rules
            .evaluate_tool("git_commit", &json!({"message": "x"}), &root())
            .unwrap();
        assert!(commit.allowed());
        assert_eq!(commit.action, PolicyAction::Exec);

        let status = rules
            .evaluate_tool("git_status", &json!({}), &root())
            .unwrap();
        assert!(status.allowed());
        assert_eq!(status.action, PolicyAction::Read);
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
    fn apply_patch_mixed_ask_and_allow_requires_confirmation() {
        let rules = PolicyRuleSet::from_config(&[
            config("write", "src/**", "allow"),
            config("write", "certs/**", "ask"),
        ])
        .unwrap();
        let evaluated = rules
            .evaluate_tool(
                "apply_patch",
                &json!({"patch": "--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1 +1 @@\n-a\n+b\n--- a/certs/server.pem\n+++ b/certs/server.pem\n@@ -1 +1 @@\n-a\n+b\n"}),
                &root(),
            )
            .unwrap();
        assert_eq!(evaluated.decision, Some(PolicyDecision::Ask));
        assert_eq!(evaluated.rule.unwrap().pattern, "certs/**");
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
            "cargo test & rm -rf /",
            "cargo test (rm -rf /)",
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
    fn exec_rules_match_past_leading_env_assignments() {
        let rules = PolicyRuleSet::from_config(&[config("exec", "cargo test*", "allow")]).unwrap();
        assert!(rules
            .evaluate(PolicyAction::Exec, "FOO=1 cargo test --all", &root())
            .allowed());
        assert_eq!(
            rules
                .evaluate(PolicyAction::Exec, "FOO=1 rm -rf /", &root())
                .decision,
            None
        );
        assert_eq!(
            rules
                .evaluate(PolicyAction::Exec, "FOO=1 cargo test && rm -rf /", &root())
                .decision,
            None
        );
        let deny = PolicyRuleSet::from_config(&[config("exec", "rm -rf *", "deny")]).unwrap();
        assert!(deny
            .evaluate(PolicyAction::Exec, "FOO=1 rm -rf /", &root())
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

    #[cfg(unix)]
    #[test]
    fn symlinked_targets_are_matched_by_their_real_path() {
        use std::os::unix::fs::symlink;
        let base = std::env::temp_dir().join(format!(
            "tipple-policy-symlink-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(base.join("secrets")).unwrap();
        std::fs::create_dir_all(base.join("docs")).unwrap();
        std::fs::write(base.join("secrets/token.txt"), "secret").unwrap();
        std::fs::write(base.join("docs/readme.md"), "hello").unwrap();
        symlink("../secrets/token.txt", base.join("docs/note.md")).unwrap();
        symlink("readme.md", base.join("docs/alias.md")).unwrap();
        let rules = PolicyRuleSet::from_config(&[config("write", "secrets/**", "deny")]).unwrap();
        let denied = rules.evaluate(PolicyAction::Write, "docs/note.md", &base);
        assert!(denied.denied(), "{}", denied.explanation);
        assert_eq!(denied.target, "docs/note.md");
        let allowed = rules.evaluate(PolicyAction::Write, "docs/alias.md", &base);
        assert_eq!(allowed.decision, None);
        let absolute = format!("{}/docs/note.md", base.display());
        assert!(rules
            .evaluate(PolicyAction::Write, &absolute, &base)
            .denied());
        let _ = std::fs::remove_dir_all(&base);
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

    #[test]
    fn exec_allow_rules_respect_read_and_write_path_denies() {
        let rules = PolicyRuleSet::from_config(&[
            config("exec", "cat *", "allow"),
            config("read", "secrets/**", "deny"),
            config("write", "protected/**", "deny"),
        ])
        .unwrap();
        let home = PathBuf::from("/home/ada");
        let denied = rules.evaluate_with_home(
            PolicyAction::Exec,
            "cat secrets/key.txt",
            &root(),
            Some(&home),
        );
        assert!(denied.denied());
        assert!(denied.explanation.contains("secrets/key.txt"));
        assert!(denied.explanation.contains("read rule"));
        let write_denied = rules.evaluate_with_home(
            PolicyAction::Exec,
            "cat protected/data.txt",
            &root(),
            Some(&home),
        );
        assert!(write_denied.denied());
        let allowed =
            rules.evaluate_with_home(PolicyAction::Exec, "cat src/lib.rs", &root(), Some(&home));
        assert!(allowed.allowed());
    }

    #[test]
    fn exec_allow_rules_do_not_cover_home_or_expanded_secret_paths() {
        let rules = PolicyRuleSet::from_config(&[
            config("exec", "cat *", "allow"),
            config("read", "**/.ssh/**", "deny"),
        ])
        .unwrap();
        let home = PathBuf::from("/home/ada");
        for command in [
            "cat $HOME/.ssh/id_rsa",
            "cat ${HOME}/.ssh/id_rsa",
            "cat ~/.ssh/id_rsa",
        ] {
            let evaluation =
                rules.evaluate_with_home(PolicyAction::Exec, command, &root(), Some(&home));
            assert!(evaluation.denied(), "{command}: {}", evaluation.explanation);
        }
        let unruled = PolicyRuleSet::from_config(&[config("exec", "cat *", "allow")]).unwrap();
        let outside = unruled.evaluate_with_home(
            PolicyAction::Exec,
            "cat $HOME/notes.txt",
            &root(),
            Some(&home),
        );
        assert_eq!(outside.decision, Some(PolicyDecision::Ask));
        assert!(outside.explanation.contains("outside the workspace"));
        let unknown = unruled.evaluate_with_home(
            PolicyAction::Exec,
            "cat $SECRET_PATH/notes.txt",
            &root(),
            Some(&home),
        );
        assert_eq!(unknown.decision, Some(PolicyDecision::Ask));
        assert!(unknown.explanation.contains("unresolved variable"));
        let spaced = unruled.evaluate_with_home(
            PolicyAction::Exec,
            "cat --file=/etc/hosts",
            &root(),
            Some(&home),
        );
        assert_eq!(spaced.decision, Some(PolicyDecision::Ask));
    }

    #[test]
    fn path_deny_rules_apply_to_shell_commands_even_without_exec_rules() {
        let rules = PolicyRuleSet::from_config(&[config("read", "secrets/**", "deny")]).unwrap();
        let evaluation =
            rules.evaluate_with_home(PolicyAction::Exec, "cat secrets/token.txt", &root(), None);
        assert!(evaluation.denied());
        assert!(evaluation.explanation.contains("read rule"));
        let safe = rules.evaluate_with_home(PolicyAction::Exec, "cat src/main.rs", &root(), None);
        assert_eq!(safe.decision, None);
    }

    #[test]
    fn network_rules_match_hosts_by_wildcard() {
        let rules = PolicyRuleSet::from_config(&[
            config("net", "*.github.com", "allow"),
            config("net", "pastebin.com", "deny"),
        ])
        .unwrap();
        let root = root();
        let allowed = rules
            .evaluate_tool(
                "http_request",
                &json!({"url": "https://API.GitHub.com/repos"}),
                &root,
            )
            .unwrap();
        assert_eq!(allowed.decision, Some(PolicyDecision::Allow));
        assert_eq!(allowed.target, "api.github.com");
        let denied = rules
            .evaluate_tool(
                "web_fetch",
                &json!({"url": "https://pastebin.com/raw?id=1"}),
                &root,
            )
            .unwrap();
        assert_eq!(denied.decision, Some(PolicyDecision::Deny));
        let unmatched = rules.evaluate_tool(
            "http_request",
            &json!({"url": "https://example.org/data"}),
            &root,
        );
        assert!(unmatched.unwrap().decision.is_none());
    }

    #[test]
    fn network_rules_can_ask_for_unknown_hosts() {
        let rules = PolicyRuleSet::from_config(&[config("net", "*", "ask")]).unwrap();
        let evaluation = rules.evaluate(PolicyAction::Net, "example.org", &root());
        assert_eq!(evaluation.decision, Some(PolicyDecision::Ask));
        assert_eq!(
            host_from_url("https://user:pass@Example.org:8443/path").as_deref(),
            Some("example.org")
        );
        assert_eq!(host_from_url("not a url"), Some("not a url".to_string()));
    }
}
