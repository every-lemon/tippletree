use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git_ops;

const START_MARKER: &str = "<!-- tippletree:conventions:start -->";
const END_MARKER: &str = "<!-- tippletree:conventions:end -->";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredConventions {
    pub root: PathBuf,
    pub languages: Vec<String>,
    pub build: Vec<String>,
    pub test: Vec<String>,
    pub lint: Vec<String>,
    pub format: Vec<String>,
    pub ci: Vec<String>,
    pub config_files: Vec<String>,
    pub commit_subject: Option<String>,
    pub commit_style: Option<String>,
}

fn exists(root: &Path, name: &str) -> bool {
    root.join(name).is_file()
}

fn read(root: &Path, name: &str) -> Option<String> {
    fs::read_to_string(root.join(name)).ok()
}

fn node_manager(root: &Path) -> &'static str {
    if exists(root, "pnpm-lock.yaml") {
        "pnpm"
    } else if exists(root, "yarn.lock") {
        "yarn"
    } else if exists(root, "bun.lockb") || exists(root, "bun.lock") {
        "bun"
    } else {
        "npm"
    }
}

fn package_scripts(source: &str) -> Vec<String> {
    let mut scripts = Vec::new();
    for name in ["build", "test", "lint", "format", "fmt", "typecheck"] {
        let needle = format!("\"{name}\"");
        if source.contains(&needle) {
            scripts.push(name.to_string());
        }
    }
    scripts
}

