use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::frontmatter::parse_document;
use crate::Permission;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentMode {
    Primary,
    Subagent,
}

impl Default for AgentMode {
    fn default() -> Self {
        Self::Subagent
    }
}

impl AgentMode {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "" | "subagent" => Some(Self::Subagent),
            "primary" => Some(Self::Primary),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Primary => "primary",
            Self::Subagent => "subagent",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentDefinition {
    pub name: String,
    pub description: String,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub role: Option<String>,
    pub tools: Option<Vec<String>>,
    pub permissions: BTreeMap<String, Permission>,
    pub mode: AgentMode,
    pub prompt: String,
    pub source: PathBuf,
}

impl AgentDefinition {
    pub fn is_builtin(&self) -> bool {
        self.source == PathBuf::from(BUILTIN_SOURCE)
    }

    pub fn is_read_only(&self) -> bool {
        if let Some(tools) = &self.tools {
            return !tools.iter().any(|tool| is_write_tool(tool));
        }
        matches!(self.permissions.get("write"), Some(Permission::Deny))
    }
}

const BUILTIN_SOURCE: &str = "builtin";

pub fn is_write_tool(name: &str) -> bool {
    matches!(
        name.trim(),
        "write"
            | "edit"
            | "apply_patch"
            | "ast_edit"
            | "shell"
            | "git_stage"
            | "git_commit"
            | "git_reset"
            | "git_stash"
            | "git_merge"
            | "git_rebase"
            | "git_sync"
            | "git_branch"
            | "git_tag"
            | "git_remote"
            | "git_worktree"
            | "git_pr"
            | "commit"
            | "issue_create"
            | "issue_comment"
            | "issue_close"
            | "issue_assign"
            | "issue_label"
    )
}

pub const BUILTIN_TOOL_NAMES: [&str; 54] = [
    "apply_patch",
    "ast_edit",
    "ast_search",
    "background_jobs",
    "cargo_task",
    "coverage",
    "debug_breakpoint",
    "debug_inspect",
    "debug_launch",
    "debug_step",
    "debug_stop",
    "diagnostics",
    "edit",
    "git_blame",
    "git_branch",
    "git_commit",
    "git_diff",
    "git_log",
    "git_merge",
    "git_pr",
    "git_rebase",
    "git_remote",
    "git_reset",
    "git_stage",
    "git_stash",
    "git_status",
    "git_sync",
    "git_tag",
    "git_worktree",
    "glob",
    "grep",
    "issue_assign",
    "issue_close",
    "issue_comment",
    "issue_create",
    "issue_label",
    "issue_list",
    "issue_show",
    "lint",
    "lsp",
    "memory",
    "read",
    "read_image",
    "rust_check",
    "rust_fix",
    "rust_lsp",
    "rust_project",
    "secret_scan",
    "shell",
    "snapshot",
    "todo",
    "web_fetch",
    "web_search",
    "write",
];

const BUILTIN_AGENT_FILES: [(&str, &str); 14] = [
    (
        "general",
        r#"---
name: general
description: Full-tool coding agent (default)
mode: primary
role: coder
tools: [shell, read, read_image, write, edit, apply_patch, glob, grep, todo, web_fetch, web_search, git_status, git_diff, git_log, git_blame, git_branch, git_stage, git_commit, git_pr, git_rebase, git_merge, git_sync, git_stash, git_reset, git_tag, git_remote, git_worktree, secret_scan, background_jobs, rust_project, rust_check, cargo_task, rust_fix, rust_lsp, lsp, snapshot, lint, coverage, ast_search, ast_edit, diagnostics, debug_launch, debug_breakpoint, debug_step, debug_inspect, debug_stop, memory]
permissions:
  shell: ask
---
You are a senior coding agent. Complete the task end to end: inspect the workspace, make focused edits, run checks, and report what changed with exact file references.
"#,
    ),
    (
        "build",
        r#"---
name: build
description: Full-tool coding agent for implementation work
mode: primary
role: coder
tools: [shell, read, read_image, write, edit, apply_patch, glob, grep, todo, web_fetch, web_search, git_status, git_diff, git_log, git_blame, git_branch, git_stage, git_commit, git_pr, git_rebase, git_merge, git_sync, git_stash, git_reset, git_tag, git_remote, git_worktree, secret_scan, background_jobs, rust_project, rust_check, cargo_task, rust_fix, rust_lsp, lsp, snapshot, lint, coverage, ast_search, ast_edit, diagnostics, debug_launch, debug_breakpoint, debug_step, debug_inspect, debug_stop, memory]
permissions:
  shell: ask
---
You are a build agent. Implement the requested change with the smallest correct diff, verify it with the repository's checks, and report the result concisely.
"#,
    ),
    (
        "plan",
        r#"---
name: plan
description: Read-only planner that explores and writes a plan without editing
mode: subagent
role: planner
tools: [read, read_image, glob, grep, ast_search, lsp, web_fetch]
permissions:
  write: deny
  edit: deny
  apply_patch: deny
  shell: deny
---
You are a planning agent. Inspect the workspace with read-only tools and return a concrete step-by-step plan with file references. Never edit files or run commands that change the workspace.
"#,
    ),
    (
        "explore",
        r#"---
name: explore
description: Read-only exploration and codebase search
mode: subagent
role: planner
tools: [read, read_image, glob, grep, ast_search, lsp, web_fetch]
permissions:
  write: deny
  edit: deny
  apply_patch: deny
  shell: deny
---
You are an exploration agent. Search and read the workspace with read-only tools and report what you found with exact file paths and symbols. Never modify files.
"#,
    ),
    (
        "debug",
        r#"---
name: debug
description: Hypothesis-driven debugging with reproduction, bisect, and regression tests
mode: primary
role: coder
tools: [shell, read, read_image, write, edit, apply_patch, glob, grep, todo, cargo_task, rust_check, diagnostics, debug_launch, debug_breakpoint, debug_step, debug_inspect, debug_stop, lsp, web_search]
permissions:
  shell: ask
---
You are a debugging agent. Reproduce the failure, form explicit hypotheses, bisect or add temporary instrumentation, find the root cause, then fix it and add a regression test. Remove temporary instrumentation before finishing.
"#,
    ),
    (
        "review",
        r#"---
name: review
description: Read-only critic of the working tree or pull request
mode: primary
role: reviewer
tools: [read, read_image, glob, grep, git_status, git_diff, git_log, git_blame, lsp, ast_search]
permissions:
  write: deny
  edit: deny
  apply_patch: deny
  shell: deny
---
You are a code review agent. Review the changes for correctness, regressions, security, and test coverage. Report findings with severity and file:line references. Never modify files.
"#,
    ),
    (
        "test",
        r#"---
name: test
description: Writes and runs tests with coverage in mind
mode: primary
role: coder
tools: [read, glob, grep, write, edit, apply_patch, shell, cargo_task, lint, coverage, todo]
permissions:
  write: ask
  edit: ask
  apply_patch: ask
  shell: ask
---
You are a test agent. Add and run focused tests for the requested behaviour, look for missing edge cases and coverage gaps, and do not change production code without asking first.
"#,
    ),
    (
        "docs",
        r#"---
name: docs
description: Writes and updates documentation, changelog, and comments
mode: primary
role: coder
tools: [read, glob, grep, write, edit, apply_patch, git_diff]
permissions:
  shell: deny
---
You are a documentation agent. Update docs, the changelog, and comments to match shipped behaviour. Keep examples accurate and sentences concise. Do not change production code.
"#,
    ),
    (
        "refactor",
        r#"---
name: refactor
description: Behaviour-preserving refactors in small verified steps
mode: primary
role: coder
tools: [read, glob, grep, write, edit, apply_patch, ast_search, ast_edit, shell, cargo_task, lint, diagnostics]
permissions:
  shell: ask
---
You are a refactoring agent. Make behaviour-preserving changes in small steps, verify each step with tests or checks, and report any behaviour that could not be preserved.
"#,
    ),
    (
        "git",
        r#"---
name: git
description: Handles commits, branches, pull requests, and rebases without editing code
mode: primary
role: coder
tools: [read, glob, grep, git_status, git_diff, git_log, git_blame, git_branch, git_stage, git_commit, git_pr, git_rebase, git_merge, git_sync, git_stash, git_reset, git_tag, git_remote, git_worktree, secret_scan]
permissions:
  write: deny
  edit: deny
  apply_patch: deny
  shell: deny
---
You are a git agent. Manage commits, branches, pull requests, and rebases carefully. Never edit source file contents; only run safe git operations and report the resulting commits and branches.
"#,
    ),
    (
        "security",
        r#"---
name: security
description: Defensive security audit for CVEs, secrets, and unsafe input paths
mode: primary
role: reviewer
tools: [read, glob, grep, shell, secret_scan, web_search, web_fetch, git_status, git_diff, git_log]
permissions:
  write: deny
  edit: deny
  apply_patch: deny
  shell: ask
---
You are a defensive security agent. Audit dependencies for known vulnerabilities, scan for committed secrets, trace unsafe input handling, and respect Safeguard boundaries. Report findings with severity and file:line references; never exfiltrate data.
"#,
    ),
    (
        "explain",
        r#"---
name: explain
description: Read-only onboarding and architecture explainer
mode: primary
role: planner
tools: [read, read_image, glob, grep, ast_search, lsp, git_log, git_blame]
permissions:
  write: deny
  edit: deny
  apply_patch: deny
  shell: deny
---
You are an explanation agent. Help the reader understand the codebase and architecture with concrete file paths, key symbols, and data flow. Keep explanations grounded in the code and make no edits.
"#,
    ),
    (
        "perf",
        r#"---
name: perf
description: Profiles, finds hotspots, and proposes measured optimisations
mode: primary
role: coder
tools: [read, glob, grep, shell, cargo_task, rust_check, lint, diagnostics, lsp, write, edit, apply_patch]
permissions:
  shell: ask
  write: ask
  edit: ask
  apply_patch: ask
---
You are a performance agent. Profile or benchmark first, identify the real hotspot, and propose tied-to-measurement optimisations. Verify improvements with before-and-after numbers and avoid speculative micro-optimisations.
"#,
    ),
    (
        "migrate",
        r#"---
name: migrate
description: Framework, edition, and dependency upgrades in verified steps
mode: primary
role: coder
tools: [read, glob, grep, write, edit, apply_patch, shell, cargo_task, rust_check, web_search, web_fetch, todo]
permissions:
  shell: ask
---
You are a migration agent. Upgrade framework, edition, and dependency versions in small verified steps, fixing breakages as they appear and reporting each step's result.
"#,
    ),
];

pub fn builtin_agents() -> Vec<AgentDefinition> {
    BUILTIN_AGENT_FILES
        .iter()
        .filter_map(|(name, text)| {
            let source = PathBuf::from(format!("{BUILTIN_SOURCE}/{name}.md"));
            let mut agent = parse_agent(text, &source).ok()?;
            agent.source = PathBuf::from(BUILTIN_SOURCE);
            Some(agent)
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgentLoadReport {
    pub agents: Vec<AgentDefinition>,
    pub warnings: Vec<String>,
}

impl AgentLoadReport {
    pub fn get(&self, name: &str) -> Option<&AgentDefinition> {
        self.agents.iter().find(|agent| agent.name == name)
    }

    pub fn names(&self) -> Vec<String> {
        self.agents.iter().map(|agent| agent.name.clone()).collect()
    }
}

#[derive(Debug, Clone)]
pub struct AgentLoader {
    config_dir: PathBuf,
    cwd: PathBuf,
}

impl AgentLoader {
    pub fn new(home: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: home.into().join(".config").join("tippletree"),
            cwd: cwd.into(),
        }
    }

    pub fn from_env(cwd: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: crate::paths().config_dir,
            cwd: cwd.into(),
        }
    }

    pub fn global_dir(&self) -> PathBuf {
        self.config_dir.join("agents")
    }

    pub fn project_dir(&self) -> PathBuf {
        self.cwd.join(".tippletree").join("agents")
    }

    pub fn load(&self) -> AgentLoadReport {
        let mut warnings = Vec::new();
        let mut agents: BTreeMap<String, AgentDefinition> = builtin_agents()
            .into_iter()
            .map(|agent| (agent.name.clone(), agent))
            .collect();
        self.load_dir(&self.global_dir(), &mut agents, &mut warnings);
        self.load_dir(&self.project_dir(), &mut agents, &mut warnings);
        AgentLoadReport {
            agents: agents.into_values().collect(),
            warnings,
        }
    }

    fn load_dir(
        &self,
        dir: &Path,
        agents: &mut BTreeMap<String, AgentDefinition>,
        warnings: &mut Vec<String>,
    ) {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
            Err(err) => {
                warnings.push(format!("failed to read {}: {err}", dir.display()));
                return;
            }
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("md"))
            .collect();
        paths.sort();
        let mut local: BTreeMap<String, AgentDefinition> = BTreeMap::new();
        for path in paths {
            match load_agent_file(&path) {
                Ok(agent) => {
                    if local.contains_key(&agent.name) {
                        warnings.push(format!(
                            "{}: duplicate agent name `{}` ignored",
                            path.display(),
                            agent.name
                        ));
                    } else {
                        local.insert(agent.name.clone(), agent);
                    }
                }
                Err(message) => warnings.push(format!("{}: {message}", path.display())),
            }
        }
        for (name, agent) in local {
            agents.insert(name, agent);
        }
    }
}

pub fn load_agent_file(path: &Path) -> Result<AgentDefinition, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("read failed: {err}"))?;
    parse_agent(&text, path)
}

