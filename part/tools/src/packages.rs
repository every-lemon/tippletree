use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;

const MAX_SCAN_DEPTH: usize = 2;
const SKIP_DIRS: [&str; 7] = [
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    "vendor",
];
const DEFAULT_TIMEOUT_MS: u64 = 180_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Ecosystem {
    Cargo,
    Node,
    Python,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageManager {
    Cargo,
    Npm,
    Pnpm,
    Yarn,
    Uv,
    Pip,
}

impl PackageManager {
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "cargo" | "rust" => Some(Self::Cargo),
            "npm" | "node" | "javascript" | "typescript" => Some(Self::Npm),
            "pnpm" => Some(Self::Pnpm),
            "yarn" => Some(Self::Yarn),
            "uv" => Some(Self::Uv),
            "pip" | "python" => Some(Self::Pip),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cargo => "cargo",
            Self::Npm => "npm",
            Self::Pnpm => "pnpm",
            Self::Yarn => "yarn",
            Self::Uv => "uv",
            Self::Pip => "pip",
        }
    }

    pub fn ecosystem(self) -> Ecosystem {
        match self {
            Self::Cargo => Ecosystem::Cargo,
            Self::Npm | Self::Pnpm | Self::Yarn => Ecosystem::Node,
            Self::Uv | Self::Pip => Ecosystem::Python,
        }
    }

    pub fn add_args(self, spec: &str, dev: bool) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        match self {
            Self::Cargo => {
                args.push("add".to_string());
                if dev {
                    args.push("--dev".to_string());
                }
            }
            Self::Npm => {
                args.push("install".to_string());
                if dev {
                    args.push("--save-dev".to_string());
                }
            }
            Self::Pnpm => {
                args.push("add".to_string());
                if dev {
                    args.push("-D".to_string());
                }
            }
            Self::Yarn => {
                args.push("add".to_string());
                if dev {
                    args.push("-D".to_string());
                }
            }
            Self::Uv => {
                args.push("add".to_string());
                if dev {
                    args.push("--dev".to_string());
                }
            }
            Self::Pip => {
                args.push("install".to_string());
            }
        }
        args.push(spec.to_string());
        args
    }

    pub fn remove_args(self, name: &str) -> Vec<String> {
        let mut args: Vec<String> = Vec::new();
        match self {
            Self::Cargo => args.push("remove".to_string()),
            Self::Npm => args.push("uninstall".to_string()),
            Self::Pnpm => args.push("remove".to_string()),
            Self::Yarn => args.push("remove".to_string()),
            Self::Uv => args.push("remove".to_string()),
            Self::Pip => {
                args.push("uninstall".to_string());
                args.push("-y".to_string());
            }
        }
        args.push(name.to_string());
        args
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageAction {
    Add,
    Remove,
}

impl PackageAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Add => "add",
            Self::Remove => "remove",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageProject {
    pub manager: PackageManager,
    pub ecosystem: Ecosystem,
    pub dir: String,
    pub manifest: String,
    pub lockfile: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Dependency {
    pub name: String,
    pub spec: String,
    pub section: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackagePlan {
    pub manager: PackageManager,
    pub action: PackageAction,
    pub package: String,
    pub dir: String,
    pub program: String,
    pub args: Vec<String>,
    pub command: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PackageChangeReport {
    pub manager: PackageManager,
    pub action: PackageAction,
    pub package: String,
    pub dir: String,
    pub command: String,
    pub exit_code: i32,
    pub success: bool,
    pub output: String,
    pub changed_files: Vec<String>,
    pub created_files: Vec<String>,
    pub lockfile_updated: bool,
    pub rolled_back: Vec<String>,
}

#[derive(Debug, Clone)]
struct Snapshot {
    path: PathBuf,
    label: String,
    contents: Option<Vec<u8>>,
}

fn rel(root: &Path, path: &Path) -> String {
    let stripped = path.strip_prefix(root).unwrap_or(path);
    let text = stripped.to_string_lossy().to_string();
    if text.is_empty() {
        ".".to_string()
    } else {
        text
    }
}

fn lockfile_name(manager: PackageManager) -> Option<&'static str> {
    match manager {
        PackageManager::Cargo => Some("Cargo.lock"),
        PackageManager::Npm => Some("package-lock.json"),
        PackageManager::Pnpm => Some("pnpm-lock.yaml"),
        PackageManager::Yarn => Some("yarn.lock"),
        PackageManager::Uv => Some("uv.lock"),
        PackageManager::Pip => None,
    }
}

fn manifest_name(manager: PackageManager) -> &'static str {
    match manager {
        PackageManager::Cargo => "Cargo.toml",
        PackageManager::Npm | PackageManager::Pnpm | PackageManager::Yarn => "package.json",
        PackageManager::Uv => "pyproject.toml",
        PackageManager::Pip => "requirements.txt",
    }
}

fn node_manager(dir: &Path) -> PackageManager {
    if dir.join("pnpm-lock.yaml").is_file() {
        PackageManager::Pnpm
    } else if dir.join("yarn.lock").is_file() {
        PackageManager::Yarn
    } else {
        PackageManager::Npm
    }
}

fn scan_dirs(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    out.push(dir.to_path_buf());
    if depth == 0 {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut children: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) {
            continue;
        }
        children.push(path);
    }
    children.sort();
    for child in children {
        scan_dirs(&child, depth - 1, out);
    }
}

fn build_project(root: &Path, dir: &Path, manager: PackageManager) -> PackageProject {
    let lockfile = lockfile_name(manager)
        .map(|name| dir.join(name))
        .filter(|path| path.is_file())
        .map(|path| rel(root, &path));
    PackageProject {
        manager,
        ecosystem: manager.ecosystem(),
        dir: rel(root, dir),
        manifest: rel(root, &dir.join(manifest_name(manager))),
        lockfile,
    }
}

pub fn detect_projects(root: &Path) -> Vec<PackageProject> {
    let mut dirs = Vec::new();
    scan_dirs(root, MAX_SCAN_DEPTH, &mut dirs);
    let mut projects = Vec::new();
    for dir in dirs {
        if dir.join("Cargo.toml").is_file() {
            projects.push(build_project(root, &dir, PackageManager::Cargo));
        }
        if dir.join("package.json").is_file() {
            projects.push(build_project(root, &dir, node_manager(&dir)));
        }
        let uv = dir.join("uv.lock").is_file();
        let pyproject = dir.join("pyproject.toml").is_file();
        let requirements = dir.join("requirements.txt").is_file();
        if uv || pyproject {
            projects.push(build_project(root, &dir, PackageManager::Uv));
        } else if requirements {
            projects.push(build_project(root, &dir, PackageManager::Pip));
        }
    }
    projects
}

pub fn validate_package_spec(spec: &str) -> Result<String, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err("package spec is empty".to_string());
    }
    if trimmed.len() > 200 {
        return Err("package spec is too long".to_string());
    }
    if trimmed.starts_with('-') {
        return Err("package spec must not start with '-'".to_string());
    }
    if trimmed.chars().any(|ch| {
        ch.is_whitespace()
            || ch.is_control()
            || matches!(
                ch,
                ';' | '|' | '&' | '`' | '$' | '"' | '\'' | '\\' | '\0' | '\n' | '\r'
            )
    }) {
        return Err("package spec contains unsupported characters".to_string());
    }
    Ok(trimmed.to_string())
}

