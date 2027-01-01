use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::frontmatter::parse_document;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    pub name: String,
    pub description: String,
    pub prompt: String,
    pub source: PathBuf,
}

impl Snippet {
    pub fn is_builtin(&self) -> bool {
        self.source == PathBuf::from(BUILTIN_SOURCE)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnippetLoadReport {
    pub snippets: Vec<Snippet>,
    pub warnings: Vec<String>,
}

impl SnippetLoadReport {
    pub fn get(&self, name: &str) -> Option<&Snippet> {
        self.snippets.iter().find(|snippet| snippet.name == name)
    }

    pub fn names(&self) -> Vec<String> {
        self.snippets
            .iter()
            .map(|snippet| snippet.name.clone())
            .collect()
    }
}

#[derive(Debug, Clone)]
pub struct SnippetLoader {
    config_dir: PathBuf,
    cwd: PathBuf,
}

impl SnippetLoader {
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
        self.config_dir.join("snippets")
    }

    pub fn project_dir(&self) -> PathBuf {
        self.cwd.join(".tippletree").join("snippets")
    }

    pub fn load(&self) -> SnippetLoadReport {
        let mut warnings = Vec::new();
        let mut snippets: BTreeMap<String, Snippet> = builtin_snippets()
            .into_iter()
            .map(|snippet| (snippet.name.clone(), snippet))
            .collect();
        self.load_dir(&self.global_dir(), &mut snippets, &mut warnings);
        self.load_dir(&self.project_dir(), &mut snippets, &mut warnings);
        SnippetLoadReport {
            snippets: snippets.into_values().collect(),
            warnings,
        }
    }

    fn load_dir(
        &self,
        dir: &Path,
        snippets: &mut BTreeMap<String, Snippet>,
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
        let mut local: BTreeMap<String, Snippet> = BTreeMap::new();
        for path in paths {
            match load_snippet_file(&path) {
                Ok(snippet) => {
                    if local.contains_key(&snippet.name) {
                        warnings.push(format!(
                            "{}: duplicate snippet name `{}` ignored",
                            path.display(),
                            snippet.name
                        ));
                    } else {
                        local.insert(snippet.name.clone(), snippet);
                    }
                }
                Err(message) => warnings.push(format!("{}: {message}", path.display())),
            }
        }
        for (name, snippet) in local {
            snippets.insert(name, snippet);
        }
    }
}

pub fn load_snippet_file(path: &Path) -> Result<Snippet, String> {
    let text = fs::read_to_string(path).map_err(|err| format!("read failed: {err}"))?;
    parse_snippet(&text, path)
}

pub fn parse_snippet(text: &str, source: &Path) -> Result<Snippet, String> {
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
        return Err("snippet needs a name".to_string());
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("invalid snippet name: {name}"));
    }
    let prompt = body.trim().to_string();
    if prompt.is_empty() {
        return Err("snippet needs a prompt body".to_string());
    }
    Ok(Snippet {
        name,
        description: front.scalar("description").unwrap_or("").trim().to_string(),
        prompt,
        source: source.to_path_buf(),
    })
}

pub fn expand_snippet(snippet: &Snippet, arguments: &str) -> String {
    if snippet.prompt.contains("$ARGUMENTS") {
        snippet.prompt.replace("$ARGUMENTS", arguments.trim())
    } else if arguments.trim().is_empty() {
        snippet.prompt.clone()
    } else {
        format!("{}\n\n{}", snippet.prompt, arguments.trim())
    }
}

const BUILTIN_SOURCE: &str = "builtin";

const BUILTIN_SNIPPETS: [(&str, &str); 5] = [
    (
        "explain",
        r#"---
name: explain
description: Explain code or a change in plain language
---
Explain the following with concrete file and symbol references. Highlight the data flow, key decisions, and pitfalls:

$ARGUMENTS
"#,
    ),
    (
        "review",
        r#"---
name: review
description: Review changes for correctness and missing tests
---
Review the following changes for correctness, regressions, security, and missing tests. Report findings with severity and file:line:

$ARGUMENTS
"#,
    ),
    (
        "tests",
        r#"---
name: tests
description: Write focused tests and note coverage gaps
---
Write focused tests for the following behaviour and point out edge cases or coverage gaps:

$ARGUMENTS
"#,
    ),
    (
        "refactor",
        r#"---
name: refactor
description: Refactor in small behaviour-preserving steps
---
Refactor the following without changing behaviour. Keep steps small and list verification after each step:

$ARGUMENTS
"#,
    ),
    (
        "commit",
        r#"---
name: commit
description: Write a concise commit message
---
Write a concise commit message for these changes, then list the files that belong in the commit:

$ARGUMENTS
"#,
    ),
];

pub fn builtin_snippets() -> Vec<Snippet> {
    BUILTIN_SNIPPETS
        .iter()
        .filter_map(|(name, text)| {
            let source = PathBuf::from(format!("{BUILTIN_SOURCE}/{name}.md"));
            let mut snippet = parse_snippet(text, &source).ok()?;
            snippet.source = PathBuf::from(BUILTIN_SOURCE);
            Some(snippet)
        })
        .collect()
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
                "tipple-snippets-{label}-{}-{id}",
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

    fn write_snippet(dir: &Path, file: &str, body: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(file), body).unwrap();
    }

    #[test]
    fn builtin_snippets_load_and_expand() {
        let snippets = builtin_snippets();
        assert_eq!(snippets.len(), BUILTIN_SNIPPETS.len());
        for snippet in &snippets {
            assert!(snippet.is_builtin());
            assert!(!snippet.description.trim().is_empty());
            assert!(!snippet.prompt.trim().is_empty());
        }
        let explain = snippets
            .iter()
            .find(|snippet| snippet.name == "explain")
            .unwrap();
        let expanded = expand_snippet(explain, "src/lib.rs");
        assert!(expanded.contains("src/lib.rs"));
        assert!(!expanded.contains("$ARGUMENTS"));
        let custom = Snippet {
            name: "custom".to_string(),
            description: String::new(),
            prompt: "Do the thing".to_string(),
            source: PathBuf::from("custom.md"),
        };
        assert_eq!(expand_snippet(&custom, ""), "Do the thing");
        assert_eq!(expand_snippet(&custom, "now"), "Do the thing\n\nnow");
    }

    #[test]
    fn user_snippets_override_builtins_and_validate() {
        let root = TempDir::new("override");
        let home = root.path.join("home");
        let cwd = root.path.join("project");
        let global = home.join(".config").join("tippletree").join("snippets");
        let project = cwd.join(".tippletree").join("snippets");
        write_snippet(
            &global,
            "review.md",
            "---\ndescription: global review\n---\nglobal prompt\n",
        );
        write_snippet(
            &project,
            "review.md",
            "---\nname: review\ndescription: project review\n---\nproject prompt $ARGUMENTS\n",
        );
        write_snippet(&project, "bad.md", "no frontmatter\n");
        let report = SnippetLoader::new(&home, &cwd).load();
        assert_eq!(report.snippets.len(), builtin_snippets().len());
        let review = report.get("review").unwrap();
        assert!(!review.is_builtin());
        assert_eq!(review.description, "project review");
        assert!(review.prompt.contains("project prompt"));
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("bad.md"));
    }
}
