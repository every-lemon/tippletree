use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, RwLock};

use serde_json::Value;
use tipple_config::{Config, Permission};

use crate::error::SandboxError;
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
    grants: Mutex<Vec<Rule>>,
    limits: ResourceLimits,
    ask_as_deny: bool,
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
            grants: Mutex::new(Vec::new()),
            limits: ResourceLimits::default(),
            ask_as_deny: false,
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
            grants: Mutex::new(self.grants.lock().unwrap().clone()),
            limits: self.limits,
            ask_as_deny: true,
            web: self.web.clone(),
        }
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
        let mut sandbox = Self::new(workspace_root);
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
        sandbox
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
        let allowed = self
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
                return Some("writes to the tippletree config file are forbidden".to_string());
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
        std::env::vars()
            .filter(|(key, _)| Self::env_allowed(key))
            .collect()
    }

    pub fn env_var_names() -> Vec<String> {
        let mut names: Vec<String> = std::env::vars()
            .map(|(key, _)| key)
            .filter(|key| !Self::env_allowed(key))
            .collect();
        names.sort();
        names
    }
}

pub fn kill_process_group(pid: u32) {
    unsafe {
        libc::kill(-(pid as i32), libc::SIGKILL);
    }
}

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
        "shell" => {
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
}