pub fn package_name(spec: &str) -> String {
    let cut = spec
        .find(['=', '<', '>', '!', '~', '[', ' ', '@', ';'])
        .unwrap_or(spec.len());
    spec[..cut].trim().to_string()
}

pub fn requirements_add(content: &str, spec: &str) -> Option<String> {
    let wanted = package_name(spec).to_ascii_lowercase();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
            continue;
        }
        if package_name(trimmed).to_ascii_lowercase() == wanted {
            return None;
        }
    }
    let mut next = content.to_string();
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(spec);
    next.push('\n');
    Some(next)
}

pub fn requirements_remove(content: &str, name: &str) -> (String, usize) {
    let wanted = package_name(name).to_ascii_lowercase();
    let mut kept: Vec<&str> = Vec::new();
    let mut removed = 0;
    for line in content.lines() {
        let trimmed = line.trim();
        let is_match = !trimmed.is_empty()
            && !trimmed.starts_with('#')
            && !trimmed.starts_with('-')
            && package_name(trimmed).to_ascii_lowercase() == wanted;
        if is_match {
            removed += 1;
        } else {
            kept.push(line);
        }
    }
    let mut next = kept.join("\n");
    if !next.is_empty() && content.ends_with('\n') {
        next.push('\n');
    }
    (next, removed)
}

