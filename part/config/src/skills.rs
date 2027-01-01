use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use crate::frontmatter::parse_document;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillDefinition {
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub source: PathBuf,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillLoadReport {
    pub skills: Vec<SkillDefinition>,
    pub warnings: Vec<String>,
}

impl SkillLoadReport {
    pub fn get(&self, name: &str) -> Option<&SkillDefinition> {
        self.skills.iter().find(|skill| skill.name == name)
    }

    pub fn prompt_listing(&self) -> String {
        if self.skills.is_empty() {
            return String::new();
        }
        let mut listing =
            String::from("Available skills (use the skill tool to load one by name):");
        for skill in &self.skills {
            listing.push_str(&format!("\n- {}: {}", skill.name, skill.description.trim()));
        }
        listing
    }
}

#[derive(Debug, Clone)]
pub struct SkillLoader {
    config_dir: PathBuf,
    cwd: PathBuf,
}

impl SkillLoader {
    pub fn new(home: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        let config_dir = home.into().join(".config").join("tippletree");
        Self {
            config_dir,
            cwd: cwd.into(),
        }
    }

    pub fn from_env(cwd: impl Into<PathBuf>) -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        Self {
            config_dir: base.join("tippletree"),
            cwd: cwd.into(),
        }
    }

    pub fn from_config_dir(config_dir: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: config_dir.into(),
            cwd: cwd.into(),
        }
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn global_dir(&self) -> PathBuf {
        self.config_dir.join("skills")
    }

    pub fn project_dir(&self) -> PathBuf {
        self.cwd.join(".tippletree").join("skills")
    }

    pub fn load(&self) -> SkillLoadReport {
        let mut warnings = Vec::new();
        let mut skills: BTreeMap<String, SkillDefinition> = BTreeMap::new();
        self.load_dir(&self.global_dir(), &mut skills, &mut warnings);
        self.load_plugin_skills(&mut skills, &mut warnings);
        self.load_dir(&self.project_dir(), &mut skills, &mut warnings);
        SkillLoadReport {
            skills: skills.into_values().collect(),
            warnings,
        }
    }

    fn load_plugin_skills(
        &self,
        skills: &mut BTreeMap<String, SkillDefinition>,
        warnings: &mut Vec<String>,
    ) {
        let config_dir = self.config_dir.clone();
        let registry = crate::plugins::InstallRegistry::load(&config_dir);
        for (name, record) in &registry.plugins {
            if !record.enabled {
                continue;
            }
            let plugin_dir = config_dir.join(crate::plugins::PLUGINS_DIR).join(name);
            let manifest = match crate::plugins::PluginManifest::load(&plugin_dir) {
                Ok(manifest) => manifest,
                Err(message) => {
                    warnings.push(format!("plugin {name}: {message}"));
                    continue;
                }
            };
            if manifest.name != *name {
                warnings.push(format!(
                    "plugin {name}: manifest name `{}` does not match its folder",
                    manifest.name
                ));
                continue;
            }
            match manifest.skills_dir(&plugin_dir) {
                Some(Ok(dir)) => self.load_dir(&dir, skills, warnings),
                Some(Err(message)) => warnings.push(format!("plugin {name}: {message}")),
                None => {}
            }
        }
    }

    fn load_dir(
        &self,
        dir: &Path,
        skills: &mut BTreeMap<String, SkillDefinition>,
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
            .filter(|path| path.is_dir())
            .collect();
        paths.sort();
        for path in paths {
            let file = path.join("SKILL.md");
            if !file.exists() {
                warnings.push(format!("{}: missing SKILL.md", path.display()));
                continue;
            }
            match load_skill_file(&file) {
                Ok(skill) => {
                    skills.insert(skill.name.clone(), skill);
                }
                Err(message) => warnings.push(format!("{}: {message}", file.display())),
            }
        }
    }
}

pub fn load_skill_file(path: &Path) -> Result<SkillDefinition, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("read failed: {err}"))?;
    let fallback_name = path
        .parent()
        .and_then(|parent| parent.file_name())
        .and_then(|name| name.to_str())
        .unwrap_or("");
    parse_skill(&text, fallback_name, path)
}

pub fn parse_skill(
    text: &str,
    fallback_name: &str,
    source: &Path,
) -> Result<SkillDefinition, String> {
    let (front, body) = parse_document(text)?;
    let name = front
        .scalar("name")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback_name)
        .trim()
        .to_string();
    if name.is_empty() {
        return Err("skill needs a name".to_string());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("invalid skill name: {name}"));
    }
    let description = front
        .scalar("description")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "skill needs a description".to_string())?
        .to_string();
    if body.trim().is_empty() {
        return Err("skill has no instructions".to_string());
    }
    Ok(SkillDefinition {
        name,
        description,
        instructions: body.trim().to_string(),
        source: source.to_path_buf(),
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillInvocation {
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub source: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillError {
    Unknown(String),
}

impl fmt::Display for SkillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(name) => write!(f, "unknown skill: {name}"),
        }
    }
}