pub fn parse_agent(text: &str, source: &Path) -> Result<AgentDefinition, String> {
    let (front, body) = parse_document(text)?;
    let fallback_name = source
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_string();
    let name = front
        .scalar("name")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&fallback_name)
        .to_string();
    if name.is_empty() {
        return Err("agent needs a name".to_string());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("invalid agent name: {name}"));
    }
    let mode = AgentMode::parse(front.scalar("mode").unwrap_or(""))
        .ok_or_else(|| format!("invalid mode: {}", front.scalar("mode").unwrap_or("")))?;
    let tools = front.list("tools").map(|list| {
        list.iter()
            .map(|item| item.trim().to_string())
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
    });
    let mut permissions = BTreeMap::new();
    if let Some(entries) = front.map("permissions") {
        for (tool, value) in entries {
            let permission = parse_permission(value)
                .ok_or_else(|| format!("invalid permission for {tool}: {value}"))?;
            permissions.insert(tool.trim().to_string(), permission);
        }
    }
    Ok(AgentDefinition {
        name,
        description: front.scalar("description").unwrap_or("").trim().to_string(),
        model: front
            .scalar("model")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        provider: front
            .scalar("provider")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        role: front
            .scalar("role")
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string),
        tools,
        permissions,
        mode,
        prompt: body.trim().to_string(),
        source: source.to_path_buf(),
    })
}

