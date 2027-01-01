use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::quality::is_test_path;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CargoPackage {
    pub dir: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TargetKind {
    Cargo {
        package: String,
        test: Option<String>,
    },
    File {
        path: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestTarget {
    pub kind: TargetKind,
    pub reason: String,
}

impl TestTarget {
    pub fn label(&self) -> String {
        match &self.kind {
            TargetKind::Cargo {
                package,
                test: Some(test),
            } => format!("cargo test -p {package} --test {test}"),
            TargetKind::Cargo {
                package,
                test: None,
            } => format!("cargo test -p {package}"),
            TargetKind::File { path } => path.clone(),
        }
    }

    pub fn filter(&self) -> Option<String> {
        match &self.kind {
            TargetKind::Cargo { .. } => None,
            TargetKind::File { path } => Some(subject_stem(&normalize(path))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestSelection {
    pub targets: Vec<TestTarget>,
    pub fallback: bool,
    pub changed: Vec<String>,
    pub ignored: Vec<String>,
}

impl TestSelection {
    pub fn labels(&self) -> Vec<String> {
        self.targets.iter().map(TestTarget::label).collect()
    }
}

const CODE_EXTENSIONS: &[&str] = &[
    "rs", "ts", "tsx", "js", "jsx", "mjs", "cjs", "py", "go", "java", "rb", "c", "cc", "cpp", "h",
    "hpp", "swift", "kt",
];

fn normalize(path: &str) -> String {
    let trimmed = path.trim().replace('\\', "/");
    trimmed
        .strip_prefix("./")
        .unwrap_or(trimmed.as_str())
        .to_string()
}

fn extension(path: &str) -> String {
    path.rsplit('.').next().unwrap_or("").to_ascii_lowercase()
}

fn file_stem(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map(|(stem, _)| stem.to_string())
        .unwrap_or_else(|| name.to_string())
}

fn subject_stem(path: &str) -> String {
    let stem = file_stem(path);
    for suffix in [".test", ".spec", "_test", "_spec", "-test", "-spec"] {
        if let Some(stripped) = stem.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    if let Some(stripped) = stem.strip_prefix("test_") {
        return stripped.to_string();
    }
    stem
}

fn package_for<'a>(path: &str, packages: &'a [CargoPackage]) -> Option<&'a CargoPackage> {
    packages
        .iter()
        .filter(|package| {
            let dir = normalize(&package.dir);
            let dir = dir.trim_end_matches('/');
            dir.is_empty() || dir == "." || path == dir || path.starts_with(&format!("{dir}/"))
        })
        .max_by_key(|package| {
            let dir = normalize(&package.dir);
            if dir == "." || dir.is_empty() {
                0
            } else {
                dir.len()
            }
        })
}

fn cargo_target(package: &CargoPackage, test: Option<String>, reason: String) -> TestTarget {
    TestTarget {
        kind: TargetKind::Cargo {
            package: package.name.clone(),
            test,
        },
        reason,
    }
}

fn file_target(path: &str, reason: String) -> TestTarget {
    TestTarget {
        kind: TargetKind::File {
            path: path.to_string(),
        },
        reason,
    }
}

fn cargo_tests_for(package: &CargoPackage, repo_files: &[String]) -> Vec<(String, String)> {
    let dir = normalize(&package.dir);
    let dir = dir.trim_end_matches('/');
    repo_files
        .iter()
        .map(|file| normalize(file))
        .filter(|file| file.ends_with(".rs"))
        .filter_map(|file| {
            let rest = if dir.is_empty() || dir == "." {
                file.strip_prefix("tests/")?
            } else {
                file.strip_prefix(&format!("{dir}/tests/"))?
            };
            if rest.contains('/') {
                return None;
            }
            Some((file_stem(&file), file))
        })
        .collect()
}

fn select_for_file(
    path: &str,
    repo_files: &[String],
    packages: &[CargoPackage],
) -> Vec<TestTarget> {
    let ext = extension(path);
    if ext == "toml" {
        if let Some(package) = package_for(path, packages) {
            if file_stem(path) == "Cargo" {
                return vec![cargo_target(
                    package,
                    None,
                    format!("manifest change in {} affects the package", package.name),
                )];
            }
        }
        return Vec::new();
    }
    if !CODE_EXTENSIONS.contains(&ext.as_str()) {
        return Vec::new();
    }
    let test_file = is_test_path(path);
    if ext == "rs" {
        let Some(package) = package_for(path, packages) else {
            return Vec::new();
        };
        if test_file {
            let in_tests_dir = path.contains("/tests/") || path.starts_with("tests/");
            let test = if in_tests_dir {
                Some(file_stem(path))
            } else {
                None
            };
            return vec![cargo_target(
                package,
                test,
                format!("changed test file in {}", package.name),
            )];
        }
        let stem = file_stem(path);
        if matches!(stem.as_str(), "lib" | "main" | "mod") {
            return vec![cargo_target(
                package,
                None,
                format!("crate root {path} affects every test in {}", package.name),
            )];
        }
        let tests = cargo_tests_for(package, repo_files);
        let exact: Vec<TestTarget> = tests
            .iter()
            .filter(|(name, _)| name == &stem)
            .map(|(name, _)| {
                cargo_target(
                    package,
                    Some(name.clone()),
                    format!("test target {name} matches {path}"),
                )
            })
            .collect();
        if !exact.is_empty() {
            return exact;
        }
        let related: Vec<TestTarget> = tests
            .iter()
            .filter(|(name, _)| name.contains(&stem) || stem.contains(name.as_str()))
            .map(|(name, _)| {
                cargo_target(
                    package,
                    Some(name.clone()),
                    format!("test target {name} covers {path}"),
                )
            })
            .collect();
        if !related.is_empty() {
            return related;
        }
        return vec![cargo_target(
            package,
            None,
            format!(
                "{path} lives in {} which has no matching test target",
                package.name
            ),
        )];
    }
    let stem = file_stem(path);
    let subject = if test_file {
        stem.clone()
    } else {
        stem.clone()
    };
    let candidates: Vec<String> = repo_files
        .iter()
        .map(|file| normalize(file))
        .filter(|file| is_test_path(file))
        .filter(|file| extension(file) == ext)
        .filter(|file| subject_stem(file) == subject)
        .filter(|file| file != path)
        .collect();
    if candidates.is_empty() {
        if test_file {
            return vec![file_target(path, "changed test file".to_string())];
        }
        return Vec::new();
    }
    candidates
        .into_iter()
        .map(|file| {
            let reason = format!("{file} matches the module name of {path}");
            file_target(&file, reason)
        })
        .collect()
}

pub fn select_targets(
    changed: &[String],
    repo_files: &[String],
    packages: &[CargoPackage],
) -> TestSelection {
    let repo_files: Vec<String> = repo_files.iter().map(|file| normalize(file)).collect();
    let mut targets: Vec<TestTarget> = Vec::new();
    let mut ignored: Vec<String> = Vec::new();
    let mut changed_paths: Vec<String> = Vec::new();
    let mut fallback = false;
    for raw in changed {
        let path = normalize(raw);
        if path.is_empty() || changed_paths.contains(&path) {
            continue;
        }
        changed_paths.push(path.clone());
        let ext = extension(&path);
        let is_code = CODE_EXTENSIONS.contains(&ext.as_str()) || ext == "toml";
        if !is_code {
            ignored.push(path);
            continue;
        }
        let selected = select_for_file(&path, &repo_files, packages);
        if selected.is_empty() {
            if ext == "toml" {
                ignored.push(path);
            } else {
                fallback = true;
            }
            continue;
        }
        for target in selected {
            if !targets
                .iter()
                .any(|existing| existing.label() == target.label())
            {
                targets.push(target);
            }
        }
    }
    TestSelection {
        targets,
        fallback,
        changed: changed_paths,
        ignored,
    }
}

pub fn discover_packages(cwd: &Path, repo_files: &[String]) -> Vec<CargoPackage> {
    let mut packages = Vec::new();
    for file in repo_files {
        let normalized = normalize(file);
        if normalized.rsplit('/').next().unwrap_or("") != "Cargo.toml" {
            continue;
        }
        let dir = normalized
            .strip_suffix("Cargo.toml")
            .unwrap_or("")
            .trim_end_matches('/')
            .to_string();
        let dir = if dir.is_empty() { ".".to_string() } else { dir };
        let content = match std::fs::read_to_string(cwd.join(&normalized)) {
            Ok(content) => content,
            Err(_) => continue,
        };
        let mut in_package = false;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_package = trimmed == "[package]";
                continue;
            }
            if !in_package {
                continue;
            }
            if let Some(name) = trimmed.strip_prefix("name") {
                if let Some((_, value)) = name.split_once('=') {
                    let name = value
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'')
                        .to_string();
                    if !name.is_empty() {
                        packages.push(CargoPackage {
                            dir: dir.clone(),
                            name,
                        });
                    }
                    break;
                }
            }
        }
    }
    packages
}

fn git_lines(cwd: &Path, args: &[&str]) -> Vec<String> {
    let output = match Command::new("git")
        .args(["-c", "core.quotepath=false"])
        .args(args)
        .current_dir(cwd)
        .output()
    {
        Ok(output) if output.status.success() => output,
        _ => return Vec::new(),
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| normalize(line))
        .filter(|line| !line.is_empty())
        .collect()
}

pub fn changed_files(cwd: &Path, base: Option<&str>) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    let mut push = |items: Vec<String>| {
        for item in items {
            if !files.contains(&item) {
                files.push(item);
            }
        }
    };
    if let Some(base) = base.map(str::trim).filter(|value| !value.is_empty()) {
        let range = format!("{base}...HEAD");
        push(git_lines(cwd, &["diff", "--name-only", &range]));
    }
    push(git_lines(cwd, &["diff", "--name-only"]));
    push(git_lines(cwd, &["diff", "--name-only", "--cached"]));
    push(git_lines(
        cwd,
        &["ls-files", "--others", "--exclude-standard"],
    ));
    files.sort();
    files
}

pub fn repo_files(cwd: &Path) -> Vec<String> {
    let mut files = git_lines(cwd, &["ls-files"]);
    for file in git_lines(cwd, &["ls-files", "--others", "--exclude-standard"]) {
        if !files.contains(&file) {
            files.push(file);
        }
    }
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(dir: &str, name: &str) -> CargoPackage {
        CargoPackage {
            dir: dir.to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn maps_rust_module_changes_to_matching_integration_tests() {
        let packages = vec![package("part/cli", "tipple-cli")];
        let repo_files = vec![
            "part/cli/src/review_bots.rs".to_string(),
            "part/cli/tests/review_bots_cli.rs".to_string(),
            "part/cli/tests/unrelated.rs".to_string(),
        ];
        let selection = select_targets(
            &["part/cli/src/review_bots.rs".to_string()],
            &repo_files,
            &packages,
        );
        assert!(!selection.fallback);
        assert_eq!(selection.targets.len(), 1);
        assert_eq!(
            selection.targets[0].label(),
            "cargo test -p tipple-cli --test review_bots_cli"
        );
    }

    #[test]
    fn crate_root_changes_run_the_whole_package() {
        let packages = vec![package("part/loop", "tipple-loop")];
        let repo_files = vec!["part/loop/src/lib.rs".to_string()];
        let selection = select_targets(
            &["part/loop/src/lib.rs".to_string()],
            &repo_files,
            &packages,
        );
        assert_eq!(selection.targets.len(), 1);
        assert_eq!(selection.targets[0].label(), "cargo test -p tipple-loop");
        let selection = select_targets(
            &["part/loop/src/agent.rs".to_string()],
            &repo_files,
            &packages,
        );
        assert_eq!(selection.targets.len(), 1);
        assert_eq!(selection.targets[0].label(), "cargo test -p tipple-loop");
    }

    #[test]
    fn changed_rust_test_files_target_themselves() {
        let packages = vec![package("part/loop", "tipple-loop")];
        let repo_files = vec!["part/loop/tests/hooks.rs".to_string()];
        let selection = select_targets(
            &["part/loop/tests/hooks.rs".to_string()],
            &repo_files,
            &packages,
        );
        assert_eq!(
            selection.targets[0].label(),
            "cargo test -p tipple-loop --test hooks"
        );
    }

    #[test]
    fn maps_js_and_python_modules_to_sibling_test_files() {
        let repo_files = vec![
            "web/src/app.ts".to_string(),
            "web/src/app.test.ts".to_string(),
            "pkg/util.py".to_string(),
            "tests/test_util.py".to_string(),
        ];
        let selection = select_targets(
            &["web/src/app.ts".to_string(), "pkg/util.py".to_string()],
            &repo_files,
            &[],
        );
        let labels = selection.labels();
        assert!(
            labels.contains(&"web/src/app.test.ts".to_string()),
            "{labels:?}"
        );
        assert!(
            labels.contains(&"tests/test_util.py".to_string()),
            "{labels:?}"
        );
        assert!(!selection.fallback);
    }

    #[test]
    fn docs_are_ignored_and_unmapped_code_falls_back() {
        let selection = select_targets(
            &["README.md".to_string(), "notes/plan.txt".to_string()],
            &[],
            &[],
        );
        assert!(selection.targets.is_empty());
        assert!(!selection.fallback);
        assert_eq!(selection.ignored.len(), 2);

        let selection = select_targets(&["tools/mobile.swift".to_string()], &[], &[]);
        assert!(selection.fallback);
    }

    #[test]
    fn manifest_changes_target_the_package() {
        let packages = vec![package("part/cli", "tipple-cli")];
        let repo_files = vec!["part/cli/Cargo.toml".to_string()];
        let selection =
            select_targets(&["part/cli/Cargo.toml".to_string()], &repo_files, &packages);
        assert_eq!(selection.targets.len(), 1);
        assert_eq!(selection.targets[0].label(), "cargo test -p tipple-cli");
    }

    #[test]
    fn changed_files_keeps_non_ascii_paths_unquoted() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-test-selection-unicode-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("caf\u{e9}")).unwrap();
        let status = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(status.success());
        std::fs::write(dir.join("caf\u{e9}/test.rs"), "fn main() {}\n").unwrap();
        let files = repo_files(&dir);
        assert!(
            files.iter().any(|file| file == "caf\u{e9}/test.rs"),
            "unexpected files: {files:?}"
        );
        let changed = changed_files(&dir, None);
        assert!(
            changed.iter().any(|file| file == "caf\u{e9}/test.rs"),
            "unexpected changed files: {changed:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn discovers_cargo_packages_from_manifests() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-test-selection-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("part/demo/src")).unwrap();
        std::fs::write(
            dir.join("part/demo/Cargo.toml"),
            "[package]\nname = \"demo-crate\"\nversion = \"0.1.0\"\n\n[dependencies]\nserde = \"1\"\n",
        )
        .unwrap();
        let packages = discover_packages(&dir, &["part/demo/Cargo.toml".to_string()]);
        assert_eq!(packages, vec![package("part/demo", "demo-crate")]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