fn make_targets(source: &str) -> Vec<String> {
    let mut targets = Vec::new();
    for line in source.lines() {
        let trimmed = line.trim_start();
        if let Some(target) = trimmed.split(':').next() {
            if !line.starts_with(char::is_whitespace) {
                let target = target.trim();
                match target {
                    "test" | "lint" | "build" | "fmt" | "format" => {
                        if !targets.iter().any(|existing| existing == target) {
                            targets.push(target.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    targets
}

fn ci_workflows(root: &Path) -> Vec<String> {
    let dir = root.join(".github").join("workflows");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".yml") || name.ends_with(".yaml"))
        .map(|name| format!(".github/workflows/{name}"))
        .collect();
    names.sort();
    names
}

fn detect_commit_style(subjects: &[String]) -> (Option<String>, Option<String>) {
    if subjects.is_empty() {
        return (None, None);
    }
    let conventional = subjects
        .iter()
        .filter(|subject| {
            let mut parts = subject.splitn(2, ':');
            let head = parts.next().unwrap_or("");
            let tail = parts.next().unwrap_or("");
            let kind = head.split('(').next().unwrap_or("");
            !tail.trim().is_empty()
                && matches!(
                    kind,
                    "feat"
                        | "fix"
                        | "docs"
                        | "refactor"
                        | "test"
                        | "tests"
                        | "chore"
                        | "build"
                        | "ci"
                        | "perf"
                        | "style"
                        | "revert"
                )
        })
        .count();
    if conventional * 2 >= subjects.len() {
        return (
            Some("type(scope): summary".to_string()),
            Some("Conventional Commits (`type(scope): summary`)".to_string()),
        );
    }
    let for_prefixes = [
        "Added for",
        "Changed for",
        "Edited for",
        "Fixed for",
        "Removed for",
    ];
    let mut counts: Vec<(&str, usize)> = for_prefixes
        .iter()
        .map(|prefix| {
            let count = subjects
                .iter()
                .filter(|subject| subject.starts_with(prefix))
                .count();
            (*prefix, count)
        })
        .collect();
    counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    if let Some((prefix, count)) = counts.first() {
        if *count > 0 && *count * 2 >= subjects.len() {
            return (
                Some(format!("{prefix} <3-5 word thing>")),
                Some(format!("subject-only `{prefix} ...` lines")),
            );
        }
    }
    let imperative = subjects
        .iter()
        .filter(|subject| {
            subject
                .chars()
                .next()
                .map(|c| c.is_ascii_uppercase())
                .unwrap_or(false)
                && !subject.ends_with('.')
                && subject.split_whitespace().count() >= 2
        })
        .count();
    if imperative * 2 >= subjects.len() {
        return (
            Some("Imperative sentence, capitalised, no period".to_string()),
            Some("short imperative subject lines".to_string()),
        );
    }
    (None, None)
}

pub fn discover_conventions(root: &Path) -> DiscoveredConventions {
    let mut languages: Vec<String> = Vec::new();
    let mut build: Vec<String> = Vec::new();
    let mut test: Vec<String> = Vec::new();
    let mut lint: Vec<String> = Vec::new();
    let mut format: Vec<String> = Vec::new();
    let mut config_files: Vec<String> = Vec::new();

    if let Some(cargo) = read(root, "Cargo.toml") {
        languages.push("Rust".to_string());
        let workspace = cargo.contains("[workspace]");
        let flag = if workspace { " --workspace" } else { "" };
        build.push(format!("cargo build{flag}"));
        test.push(format!("cargo test{flag}"));
        lint.push(format!("cargo clippy{flag} --all-targets"));
        format.push(format!("cargo fmt{flag} -- --check"));
        config_files.push("Cargo.toml".to_string());
    }
    if let Some(package) = read(root, "package.json") {
        let manager = node_manager(root);
        let scripts = package_scripts(&package);
        if !languages.iter().any(|language| language == "Node") {
            languages.push("Node".to_string());
        }
        let mut any = false;
        for script in scripts {
            let command = format!("{manager} {script}");
            match script.as_str() {
                "build" => {
                    build.push(command);
                    any = true;
                }
                "test" => {
                    test.push(command);
                    any = true;
                }
                "lint" | "typecheck" => {
                    lint.push(command);
                    any = true;
                }
                "format" | "fmt" => {
                    format.push(command);
                    any = true;
                }
                _ => {}
            }
        }
        if !any {
            test.push(format!("{manager} test"));
        }
        config_files.push("package.json".to_string());
        for lock in [
            "pnpm-lock.yaml",
            "yarn.lock",
            "bun.lockb",
            "bun.lock",
            "package-lock.json",
        ] {
            if exists(root, lock) {
                config_files.push(lock.to_string());
            }
        }
    }
    if exists(root, "pyproject.toml")
        || exists(root, "setup.py")
        || exists(root, "requirements.txt")
        || exists(root, "pytest.ini")
    {
        languages.push("Python".to_string());
        test.push("pytest".to_string());
        if exists(root, "ruff.toml")
            || read(root, "pyproject.toml").is_some_and(|c| c.contains("ruff"))
        {
            lint.push("ruff check .".to_string());
            format.push("ruff format --check .".to_string());
        }
        if exists(root, "pyproject.toml") {
            config_files.push("pyproject.toml".to_string());
        }
        if exists(root, "pytest.ini") {
            config_files.push("pytest.ini".to_string());
        }
    }
    if exists(root, "go.mod") {
        languages.push("Go".to_string());
        build.push("go build ./...".to_string());
        test.push("go test ./...".to_string());
        lint.push("go vet ./...".to_string());
        format.push("gofmt -l .".to_string());
        config_files.push("go.mod".to_string());
    }
    if let Some(makefile) = read(root, "Makefile") {
        for target in make_targets(&makefile) {
            let command = format!("make {target}");
            match target.as_str() {
                "build" => build.push(command),
                "test" => test.push(command),
                "lint" => lint.push(command),
                "fmt" | "format" => format.push(command),
                _ => {}
            }
        }
    }
    for config in [
        "rustfmt.toml",
        ".rustfmt.toml",
        "clippy.toml",
        ".editorconfig",
        "ruff.toml",
        ".prettierrc",
        ".prettierrc.json",
        ".eslintrc",
        ".eslintrc.json",
        ".golangci.yml",
        "tsconfig.json",
    ] {
        if exists(root, config) {
            config_files.push(config.to_string());
        }
    }
    let ci = ci_workflows(root);
    let subjects: Vec<String> = git_ops::run_git(root, &["log", "-n", "30", "--format=%s"])
        .map(|output| {
            output
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let (commit_subject, commit_style) = detect_commit_style(&subjects);
    dedupe(&mut languages);
    dedupe(&mut build);
    dedupe(&mut test);
    dedupe(&mut lint);
    dedupe(&mut format);
    dedupe(&mut config_files);
    DiscoveredConventions {
        root: root.to_path_buf(),
        languages,
        build,
        test,
        lint,
        format,
        ci,
        config_files,
        commit_subject,
        commit_style,
    }
}

fn dedupe(items: &mut Vec<String>) {
    let mut unique: Vec<String> = Vec::new();
    for item in items.drain(..) {
        if !unique.contains(&item) {
            unique.push(item);
        }
    }
    *items = unique;
}

fn inline_list(values: &[String]) -> String {
    values
        .iter()
        .map(|value| format!("`{value}`"))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn render_conventions(discovered: &DiscoveredConventions) -> String {
    let mut out = String::new();
    out.push_str(START_MARKER);
    out.push('\n');
    out.push_str("Discovered by `tipple conventions`. Review and edit as needed.\n\n");
    if !discovered.languages.is_empty() {
        out.push_str(&format!(
            "- Languages: {}\n",
            discovered.languages.join(", ")
        ));
    }
    if !discovered.build.is_empty() {
        out.push_str(&format!("- Build: {}\n", inline_list(&discovered.build)));
    }
    if !discovered.test.is_empty() {
        out.push_str(&format!("- Test: {}\n", inline_list(&discovered.test)));
    }
    if !discovered.lint.is_empty() {
        out.push_str(&format!("- Lint: {}\n", inline_list(&discovered.lint)));
    }
    if !discovered.format.is_empty() {
        out.push_str(&format!("- Format: {}\n", inline_list(&discovered.format)));
    }
    if !discovered.ci.is_empty() {
        out.push_str(&format!("- CI: {}\n", inline_list(&discovered.ci)));
    }
    if !discovered.config_files.is_empty() {
        out.push_str(&format!(
            "- Config: {}\n",
            inline_list(&discovered.config_files)
        ));
    }
    if let Some(subject) = &discovered.commit_subject {
        out.push_str(&format!("- commit subject: {subject}\n"));
    }
    if let Some(style) = &discovered.commit_style {
        out.push_str(&format!("- Commit style: {style}\n"));
    }
    out.push_str(END_MARKER);
    out.push('\n');
    out
}

fn replace_block(existing: &str, block: &str) -> String {
    if let Some(start) = existing.find(START_MARKER) {
        if let Some(end_offset) = existing[start..].find(END_MARKER) {
            let end = start + end_offset + END_MARKER.len();
            let mut updated = String::new();
            updated.push_str(&existing[..start]);
            updated.push_str(block.trim_end_matches('\n'));
            updated.push_str(&existing[end..]);
            if !updated.ends_with('\n') {
                updated.push('\n');
            }
            return updated;
        }
    }
    let mut updated = existing.trim_end().to_string();
    if updated.is_empty() {
        updated = "# Project instructions".to_string();
    }
    updated.push_str("\n\n## Repository conventions\n\n");
    updated.push_str(block.trim_end_matches('\n'));
    updated.push('\n');
    updated
}

pub fn write_conventions(
    root: &Path,
    discovered: &DiscoveredConventions,
) -> Result<PathBuf, String> {
    let path = root.join("TIPPLE.md");
    let existing = fs::read_to_string(&path).unwrap_or_default();
    let block = render_conventions(discovered);
    let updated = replace_block(&existing, &block);
    fs::write(&path, updated).map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    Ok(path)
}

pub fn format_conventions_report(
    discovered: &DiscoveredConventions,
    written: Option<&Path>,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "Conventions for {}\n\n",
        discovered.root.display()
    ));
    out.push_str(&render_conventions(discovered));
    match written {
        Some(path) => out.push_str(&format!("\nwrote conventions to {}\n", path.display())),
        None => out.push_str("\nrun with --apply to write these into TIPPLE.md\n"),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "tipple-conventions-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn git(&self, args: &[&str]) {
            let status = Command::new("git")
                .args(args)
                .current_dir(&self.path)
                .env("GIT_AUTHOR_NAME", "Tester")
                .env("GIT_AUTHOR_EMAIL", "tester@example.com")
                .env("GIT_COMMITTER_NAME", "Tester")
                .env("GIT_COMMITTER_EMAIL", "tester@example.com")
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn detects_rust_node_conventions_and_commit_style() {
        let dir = TempDir::new("detect");
        fs::write(
            dir.path.join("Cargo.toml"),
            "[workspace]\nmembers = [\"a\"]\n",
        )
        .unwrap();
        fs::write(
            dir.path.join("package.json"),
            r#"{"scripts": {"build": "tsc", "test": "vitest", "lint": "eslint ."}}"#,
        )
        .unwrap();
        fs::write(dir.path.join("pnpm-lock.yaml"), "lockfileVersion: 9\n").unwrap();
        fs::write(dir.path.join(".editorconfig"), "root = true\n").unwrap();
        fs::create_dir_all(dir.path.join(".github").join("workflows")).unwrap();
        fs::write(
            dir.path.join(".github").join("workflows").join("ci.yml"),
            "name: ci\n",
        )
        .unwrap();
        dir.git(&["init"]);
        dir.git(&["add", "."]);
        dir.git(&["commit", "-m", "Added for convention discovery"]);
        let discovered = discover_conventions(&dir.path);
        assert_eq!(discovered.languages, vec!["Rust", "Node"]);
        assert!(discovered
            .build
            .contains(&"cargo build --workspace".to_string()));
        assert!(discovered.build.contains(&"pnpm build".to_string()));
        assert!(discovered
            .test
            .contains(&"cargo test --workspace".to_string()));
        assert!(discovered.test.contains(&"pnpm test".to_string()));
        assert!(discovered.lint.contains(&"pnpm lint".to_string()));
        assert!(discovered
            .format
            .contains(&"cargo fmt --workspace -- --check".to_string()));
        assert_eq!(discovered.ci, vec![".github/workflows/ci.yml".to_string()]);
        assert!(discovered
            .config_files
            .contains(&".editorconfig".to_string()));
        assert_eq!(
            discovered.commit_subject.as_deref(),
            Some("Added for <3-5 word thing>")
        );
    }

    #[test]
    fn convention_block_is_replaced_in_place() {
        let dir = TempDir::new("write");
        fs::write(dir.path.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let discovered = discover_conventions(&dir.path);
        let path = write_conventions(&dir.path, &discovered).unwrap();
        let first = fs::read_to_string(&path).unwrap();
        assert!(first.starts_with("# Project instructions"));
        assert!(first.contains("## Repository conventions"));
        assert!(first.contains(START_MARKER));
        assert!(first.contains("`cargo test`"));
        fs::write(&path, format!("{first}\n## Notes\n\nKeep me.\n")).unwrap();
        let again = write_conventions(&dir.path, &discovered).unwrap();
        let second = fs::read_to_string(&again).unwrap();
        assert_eq!(second.matches(START_MARKER).count(), 1);
        assert!(second.contains("Keep me."));
        assert!(second.contains("`cargo test`"));
    }

    #[test]
    fn detects_conventional_commits() {
        let subjects: Vec<String> = vec![
            "feat(cli): add flag".to_string(),
            "fix: handle empty input".to_string(),
            "docs: update guide".to_string(),
        ];
        let (subject, style) = detect_commit_style(&subjects);
        assert_eq!(subject.as_deref(), Some("type(scope): summary"));
        assert!(style.unwrap_or_default().contains("Conventional Commits"));
        let (subject, _) = detect_commit_style(&[]);
        assert!(subject.is_none());
    }
}