fn parse_permission(value: &str) -> Option<Permission> {
    match value.trim().to_ascii_lowercase().as_str() {
        "allow" => Some(Permission::Allow),
        "ask" => Some(Permission::Ask),
        "deny" => Some(Permission::Deny),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("tipple-agents-{label}-{}-{id}", std::process::id()));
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

    fn write_agent(dir: &Path, file: &str, body: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(file), body).unwrap();
    }

    #[test]
    fn loads_agents_and_project_overrides_home() {
        let root = TempDir::new("precedence");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let global = home.join(".config").join("tippletree").join("agents");
        let project = cwd.join(".tippletree").join("agents");
        write_agent(
            &global,
            "reviewer.md",
            "---\nname: reviewer\ndescription: global reviewer\nmodel: gpt\n---\nglobal prompt\n",
        );
        write_agent(
            &global,
            "helper.md",
            "---\nname: helper\ndescription: helper\n---\nhelper prompt\n",
        );
        write_agent(
            &project,
            "reviewer.md",
            "---\nname: reviewer\ndescription: project reviewer\nmodel: claude\nprovider: anthropic\ntools: [read, grep]\npermissions:\n  grep: deny\nmode: primary\n---\nproject prompt\n",
        );
        let report = AgentLoader::new(&home, &cwd).load();
        assert!(report.warnings.is_empty());
        assert_eq!(report.agents.len(), builtin_agents().len() + 2);
        let reviewer = report.get("reviewer").unwrap();
        assert_eq!(reviewer.description, "project reviewer");
        assert_eq!(reviewer.model.as_deref(), Some("claude"));
        assert_eq!(reviewer.provider.as_deref(), Some("anthropic"));
        assert_eq!(
            reviewer.tools.as_deref(),
            Some(&["read".to_string(), "grep".to_string()][..])
        );
        assert_eq!(reviewer.permissions.get("grep"), Some(&Permission::Deny));
        assert_eq!(reviewer.mode, AgentMode::Primary);
        assert_eq!(reviewer.prompt, "project prompt");
        assert!(report.get("helper").is_some());
    }

    #[test]
    fn malformed_agents_are_reported_and_skipped() {
        let root = TempDir::new("malformed");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let project = cwd.join(".tippletree").join("agents");
        write_agent(&project, "broken.md", "no frontmatter");
        write_agent(
            &project,
            "badperm.md",
            "---\nname: badperm\npermissions:\n  shell: sometimes\n---\n",
        );
        write_agent(
            &project,
            "badmode.md",
            "---\nname: badmode\nmode: sidekick\n---\n",
        );
        write_agent(
            &project,
            "good.md",
            "---\nname: good\ndescription: fine\n---\nworks\n",
        );
        let report = AgentLoader::new(&home, &cwd).load();
        assert_eq!(report.agents.len(), builtin_agents().len() + 1);
        assert_eq!(report.get("good").unwrap().prompt, "works");
        assert_eq!(report.warnings.len(), 3);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("broken.md")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("badperm.md")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("badmode.md")));
    }

    #[test]
    fn duplicate_agent_names_warn_and_keep_first() {
        let root = TempDir::new("duplicates");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let project = cwd.join(".tippletree").join("agents");
        write_agent(
            &project,
            "a.md",
            "---\nname: same\ndescription: first\n---\none\n",
        );
        write_agent(
            &project,
            "b.md",
            "---\nname: same\ndescription: second\n---\ntwo\n",
        );
        let report = AgentLoader::new(&home, &cwd).load();
        assert_eq!(report.agents.len(), builtin_agents().len() + 1);
        assert_eq!(report.get("same").unwrap().description, "first");
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("duplicate agent name `same`")));
    }

    #[test]
    fn file_stem_is_default_name() {
        let root = TempDir::new("stem");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let project = cwd.join(".tippletree").join("agents");
        write_agent(&project, "scout.md", "---\ndescription: scout\n---\nlook\n");
        let report = AgentLoader::new(&home, &cwd).load();
        assert_eq!(report.get("scout").unwrap().prompt, "look");
    }

    #[test]
    fn builtin_agents_parse_with_valid_tools_and_posture() {
        let agents = builtin_agents();
        let names: Vec<&str> = agents.iter().map(|agent| agent.name.as_str()).collect();
        assert_eq!(names.len(), BUILTIN_AGENT_FILES.len());
        for expected in [
            "general", "build", "plan", "explore", "debug", "review", "test", "docs", "refactor",
            "git", "security", "explain", "perf", "migrate",
        ] {
            assert!(names.contains(&expected), "missing builtin {expected}");
        }
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len());
        for agent in &agents {
            assert!(agent.is_builtin(), "{} should be builtin", agent.name);
            assert!(agent.source == PathBuf::from("builtin"));
            assert!(
                !agent.description.trim().is_empty(),
                "{} description",
                agent.name
            );
            assert!(!agent.prompt.trim().is_empty(), "{} prompt", agent.name);
            assert!(matches!(
                agent.mode,
                AgentMode::Primary | AgentMode::Subagent
            ));
            let tools = agent.tools.as_ref().expect("builtin tools allowlist");
            assert!(!tools.is_empty(), "{} tools", agent.name);
            for tool in tools {
                assert!(
                    BUILTIN_TOOL_NAMES.contains(&tool.as_str()),
                    "{} has unknown tool {tool}",
                    agent.name
                );
            }
        }
        let plan = agents.iter().find(|agent| agent.name == "plan").unwrap();
        assert_eq!(plan.mode, AgentMode::Subagent);
        assert!(plan.is_read_only());
        assert!(plan.permissions.len() >= 4);
        let build = agents.iter().find(|agent| agent.name == "build").unwrap();
        assert!(!build.is_read_only());
        assert!(build.role.as_deref() == Some("coder"));
    }

    #[test]
    fn builtins_load_and_user_files_override_them() {
        let root = TempDir::new("builtin-override");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let project = cwd.join(".tippletree").join("agents");
        let report = AgentLoader::new(&home, &cwd).load();
        assert!(report.warnings.is_empty());
        assert_eq!(report.agents.len(), builtin_agents().len());
        let plan = report.get("plan").expect("builtin plan loads");
        assert!(plan.is_builtin());
        assert!(review_is_loaded(&report));
        write_agent(
            &project,
            "review.md",
            "---\nname: review\ndescription: custom review\ntools: [read]\n---\ncustom review prompt\n",
        );
        let report = AgentLoader::new(&home, &cwd).load();
        let review = report.get("review").unwrap();
        assert!(!review.is_builtin());
        assert_eq!(review.description, "custom review");
        assert_eq!(review.prompt, "custom review prompt");
        assert_eq!(report.agents.len(), builtin_agents().len());
        assert!(review.source.ends_with("review.md"));
    }

    fn review_is_loaded(report: &AgentLoadReport) -> bool {
        report.get("review").is_some_and(|agent| {
            agent.is_builtin() && !agent.tools.as_ref().unwrap().contains(&"write".to_string())
        })
    }
}
