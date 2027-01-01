use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

fn is_test_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    let name = normalized.rsplit('/').next().unwrap_or(&normalized);
    normalized
        .split('/')
        .any(|part| part == "tests" || part == "test" || part == "__tests__")
        || name.starts_with("test_")
        || name.contains("_test.")
        || name.contains(".test.")
        || name.contains("_spec.")
        || name.contains(".spec.")
}

const SKIP_DIRS: [&str; 12] = [
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".idea",
    ".cache",
];
const MAX_FILES: usize = 50_000;
const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageStat {
    pub language: String,
    pub files: usize,
    pub lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryStat {
    pub path: String,
    pub files: usize,
    pub lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestInfo {
    pub ecosystem: String,
    pub path: String,
    pub commands: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoOverview {
    pub root: String,
    pub name: String,
    pub total_files: usize,
    pub total_lines: usize,
    pub languages: Vec<LanguageStat>,
    pub directories: Vec<DirectoryStat>,
    pub manifests: Vec<ManifestInfo>,
    pub entry_points: Vec<String>,
    pub test_files: Vec<String>,
    pub docs: Vec<String>,
    pub ci_workflows: Vec<String>,
    pub guidance: Vec<String>,
}

fn language_for_path(path: &str) -> Option<&'static str> {
    let extension = path.rsplit('.').next()?.to_ascii_lowercase();
    let language = match extension.as_str() {
        "rs" => "Rust",
        "py" => "Python",
        "ts" | "tsx" => "TypeScript",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "go" => "Go",
        "java" => "Java",
        "rb" => "Ruby",
        "c" | "h" => "C",
        "cc" | "cpp" | "hpp" | "hh" | "cxx" => "C++",
        "cs" => "C#",
        "kt" => "Kotlin",
        "swift" => "Swift",
        "php" => "PHP",
        "sh" | "bash" => "Shell",
        "lua" => "Lua",
        "scala" => "Scala",
        "sql" => "SQL",
        _ => return None,
    };
    Some(language)
}

fn is_entry_point(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let lowered = normalized.to_ascii_lowercase();
    if lowered == "main.go" {
        return true;
    }
    if lowered.starts_with("cmd/") && lowered.ends_with("/main.go") {
        return true;
    }
    let name = lowered.rsplit('/').next().unwrap_or(&lowered);
    let in_src = lowered.contains("/src/") || lowered.starts_with("src/");
    matches!(
        name,
        "main.rs"
            | "lib.rs"
            | "main.py"
            | "app.py"
            | "manage.py"
            | "index.ts"
            | "index.tsx"
            | "index.js"
            | "index.jsx"
            | "server.ts"
            | "server.js"
    ) && (in_src || lowered == name || lowered.contains("/src/"))
}

fn detect_manifests(root: &Path) -> Vec<ManifestInfo> {
    let mut manifests = Vec::new();
    if root.join("Cargo.toml").is_file() {
        manifests.push(ManifestInfo {
            ecosystem: "Rust".to_string(),
            path: "Cargo.toml".to_string(),
            commands: vec![
                ("build".to_string(), "cargo build".to_string()),
                ("test".to_string(), "cargo test --workspace".to_string()),
                ("lint".to_string(), "cargo clippy".to_string()),
                (
                    "coverage".to_string(),
                    "cargo llvm-cov --workspace".to_string(),
                ),
            ],
        });
    }
    if root.join("go.mod").is_file() {
        manifests.push(ManifestInfo {
            ecosystem: "Go".to_string(),
            path: "go.mod".to_string(),
            commands: vec![
                ("build".to_string(), "go build ./...".to_string()),
                ("test".to_string(), "go test ./...".to_string()),
                ("lint".to_string(), "go vet ./...".to_string()),
                (
                    "coverage".to_string(),
                    "go test ./... -coverprofile=coverage.out".to_string(),
                ),
            ],
        });
    }
    if root.join("package.json").is_file() {
        manifests.push(ManifestInfo {
            ecosystem: "Node".to_string(),
            path: "package.json".to_string(),
            commands: vec![
                ("build".to_string(), "npm run build".to_string()),
                ("test".to_string(), "npm test".to_string()),
                ("lint".to_string(), "npx eslint .".to_string()),
                ("coverage".to_string(), "npm test -- --coverage".to_string()),
            ],
        });
    }
    for marker in ["pyproject.toml", "setup.py", "requirements.txt"] {
        if root.join(marker).is_file() {
            manifests.push(ManifestInfo {
                ecosystem: "Python".to_string(),
                path: marker.to_string(),
                commands: vec![
                    (
                        "install".to_string(),
                        "pip install -r requirements.txt".to_string(),
                    ),
                    ("test".to_string(), "pytest".to_string()),
                    ("lint".to_string(), "ruff check .".to_string()),
                    ("coverage".to_string(), "pytest --cov".to_string()),
                ],
            });
            break;
        }
    }
    if root.join("Makefile").is_file() {
        manifests.push(ManifestInfo {
            ecosystem: "Make".to_string(),
            path: "Makefile".to_string(),
            commands: vec![("build".to_string(), "make".to_string())],
        });
    }
    manifests
}

fn collect_files(root: &Path, dir: &Path, depth: usize, files: &mut Vec<String>) {
    if depth > MAX_DEPTH || files.len() >= MAX_FILES {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    paths.sort();
    for path in paths {
        if files.len() >= MAX_FILES {
            return;
        }
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if path.is_dir() {
            if SKIP_DIRS.contains(&name) {
                continue;
            }
            if name.starts_with('.') && name != ".github" && name != ".tippletree" {
                continue;
            }
            collect_files(root, &path, depth + 1, files);
        } else if path.is_file() {
            if let Ok(relative) = path.strip_prefix(root) {
                if let Some(relative) = relative.to_str() {
                    files.push(relative.replace('\\', "/"));
                }
            }
        }
    }
}

fn line_count(root: &Path, relative: &str) -> usize {
    fs::read(root.join(relative))
        .map(|bytes| {
            bytes.iter().filter(|byte| **byte == b'\n').count()
                + usize::from(!bytes.is_empty() && !bytes.ends_with(b"\n"))
        })
        .unwrap_or(0)
}

pub fn scan_repo(root: &Path) -> RepoOverview {
    let name = root
        .canonicalize()
        .ok()
        .and_then(|path| {
            path.file_name()
                .map(|value| value.to_string_lossy().into_owned())
        })
        .or_else(|| {
            root.file_name()
                .map(|value| value.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "repository".to_string());
    let mut files = Vec::new();
    collect_files(root, root, 0, &mut files);
    let mut languages: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut directories: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut total_lines = 0usize;
    let mut entry_points = Vec::new();
    let mut test_files = Vec::new();
    let mut docs = Vec::new();
    let mut ci_workflows = Vec::new();
    for file in &files {
        let lines = line_count(root, file);
        total_lines += lines;
        if let Some(language) = language_for_path(file) {
            let entry = languages.entry(language.to_string()).or_insert((0, 0));
            entry.0 += 1;
            entry.1 += lines;
        }
        let mut parts = file.split('/');
        let group = match (parts.next(), parts.next()) {
            (Some(first), Some(second)) if !file.starts_with("docs/") => {
                format!("{first}/{second}")
            }
            (Some(first), _) => first.to_string(),
            _ => "(root)".to_string(),
        };
        let directory = directories.entry(group).or_insert((0, 0));
        directory.0 += 1;
        directory.1 += lines;
        let lowered = file.to_ascii_lowercase();
        if is_entry_point(file) && !is_test_path(file) {
            entry_points.push(file.clone());
        }
        if is_test_path(file) {
            test_files.push(file.clone());
        }
        if lowered.ends_with(".md") && (lowered != "license.md" && lowered != "changelog.md") {
            docs.push(file.clone());
        }
        if lowered.starts_with(".github/workflows/")
            && (lowered.ends_with(".yml") || lowered.ends_with(".yaml"))
        {
            ci_workflows.push(file.clone());
        }
    }
    let mut language_list: Vec<LanguageStat> = languages
        .into_iter()
        .map(|(language, (files, lines))| LanguageStat {
            language,
            files,
            lines,
        })
        .collect();
    language_list.sort_by(|left, right| {
        right
            .lines
            .cmp(&left.lines)
            .then_with(|| left.language.cmp(&right.language))
    });
    let mut directory_list: Vec<DirectoryStat> = directories
        .into_iter()
        .map(|(path, (files, lines))| DirectoryStat { path, files, lines })
        .collect();
    directory_list.sort_by(|left, right| {
        right
            .lines
            .cmp(&left.lines)
            .then_with(|| left.path.cmp(&right.path))
    });
    directory_list.truncate(12);
    entry_points.sort();
    entry_points.truncate(20);
    test_files.sort();
    docs.sort();
    ci_workflows.sort();
    let mut guidance = Vec::new();
    for marker in ["TIPPLE.md", "AGENTS.md", "CLAUDE.md", "CONTRIBUTING.md"] {
        if root.join(marker).is_file() {
            guidance.push(marker.to_string());
        }
    }
    for (dir, label) in [
        (".tippletree/agents", "agents"),
        (".tippletree/commands", "commands"),
        (".tippletree/skills", "skills"),
    ] {
        let count = fs::read_dir(root.join(dir))
            .map(|entries| entries.filter_map(|entry| entry.ok()).count())
            .unwrap_or(0);
        if count > 0 {
            guidance.push(format!("{dir} ({count} {label})"));
        }
    }
    RepoOverview {
        root: root
            .canonicalize()
            .unwrap_or_else(|_| root.to_path_buf())
            .display()
            .to_string(),
        name,
        total_files: files.len(),
        total_lines,
        languages: language_list,
        directories: directory_list,
        manifests: detect_manifests(root),
        entry_points,
        test_files,
        docs,
        ci_workflows,
        guidance,
    }
}

fn format_count(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn format_overview(overview: &RepoOverview) -> String {
    let mut text = String::new();
    text.push_str(&format!(
        "Repository: {} ({})\n",
        overview.name, overview.root
    ));
    text.push_str(&format!(
        "Size: {} files, {} lines\n",
        format_count(overview.total_files),
        format_count(overview.total_lines)
    ));
    text.push_str("\nLanguages:\n");
    if overview.languages.is_empty() {
        text.push_str("  (none detected)\n");
    }
    for language in &overview.languages {
        text.push_str(&format!(
            "  {:<12} {:>5} files  {:>9} lines\n",
            language.language,
            language.files,
            format_count(language.lines)
        ));
    }
    text.push_str("\nTop directories:\n");
    for directory in &overview.directories {
        text.push_str(&format!(
            "  {:<28} {:>4} files  {:>8} lines\n",
            directory.path,
            directory.files,
            format_count(directory.lines)
        ));
    }
    text.push_str("\nBuild and test:\n");
    if overview.manifests.is_empty() {
        text.push_str("  (no known manifest found)\n");
    }
    for manifest in &overview.manifests {
        let commands = manifest
            .commands
            .iter()
            .map(|(label, command)| format!("{label}: `{command}`"))
            .collect::<Vec<_>>()
            .join(", ");
        text.push_str(&format!(
            "  {} ({}): {}\n",
            manifest.ecosystem, manifest.path, commands
        ));
    }
    text.push_str("\nEntry points:\n");
    if overview.entry_points.is_empty() {
        text.push_str("  (none detected)\n");
    }
    for entry in &overview.entry_points {
        text.push_str(&format!("  {entry}\n"));
    }
    text.push_str(&format!(
        "\nTests: {} test files\n",
        overview.test_files.len()
    ));
    for test in overview.test_files.iter().take(8) {
        text.push_str(&format!("  {test}\n"));
    }
    if overview.test_files.len() > 8 {
        text.push_str(&format!("  ... {} more\n", overview.test_files.len() - 8));
    }
    text.push_str(&format!("\nDocs: {} markdown files\n", overview.docs.len()));
    for doc in overview.docs.iter().take(10) {
        text.push_str(&format!("  {doc}\n"));
    }
    if overview.docs.len() > 10 {
        text.push_str(&format!("  ... {} more\n", overview.docs.len() - 10));
    }
    if !overview.ci_workflows.is_empty() {
        text.push_str("\nCI workflows:\n");
        for workflow in &overview.ci_workflows {
            text.push_str(&format!("  {workflow}\n"));
        }
    }
    if !overview.guidance.is_empty() {
        text.push_str("\nProject guidance:\n");
        for item in &overview.guidance {
            text.push_str(&format!("  {item}\n"));
        }
    }
    text
}

pub fn overview_json(overview: &RepoOverview) -> Value {
    json!({
        "root": overview.root,
        "name": overview.name,
        "total_files": overview.total_files,
        "total_lines": overview.total_lines,
        "languages": overview.languages.iter().map(|language| json!({
            "language": language.language,
            "files": language.files,
            "lines": language.lines,
        })).collect::<Vec<_>>(),
        "directories": overview.directories.iter().map(|directory| json!({
            "path": directory.path,
            "files": directory.files,
            "lines": directory.lines,
        })).collect::<Vec<_>>(),
        "manifests": overview.manifests.iter().map(|manifest| json!({
            "ecosystem": manifest.ecosystem,
            "path": manifest.path,
            "commands": manifest.commands.iter().map(|(label, command)| json!({
                "label": label,
                "command": command,
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "entry_points": overview.entry_points,
        "test_files": overview.test_files,
        "docs": overview.docs,
        "ci_workflows": overview.ci_workflows,
        "guidance": overview.guidance,
    })
}

pub fn onboarding_prompt(question: &str, overview_text: &str) -> String {
    format!(
        "You are onboarding a new contributor to this repository. Use the repository overview below and the workspace tools to answer the question.\n\nRepository overview:\n{overview_text}\nQuestion: {question}\n\nGive a concise, concrete tour: what the project does, how it is organized, where to start reading, and how to build and test. Cite file paths for anything you explain."
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-overview-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("tests")).unwrap();
        fs::create_dir_all(dir.join(".github").join("workflows")).unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(dir.join("README.md"), "# Demo\n").unwrap();
        fs::write(dir.join("src").join("main.rs"), "fn main() {}\n").unwrap();
        fs::write(
            dir.join("src").join("lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n",
        )
        .unwrap();
        fs::write(
            dir.join("tests").join("add_test.rs"),
            "#[test]\nfn adds() {}\n",
        )
        .unwrap();
        fs::write(
            dir.join(".github").join("workflows").join("ci.yml"),
            "name: ci\n",
        )
        .unwrap();
        fs::write(dir.join("TIPPLE.md"), "project rules\n").unwrap();
        dir
    }

    #[test]
    fn scans_languages_entry_points_and_manifests() {
        let dir = fixture("scan");
        let overview = scan_repo(&dir);
        assert_eq!(overview.name, dir.file_name().unwrap().to_string_lossy());
        let rust = overview
            .languages
            .iter()
            .find(|language| language.language == "Rust")
            .unwrap();
        assert_eq!(rust.files, 3);
        assert!(overview
            .entry_points
            .iter()
            .any(|entry| entry == "src/main.rs"));
        assert_eq!(overview.test_files.len(), 1);
        assert!(overview
            .manifests
            .iter()
            .any(|manifest| manifest.ecosystem == "Rust"));
        assert_eq!(
            overview.ci_workflows,
            vec![".github/workflows/ci.yml".to_string()]
        );
        assert!(overview.guidance.contains(&"TIPPLE.md".to_string()));
        let text = format_overview(&overview);
        assert!(text.contains("Repository:"));
        assert!(text.contains("cargo build"));
        assert!(text.contains("Tests: 1 test files"));
        let value = overview_json(&overview);
        assert_eq!(value["name"], overview.name);
        assert_eq!(value["manifests"][0]["ecosystem"], "Rust");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn builds_onboarding_prompt_with_overview() {
        let dir = fixture("prompt");
        let overview = scan_repo(&dir);
        let prompt = onboarding_prompt("How do tests run?", &format_overview(&overview));
        assert!(prompt.contains("Repository overview:"));
        assert!(prompt.contains("Question: How do tests run?"));
        assert!(prompt.contains("cargo test --workspace"));
        let _ = fs::remove_dir_all(&dir);
    }
}