impl std::error::Error for SkillError {}

#[derive(Debug, Clone, Default)]
pub struct SkillResolver {
    skills: BTreeMap<String, SkillDefinition>,
}

impl SkillResolver {
    pub fn load(home: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        Self::from_report(SkillLoader::new(home, cwd).load())
    }

    pub fn from_env(cwd: impl Into<PathBuf>) -> Self {
        Self::from_report(SkillLoader::from_env(cwd).load())
    }

    pub fn from_report(report: SkillLoadReport) -> Self {
        let skills = report
            .skills
            .into_iter()
            .map(|skill| (skill.name.clone(), skill))
            .collect();
        Self { skills }
    }

    pub fn from_skills(skills: Vec<SkillDefinition>) -> Self {
        Self {
            skills: skills
                .into_iter()
                .map(|skill| (skill.name.clone(), skill))
                .collect(),
        }
    }

    pub fn list(&self) -> Vec<SkillDefinition> {
        self.skills.values().cloned().collect()
    }

    pub fn names(&self) -> Vec<String> {
        self.skills.keys().cloned().collect()
    }

    pub fn get(&self, name: &str) -> Option<&SkillDefinition> {
        self.skills.get(name)
    }

    pub fn expand(&self, name: &str) -> Result<String, SkillError> {
        let skill = self
            .skills
            .get(name)
            .ok_or_else(|| SkillError::Unknown(name.to_string()))?;
        Ok(format!(
            "# Skill: {}\n\n{}\n\n{}",
            skill.name, skill.description, skill.instructions
        ))
    }

    pub fn resolve(&self, name: &str) -> Result<SkillInvocation, SkillError> {
        let skill = self
            .skills
            .get(name)
            .ok_or_else(|| SkillError::Unknown(name.to_string()))?;
        Ok(SkillInvocation {
            name: skill.name.clone(),
            description: skill.description.clone(),
            instructions: skill.instructions.clone(),
            source: skill.source.clone(),
        })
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
                .join(format!("tipple-skills-{label}-{}-{id}", std::process::id()));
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

    fn write_skill(dir: &Path, name: &str, content: &str) {
        let folder = dir.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("SKILL.md"), content).unwrap();
    }

