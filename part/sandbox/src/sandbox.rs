use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, RwLock};

use serde_json::Value;
use tipple_config::{Config, Permission};

use crate::error::SandboxError;
use crate::policy_rules::{PolicyDecision, PolicyRuleSet};
use crate::shell_allowlist::ShellAllowlist;
use crate::types::{Decision, PathMode, ResourceLimits, Rule, WebPolicy};

#[derive(Debug)]
pub struct Sandbox {
    workspace_root: PathBuf,
    config_file: Option<PathBuf>,
    home_dir: Option<PathBuf>,
    allowed_paths: Vec<PathBuf>,
    permissions: RwLock<BTreeMap<String, Permission>>,
    default_permission: RwLock<Permission>,
    rules: Vec<Rule>,
    policy_rules: PolicyRuleSet,
    shell_allowlist: ShellAllowlist,
    grants: Mutex<Vec<Rule>>,
    limits: ResourceLimits,
    ask_as_deny: bool,
    safe_mode: bool,
    web: WebPolicy,
}

impl Sandbox {
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        let workspace_root = canonicalize_best(&normalize_lexical(&workspace_root.into()));
        Self {
            workspace_root,
            config_file: None,
            home_dir: std::env::var_os("HOME").map(PathBuf::from),
            allowed_paths: Vec::new(),
            permissions: RwLock::new(BTreeMap::new()),
            default_permission: RwLock::new(Permission::Ask),
            rules: Vec::new(),
            policy_rules: PolicyRuleSet::default(),
            shell_allowlist: ShellAllowlist::default(),
            grants: Mutex::new(Vec::new()),
            limits: ResourceLimits::default(),
            ask_as_deny: false,
            safe_mode: false,
            web: WebPolicy::default(),
        }
    }

    pub fn subagent_view(&self) -> Self {
        Self {
            workspace_root: self.workspace_root.clone(),
            config_file: self.config_file.clone(),
            home_dir: self.home_dir.clone(),
            allowed_paths: self.allowed_paths.clone(),
            permissions: RwLock::new(self.permissions.read().unwrap().clone()),
            default_permission: RwLock::new(*self.default_permission.read().unwrap()),
            rules: self.rules.clone(),
            policy_rules: self.policy_rules.clone(),
            shell_allowlist: self.shell_allowlist.clone(),
            grants: Mutex::new(self.grants.lock().unwrap().clone()),
            limits: self.limits,
            ask_as_deny: true,
            safe_mode: self.safe_mode,
            web: self.web.clone(),
        }
    }

    pub fn with_permission_overrides(&self, overrides: &BTreeMap<String, Permission>) -> Self {
        let mut view = self.subagent_view();
        view.ask_as_deny = self.ask_as_deny;
        if !overrides.is_empty() {
            let mut permissions = view.permissions.write().unwrap();
            for (tool, permission) in overrides {
                permissions.insert(tool.clone(), *permission);
            }
        }
        view
    }

    pub fn with_web_policy(mut self, policy: WebPolicy) -> Self {
        self.web = policy;
        self
    }

    pub fn web_policy(&self) -> &WebPolicy {
        &self.web
    }

    pub fn check_url(&self, url: &str) -> Result<(), SandboxError> {
        self.web.check_url(url)
    }

    pub fn from_config(config: &Config, workspace_root: impl Into<PathBuf>) -> Self {
        let root: PathBuf = workspace_root.into();
        let policy = tipple_config::effective_config_policy(&config.policy, &root);
        let mut sandbox = Self::new(root);
        *sandbox.permissions.write().unwrap() = config.tools.permissions.clone();
        *sandbox.default_permission.write().unwrap() = config.tools.default;
        let mut rules = Vec::new();
        for (tool, patterns) in &config.tools.rules {
            for (pattern, permission) in patterns {
                rules.push(Rule {
                    tool: tool.clone(),
                    pattern: pattern.clone(),
                    decision: Decision::from_permission(*permission),
                });
            }
        }
        sandbox.rules = rules;
        sandbox.policy_rules = PolicyRuleSet::lenient(&policy.policy.rules);
        sandbox.shell_allowlist = ShellAllowlist::new(
            policy.policy.shell_allowlist_mode,
            &policy.policy.shell_allowlist,
        );
        sandbox.safe_mode = config.safe_mode.enabled;
        sandbox
    }

    pub fn with_safe_mode(mut self, enabled: bool) -> Self {
        self.safe_mode = enabled;
        self
    }

    pub fn safe_mode(&self) -> bool {
        self.safe_mode
    }

    pub fn with_config_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.config_file = Some(normalize_lexical(&path.into()));
        self
    }

    pub fn with_home_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.home_dir = Some(normalize_lexical(&path.into()));
        self
    }

    pub fn allow_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.allowed_paths
            .push(canonicalize_best(&normalize_lexical(&path.into())));
        self
    }

    pub fn with_limits(mut self, limits: ResourceLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn config_file(&self) -> Option<&Path> {
        self.config_file.as_deref()
    }

    pub fn home_dir(&self) -> Option<&Path> {
        self.home_dir.as_deref()
    }

    pub fn limits(&self) -> &ResourceLimits {
        &self.limits
    }

    pub fn set_permission(&self, tool: impl Into<String>, permission: Permission) {
        self.permissions
            .write()
            .unwrap()
            .insert(tool.into(), permission);
    }

    pub fn set_default_permission(&self, permission: Permission) {
        *self.default_permission.write().unwrap() = permission;
    }

    pub fn permission_for(&self, tool: &str) -> Permission {
        self.permissions
            .read()
            .unwrap()
            .get(tool)
            .copied()
            .unwrap_or_else(|| *self.default_permission.read().unwrap())
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    pub fn grant(&self, tool: impl Into<String>, pattern: impl Into<String>) {
        self.grants.lock().unwrap().push(Rule {
            tool: tool.into(),
            pattern: pattern.into(),
            decision: Decision::Allow,
        });
    }

    pub fn grants(&self) -> Vec<Rule> {
        self.grants.lock().unwrap().clone()
    }

    pub fn denial_reason(&self, tool: &str, args: &Value) -> Option<String> {
        if tool == "shell" {
            if let Some(command) = args.get("command").and_then(Value::as_str) {
                if let Some(program) = forbidden_shell_reason(command) {
                    return Some(format!("`{program}` is not allowed"));
                }
                if self.safe_mode {
                    if let Some(reason) = self.safe_mode_shell_denial(command) {
                        return Some(reason);
                    }
                }
            }
        }
        if self.safe_mode {
            if let Some(reason) = self.safe_mode_denial(tool, args) {
                return Some(reason);
            }
        }
        if let Some(evaluation) = self
            .policy_rules
            .evaluate_tool(tool, args, &self.workspace_root)
        {
            if evaluation.denied() {
                return Some(evaluation.explanation);
            }
        }
        let candidates = argument_candidates(tool, args, &self.workspace_root);
        if let Some(rule) = self.best_matching_rule(tool, &candidates) {
            if rule.decision == Decision::Deny {
                return Some(format!("{tool} is denied by rule `{}`", rule.pattern));
            }
        }
        None
    }

    pub fn resolve(&self, tool: &str, args: &Value) -> Decision {
        let fallback = *self.default_permission.read().unwrap();
        self.resolve_with_default(tool, args, fallback)
    }

    pub fn resolve_with_default(&self, tool: &str, args: &Value, fallback: Permission) -> Decision {
        if tool == "shell" {
            if let Some(command) = args.get("command").and_then(Value::as_str) {
                if forbidden_shell_reason(command).is_some() {
                    return Decision::Deny;
                }
            }
        }
        if self.safe_mode && self.safe_mode_denial(tool, args).is_some() {
            return Decision::Deny;
        }
        if let Some(evaluation) = self.policy_rules.evaluate_tool_with_home(
            tool,
            args,
            &self.workspace_root,
            self.home_dir.as_deref(),
        ) {
            match evaluation.decision {
                Some(PolicyDecision::Deny) => return Decision::Deny,
                Some(PolicyDecision::Allow) => return Decision::Allow,
                Some(PolicyDecision::Ask) => {
                    return if self.ask_as_deny {
                        Decision::Deny
                    } else {
                        Decision::Ask
                    };
                }
                None => {}
            }
        }
        let candidates = argument_candidates(tool, args, &self.workspace_root);
        let best = self.best_matching_rule(tool, &candidates);
        if let Some(rule) = &best {
            if rule.decision == Decision::Deny {
                return Decision::Deny;
            }
        }
        let granted = self
            .grants
            .lock()
            .unwrap()
            .iter()
            .any(|grant| grant.tool == tool && pattern_matches(&grant.pattern, &candidates));
        if granted {
            return Decision::Allow;
        }
        if tool == "shell" && self.shell_allowlist.is_enabled() {
            if let Some(command) = args.get("command").and_then(Value::as_str) {
                match self.shell_allowlist.evaluate(command).decision {
                    Some(PolicyDecision::Allow) => return Decision::Allow,
                    Some(PolicyDecision::Ask) => {
                        return if self.ask_as_deny {
                            Decision::Deny
                        } else {
                            Decision::Ask
                        };
                    }
                    Some(PolicyDecision::Deny) => return Decision::Deny,
                    None => {}
                }
            }
        }
        let decision = if let Some(rule) = best {
            rule.decision
        } else {
            let configured = self
                .permissions
                .read()
                .unwrap()
                .get(tool)
                .copied()
                .unwrap_or(fallback);
            Decision::from_permission(configured)
        };
        if self.ask_as_deny && decision == Decision::Ask {
            Decision::Deny
        } else {
            decision
        }
    }

    fn best_matching_rule(&self, tool: &str, candidates: &[String]) -> Option<Rule> {
        let mut best: Option<(usize, u8, Rule)> = None;
        for rule in &self.rules {
            if rule.tool != tool || !pattern_matches(&rule.pattern, candidates) {
                continue;
            }
            let specificity = rule
                .pattern
                .chars()
                .filter(|character| !matches!(character, '*' | '?' | '[' | ']'))
                .count();
            let priority = rule.decision.priority();
            let replace = match &best {
                Some((best_specificity, best_priority, _)) => {
                    specificity > *best_specificity
                        || (specificity == *best_specificity && priority > *best_priority)
                }
                None => true,
            };
            if replace {
                best = Some((specificity, priority, rule.clone()));
            }
        }
        best.map(|(_, _, rule)| rule)
    }

    pub fn check_path(&self, path: &str, mode: PathMode) -> Result<PathBuf, SandboxError> {
        if path.trim().is_empty() {
            return Err(SandboxError::InvalidPath("empty path".to_string()));
        }
        let raw = Path::new(path);
        let joined = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            self.workspace_root.join(raw)
        };
        let resolved = canonicalize_best(&normalize_lexical(&joined));
        if mode == PathMode::Write {
            if let Some(reason) = self.sensitive_reason(&resolved) {
                return Err(SandboxError::Sensitive(reason));
            }
        }
        let inside = resolved.starts_with(&self.workspace_root);
        let allowed = (!self.safe_mode || mode == PathMode::Read)
            && self
                .allowed_paths
                .iter()
                .any(|allowed| resolved.starts_with(allowed));
        if !inside && !allowed {
            return Err(SandboxError::Escape(format!(
                "{} is outside workspace {}",
                resolved.display(),
                self.workspace_root.display()
            )));
        }
        Ok(resolved)
    }

    fn sensitive_reason(&self, resolved: &Path) -> Option<String> {
        if let Some(home) = &self.home_dir {
            let ssh = canonicalize_best(&normalize_lexical(&home.join(".ssh")));
            if resolved.starts_with(&ssh) {
                return Some("writes to ~/.ssh are forbidden".to_string());
            }
            let credentials = canonicalize_best(&normalize_lexical(&home.join(".git-credentials")));
            if resolved == credentials {
                return Some("writes to ~/.git-credentials are forbidden".to_string());
            }
            let netrc = canonicalize_best(&normalize_lexical(&home.join(".netrc")));
            if resolved == netrc {
                return Some("writes to ~/.netrc are forbidden".to_string());
            }
        }
        if let Some(config_file) = &self.config_file {
            if resolved == canonicalize_best(config_file) {
                return Some("writes to the tipple config file are forbidden".to_string());
            }
        }
        None
    }

    pub fn env_allowed(key: &str) -> bool {
        let upper = key.to_ascii_uppercase();
        const BLOCKED_SUFFIXES: [&str; 4] = ["_API_KEY", "_SECRET_KEY", "_ACCESS_KEY", "_TOKEN"];
        if BLOCKED_SUFFIXES
            .iter()
            .any(|suffix| upper.ends_with(suffix))
        {
            return false;
        }
        if upper == "OPENAI_API_KEY" || upper == "ANTHROPIC_API_KEY" {
            return false;
        }
        if upper.contains("SECRET")
            || upper.contains("PASSWORD")
            || upper.contains("CREDENTIAL")
            || upper.contains("PRIVATE_KEY")
        {
            return false;
        }
        true
    }

    pub fn scrubbed_env(&self) -> Vec<(String, String)> {
        scrubbed_env()
    }

    pub fn env_var_names() -> Vec<String> {
        let mut names: Vec<String> = std::env::vars()
            .map(|(key, _)| key)
            .filter(|key| !Self::env_allowed(key))
            .collect();
        names.sort();
        names
    }

    fn safe_mode_denial(&self, tool: &str, args: &Value) -> Option<String> {
        match tool {
            "web_fetch" | "web_search" => {
                return Some("network access is disabled in safe mode".to_string());
            }
            "issue_list"
            | "issue_show"
            | "issue_create"
            | "issue_comment"
            | "issue_close"
            | "issue_label"
            | "issue_assign"
            | "git_sync"
            | "git_pr"
            | "issue_triage"
            | "pr_review"
            | "browser"
            | "docs_lookup"
            | "http_request"
            | "sql"
            | "db_query"
            | "preview"
            | "package_add"
            | "package_remove"
            | "toolchain_bootstrap" => {
                return Some("network access is disabled in safe mode".to_string());
            }
            name if name.starts_with("mcp__") => {
                return Some("MCP tools are disabled in safe mode".to_string());
            }
            "shell" | "lint" | "coverage" | "dependency_audit" | "test_run" | "fix_build" => {
                if let Some(command) = args.get("command").and_then(Value::as_str) {
                    return self.safe_mode_shell_denial(command);
                }
            }
            _ => {}
        }
        None
    }

    fn safe_mode_shell_denial(&self, command: &str) -> Option<String> {
        if command.contains('`') {
            return Some("command substitution is blocked in safe mode".to_string());
        }
        let tokens = shell_tokens(command);
        if tokens.is_empty() {
            return None;
        }
        for (index, token) in tokens.iter().enumerate() {
            let program = token.rsplit('/').next().unwrap_or(token);
            if NETWORK_PROGRAMS.contains(&program) {
                return Some(format!(
                    "network command `{program}` is blocked in safe mode"
                ));
            }
            if program == "git" {
                let mut cursor = index + 1;
                while let Some(argument) = tokens.get(cursor) {
                    if matches!(
                        argument.as_str(),
                        "-C" | "-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env"
                    ) {
                        cursor += 2;
                    } else if argument.starts_with('-') {
                        cursor += 1;
                    } else {
                        break;
                    }
                }
                if let Some(subcommand) = tokens.get(cursor) {
                    if matches!(
                        subcommand.as_str(),
                        "clone" | "fetch" | "pull" | "push" | "ls-remote" | "submodule" | "remote"
                    ) {
                        return Some(format!(
                            "`git {subcommand}` uses the network and is blocked in safe mode"
                        ));
                    }
                }
            }
            if program == "xargs" {
                return Some("xargs is blocked in safe mode".to_string());
            }
            if program == "find"
                && tokens.iter().skip(index + 1).any(|argument| {
                    matches!(
                        argument.as_str(),
                        "-exec" | "-execdir" | "-ok" | "-okdir" | "-delete"
                    )
                })
            {
                return Some("find -exec and -delete are blocked in safe mode".to_string());
            }
        }
        if let Some(reason) = install_denial(&tokens) {
            return Some(reason);
        }
        self.safe_mode_write_denial(&tokens)
    }

    fn safe_mode_write_denial(&self, tokens: &[String]) -> Option<String> {
        let mut cwd = self.workspace_root.clone();
        let mut index = 0;
        while index < tokens.len() {
            let token = tokens[index].as_str();
            let program = token.rsplit('/').next().unwrap_or(token);
            if program == "cd" || program == "pushd" {
                let mut next = index + 1;
                while next < tokens.len() && tokens[next].starts_with('-') {
                    next += 1;
                }
                if let Some(target) = tokens.get(next) {
                    let Some(resolved) = self.resolve_directory_target(target, &cwd) else {
                        return Some(format!("cannot resolve directory in safe mode: {target}"));
                    };
                    if !resolved.starts_with(&self.workspace_root) {
                        return Some(format!(
                            "changing directory outside the workspace is blocked in safe mode: {target}"
                        ));
                    }
                    cwd = resolved;
                }
                index += 1;
                continue;
            }
            let mut paths: Vec<String> = Vec::new();
            let redirect = token
                .strip_prefix(">>")
                .or_else(|| token.strip_prefix('>'))
                .or_else(|| {
                    token
                        .strip_prefix("&>>")
                        .or_else(|| token.strip_prefix("&>"))
                })
                .or_else(|| {
                    token
                        .trim_start_matches(|character: char| character.is_ascii_digit())
                        .strip_prefix("<>")
                })
                .or_else(|| {
                    let position = token.find('>')?;
                    let (prefix, rest) = token.split_at(position);
                    if !prefix.is_empty()
                        && prefix.chars().all(|character| character.is_ascii_digit())
                    {
                        Some(rest.trim_start_matches('>'))
                    } else {
                        None
                    }
                });
            if let Some(rest) = redirect {
                if rest.is_empty() {
                    if let Some(next) = tokens.get(index + 1) {
                        paths.push(next.clone());
                    }
                } else if !rest.starts_with('&') {
                    paths.push(rest.to_string());
                }
            }
            if let Some(rest) = token.strip_prefix("of=") {
                if !rest.is_empty() {
                    paths.push(rest.to_string());
                }
            }
            if WRITE_PROGRAMS.contains(&program) {
                let mut arg_index = index + 1;
                while arg_index < tokens.len() {
                    let argument = tokens[arg_index].as_str();
                    if let Some(rest) = argument.strip_prefix("--target-directory=") {
                        paths.push(rest.to_string());
                    } else if argument == "-t" || argument == "--target-directory" {
                        if let Some(next) = tokens.get(arg_index + 1) {
                            paths.push(next.clone());
                        }
                        arg_index += 2;
                        continue;
                    } else if let Some(rest) = argument.strip_prefix("-t") {
                        if !rest.is_empty() {
                            paths.push(rest.to_string());
                        }
                    } else if !argument.starts_with('-') {
                        paths.push(argument.to_string());
                    }
                    arg_index += 1;
                }
            }
            for path in paths {
                if let Some(reason) = self.outside_workspace_reason(&path, &cwd) {
                    return Some(reason);
                }
            }
            index += 1;
        }
        None
    }

    fn resolve_directory_target(&self, target: &str, cwd: &Path) -> Option<PathBuf> {
        let trimmed = target.trim_matches(|character: char| {
            matches!(
                character,
                '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '`'
            )
        });
        if trimmed.is_empty() || trimmed.contains('$') || trimmed.contains('`') {
            return None;
        }
        let expanded = if trimmed == "~" {
            self.home_dir.clone()?
        } else if let Some(rest) = trimmed.strip_prefix("~/") {
            self.home_dir.as_ref()?.join(rest)
        } else {
            PathBuf::from(trimmed)
        };
        let candidate = if expanded.is_absolute() {
            expanded
        } else {
            cwd.join(expanded)
        };
        Some(canonicalize_best(&normalize_lexical(&candidate)))
    }

    fn outside_workspace_reason(&self, raw: &str, cwd: &Path) -> Option<String> {
        let trimmed = raw.trim_matches(|character: char| {
            matches!(
                character,
                '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}' | '`'
            )
        });
        if trimmed.is_empty() || trimmed.starts_with('-') {
            return None;
        }
        if trimmed.contains('$') || trimmed.contains('`') {
            return Some(format!("cannot resolve write path in safe mode: {trimmed}"));
        }
        let expanded = if trimmed == "~" {
            self.home_dir
                .as_ref()
                .map(|home| home.to_string_lossy().to_string())?
        } else if let Some(rest) = trimmed.strip_prefix("~/") {
            match &self.home_dir {
                Some(home) => home.join(rest).to_string_lossy().to_string(),
                None => return Some("cannot resolve home path in safe mode".to_string()),
            }
        } else {
            trimmed.to_string()
        };
        let candidate = if expanded.starts_with('/') {
            PathBuf::from(&expanded)
        } else {
            cwd.join(&expanded)
        };
        let resolved = canonicalize_best(&normalize_lexical(&candidate));
        if resolved.starts_with(&self.workspace_root) {
            None
        } else {
            Some(format!(
                "writing outside the workspace is blocked in safe mode: {trimmed}"
            ))
        }
    }
}

pub fn scrubbed_env() -> Vec<(String, String)> {
    std::env::vars()
        .filter(|(key, _)| Sandbox::env_allowed(key))
        .collect()
}

#[cfg(unix)]
pub fn kill_process_group(pid: u32) {
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
}

#[cfg(windows)]
pub fn kill_process_group(pid: u32) {
    let _ = std::process::Command::new("taskkill")
        .args(["/F", "/T", "/PID", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(not(any(unix, windows)))]
pub fn kill_process_group(_pid: u32) {}

#[cfg(unix)]
pub fn apply_limits(limits: &ResourceLimits) {
    unsafe {
        if let Some(seconds) = limits.cpu_seconds {
            let limit = libc::rlimit {
                rlim_cur: seconds,
                rlim_max: seconds,
            };
            libc::setrlimit(libc::RLIMIT_CPU, &limit);
        }
        if let Some(bytes) = limits.address_space_bytes {
            let limit = libc::rlimit {
                rlim_cur: bytes,
                rlim_max: bytes,
            };
            libc::setrlimit(libc::RLIMIT_AS, &limit);
        }
        if let Some(files) = limits.open_files {
            let limit = libc::rlimit {
                rlim_cur: files,
                rlim_max: files,
            };
            libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
        }
    }
}

#[cfg(not(unix))]
pub fn apply_limits(_limits: &ResourceLimits) {}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push("..");
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    if normalized.as_os_str().is_empty() {
        normalized.push(".");
    }
    normalized
}

fn canonicalize_best(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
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
            return normalize_lexical(&base);
        }
        current = parent;
    }
    path.to_path_buf()
}

fn forbidden_shell_reason(command: &str) -> Option<String> {
    const BLOCKED: [&str; 10] = [
        "kill", "pkill", "killall", "shutdown", "reboot", "halt", "poweroff", "mkfs", "dd", "init",
    ];
    for token in command.split(|character: char| {
        character.is_whitespace()
            || matches!(
                character,
                ';' | '|' | '&' | '(' | ')' | '$' | '`' | '"' | '\'' | '<' | '>' | '=' | '\n'
            )
    }) {
        let program = token.rsplit('/').next().unwrap_or(token);
        if BLOCKED.contains(&program) {
            return Some(program.to_string());
        }
    }
    None
}

const NETWORK_PROGRAMS: [&str; 20] = [
    "curl",
    "wget",
    "nc",
    "ncat",
    "netcat",
    "ssh",
    "scp",
    "sftp",
    "rsync",
    "ftp",
    "telnet",
    "socat",
    "aria2c",
    "http",
    "https",
    "ping",
    "dig",
    "nslookup",
    "traceroute",
    "nmap",
];

const WRITE_PROGRAMS: [&str; 14] = [
    "cp", "mv", "rm", "rmdir", "chmod", "chown", "chgrp", "ln", "mkdir", "touch", "tee",
    "truncate", "dd", "install",
];

fn shell_tokens(command: &str) -> Vec<String> {
    command
        .split(|character: char| {
            character.is_whitespace()
                || matches!(character, ';' | '|' | '&' | '(' | ')' | '`' | '\n')
        })
        .map(|token| {
            token
                .chars()
                .filter(|character| !matches!(character, '\'' | '"' | '\\'))
                .collect::<String>()
        })
        .filter(|token| !token.is_empty())
        .collect()
}

fn install_denial(tokens: &[String]) -> Option<String> {
    let normalized: Vec<String> = tokens
        .iter()
        .map(|token| {
            token
                .rsplit('/')
                .next()
                .unwrap_or(token)
                .to_ascii_lowercase()
        })
        .collect();
    for (index, token) in normalized.iter().enumerate() {
        let mut subcommand = index + 1;
        if matches!(
            token.as_str(),
            "npm"
                | "pnpm"
                | "bun"
                | "yarn"
                | "pip"
                | "pip3"
                | "pipx"
                | "uv"
                | "poetry"
                | "pdm"
                | "hatch"
                | "pixi"
        ) {
            while let Some(argument) = normalized.get(subcommand) {
                if matches!(
                    argument.as_str(),
                    "--prefix"
                        | "--registry"
                        | "--cache"
                        | "--proxy"
                        | "--directory"
                        | "--userconfig"
                ) {
                    subcommand += 2;
                } else if argument.starts_with('-') {
                    subcommand += 1;
                } else {
                    break;
                }
            }
        }
        let next = normalized.get(subcommand).map(String::as_str);
        let third = normalized.get(subcommand + 1).map(String::as_str);
        let blocked = match token.as_str() {
            "npm" | "pnpm" | "bun" => matches!(
                next,
                Some(
                    "install"
                        | "i"
                        | "ci"
                        | "add"
                        | "update"
                        | "up"
                        | "uninstall"
                        | "remove"
                        | "exec"
                        | "dlx"
                        | "create"
                )
            ),
            "yarn" => match next {
                None => true,
                Some(command) => matches!(
                    command,
                    "install" | "add" | "up" | "upgrade" | "remove" | "dlx" | "create" | "exec"
                ),
            },
            "pip" | "pip3" => matches!(next, Some("install" | "download" | "wheel")),
            "pipx" => matches!(next, Some("install" | "run" | "upgrade")),
            "uv" => matches!(
                next,
                Some("pip" | "add" | "sync" | "tool" | "venv" | "lock" | "run")
            ),
            "poetry" | "pdm" | "hatch" | "pixi" => matches!(
                next,
                Some("add" | "install" | "update" | "sync" | "lock" | "run")
            ),
            "gem" => matches!(next, Some("install" | "update")),
            "bundle" => matches!(next, Some("install" | "update" | "add")),
            "composer" => matches!(next, Some("install" | "require" | "update")),
            "cargo" => matches!(
                next,
                Some(
                    "install"
                        | "add"
                        | "update"
                        | "fetch"
                        | "publish"
                        | "login"
                        | "search"
                        | "uninstall"
                        | "generate-lockfile"
                )
            ),
            "go" => matches!(next, Some("install" | "get" | "mod")),
            "apt" | "apt-get" | "yum" | "dnf" | "apk" | "zypper" | "pacman" | "brew" | "port" => {
                matches!(
                    next,
                    Some(
                        "install"
                            | "add"
                            | "upgrade"
                            | "update"
                            | "refresh"
                            | "dist-upgrade"
                            | "-s"
                            | "-syu"
                            | "-syyu"
                    )
                )
            }
            "conda" | "mamba" => matches!(next, Some("install" | "create" | "update" | "env")),
            "nix" | "nix-env" => matches!(
                next,
                Some("install" | "profile" | "shell" | "build" | "develop")
            ),
            "rustup" => matches!(
                next,
                Some("update" | "install" | "component" | "toolchain" | "target")
            ),
            "docker" | "podman" => {
                matches!(next, Some("pull" | "run" | "build" | "login" | "push"))
            }
            "make" => matches!(next, Some("install")),
            program if program.starts_with("python") => {
                (next == Some("-m") && third == Some("pip")) || next == Some("-mpip")
            }
            _ => false,
        };
        if blocked {
            return Some(format!(
                "package installs are blocked in safe mode: `{token}`"
            ));
        }
    }
    None
}

fn pattern_matches(pattern: &str, candidates: &[String]) -> bool {
    if pattern == "*" {
        return true;
    }
    match glob::Pattern::new(pattern) {
        Ok(compiled) => candidates
            .iter()
            .any(|candidate| compiled.matches(candidate)),
        Err(_) => candidates.iter().any(|candidate| candidate == pattern),
    }
}

fn path_candidates(path: &str, workspace_root: &Path) -> Vec<String> {
    let mut candidates = vec![path.to_string()];
    let raw = Path::new(path);
    let joined = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        workspace_root.join(raw)
    };
    let resolved = normalize_lexical(&joined);
    candidates.push(resolved.to_string_lossy().to_string());
    if let Ok(relative) = resolved.strip_prefix(workspace_root) {
        candidates.push(relative.to_string_lossy().to_string());
    }
    candidates
}