fn parse_cargo_dependencies(content: &str) -> Vec<Dependency> {
    let mut deps = Vec::new();
    let mut section = String::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed
                .trim_matches(|ch| ch == '[' || ch == ']')
                .trim()
                .to_string();
            continue;
        }
        if !section.ends_with("dependencies") {
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((name, value)) = trimmed.split_once('=') {
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let spec = value.trim().trim_matches('"').to_string();
            deps.push(Dependency {
                name: name.to_string(),
                spec,
                section: section.clone(),
            });
        }
    }
    deps
}

fn parse_package_json_dependencies(content: &str) -> Vec<Dependency> {
    let mut deps = Vec::new();
    let value: serde_json::Value = match serde_json::from_str(content) {
        Ok(value) => value,
        Err(_) => return deps,
    };
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        if let Some(map) = value.get(section).and_then(|entry| entry.as_object()) {
            for (name, spec) in map {
                deps.push(Dependency {
                    name: name.clone(),
                    spec: spec.as_str().unwrap_or_default().to_string(),
                    section: section.to_string(),
                });
            }
        }
    }
    deps
}

fn parse_requirements_dependencies(content: &str) -> Vec<Dependency> {
    let mut deps = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('-') {
            continue;
        }
        let name = package_name(trimmed);
        if name.is_empty() {
            continue;
        }
        let spec = trimmed[name.len()..].trim().to_string();
        deps.push(Dependency {
            name,
            spec,
            section: "requirements".to_string(),
        });
    }
    deps
}

fn parse_pyproject_dependencies(content: &str) -> Vec<Dependency> {
    let mut deps = Vec::new();
    let mut section = String::new();
    let mut in_deps = false;
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed
                .trim_matches(|ch| ch == '[' || ch == ']')
                .trim()
                .to_string();
            in_deps = false;
            continue;
        }
        if section == "project" && trimmed.starts_with("dependencies") && trimmed.contains('[') {
            in_deps = true;
        }
        if !in_deps {
            continue;
        }
        let quoted: Vec<String> = trimmed
            .split('"')
            .enumerate()
            .filter(|(index, _)| index % 2 == 1)
            .map(|(_, part)| part.to_string())
            .collect();
        for entry in quoted {
            let name = package_name(&entry);
            if name.is_empty() {
                continue;
            }
            let spec = entry[name.len()..].trim().to_string();
            deps.push(Dependency {
                name,
                spec,
                section: "dependencies".to_string(),
            });
        }
        if trimmed.ends_with(']') {
            in_deps = false;
        }
    }
    deps
}

pub fn list_dependencies(root: &Path, project: &PackageProject) -> Result<Vec<Dependency>, String> {
    let path = root.join(&project.manifest);
    let content = std::fs::read_to_string(&path)
        .map_err(|err| format!("could not read {}: {err}", project.manifest))?;
    Ok(match project.manager {
        PackageManager::Cargo => parse_cargo_dependencies(&content),
        PackageManager::Npm | PackageManager::Pnpm | PackageManager::Yarn => {
            parse_package_json_dependencies(&content)
        }
        PackageManager::Uv => parse_pyproject_dependencies(&content),
        PackageManager::Pip => parse_requirements_dependencies(&content),
    })
}

