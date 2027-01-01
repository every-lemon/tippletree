use std::path::{Path, PathBuf};

use serde::Serialize;

const RUNTIMES: [&str; 4] = ["node", "python", "go", "rust"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeEntry {
    pub runtime: String,
    pub version: String,
    pub source: String,
    pub bin_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeRequirement {
    pub runtime: String,
    pub version: String,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RuntimeResolution {
    pub runtime: String,
    pub requested: String,
    pub source: String,
    pub resolved: Option<String>,
    pub reason: String,
    pub bin_dir: Option<String>,
}

fn version_in(text: &str) -> Option<String> {
    let mut digits = String::new();
    let mut parts = 0usize;
    for ch in text.chars() {
        if ch.is_ascii_digit() {
            digits.push(ch);
        } else if ch == '.' && !digits.is_empty() && !digits.ends_with('.') && parts < 2 {
            digits.push('.');
        } else if !digits.is_empty() {
            break;
        }
    }
    let trimmed = digits.trim_matches('.').to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn parse_parts(version: &str) -> Vec<u32> {
    version
        .split('.')
        .filter_map(|part| {
            part.chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect::<String>()
                .parse::<u32>()
                .ok()
        })
        .collect()
}

fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let left_parts = parse_parts(left);
    let right_parts = parse_parts(right);
    for index in 0..left_parts.len().max(right_parts.len()).max(1) {
        let left_value = left_parts.get(index).copied().unwrap_or(0);
        let right_value = right_parts.get(index).copied().unwrap_or(0);
        match left_value.cmp(&right_value) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    std::cmp::Ordering::Equal
}

fn child_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    let mut children: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .map(|entry| {
            (
                entry.file_name().to_string_lossy().to_string(),
                entry.path(),
            )
        })
        .collect();
    children.sort_by(|left, right| left.0.cmp(&right.0));
    children
}

fn push_entry(
    entries: &mut Vec<RuntimeEntry>,
    runtime: &str,
    source: &str,
    name: &str,
    bin_dir: PathBuf,
) {
    let version = match version_in(name) {
        Some(version) => version,
        None => return,
    };
    if !bin_dir.is_dir() {
        return;
    }
    entries.push(RuntimeEntry {
        runtime: runtime.to_string(),
        version,
        source: source.to_string(),
        bin_dir: bin_dir.to_string_lossy().to_string(),
    });
}

pub fn scan_installed(home: &Path) -> Vec<RuntimeEntry> {
    let mut entries: Vec<RuntimeEntry> = Vec::new();
    for (name, dir) in child_dirs(&home.join(".nvm").join("versions").join("node")) {
        push_entry(&mut entries, "node", "nvm", &name, dir.join("bin"));
    }
    for (name, dir) in child_dirs(&home.join(".pyenv").join("versions")) {
        push_entry(&mut entries, "python", "pyenv", &name, dir.join("bin"));
    }
    for (name, dir) in child_dirs(&home.join(".local").join("share").join("uv").join("python")) {
        push_entry(&mut entries, "python", "uv", &name, dir.join("bin"));
    }
    for (name, dir) in child_dirs(&home.join(".rustup").join("toolchains")) {
        push_entry(&mut entries, "rust", "rustup", &name, dir.join("bin"));
    }
    let mise = home
        .join(".local")
        .join("share")
        .join("mise")
        .join("installs");
    for (runtime, dir) in child_dirs(&mise) {
        if !RUNTIMES.contains(&runtime.as_str()) {
            continue;
        }
        for (name, tool_dir) in child_dirs(&dir) {
            push_entry(&mut entries, &runtime, "mise", &name, tool_dir.join("bin"));
        }
    }
    for (program, runtime, source) in [
        ("node", "node", "system"),
        ("python3", "python", "system"),
        ("go", "go", "system"),
    ] {
        if let Some(path) = find_in_path(program) {
            if let Some(parent) = path.parent() {
                if !entries
                    .iter()
                    .any(|entry| entry.runtime == runtime && entry.source == source)
                {
                    entries.push(RuntimeEntry {
                        runtime: runtime.to_string(),
                        version: "0".to_string(),
                        source: source.to_string(),
                        bin_dir: parent.to_string_lossy().to_string(),
                    });
                }
            }
        }
    }
    entries
}

fn find_in_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var("PATH").ok()?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(program);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn read_trimmed(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()
        .map(|content| content.trim().to_string())
        .filter(|content| !content.is_empty())
}

fn requirement(runtime: &str, version: &str, source: &str) -> Option<RuntimeRequirement> {
    let cleaned = version
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .trim_start_matches('v')
        .trim()
        .to_string();
    if cleaned.is_empty() {
        return None;
    }
    Some(RuntimeRequirement {
        runtime: runtime.to_string(),
        version: cleaned,
        source: source.to_string(),
    })
}

fn package_json_engine_node(root: &Path) -> Option<String> {
    let content = std::fs::read_to_string(root.join("package.json")).ok()?;
    let value: serde_json::Value = serde_json::from_str(&content).ok()?;
    value
        .pointer("/engines/node")
        .and_then(|entry| entry.as_str())
        .map(|entry| entry.to_string())
}

fn pyproject_requires_python(root: &Path) -> Option<String> {
    let content = std::fs::read_to_string(root.join("pyproject.toml")).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("requires-python") {
            if let Some((_, value)) = rest.split_once('=') {
                return Some(value.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

fn rust_toolchain_channel(root: &Path) -> Option<String> {
    let content = std::fs::read_to_string(root.join("rust-toolchain.toml")).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("channel") {
            if let Some((_, value)) = rest.split_once('=') {
                return Some(value.trim().trim_matches('"').to_string());
            }
        }
    }
    None
}

fn go_mod_version(root: &Path) -> Option<String> {
    let content = std::fs::read_to_string(root.join("go.mod")).ok()?;
    for line in content.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("go ") {
            return Some(rest.trim().to_string());
        }
    }
    None
}

pub fn detect_requirements(root: &Path) -> Vec<RuntimeRequirement> {
    let mut requirements: Vec<RuntimeRequirement> = Vec::new();
    if let Some(version) = read_trimmed(&root.join(".nvmrc")) {
        if let Some(item) = requirement("node", &version, ".nvmrc") {
            requirements.push(item);
        }
    }
    if let Some(version) = read_trimmed(&root.join(".node-version")) {
        if let Some(item) = requirement("node", &version, ".node-version") {
            requirements.push(item);
        }
    }
    if let Some(version) = package_json_engine_node(root) {
        if let Some(item) = requirement("node", &version, "package.json engines.node") {
            requirements.push(item);
        }
    }
    if let Some(version) = read_trimmed(&root.join(".python-version")) {
        if let Some(item) = requirement("python", &version, ".python-version") {
            requirements.push(item);
        }
    }
    if let Some(version) = pyproject_requires_python(root) {
        if let Some(item) = requirement("python", &version, "pyproject.toml requires-python") {
            requirements.push(item);
        }
    }
    if let Some(version) = rust_toolchain_channel(root) {
        if let Some(item) = requirement("rust", &version, "rust-toolchain.toml") {
            requirements.push(item);
        }
    }
    if let Some(version) = go_mod_version(root) {
        if let Some(item) = requirement("go", &version, "go.mod") {
            requirements.push(item);
        }
    }
    requirements
}

fn matches(installed: &str, requirement: &str) -> bool {
    let requested = requirement.trim();
    if requested.contains(',') {
        return requested.split(',').all(|part| matches(installed, part));
    }
    if let Some(minimum) = requested
        .strip_prefix(">=")
        .or_else(|| requested.strip_prefix('^'))
    {
        return compare_versions(installed, minimum.trim()) != std::cmp::Ordering::Less;
    }
    if let Some(minimum) = requested.strip_prefix('~') {
        return compare_versions(installed, minimum.trim()) != std::cmp::Ordering::Less
            && compare_versions(installed, minimum.trim().split('.').next().unwrap_or(""))
                != std::cmp::Ordering::Greater;
    }
    if let Some(maximum) = requested.strip_prefix('<') {
        return compare_versions(installed, maximum.trim()) == std::cmp::Ordering::Less;
    }
    if requested.contains('x') || requested.contains('*') {
        let prefix = requested
            .split('.')
            .take_while(|part| *part != "x" && *part != "*")
            .collect::<Vec<_>>()
            .join(".");
        return installed == prefix || installed.starts_with(&format!("{prefix}."));
    }
    installed == requested
        || installed.starts_with(&format!("{requested}."))
        || compare_versions(installed, requested) == std::cmp::Ordering::Equal
}

pub fn resolve_runtime(
    installed: &[RuntimeEntry],
    requirement: &RuntimeRequirement,
) -> RuntimeResolution {
    let candidates: Vec<&RuntimeEntry> = installed
        .iter()
        .filter(|entry| entry.runtime == requirement.runtime)
        .collect();
    if candidates.is_empty() {
        return RuntimeResolution {
            runtime: requirement.runtime.clone(),
            requested: requirement.version.clone(),
            source: requirement.source.clone(),
            resolved: None,
            reason: format!("no installed {} runtime found", requirement.runtime),
            bin_dir: None,
        };
    }
    let mut best: Option<&RuntimeEntry> = None;
    for entry in &candidates {
        if !matches(&entry.version, &requirement.version) {
            continue;
        }
        best = match best {
            Some(current)
                if compare_versions(&entry.version, &current.version)
                    != std::cmp::Ordering::Greater =>
            {
                Some(current)
            }
            _ => Some(entry),
        };
    }
    match best {
        Some(entry) => RuntimeResolution {
            runtime: requirement.runtime.clone(),
            requested: requirement.version.clone(),
            source: requirement.source.clone(),
            resolved: Some(entry.version.clone()),
            reason: format!("matched {} from {}", entry.version, entry.source),
            bin_dir: Some(entry.bin_dir.clone()),
        },
        None => RuntimeResolution {
            runtime: requirement.runtime.clone(),
            requested: requirement.version.clone(),
            source: requirement.source.clone(),
            resolved: None,
            reason: format!(
                "no installed {} matches {} (available: {})",
                requirement.runtime,
                requirement.version,
                candidates
                    .iter()
                    .map(|entry| entry.version.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            bin_dir: None,
        },
    }
}

pub fn detect_all(
    root: &Path,
    home: &Path,
) -> (
    Vec<RuntimeEntry>,
    Vec<RuntimeRequirement>,
    Vec<RuntimeResolution>,
) {
    let installed = scan_installed(home);
    let requirements = detect_requirements(root);
    let resolutions = requirements
        .iter()
        .map(|requirement| resolve_runtime(&installed, requirement))
        .collect();
    (installed, requirements, resolutions)
}

pub fn path_prepend(root: &Path, home: &Path, current_path: &str) -> Option<String> {
    let (_, _, resolutions) = detect_all(root, home);
    let mut dirs: Vec<String> = Vec::new();
    for resolution in resolutions {
        if let Some(dir) = resolution.bin_dir {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    if dirs.is_empty() {
        return None;
    }
    dirs.push(current_path.to_string());
    Some(dirs.join(":"))
}

pub fn apply_toolchain_env(command: &mut tokio::process::Command, cwd: &Path) {
    let home = match std::env::var("HOME") {
        Ok(home) => PathBuf::from(home),
        Err(_) => return,
    };
    let current = std::env::var("PATH").unwrap_or_default();
    if let Some(path) = path_prepend(cwd, &home, &current) {
        command.env("PATH", path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-runtimes-{label}-{}-{}",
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

    fn make_bin(dir: &Path) {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("runtime"), "#!/bin/sh\n").unwrap();
    }

    #[test]
    fn scans_nvm_pyenv_uv_rustup_and_mise() {
        let home = temp_dir("home");
        let nvm = home.join(".nvm/versions/node/v20.11.0");
        make_bin(&nvm);
        let pyenv = home.join(".pyenv/versions/3.12.1");
        make_bin(&pyenv);
        let uv = home.join(".local/share/uv/python/cpython-3.11.7-linux-x86_64-gnu");
        make_bin(&uv);
        let rustup = home.join(".rustup/toolchains/1.93.1-x86_64-unknown-linux-gnu");
        make_bin(&rustup);
        let mise = home.join(".local/share/mise/installs/go/1.22.4");
        make_bin(&mise);
        let entries = scan_installed(&home);
        assert!(entries.iter().any(|entry| entry.runtime == "node"
            && entry.version == "20.11.0"
            && entry.source == "nvm"));
        assert!(entries.iter().any(|entry| entry.runtime == "python"
            && entry.version == "3.12.1"
            && entry.source == "pyenv"));
        assert!(entries.iter().any(|entry| entry.runtime == "python"
            && entry.version == "3.11.7"
            && entry.source == "uv"));
        assert!(entries
            .iter()
            .any(|entry| entry.runtime == "rust" && entry.version == "1.93.1"));
        assert!(entries.iter().any(|entry| entry.runtime == "go"
            && entry.version == "1.22.4"
            && entry.source == "mise"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn detects_project_version_requirements() {
        let root = temp_dir("project");
        std::fs::write(root.join(".nvmrc"), "20\n").unwrap();
        std::fs::write(
            root.join("package.json"),
            "{\"engines\":{\"node\":\">=18\"}}",
        )
        .unwrap();
        std::fs::write(root.join(".python-version"), "3.12.1\n").unwrap();
        std::fs::write(
            root.join("pyproject.toml"),
            "[project]\nname = \"demo\"\nrequires-python = \">=3.11\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.93.1\"\n",
        )
        .unwrap();
        std::fs::write(root.join("go.mod"), "module example.com/demo\n\ngo 1.22\n").unwrap();
        let requirements = detect_requirements(&root);
        let by_source: Vec<(&str, &str)> = requirements
            .iter()
            .map(|item| (item.source.as_str(), item.version.as_str()))
            .collect();
        assert!(by_source.contains(&(".nvmrc", "20")));
        assert!(by_source.contains(&("package.json engines.node", ">=18")));
        assert!(by_source.contains(&(".python-version", "3.12.1")));
        assert!(by_source.contains(&("pyproject.toml requires-python", ">=3.11")));
        assert!(by_source.contains(&("rust-toolchain.toml", "1.93.1")));
        assert!(by_source.contains(&("go.mod", "1.22")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_the_newest_matching_installed_runtime() {
        let installed = vec![
            RuntimeEntry {
                runtime: "node".to_string(),
                version: "18.19.0".to_string(),
                source: "nvm".to_string(),
                bin_dir: "/home/u/.nvm/versions/node/v18.19.0/bin".to_string(),
            },
            RuntimeEntry {
                runtime: "node".to_string(),
                version: "20.11.0".to_string(),
                source: "nvm".to_string(),
                bin_dir: "/home/u/.nvm/versions/node/v20.11.0/bin".to_string(),
            },
        ];
        let requirement = RuntimeRequirement {
            runtime: "node".to_string(),
            version: ">=18".to_string(),
            source: ".nvmrc".to_string(),
        };
        let resolved = resolve_runtime(&installed, &requirement);
        assert_eq!(resolved.resolved.as_deref(), Some("20.11.0"));
        let exact = RuntimeRequirement {
            runtime: "node".to_string(),
            version: "18".to_string(),
            source: ".nvmrc".to_string(),
        };
        assert_eq!(
            resolve_runtime(&installed, &exact).resolved.as_deref(),
            Some("18.19.0")
        );
        let missing = RuntimeRequirement {
            runtime: "python".to_string(),
            version: "3.12".to_string(),
            source: ".python-version".to_string(),
        };
        let resolution = resolve_runtime(&installed, &missing);
        assert!(resolution.resolved.is_none());
        assert!(resolution.reason.contains("no installed python"));
    }

    #[test]
    fn builds_a_path_prepend_for_resolved_runtimes() {
        let home = temp_dir("path-home");
        let node = home.join(".nvm/versions/node/v20.11.0");
        make_bin(&node);
        let root = temp_dir("path-project");
        std::fs::write(root.join(".nvmrc"), "20\n").unwrap();
        let path = path_prepend(&root, &home, "/usr/bin:/bin").unwrap();
        assert!(path.starts_with(&node.join("bin").to_string_lossy().to_string()));
        assert!(path.ends_with(":/usr/bin:/bin"));
        assert!(path_prepend(&root, &home.join("nowhere"), "/usr/bin").is_none());
        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&root);
    }
}
