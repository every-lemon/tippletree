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
    pub tools: Option<Vec<String>>,
    pub permissions: BTreeMap<String, Permission>,
    pub mode: AgentMode,
    pub prompt: String,
    pub source: PathBuf,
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
        let mut agents: BTreeMap<String, AgentDefinition> = BTreeMap::new();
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
        assert_eq!(report.agents.len(), 2);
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
        assert_eq!(report.agents.len(), 1);
        assert_eq!(report.agents[0].name, "good");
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
        assert_eq!(report.agents.len(), 1);
        assert_eq!(report.agents[0].description, "first");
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
        assert_eq!(report.agents[0].name, "scout");
    }
}