pub fn plan_change(
    root: &Path,
    project: &PackageProject,
    action: PackageAction,
    package: &str,
    dev: bool,
) -> PackagePlan {
    let args = match action {
        PackageAction::Add => project.manager.add_args(package, dev),
        PackageAction::Remove => project.manager.remove_args(package),
    };
    let program = project.manager.label().to_string();
    let command = std::iter::once(program.clone())
        .chain(args.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    let mut files = vec![project.manifest.clone()];
    if let Some(lockfile) = &project.lockfile {
        if !files.contains(lockfile) {
            files.push(lockfile.clone());
        }
    }
    let _ = root;
    PackagePlan {
        manager: project.manager,
        action,
        package: package.to_string(),
        dir: project.dir.clone(),
        program,
        args,
        command,
        files,
    }
}

fn snapshot_files(root: &Path, plan: &PackagePlan, project: &PackageProject) -> Vec<Snapshot> {
    let mut labels = plan.files.clone();
    if let Some(name) = lockfile_name(plan.manager) {
        let candidate = rel(root, &root.join(&project.dir).join(name));
        if !labels.contains(&candidate) {
            labels.push(candidate);
        }
    }
    labels
        .into_iter()
        .map(|label| {
            let path = if label == "." {
                root.to_path_buf()
            } else {
                root.join(&label)
            };
            let contents = std::fs::read(&path).ok();
            Snapshot {
                path,
                label,
                contents,
            }
        })
        .collect()
}

async fn run_program(
    program: &str,
    args: &[String],
    cwd: &Path,
    timeout_ms: u64,
) -> Result<(i32, String), String> {
    let mut command = tokio::process::Command::new(program);
    command.env_clear();
    for (key, value) in tipple_sandbox::scrubbed_env() {
        command.env(key, value);
    }
    crate::runtimes::apply_toolchain_env(&mut command, cwd);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tipple_sandbox::isolate_process_group(&mut command);
    let child = command.spawn().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            format!("`{program}` is not installed or not on PATH")
        } else {
            format!("could not start `{program}`: {err}")
        }
    })?;
    let pid = child.id();
    let output =
        match tokio::time::timeout(Duration::from_millis(timeout_ms), child.wait_with_output())
            .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => return Err(format!("`{program}` failed to run: {err}")),
            Err(_) => {
                if let Some(pid) = pid {
                    tipple_sandbox::kill_process_group(pid);
                }
                return Err(format!("`{program}` timed out after {timeout_ms} ms"));
            }
        };
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    Ok((output.status.code().unwrap_or(-1), text))
}

fn restore(snapshots: &[Snapshot]) -> Vec<String> {
    let mut restored = Vec::new();
    for snapshot in snapshots {
        match &snapshot.contents {
            Some(bytes) => {
                let changed = std::fs::read(&snapshot.path)
                    .map(|current| current != *bytes)
                    .unwrap_or(true);
                if changed && tipple_sandbox::write_file_no_follow(&snapshot.path, bytes).is_ok() {
                    restored.push(snapshot.label.clone());
                }
            }
            None => {
                if snapshot.path.exists() && std::fs::remove_file(&snapshot.path).is_ok() {
                    restored.push(snapshot.label.clone());
                }
            }
        }
    }
    restored
}