fn argument_candidates(tool: &str, args: &Value, workspace_root: &Path) -> Vec<String> {
    let mut candidates = Vec::new();
    match tool {
        "shell" | "lint" | "coverage" | "dependency_audit" | "test_run" | "fix_build" => {
            if let Some(command) = args.get("command").and_then(Value::as_str) {
                candidates.push(command.to_string());
            }
        }
        "read" | "write" | "edit" => {
            if let Some(path) = args.get("path").and_then(Value::as_str) {
                candidates.extend(path_candidates(path, workspace_root));
            }
        }
        "glob" | "grep" => {
            if let Some(path) = args.get("path").and_then(Value::as_str) {
                candidates.extend(path_candidates(path, workspace_root));
            } else if let Some(pattern) = args.get("pattern").and_then(Value::as_str) {
                candidates.push(pattern.to_string());
            }
        }
        _ => {}
    }
    if candidates.is_empty() {
        candidates.push(args.to_string());
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "tipple-sandbox-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn config_with_rules(rules: &[(&str, &str, Permission)]) -> Config {
        let mut config = Config::default();
        config.tools.default = Permission::Ask;
        for (tool, pattern, permission) in rules {
            config
                .tools
                .rules
                .entry((*tool).to_string())
                .or_default()
                .insert((*pattern).to_string(), *permission);
        }
        config
    }

    #[test]
    fn resolves_shell_command_patterns() {
        let config = config_with_rules(&[
            ("shell", "git *", Permission::Allow),
            ("shell", "rm -rf *", Permission::Deny),
        ]);
        let dir = TempDir::new("rules");
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "git status"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "rm -rf /"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "curl example.com"})),
            Decision::Ask
        );
    }

    #[test]
    fn most_specific_rule_wins() {
        let config = config_with_rules(&[
            ("shell", "*", Permission::Ask),
            ("shell", "git status*", Permission::Allow),
        ]);
        let dir = TempDir::new("specific");
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "git status --short"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "ls"})),
            Decision::Ask
        );
    }

    #[test]
    fn path_globs_match_resolved_paths() {
        let config = config_with_rules(&[("write", "src/**", Permission::Allow)]);
        let dir = TempDir::new("path-glob");
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(
            sandbox.resolve("write", &json!({"path": "src/main.rs"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("write", &json!({"path": "other/main.rs"})),
            Decision::Ask
        );
    }

    #[test]
    fn session_grant_allows_but_does_not_override_deny() {
        let config = config_with_rules(&[
            ("shell", "ls *", Permission::Ask),
            ("shell", "rm *", Permission::Deny),
        ]);
        let dir = TempDir::new("grant");
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "ls -la"})),
            Decision::Ask
        );
        sandbox.grant("shell", "ls *");
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "ls -la"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "rm -rf /tmp"})),
            Decision::Deny
        );
        assert_eq!(sandbox.grants().len(), 1);
    }

    #[test]
    fn denies_workspace_escape_paths() {
        let dir = TempDir::new("escape");
        let workspace = dir.path.join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let sandbox = Sandbox::new(&workspace);
        assert!(sandbox.check_path("src/main.rs", PathMode::Read).is_ok());
        assert!(matches!(
            sandbox.check_path("../outside.txt", PathMode::Read),
            Err(SandboxError::Escape(_))
        ));
        assert!(matches!(
            sandbox.check_path("/etc/passwd", PathMode::Read),
            Err(SandboxError::Escape(_))
        ));
        assert!(matches!(
            sandbox.check_path("sub/../../outside.txt", PathMode::Write),
            Err(SandboxError::Escape(_))
        ));
    }

    #[test]
    fn allowed_paths_may_leave_workspace() {
        let dir = TempDir::new("allowed");
        let workspace = dir.path.join("workspace");
        let shared = dir.path.join("shared");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&shared).unwrap();
        let sandbox = Sandbox::new(&workspace).allow_path(&shared);
        let target = shared.join("data.txt");
        let resolved = sandbox
            .check_path(target.to_str().unwrap(), PathMode::Read)
            .unwrap();
        assert_eq!(resolved, canonicalize_best(&target));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_escape_is_rejected() {
        let dir = TempDir::new("symlink");
        let workspace = dir.path.join("workspace");
        let outside = dir.path.join("outside");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, workspace.join("link")).unwrap();
        let sandbox = Sandbox::new(&workspace);
        assert!(matches!(
            sandbox.check_path("link/secret.txt", PathMode::Read),
            Err(SandboxError::Escape(_))
        ));
        assert!(matches!(
            sandbox.check_path("link/secret.txt", PathMode::Write),
            Err(SandboxError::Sensitive(_)) | Err(SandboxError::Escape(_))
        ));
    }

    #[test]
    fn blocks_writes_to_sensitive_paths() {
        let dir = TempDir::new("sensitive");
        let workspace = dir.path.join("workspace");
        let home = dir.path.join("home");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&home).unwrap();
        let config_file = home.join(".config/tippletree/config.toml");
        let sandbox = Sandbox::new(&workspace)
            .with_home_dir(&home)
            .with_config_file(&config_file)
            .allow_path(&home);
        assert!(matches!(
            sandbox.check_path(
                home.join(".ssh/authorized_keys").to_str().unwrap(),
                PathMode::Write
            ),
            Err(SandboxError::Sensitive(_))
        ));
        assert!(matches!(
            sandbox.check_path(
                home.join(".git-credentials").to_str().unwrap(),
                PathMode::Write
            ),
            Err(SandboxError::Sensitive(_))
        ));
        assert!(matches!(
            sandbox.check_path(config_file.to_str().unwrap(), PathMode::Write),
            Err(SandboxError::Sensitive(_))
        ));
        assert!(sandbox
            .check_path(home.join(".ssh").to_str().unwrap(), PathMode::Read)
            .is_ok());
        assert!(sandbox.check_path("src/lib.rs", PathMode::Write).is_ok());
    }

    #[test]
    fn scrubs_provider_keys_from_env() {
        assert!(!Sandbox::env_allowed("ANTHROPIC_API_KEY"));
        assert!(!Sandbox::env_allowed("OPENAI_API_KEY"));
        assert!(!Sandbox::env_allowed("GEMINI_API_KEY"));
        assert!(!Sandbox::env_allowed("OPENROUTER_API_KEY"));
        assert!(!Sandbox::env_allowed("AWS_SECRET_ACCESS_KEY"));
        assert!(!Sandbox::env_allowed("GITHUB_TOKEN"));
        assert!(!Sandbox::env_allowed("MY_PASSWORD"));
        assert!(Sandbox::env_allowed("PATH"));
        assert!(Sandbox::env_allowed("HOME"));
        assert!(Sandbox::env_allowed("LANG"));
        let dir = TempDir::new("env");
        let sandbox = Sandbox::new(&dir.path);
        assert!(sandbox
            .scrubbed_env()
            .iter()
            .all(|(key, _)| Sandbox::env_allowed(key)));
    }

    #[test]
    fn resource_limits_builder_tracks_values() {
        let limits = ResourceLimits::default()
            .cpu_seconds(10)
            .address_space_bytes(1024)
            .open_files(64);
        assert!(!limits.is_empty());
        assert_eq!(limits.cpu_seconds, Some(10));
        assert_eq!(limits.address_space_bytes, Some(1024));
        assert_eq!(limits.open_files, Some(64));
        assert!(ResourceLimits::default().is_empty());
    }

    #[test]
    fn subagent_view_degrades_ask_to_deny() {
        let config = config_with_rules(&[("shell", "git *", Permission::Allow)]);
        let dir = TempDir::new("subagent-view");
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "ls"})),
            Decision::Ask
        );
        let child = sandbox.subagent_view();
        assert_eq!(
            child.resolve("shell", &json!({"command": "ls"})),
            Decision::Deny
        );
        assert_eq!(
            child.resolve("shell", &json!({"command": "git status"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "ls"})),
            Decision::Ask
        );
    }

    #[test]
    fn blocks_dangerous_shell_commands_even_when_allowed() {
        let mut config = Config::default();
        config.tools.default = Permission::Allow;
        let dir = TempDir::new("dangerous-shell");
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "kill -9 $PPID"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "echo ok; pkill -f tipple"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "sudo reboot"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "bash -c 'kill -9 $PPID'"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "/bin/kill -9 1"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "git status"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "echo hello"})),
            Decision::Allow
        );
    }

    #[test]
    fn config_permissions_fallback_to_default() {
        let mut config = Config::default();
        config.tools.default = Permission::Deny;
        config
            .tools
            .permissions
            .insert("read".to_string(), Permission::Allow);
        let dir = TempDir::new("fallback");
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(
            sandbox.resolve("read", &json!({"path": "a"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("write", &json!({"path": "a"})),
            Decision::Deny
        );
    }

    fn safe_mode_config() -> Config {
        let mut config = Config::default();
        config.tools.default = Permission::Allow;
        config.safe_mode.enabled = true;
        config
    }

    #[test]
    fn safe_mode_blocks_network_and_installs() {
        let dir = TempDir::new("safe-mode-network");
        let sandbox = Sandbox::from_config(&safe_mode_config(), &dir.path);
        assert!(sandbox.safe_mode());
        assert_eq!(
            sandbox.resolve("web_fetch", &json!({"url": "https://example.com"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("web_search", &json!({"query": "rust"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("mcp__docs__lookup", &json!({})),
            Decision::Deny
        );
        assert_eq!(sandbox.resolve("issue_list", &json!({})), Decision::Deny);
        for tool in [
            "browser",
            "docs_lookup",
            "package_add",
            "package_remove",
            "toolchain_bootstrap",
            "pr_review",
            "issue_triage",
            "http_request",
            "sql",
            "db_query",
            "preview",
        ] {
            assert_eq!(sandbox.resolve(tool, &json!({})), Decision::Deny, "{tool}");
        }
        for command in [
            "curl https://example.com",
            "wget https://example.com/file",
            "git push origin main",
            "git clone https://example.com/repo",
            "git -C . push origin main",
            "git -c core.hooksPath=. clone https://example.com/repo",
            "npm install left-pad",
            "npm ci",
            "pnpm add vite",
            "yarn add react",
            "pip install requests",
            "pip --isolated install requests",
            "npm --prefix . install left-pad",
            "uv --directory . pip install ruff",
            "python3 -m pip install requests",
            "python3 -mpip install requests",
            "python -mpip install requests",
            "python3.12 -m pip install requests",
            "python3.11 -mpip install requests",
            "uv pip install ruff",
            "cargo install ripgrep",
            "cargo add serde",
            "apt-get install curl",
            "brew install jq",
            "go install example.com/tool@latest",
            "docker pull alpine",
        ] {
            assert_eq!(
                sandbox.resolve("shell", &json!({"command": command})),
                Decision::Deny,
                "{command}"
            );
        }
        for command in [
            "cargo test --workspace",
            "npm test",
            "git status",
            "git -C . status",
            "ls -la",
            "python3 script.py",
        ] {
            assert_eq!(
                sandbox.resolve("shell", &json!({"command": command})),
                Decision::Allow,
                "{command}"
            );
        }
    }

    #[test]
    fn safe_mode_blocks_quoted_network_programs() {
        let dir = TempDir::new("safe-mode-quoted");
        let sandbox = Sandbox::from_config(&safe_mode_config(), &dir.path);
        for command in [
            "'curl' https://example.com",
            "sh -c 'curl https://example.com'",
            "\"wget\" https://example.com/file",
            "c\\url https://example.com",
            "sh -c \"npm install left-pad\"",
        ] {
            assert_eq!(
                sandbox.resolve("shell", &json!({"command": command})),
                Decision::Deny,
                "{command}"
            );
        }
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "cargo test"})),
            Decision::Allow
        );
    }

    #[test]
    fn safe_mode_confines_writes_to_workspace() {
        let dir = TempDir::new("safe-mode-writes");
        let workspace = dir.path.join("workspace");
        let outside = dir.path.join("outside");
        let home = dir.path.join("home");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&home).unwrap();
        let sandbox = Sandbox::from_config(&safe_mode_config(), &workspace)
            .allow_path(&outside)
            .with_home_dir(&home);
        assert!(sandbox
            .check_path(outside.to_str().unwrap(), PathMode::Read)
            .is_ok());
        assert!(matches!(
            sandbox.check_path(outside.to_str().unwrap(), PathMode::Write),
            Err(SandboxError::Escape(_))
        ));
        assert!(sandbox.check_path("src/main.rs", PathMode::Write).is_ok());
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "echo hi > src/out.txt"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "echo hi 2>&1"})),
            Decision::Allow
        );
        for command in [
            "echo hi > /etc/hosts",
            "echo hi >> /tmp/outside.txt",
            "cp file /opt/elsewhere",
            "rm -rf /usr/local/bin",
            "tee /var/log/app.log",
            "echo hi > ~/.bashrc",
            "echo hi > ../outside.txt",
            "echo hi > sub/../../outside.txt",
            "cp file ../escaped.txt",
            "cp -t/tmp file",
            "cp --target-directory=/tmp file",
            "mv --target-directory=/tmp file",
            "mv -t /tmp file",
            "cp -t ~/ file",
            "echo hi > $HOME/outside.txt",
            "echo hi > ${HOME}/outside.txt",
            "echo hi > src/$(pwd)/out.txt",
            "touch $HOME/pwned.txt",
            "cp file $HOME/outside.txt",
            "echo hi 2> /tmp/outside.txt",
            "echo hi 2>/tmp/outside.txt",
            "echo hi > `echo /tmp/outside.txt`",
            "echo /tmp/outside.txt | xargs touch",
            "find /tmp -exec touch {} \\;",
            "find /tmp -delete",
            "echo hi 1>>/tmp/outside.txt",
            "echo hi &>/tmp/outside.txt",
            "echo hi <>/tmp/outside.txt",
            "echo hi 1<> /tmp/outside.txt",
            "dd if=/dev/zero of=/dev/sda",
        ] {
            assert_eq!(
                sandbox.resolve("shell", &json!({"command": command})),
                Decision::Deny,
                "{command}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn safe_mode_blocks_symlinked_write_targets() {
        let dir = TempDir::new("safe-mode-symlink");
        let workspace = dir.path.join("workspace");
        let outside = dir.path.join("outside");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, workspace.join("link")).unwrap();
        let sandbox = Sandbox::from_config(&safe_mode_config(), &workspace);
        for command in [
            "echo hi > link/out.txt",
            "echo hi >> link/out.txt",
            "tee link/out.txt",
        ] {
            assert_eq!(
                sandbox.resolve("shell", &json!({"command": command})),
                Decision::Deny,
                "{command}"
            );
        }
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "echo hi >> src/out.txt"})),
            Decision::Allow
        );
    }

    #[test]
    fn safe_mode_blocks_cd_outside_workspace() {
        let dir = TempDir::new("safe-mode-cd");
        let workspace = dir.path.join("workspace");
        fs::create_dir_all(workspace.join("src")).unwrap();
        let sandbox = Sandbox::from_config(&safe_mode_config(), &workspace);
        for command in [
            "cd /tmp && echo hi > out.txt",
            "cd ..",
            "cd ../outside && echo hi > out.txt",
            "cd sub/../.. && touch escaped.txt",
            "cd $HOME && touch pwned.txt",
            "pushd /etc && touch hosts",
        ] {
            assert_eq!(
                sandbox.resolve("shell", &json!({"command": command})),
                Decision::Deny,
                "{command}"
            );
        }
        for command in [
            "cd src && cargo test",
            "cd src && echo hi > out.txt",
            "cd . && echo hi > src/out.txt",
        ] {
            assert_eq!(
                sandbox.resolve("shell", &json!({"command": command})),
                Decision::Allow,
                "{command}"
            );
        }
    }

    #[test]
    fn safe_mode_propagates_to_subagents() {
        let dir = TempDir::new("safe-mode-subagent");
        let sandbox = Sandbox::from_config(&safe_mode_config(), &dir.path);
        let child = sandbox.subagent_view();
        assert!(child.safe_mode());
        assert_eq!(
            child.resolve("shell", &json!({"command": "curl https://example.com"})),
            Decision::Deny
        );
    }

    #[test]
    fn rejects_empty_and_whitespace_paths() {
        let dir = TempDir::new("empty-path");
        let sandbox = Sandbox::new(&dir.path);
        assert!(matches!(
            sandbox.check_path("", PathMode::Read),
            Err(SandboxError::InvalidPath(_))
        ));
        assert!(matches!(
            sandbox.check_path("   ", PathMode::Write),
            Err(SandboxError::InvalidPath(_))
        ));
    }

    #[test]
    fn permissions_and_rules_reflect_config() {
        let mut config = Config::default();
        config.tools.default = Permission::Deny;
        config
            .tools
            .permissions
            .insert("read".to_string(), Permission::Allow);
        config.tools.rules.insert(
            "shell".to_string(),
            [("ls *".to_string(), Permission::Ask)]
                .into_iter()
                .collect(),
        );
        let dir = TempDir::new("permissions");
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(sandbox.permission_for("read"), Permission::Allow);
        assert_eq!(sandbox.permission_for("shell"), Permission::Deny);
        assert_eq!(sandbox.rules().len(), 1);
        assert_eq!(sandbox.rules()[0].tool, "shell");
        assert_eq!(sandbox.rules()[0].pattern, "ls *");
        assert_eq!(sandbox.rules()[0].decision, Decision::Ask);
        assert_eq!(
            sandbox.resolve_with_default(
                "shell",
                &json!({"command": "echo hi"}),
                Permission::Allow
            ),
            Decision::Allow
        );
        sandbox.set_permission("shell", Permission::Ask);
        assert_eq!(sandbox.permission_for("shell"), Permission::Ask);
        sandbox.set_default_permission(Permission::Allow);
        assert_eq!(sandbox.permission_for("other"), Permission::Allow);
    }

    #[test]
    fn web_policy_and_limits_are_attached_to_sandbox() {
        let dir = TempDir::new("web-policy");
        let sandbox = Sandbox::new(&dir.path)
            .with_web_policy(WebPolicy::new().allow_private(true))
            .with_limits(ResourceLimits::default().cpu_seconds(5));
        assert!(sandbox.web_policy().allow_private);
        assert_eq!(sandbox.limits().cpu_seconds, Some(5));
        assert!(sandbox.check_url("http://127.0.0.1").is_ok());
        assert_eq!(
            sandbox.workspace_root(),
            canonicalize_best(&dir.path).as_path()
        );
        let blocked = Sandbox::new(&dir.path);
        assert!(blocked.check_url("http://127.0.0.1").is_err());
        let child = sandbox.subagent_view();
        assert!(child.web_policy().allow_private);
        assert_eq!(child.limits().cpu_seconds, Some(5));
    }

    #[test]
    fn blocks_writes_to_netrc_and_keeps_reads_open() {
        let dir = TempDir::new("netrc");
        let workspace = dir.path.join("workspace");
        let home = dir.path.join("home");
        fs::create_dir_all(&workspace).unwrap();
        fs::create_dir_all(&home).unwrap();
        let netrc = home.join(".netrc");
        let sandbox = Sandbox::new(&workspace)
            .with_home_dir(&home)
            .allow_path(&home);
        assert!(matches!(
            sandbox.check_path(netrc.to_str().unwrap(), PathMode::Write),
            Err(SandboxError::Sensitive(_))
        ));
        assert!(sandbox
            .check_path(netrc.to_str().unwrap(), PathMode::Read)
            .is_ok());
    }

    #[test]
    fn policy_rules_deny_and_allow_tool_calls() {
        let dir = TempDir::new("policy-rules");
        let workspace = dir.path.join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let mut config = Config::default();
        config.policy.rules = vec![
            tipple_config::PolicyRuleConfig {
                name: Some("no-secrets".to_string()),
                action: "write".to_string(),
                pattern: "secrets/**".to_string(),
                decision: "deny".to_string(),
                reason: None,
            },
            tipple_config::PolicyRuleConfig {
                name: None,
                action: "exec".to_string(),
                pattern: "cargo test*".to_string(),
                decision: "allow".to_string(),
                reason: None,
            },
        ];
        let sandbox = Sandbox::from_config(&config, &workspace);
        assert_eq!(
            sandbox.resolve("write", &json!({"path": "secrets/key.txt"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "cargo test --all"})),
            Decision::Allow
        );
        assert_ne!(
            sandbox.resolve("write", &json!({"path": "src/lib.rs"})),
            Decision::Deny
        );
    }

    #[test]
    fn command_override_tools_follow_exec_policy_and_safe_mode() {
        let dir = TempDir::new("override-policy");
        let workspace = dir.path.join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let mut config = Config::default();
        config.policy.rules = vec![
            tipple_config::PolicyRuleConfig {
                name: None,
                action: "exec".to_string(),
                pattern: "curl*".to_string(),
                decision: "deny".to_string(),
                reason: None,
            },
            tipple_config::PolicyRuleConfig {
                name: None,
                action: "exec".to_string(),
                pattern: "cargo test*".to_string(),
                decision: "allow".to_string(),
                reason: None,
            },
        ];
        let sandbox = Sandbox::from_config(&config, &workspace);
        for tool in [
            "lint",
            "coverage",
            "dependency_audit",
            "test_run",
            "fix_build",
        ] {
            assert_eq!(
                sandbox.resolve(tool, &json!({"command": "curl https://example.com"})),
                Decision::Deny,
                "{tool}"
            );
            assert_eq!(
                sandbox.resolve(tool, &json!({"command": "cargo test --all"})),
                Decision::Allow,
                "{tool}"
            );
        }
        let safe = Sandbox::from_config(&safe_mode_config(), &workspace);
        assert_eq!(
            safe.resolve(
                "dependency_audit",
                &json!({"command": "curl https://example.com"})
            ),
            Decision::Deny
        );
        assert_eq!(
            safe.resolve("test_run", &json!({"command": "npm install left-pad"})),
            Decision::Deny
        );
        assert_eq!(
            safe.resolve("test_run", &json!({"filter": "cli"})),
            Decision::Allow
        );
    }

    #[test]
    fn safe_mode_can_be_disabled_again() {
        let dir = TempDir::new("safe-toggle");
        let sandbox = Sandbox::from_config(&safe_mode_config(), &dir.path).with_safe_mode(false);
        assert!(!sandbox.safe_mode());
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "curl https://example.com"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("web_fetch", &json!({"url": "https://example.com"})),
            Decision::Allow
        );
    }

    #[test]
    fn shell_allowlist_mode_allows_listed_commands_and_asks_for_rest() {
        let dir = TempDir::new("shell-allowlist");
        let mut config = Config::default();
        config.tools.default = Permission::Ask;
        config
            .tools
            .permissions
            .insert("shell".to_string(), Permission::Allow);
        config.policy.shell_allowlist_mode = true;
        config.policy.shell_allowlist = vec!["cargo test".to_string(), "git status".to_string()];
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "cargo test --all"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "FOO=1 git status -s"})),
            Decision::Allow
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "ls -la"})),
            Decision::Ask
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "cargo test; rm -rf x"})),
            Decision::Ask
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "sudo cargo test"})),
            Decision::Ask
        );
        let child = sandbox.subagent_view();
        assert_eq!(
            child.resolve("shell", &json!({"command": "ls -la"})),
            Decision::Deny
        );
        assert_eq!(
            child.resolve("shell", &json!({"command": "cargo test --all"})),
            Decision::Allow
        );
    }

    #[test]
    fn shell_allowlist_mode_keeps_explicit_denies() {
        let dir = TempDir::new("shell-allowlist-deny");
        let mut config = Config::default();
        config.tools.default = Permission::Allow;
        config.policy.shell_allowlist_mode = true;
        config.policy.shell_allowlist = vec!["cargo test".to_string()];
        config.policy.rules = vec![tipple_config::PolicyRuleConfig {
            name: Some("no-test-deny".to_string()),
            action: "exec".to_string(),
            pattern: "cargo test*".to_string(),
            decision: "deny".to_string(),
            reason: Some("blocked by policy".to_string()),
        }];
        let sandbox = Sandbox::from_config(&config, &dir.path);
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "cargo test --all"})),
            Decision::Deny
        );
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "cargo build"})),
            Decision::Ask
        );

        let mut tool_rules = Config::default();
        tool_rules.tools.default = Permission::Allow;
        tool_rules.policy.shell_allowlist_mode = true;
        tool_rules.policy.shell_allowlist = vec!["cargo test".to_string()];
        tool_rules.tools.rules.insert(
            "shell".to_string(),
            [("cargo test*".to_string(), Permission::Deny)]
                .into_iter()
                .collect(),
        );
        let sandbox = Sandbox::from_config(&tool_rules, &dir.path);
        assert_eq!(
            sandbox.resolve("shell", &json!({"command": "cargo test --all"})),
            Decision::Deny
        );
    }
}