    #[test]
    fn discovers_project_over_global_and_reports_malformed() {
        let root = TempDir::new("precedence");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let global = home.join(".config").join("tippletree").join("skills");
        let project = cwd.join(".tippletree").join("skills");
        write_skill(
            &global,
            "deploy",
            "---\nname: deploy\ndescription: global deploy\n---\nglobal steps\n",
        );
        write_skill(
            &global,
            "review",
            "---\nname: review\ndescription: code review\n---\nreview steps\n",
        );
        write_skill(
            &project,
            "deploy",
            "---\nname: deploy\ndescription: project deploy\n---\nproject steps\n",
        );
        write_skill(&project, "broken", "no frontmatter");
        write_skill(&project, "nodesc", "---\nname: nodesc\n---\nbody\n");
        fs::create_dir_all(project.join("empty")).unwrap();
        let report = SkillLoader::new(&home, &cwd).load();
        assert_eq!(report.skills.len(), 2);
        assert_eq!(report.get("deploy").unwrap().description, "project deploy");
        assert_eq!(report.get("deploy").unwrap().instructions, "project steps");
        assert!(report.get("review").is_some());
        assert_eq!(report.warnings.len(), 3);
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("broken")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("nodesc")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("empty")));
    }

    #[test]
    fn resolver_lists_and_expands_skills() {
        let root = TempDir::new("resolver");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let project = cwd.join(".tippletree").join("skills");
        write_skill(
            &project,
            "deploy",
            "---\nname: deploy\ndescription: deploy app\n---\nRun the deploy steps.\n",
        );
        let resolver = SkillResolver::load(&home, &cwd);
        assert_eq!(resolver.names(), vec!["deploy".to_string()]);
        let invocation = resolver.resolve("deploy").unwrap();
        assert_eq!(invocation.description, "deploy app");
        assert!(invocation.instructions.contains("Run the deploy steps."));
        let expanded = resolver.expand("deploy").unwrap();
        assert!(expanded.contains("# Skill: deploy"));
        assert!(resolver.expand("missing").is_err());
        let report = SkillLoader::new(&home, &cwd).load();
        let listing = report.prompt_listing();
        assert!(listing.contains("deploy"));
        assert!(listing.contains("deploy app"));
    }

    #[test]
    fn plugin_skills_load_when_enabled_and_report_plugin_problems() {
        let root = TempDir::new("plugins");
        let config_dir = root.path.join("config");
        let cwd = root.path.join("project");
        write_skill(
            &config_dir.join("skills"),
            "shared",
            "---\nname: shared\ndescription: global shared\n---\nglobal steps\n",
        );
        let plugins = config_dir.join("plugins");
        let good = plugins.join("good");
        fs::create_dir_all(good.join("skills").join("shared")).unwrap();
        fs::write(
            good.join(".tipple-plugin.toml"),
            "name = \"good\"\nversion = \"1.0.0\"\ndescription = \"good plugin\"\nskills = \"skills\"\n",
        )
        .unwrap();
        fs::write(
            good.join("skills").join("shared").join("SKILL.md"),
            "---\nname: shared\ndescription: plugin shared\n---\nplugin steps\n",
        )
        .unwrap();
        let disabled = plugins.join("off");
        fs::create_dir_all(disabled.join("skills").join("dormant")).unwrap();
        fs::write(
            disabled.join(".tipple-plugin.toml"),
            "name = \"off\"\nversion = \"1.0.0\"\nskills = \"skills\"\n",
        )
        .unwrap();
        fs::write(
            disabled.join("skills").join("dormant").join("SKILL.md"),
            "---\nname: dormant\ndescription: dormant skill\n---\nnothing\n",
        )
        .unwrap();
        let mismatch = plugins.join("mismatch");
        fs::create_dir_all(&mismatch).unwrap();
        fs::write(
            mismatch.join(".tipple-plugin.toml"),
            "name = \"other\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(
            config_dir.join("installed.json"),
            serde_json::json!({
                "plugins": {
                    "good": {"source": "local", "commit": "abc", "enabled": true, "version": "1.0.0"},
                    "off": {"source": "local", "commit": "abc", "enabled": false, "version": "1.0.0"},
                    "mismatch": {"source": "local", "commit": "abc", "enabled": true, "version": "1.0.0"},
                    "missing": {"source": "local", "commit": "abc", "enabled": true, "version": "1.0.0"}
                }
            })
            .to_string(),
        )
        .unwrap();
        let report = SkillLoader::from_config_dir(&config_dir, &cwd).load();
        assert_eq!(report.skills.len(), 1);
        let shared = report.get("shared").unwrap();
        assert_eq!(shared.description, "plugin shared");
        assert_eq!(shared.instructions, "plugin steps");
        assert!(!report
            .warnings
            .iter()
            .any(|warning| warning.contains("plugin off")));
        assert!(!report
            .warnings
            .iter()
            .any(|warning| warning.contains("dormant")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("plugin mismatch")
                && warning.contains("does not match its folder")));
        assert!(report
            .warnings
            .iter()
            .any(|warning| warning.contains("plugin missing")));
    }

    #[test]
    fn parse_skill_validates_names_and_instructions() {
        let source = PathBuf::from("/tmp/skills/deploy/SKILL.md");
        let skill = parse_skill(
            "---\ndescription: deploy app\n---\nsteps\n",
            "deploy",
            &source,
        )
        .unwrap();
        assert_eq!(skill.name, "deploy");
        assert_eq!(skill.description, "deploy app");
        assert_eq!(skill.instructions, "steps");
        assert_eq!(skill.source, source);
        let error = parse_skill(
            "---\nname: bad name!\ndescription: x\n---\nsteps\n",
            "fallback",
            &source,
        )
        .unwrap_err();
        assert!(error.contains("invalid skill name"), "{error}");
        let error =
            parse_skill("---\ndescription: x\n---\nsteps\n", "bad name", &source).unwrap_err();
        assert!(error.contains("invalid skill name"), "{error}");
        let error = parse_skill("---\ndescription: x\n---\n   \n", "deploy", &source).unwrap_err();
        assert!(error.contains("no instructions"), "{error}");
        let error = parse_skill("---\nname: deploy\n---\nsteps\n", "deploy", &source).unwrap_err();
        assert!(error.contains("needs a description"), "{error}");
        assert!(parse_skill("no frontmatter", "deploy", &source).is_err());
    }

    #[test]
    fn loader_paths_follow_the_config_dir_and_cwd() {
        let root = TempDir::new("paths");
        let config_dir = root.path.join("cfg");
        let cwd = root.path.join("work");
        let loader = SkillLoader::from_config_dir(&config_dir, &cwd);
        assert_eq!(loader.config_dir(), config_dir.as_path());
        assert_eq!(loader.global_dir(), config_dir.join("skills"));
        assert_eq!(loader.project_dir(), cwd.join(".tippletree").join("skills"));
        let report = loader.load();
        assert!(report.skills.is_empty());
        assert!(report.warnings.is_empty());
        assert_eq!(report.prompt_listing(), "");
        let skill = parse_skill(
            "---\ndescription: deploy app\n---\nsteps\n",
            "deploy",
            &cwd.join("SKILL.md"),
        )
        .unwrap();
        let resolver = SkillResolver::from_skills(vec![skill.clone()]);
        assert_eq!(resolver.names(), vec!["deploy".to_string()]);
        assert!(resolver.get("missing").is_none());
        let from_report = SkillResolver::from_report(SkillLoadReport {
            skills: vec![skill],
            warnings: Vec::new(),
        });
        assert!(from_report.get("deploy").is_some());
    }
}