pub async fn run_change(
    root: &Path,
    project: &PackageProject,
    action: PackageAction,
    package: &str,
    dev: bool,
    timeout_ms: Option<u64>,
) -> Result<PackageChangeReport, String> {
    let plan = plan_change(root, project, action, package, dev);
    let snapshots = snapshot_files(root, &plan, project);
    let cwd = if project.dir == "." {
        root.to_path_buf()
    } else {
        root.join(&project.dir)
    };
    let timeout_ms = timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    let (exit_code, mut output) = run_program(&plan.program, &plan.args, &cwd, timeout_ms).await?;
    let mut manifest_note: Option<String> = None;
    let mut success = exit_code == 0;
    if success && project.manager == PackageManager::Pip {
        let manifest = root.join(&project.manifest);
        let current = std::fs::read_to_string(&manifest).unwrap_or_default();
        match action {
            PackageAction::Add => match requirements_add(&current, package) {
                Some(next) => {
                    if let Err(err) = std::fs::write(&manifest, next) {
                        success = false;
                        output.push_str(&format!("\nfailed to update {}: {err}", project.manifest));
                    } else {
                        manifest_note = Some(format!("{package} added to {}", project.manifest));
                    }
                }
                None => {
                    manifest_note =
                        Some(format!("{package} already listed in {}", project.manifest))
                }
            },
            PackageAction::Remove => {
                let (next, removed) = requirements_remove(&current, package);
                if removed > 0 {
                    if let Err(err) = std::fs::write(&manifest, next) {
                        success = false;
                        output.push_str(&format!("\nfailed to update {}: {err}", project.manifest));
                    } else {
                        manifest_note =
                            Some(format!("{package} removed from {}", project.manifest));
                    }
                } else {
                    manifest_note =
                        Some(format!("{package} was not listed in {}", project.manifest));
                }
            }
        }
    }
    let mut rolled_back = Vec::new();
    if !success {
        rolled_back = restore(&snapshots);
    }
    let mut changed_files = Vec::new();
    let mut created_files = Vec::new();
    if success {
        for snapshot in &snapshots {
            let current = std::fs::read(&snapshot.path).ok();
            if current == snapshot.contents {
                continue;
            }
            changed_files.push(snapshot.label.clone());
            if snapshot.contents.is_none() && current.is_some() {
                created_files.push(snapshot.label.clone());
            }
        }
    }
    let lockfile_updated = changed_files.iter().any(|file| {
        file.ends_with("Cargo.lock")
            || file.ends_with("package-lock.json")
            || file.ends_with("pnpm-lock.yaml")
            || file.ends_with("yarn.lock")
            || file.ends_with("uv.lock")
    });
    if let Some(note) = manifest_note {
        if !output.trim().is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&note);
    }
    Ok(PackageChangeReport {
        manager: project.manager,
        action,
        package: package.to_string(),
        dir: project.dir.clone(),
        command: plan.command,
        exit_code,
        success,
        output,
        changed_files,
        created_files,
        lockfile_updated,
        rolled_back,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-packages-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_cargo_node_and_python_projects() {
        let root = temp_dir("detect");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(root.join("Cargo.lock"), "version = 3\n").unwrap();
        let web = root.join("web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(
            web.join("package.json"),
            "{\"name\":\"web\",\"dependencies\":{\"react\":\"^18\"}}",
        )
        .unwrap();
        std::fs::write(web.join("pnpm-lock.yaml"), "lockfileVersion: 9\n").unwrap();
        let py = root.join("scripts");
        std::fs::create_dir_all(&py).unwrap();
        std::fs::write(py.join("requirements.txt"), "requests==2.31.0\n").unwrap();
        let projects = detect_projects(&root);
        assert!(projects
            .iter()
            .any(|project| project.manager == PackageManager::Cargo
                && project.dir == "."
                && project.lockfile.as_deref() == Some("Cargo.lock")));
        assert!(projects
            .iter()
            .any(|project| project.manager == PackageManager::Pnpm
                && project.dir == "web"
                && project.manifest == "web/package.json"));
        assert!(projects
            .iter()
            .any(|project| project.manager == PackageManager::Pip && project.dir == "scripts"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn skips_ignored_directories_during_detection() {
        let root = temp_dir("skip");
        let nested = root.join("node_modules").join("pkg");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(nested.join("package.json"), "{\"name\":\"pkg\"}").unwrap();
        assert!(detect_projects(&root).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn builds_add_and_remove_commands_per_manager() {
        assert_eq!(
            PackageManager::Cargo.add_args("serde@1", true),
            vec!["add", "--dev", "serde@1"]
        );
        assert_eq!(
            PackageManager::Npm.add_args("react", true),
            vec!["install", "--save-dev", "react"]
        );
        assert_eq!(
            PackageManager::Pnpm.add_args("zod", false),
            vec!["add", "zod"]
        );
        assert_eq!(
            PackageManager::Yarn.remove_args("left-pad"),
            vec!["remove", "left-pad"]
        );
        assert_eq!(
            PackageManager::Uv.add_args("httpx", true),
            vec!["add", "--dev", "httpx"]
        );
        assert_eq!(
            PackageManager::Pip.remove_args("requests"),
            vec!["uninstall", "-y", "requests"]
        );
    }

    #[test]
    fn validates_package_specs() {
        assert!(validate_package_spec("serde").is_ok());
        assert!(validate_package_spec("@scope/pkg@^1.2").is_ok());
        assert!(validate_package_spec("").is_err());
        assert!(validate_package_spec("--registry").is_err());
        assert!(validate_package_spec("serde; rm -rf /").is_err());
        assert!(validate_package_spec("a\nb").is_err());
    }

    #[test]
    fn pyproject_dependencies_keep_entries_after_extras() {
        let content = r#"[project]
name = "demo"
dependencies = [
    "pydantic[email]>=2.0",
    "requests>=2.31",
]
"#;
        let deps = parse_pyproject_dependencies(content);
        let names: Vec<&str> = deps.iter().map(|dep| dep.name.as_str()).collect();
        assert_eq!(names, vec!["pydantic", "requests"]);
        assert_eq!(deps[0].spec, "[email]>=2.0");
        assert_eq!(deps[1].spec, ">=2.31");
    }

    #[test]
    fn updates_requirements_lines() {
        let added = requirements_add("requests==2.31.0\n", "httpx>=0.27").unwrap();
        assert!(added.contains("httpx>=0.27"));
        assert!(requirements_add("httpx==0.27.0\n", "httpx>=0.27").is_none());

        #[test]
        fn requirements_remove_matches_a_name_given_as_a_spec() {
            let (next, removed) = requirements_remove("httpx>=0.27\nflask==3.0\n", "httpx");
            assert_eq!(removed, 1);
            assert_eq!(next, "flask==3.0\n");
            let (next, removed) = requirements_remove("httpx>=0.27\nflask==3.0\n", "flask>=2");
            assert_eq!(removed, 1);
            assert_eq!(next, "httpx>=0.27\n");
            let (next, removed) = requirements_remove("httpx[cli]==0.27\n", "httpx[cli]");
            assert_eq!(removed, 1);
            assert_eq!(next, "");
        }
        let (next, removed) = requirements_remove(&added, "httpx");
        assert_eq!(removed, 1);
        assert!(!next.contains("httpx"));
        assert!(next.contains("requests==2.31.0"));
    }

    #[test]
    fn parses_dependencies_of_each_manifest_kind() {
        let cargo = parse_cargo_dependencies(
            "[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\ntokio = { version = \"1\" }\n\n[dev-dependencies]\ntempfile = \"3\"\n",
        );
        assert_eq!(cargo.len(), 3);
        assert_eq!(cargo[0].name, "serde");
        assert_eq!(cargo[2].section, "dev-dependencies");
        let node = parse_package_json_dependencies(
            "{\"dependencies\":{\"react\":\"^18\"},\"devDependencies\":{\"vite\":\"^5\"}}",
        );
        assert_eq!(node.len(), 2);
        let py = parse_pyproject_dependencies(
            "[project]\nname = \"demo\"\ndependencies = [\n  \"httpx>=0.27\",\n  \"rich\",\n]\n",
        );
        assert_eq!(py.len(), 2);
        assert_eq!(py[0].name, "httpx");
        let pip = parse_requirements_dependencies("# comment\nrequests==2.31.0\n-r other.txt\n");
        assert_eq!(pip.len(), 1);
        assert_eq!(pip[0].name, "requests");
        assert_eq!(pip[0].spec, "==2.31.0");
    }

    #[cfg(unix)]
    #[test]
    fn rollback_restore_refuses_a_symlinked_manifest() {
        let root = temp_dir("rollback-symlink");
        let outside = root.join("outside.json");
        std::fs::write(&outside, "keep").unwrap();
        let link = root.join("package.json");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let snapshots = vec![Snapshot {
            path: link,
            label: "package.json".to_string(),
            contents: Some(b"rollback".to_vec()),
        }];
        let restored = restore(&snapshots);
        assert!(restored.is_empty());
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rolls_back_manifest_and_lockfile_when_install_fails() {
        let root = temp_dir("rollback");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(root.join("Cargo.lock"), "version = 3\n").unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("cargo");
        std::fs::write(
            &script,
            "#!/bin/sh\necho 'serde = \"1\"' >> Cargo.toml\necho 'lock' >> Cargo.lock\necho 'network unavailable' >&2\nexit 1\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let previous = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{previous}", bin.display()));
        let project = PackageProject {
            manager: PackageManager::Cargo,
            ecosystem: Ecosystem::Cargo,
            dir: ".".to_string(),
            manifest: "Cargo.toml".to_string(),
            lockfile: Some("Cargo.lock".to_string()),
        };
        let report = rt
            .block_on(run_change(
                &root,
                &project,
                PackageAction::Add,
                "serde",
                false,
                Some(10_000),
            ))
            .unwrap();
        std::env::set_var("PATH", previous);
        assert!(!report.success);
        assert_eq!(report.exit_code, 1);
        assert!(report.rolled_back.contains(&"Cargo.toml".to_string()));
        assert!(report.rolled_back.contains(&"Cargo.lock".to_string()));
        assert_eq!(
            std::fs::read_to_string(root.join("Cargo.toml")).unwrap(),
            "[package]\nname = \"demo\"\n"
        );
        assert_eq!(
            std::fs::read_to_string(root.join("Cargo.lock")).unwrap(),
            "version = 3\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reports_changed_and_created_lockfile_on_success() {
        let root = temp_dir("success");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("cargo");
        std::fs::write(
            &script,
            "#!/bin/sh\nprintf 'serde = \"1\"\\n' >> Cargo.toml\nprintf 'version = 3\\n' > Cargo.lock\necho 'Adding serde'\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let previous = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{previous}", bin.display()));
        let project = PackageProject {
            manager: PackageManager::Cargo,
            ecosystem: Ecosystem::Cargo,
            dir: ".".to_string(),
            manifest: "Cargo.toml".to_string(),
            lockfile: None,
        };
        let report = rt
            .block_on(run_change(
                &root,
                &project,
                PackageAction::Add,
                "serde",
                false,
                Some(10_000),
            ))
            .unwrap();
        std::env::set_var("PATH", previous);
        assert!(report.success);
        assert!(report.changed_files.contains(&"Cargo.toml".to_string()));
        assert!(report.created_files.contains(&"Cargo.lock".to_string()));
        assert!(report.lockfile_updated);
        assert!(report.output.contains("Adding serde"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn updates_requirements_file_for_pip_add() {
        let root = temp_dir("pip");
        std::fs::write(root.join("requirements.txt"), "requests==2.31.0\n").unwrap();
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = bin.join("pip");
        std::fs::write(&script, "#!/bin/sh\necho \"installed $2\"\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let _guard = crate::TEST_ENV_LOCK.lock().unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let previous = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{previous}", bin.display()));
        let project = PackageProject {
            manager: PackageManager::Pip,
            ecosystem: Ecosystem::Python,
            dir: ".".to_string(),
            manifest: "requirements.txt".to_string(),
            lockfile: None,
        };
        let report = rt
            .block_on(run_change(
                &root,
                &project,
                PackageAction::Add,
                "httpx==0.27.0",
                false,
                Some(10_000),
            ))
            .unwrap();
        assert!(report.success);
        let content = std::fs::read_to_string(root.join("requirements.txt")).unwrap();
        assert!(content.contains("httpx==0.27.0"));
        assert!(report
            .changed_files
            .contains(&"requirements.txt".to_string()));
        let removed = rt
            .block_on(run_change(
                &root,
                &project,
                PackageAction::Remove,
                "httpx",
                false,
                Some(10_000),
            ))
            .unwrap();
        std::env::set_var("PATH", previous);
        assert!(removed.success);
        let content = std::fs::read_to_string(root.join("requirements.txt")).unwrap();
        assert!(!content.contains("httpx"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn plans_list_manifest_and_lockfile() {
        let root = temp_dir("plan");
        let web = root.join("web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("package.json"), "{\"name\":\"web\"}").unwrap();
        std::fs::write(web.join("package-lock.json"), "{}").unwrap();
        let projects = detect_projects(&root);
        let project = projects
            .iter()
            .find(|project| project.manager == PackageManager::Npm)
            .unwrap();
        let plan = plan_change(&root, project, PackageAction::Add, "zod", true);
        assert_eq!(plan.command, "npm install --save-dev zod");
        assert_eq!(
            plan.files,
            vec!["web/package.json", "web/package-lock.json"]
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn installers_do_not_see_scrubbed_environment_variables() {
        let dir = temp_dir("env");
        std::env::set_var("TIPPLE_TEST_PACKAGE_TOKEN", "super-secret-value");
        let (code, output) = run_program(
            "sh",
            &[
                "-c".to_string(),
                "echo token=[$TIPPLE_TEST_PACKAGE_TOKEN] path=[${PATH:+set}]".to_string(),
            ],
            &dir,
            10_000,
        )
        .await
        .unwrap();
        std::env::remove_var("TIPPLE_TEST_PACKAGE_TOKEN");
        assert_eq!(code, 0, "{output}");
        assert!(!output.contains("super-secret-value"), "{output}");
        assert!(output.contains("token=[]"), "{output}");
        assert!(output.contains("path=[set]"), "{output}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
