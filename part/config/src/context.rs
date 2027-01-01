use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContextScope {
    Global,
    Project,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextDocument {
    pub path: PathBuf,
    pub content: String,
    pub scope: ContextScope,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContextBundle {
    pub documents: Vec<ContextDocument>,
    pub system_prompt: Option<String>,
    pub warnings: Vec<String>,
}

impl ContextBundle {
    pub fn is_empty(&self) -> bool {
        self.documents.is_empty()
            && self
                .system_prompt
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .is_none()
    }

    pub fn sources(&self) -> Vec<PathBuf> {
        self.documents
            .iter()
            .map(|document| document.path.clone())
            .collect()
    }

    pub fn prompt(&self) -> String {
        let mut sections = Vec::new();
        for document in &self.documents {
            let content = document.content.trim();
            if content.is_empty() {
                continue;
            }
            sections.push(format!(
                "Context from {}:\n{content}",
                document.path.display()
            ));
        }
        if let Some(system) = &self.system_prompt {
            let system = system.trim();
            if !system.is_empty() {
                sections.push(format!("System instructions:\n{system}"));
            }
        }
        sections.join("\n\n")
    }

    pub fn describe(&self) -> String {
        let mut parts = Vec::new();
        for document in &self.documents {
            let scope = match document.scope {
                ContextScope::Global => "global",
                ContextScope::Project => "project",
            };
            parts.push(format!("{scope}:{}", document.path.display()));
        }
        if self
            .system_prompt
            .as_deref()
            .map(str::trim)
            .is_some_and(|value| !value.is_empty())
        {
            parts.push("config-system-prompt".to_string());
        }
        if parts.is_empty() {
            "no context included".to_string()
        } else {
            format!("included context: {}", parts.join(", "))
        }
    }
}

#[derive(Debug, Clone)]
pub struct ContextLoader {
    home: PathBuf,
    cwd: PathBuf,
    config_system: Option<String>,
}

pub type ConfigLoader = ContextLoader;

impl ContextLoader {
    pub fn new(cwd: impl Into<PathBuf>, home: impl Into<PathBuf>) -> Self {
        Self {
            home: home.into(),
            cwd: cwd.into(),
            config_system: None,
        }
    }

    pub fn from_env(cwd: impl Into<PathBuf>) -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        Self::new(cwd, home)
    }

    pub fn with_config_system(mut self, system: Option<String>) -> Self {
        self.config_system = system;
        self
    }

    pub fn global_path(&self) -> PathBuf {
        self.home
            .join(".config")
            .join("tippletree")
            .join("TIPPLE.md")
    }

    fn global_candidates(&self) -> Vec<PathBuf> {
        let root = self.home.join(".config").join("tippletree");
        vec![
            root.join("TIPPLE.md"),
            root.join("TIPPLETREE.md"),
            root.join("AGENTS.md"),
        ]
    }

    fn project_candidates(&self, dir: &Path) -> Vec<PathBuf> {
        vec![
            dir.join("TIPPLE.md"),
            dir.join("TIPPLETREE.md"),
            dir.join("AGENTS.md"),
        ]
    }

    fn first_existing(paths: &[PathBuf]) -> Option<PathBuf> {
        paths.iter().find(|path| path.is_file()).cloned()
    }

    pub fn load(&self) -> ContextBundle {
        let mut bundle = ContextBundle::default();
        if let Some(system) = &self.config_system {
            if !system.trim().is_empty() {
                bundle.system_prompt = Some(system.clone());
            }
        }
        let mut seen: Vec<PathBuf> = Vec::new();
        if let Some(path) = Self::first_existing(&self.global_candidates()) {
            self.collect_file(&path, ContextScope::Global, &mut bundle, &mut seen);
        }
        let mut ancestors: Vec<&Path> = self.cwd.ancestors().collect();
        ancestors.reverse();
        for ancestor in ancestors {
            if let Some(path) = Self::first_existing(&self.project_candidates(ancestor)) {
                self.collect_file(&path, ContextScope::Project, &mut bundle, &mut seen);
            }
        }
        bundle
    }

    fn collect_file(
        &self,
        path: &Path,
        scope: ContextScope,
        bundle: &mut ContextBundle,
        seen: &mut Vec<PathBuf>,
    ) {
        if seen.iter().any(|existing| existing == path) {
            return;
        }
        match fs::read_to_string(path) {
            Ok(content) => {
                seen.push(path.to_path_buf());
                bundle.documents.push(ContextDocument {
                    path: path.to_path_buf(),
                    content,
                    scope,
                });
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => bundle
                .warnings
                .push(format!("failed to read {}: {err}", path.display())),
        }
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
            let path = std::env::temp_dir().join(format!(
                "tipple-context-{label}-{}-{id}",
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

    #[test]
    fn loads_global_and_project_agents_root_to_leaf() {
        let root = TempDir::new("hierarchy");
        let home = root.path.join("home");
        let project = root.path.join("project");
        let nested = project.join("crates").join("app");
        fs::create_dir_all(home.join(".config").join("tippletree")).unwrap();
        fs::create_dir_all(&nested).unwrap();
        fs::write(
            home.join(".config").join("tippletree").join("TIPPLE.md"),
            "global rules",
        )
        .unwrap();
        fs::write(project.join("TIPPLE.md"), "root rules").unwrap();
        fs::write(project.join("crates").join("TIPPLE.md"), "mid rules").unwrap();
        fs::write(nested.join("TIPPLE.md"), "leaf rules").unwrap();
        let bundle = ContextLoader::new(&nested, &home)
            .with_config_system(Some("config prompt".to_string()))
            .load();
        let contents: Vec<&str> = bundle
            .documents
            .iter()
            .map(|document| document.content.as_str())
            .collect();
        assert_eq!(
            contents,
            vec!["global rules", "root rules", "mid rules", "leaf rules"]
        );
        assert_eq!(bundle.documents[0].scope, ContextScope::Global);
        assert_eq!(bundle.documents[1].scope, ContextScope::Project);
        assert_eq!(bundle.system_prompt.as_deref(), Some("config prompt"));
        let prompt = bundle.prompt();
        assert!(prompt.contains("global rules"));
        assert!(prompt.contains("leaf rules"));
        assert!(prompt.contains("config prompt"));
        assert!(bundle.describe().contains("config-system-prompt"));
    }

    #[test]
    fn missing_context_is_empty() {
        let root = TempDir::new("missing");
        let bundle = ContextLoader::new(root.path.join("work"), root.path.join("home")).load();
        assert!(bundle.is_empty());
        assert!(bundle.prompt().is_empty());
        assert_eq!(bundle.describe(), "no context included");
    }

    #[test]
    fn duplicate_paths_are_included_once() {
        let root = TempDir::new("dedup");
        let home = root.path.join("home");
        let work = home.join(".config").join("tippletree");
        fs::create_dir_all(&work).unwrap();
        fs::write(
            home.join(".config").join("tippletree").join("TIPPLE.md"),
            "global",
        )
        .unwrap();
        let bundle = ContextLoader::new(&work, &home).load();
        assert_eq!(bundle.documents.len(), 1);
    }

    #[test]
    fn prefers_tipple_md_and_accepts_legacy_fallbacks() {
        let root = TempDir::new("legacy");
        let home = root.path.join("home");
        let project = root.path.join("project");
        fs::create_dir_all(project.join(".tippletree")).unwrap();
        fs::write(project.join("TIPPLETREE.md"), "legacy tippletree").unwrap();
        let bundle = ContextLoader::new(&project, &home).load();
        assert_eq!(bundle.documents.len(), 1);
        assert!(bundle.documents[0].path.ends_with("TIPPLETREE.md"));
        fs::write(project.join("AGENTS.md"), "legacy agents").unwrap();
        fs::write(project.join("TIPPLE.md"), "primary").unwrap();
        let bundle = ContextLoader::new(&project, &home).load();
        assert_eq!(bundle.documents.len(), 1);
        assert!(bundle.documents[0].content.contains("primary"));
    }
}
