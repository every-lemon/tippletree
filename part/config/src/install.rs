use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::plugins::{
    validate_extension_name, InstallRegistry, InstalledPlugin, InstalledSkill, PluginManifest,
    MANIFEST_FILE, PLUGINS_DIR, SKILLS_DIR,
};
use crate::skills::{load_skill_file, SkillDefinition};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledSkillOutcome {
    pub name: String,
    pub description: String,
    pub source: String,
    pub commit: String,
    pub installed_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPluginOutcome {
    pub name: String,
    pub version: String,
    pub source: String,
    pub commit: String,
    pub installed_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginSummary {
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub source: String,
    pub commit: String,
    pub skills_dir: Option<PathBuf>,
    pub hook_count: usize,
    pub error: Option<String>,
}

struct TempClone {
    path: PathBuf,
}

impl Drop for TempClone {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("tipple-{label}-{}-{nanos}", std::process::id()))
}

fn git_failure(args: &[&str], stderr: &str) -> String {
    let detail = stderr.trim();
    let hint = if detail.contains("Could not resolve host")
        || detail.contains("unable to access")
        || detail.contains("Connection refused")
        || detail.contains("timed out")
    {
        " (network unavailable; check the URL and your connection)"
    } else if detail.contains("not found") || detail.contains("does not exist") {
        " (repository or ref not found)"
    } else {
        ""
    };
    if detail.is_empty() {
        format!("git {} failed{hint}", args.join(" "))
    } else {
        format!("git {} failed: {detail}{hint}", args.join(" "))
    }
}

fn run_git(args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
    let mut command = Command::new("git");
    command.args(args);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command.env("GIT_TERMINAL_PROMPT", "0");
    let output = command.output().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            "git is not installed or not on PATH; install git to fetch skills and plugins"
                .to_string()
        } else {
            format!("cannot run git: {err}")
        }
    })?;
    if !output.status.success() {
        return Err(git_failure(args, &String::from_utf8_lossy(&output.stderr)));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn clone_repo(
    url: &str,
    git_ref: Option<&str>,
    label: &str,
) -> Result<(TempClone, String), String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("repository URL cannot be empty".to_string());
    }
    let dest = unique_temp_dir(label);
    let dest_text = dest.display().to_string();
    let mut args: Vec<&str> = vec!["clone", "--quiet", "--depth", "1"];
    if let Some(git_ref) = git_ref.map(str::trim).filter(|value| !value.is_empty()) {
        args.push("--branch");
        args.push(git_ref);
    }
    args.push("--");
    args.push(url);
    args.push(&dest_text);
    if let Err(err) = run_git(&args, None) {
        let _ = fs::remove_dir_all(&dest);
        return Err(err);
    }
    let commit = match run_git(&["rev-parse", "HEAD"], Some(&dest)) {
        Ok(commit) => commit,
        Err(err) => {
            let _ = fs::remove_dir_all(&dest);
            return Err(err);
        }
    };
    Ok((TempClone { path: dest }, commit))
}

fn copy_tree(src: &Path, dest: &Path) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|err| format!("cannot create {}: {err}", dest.display()))?;
    let entries =
        fs::read_dir(src).map_err(|err| format!("cannot read {}: {err}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("cannot read {}: {err}", src.display()))?;
        let name = entry.file_name();
        if name == ".git" {
            continue;
        }
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|err| format!("cannot inspect {}: {err}", path.display()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let target = dest.join(&name);
        if meta.is_dir() {
            copy_tree(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target).map_err(|err| {
                format!(
                    "cannot copy {} to {}: {err}",
                    path.display(),
                    target.display()
                )
            })?;
        }
    }
    Ok(())
}

fn replace_dir(staged_src: &Path, dest: &Path, label: &str) -> Result<(), String> {
    let staging = unique_temp_dir(&format!("{label}-dst"));
    copy_tree(staged_src, &staging)?;
    if dest.exists() {
        if dest.is_dir() {
            fs::remove_dir_all(dest)
                .map_err(|err| format!("cannot replace {}: {err}", dest.display()))?;
        } else {
            fs::remove_file(dest)
                .map_err(|err| format!("cannot replace {}: {err}", dest.display()))?;
        }
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    if let Err(err) = fs::rename(&staging, dest) {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!("cannot install into {}: {err}", dest.display()));
    }
    Ok(())
}

struct DiscoveredSkill {
    definition: SkillDefinition,
    root: PathBuf,
}

fn discover_skills(repo_root: &Path) -> Result<Vec<DiscoveredSkill>, String> {
    let root_file = repo_root.join("SKILL.md");
    if root_file.is_file() {
        let definition =
            load_skill_file(&root_file).map_err(|err| format!("{}: {err}", root_file.display()))?;
        return Ok(vec![DiscoveredSkill {
            definition,
            root: repo_root.to_path_buf(),
        }]);
    }
    let mut found = Vec::new();
    let mut search_dirs = Vec::new();
    let skills_dir = repo_root.join("skills");
    if skills_dir.is_dir() {
        search_dirs.push(skills_dir);
    } else {
        search_dirs.push(repo_root.to_path_buf());
    }
    for dir in search_dirs {
        let entries =
            fs::read_dir(&dir).map_err(|err| format!("cannot read {}: {err}", dir.display()))?;
        let mut candidates: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .filter(|path| path.join("SKILL.md").is_file())
            .collect();
        candidates.sort();
        for candidate in candidates {
            let file = candidate.join("SKILL.md");
            let definition =
                load_skill_file(&file).map_err(|err| format!("{}: {err}", file.display()))?;
            found.push(DiscoveredSkill {
                definition,
                root: candidate,
            });
        }
    }
    if found.is_empty() {
        return Err(
            "no SKILL.md found: expected SKILL.md or skills/<name>/SKILL.md in the repository"
                .to_string(),
        );
    }
    Ok(found)
}

fn skills_root(config_dir: &Path) -> PathBuf {
    config_dir.join(SKILLS_DIR)
}

fn plugins_root(config_dir: &Path) -> PathBuf {
    config_dir.join(PLUGINS_DIR)
}

pub fn install_skill_repo(
    config_dir: &Path,
    url: &str,
    git_ref: Option<&str>,
    force: bool,
) -> Result<Vec<InstalledSkillOutcome>, String> {
    let (clone, commit) = clone_repo(url, git_ref, "skill-clone")?;
    let discovered = discover_skills(&clone.path)?;
    let mut registry = InstallRegistry::load(config_dir);
    let mut seen = Vec::new();
    for skill in &discovered {
        let name = validate_extension_name("skill", &skill.definition.name)?;
        if seen.contains(&name) {
            return Err(format!("repository defines two skills named `{name}`"));
        }
        seen.push(name.clone());
        let dest = skills_root(config_dir).join(&name);
        let managed = registry.skills.contains_key(&name);
        if dest.exists() && !managed && !force {
            return Err(format!(
                "skill `{name}` already exists at {} (pass --force to replace it)",
                dest.display()
            ));
        }
    }
    let mut outcomes = Vec::new();
    for skill in discovered {
        let name = validate_extension_name("skill", &skill.definition.name)?;
        let dest = skills_root(config_dir).join(&name);
        replace_dir(&skill.root, &dest, "skill-copy")?;
        registry.skills.insert(
            name.clone(),
            InstalledSkill {
                source: url.trim().to_string(),
                commit: commit.clone(),
                git_ref: git_ref.map(|value| value.trim().to_string()),
            },
        );
        outcomes.push(InstalledSkillOutcome {
            name,
            description: skill.definition.description,
            source: url.trim().to_string(),
            commit: commit.clone(),
            installed_dir: dest,
        });
    }
    registry.save(config_dir)?;
    Ok(outcomes)
}

pub fn update_skill(
    config_dir: &Path,
    name: Option<&str>,
) -> Vec<Result<InstalledSkillOutcome, String>> {
    let registry = InstallRegistry::load(config_dir);
    let targets: Vec<(String, InstalledSkill)> = match name {
        Some(name) => match validate_extension_name("skill", name) {
            Ok(name) => match registry.skills.get(&name) {
                Some(record) => vec![(name, record.clone())],
                None => {
                    return vec![Err(format!(
                        "skill `{name}` is not tracked as installed (add it with `tipple skills add <url>`)"
                    ))]
                }
            },
            Err(err) => return vec![Err(err)],
        },
        None => registry
            .skills
            .iter()
            .map(|(name, record)| (name.clone(), record.clone()))
            .collect(),
    };
    targets
        .iter()
        .map(|(name, record)| update_one_skill(config_dir, name, record))
        .collect()
}

fn update_one_skill(
    config_dir: &Path,
    name: &str,
    record: &InstalledSkill,
) -> Result<InstalledSkillOutcome, String> {
    let (clone, commit) = clone_repo(&record.source, record.git_ref.as_deref(), "skill-update")?;
    let discovered = discover_skills(&clone.path)?;
    let skill = discovered
        .into_iter()
        .find(|skill| skill.definition.name == name)
        .ok_or_else(|| {
            format!(
                "repository {} no longer defines skill `{name}`",
                record.source
            )
        })?;
    let dest = skills_root(config_dir).join(name);
    replace_dir(&skill.root, &dest, "skill-copy")?;
    let mut registry = InstallRegistry::load(config_dir);
    registry.skills.insert(
        name.to_string(),
        InstalledSkill {
            source: record.source.clone(),
            commit: commit.clone(),
            git_ref: record.git_ref.clone(),
        },
    );
    registry.save(config_dir)?;
    Ok(InstalledSkillOutcome {
        name: name.to_string(),
        description: skill.definition.description,
        source: record.source.clone(),
        commit,
        installed_dir: dest,
    })
}

pub fn remove_skill(config_dir: &Path, name: &str) -> Result<String, String> {
    let name = validate_extension_name("skill", name)?;
    let mut registry = InstallRegistry::load(config_dir);
    let tracked = registry.skills.remove(&name).is_some();
    let dest = skills_root(config_dir).join(&name);
    let existed = dest.is_dir();
    if !existed && !tracked {
        return Err(format!("no skill named `{name}` is installed"));
    }
    if existed {
        fs::remove_dir_all(&dest)
            .map_err(|err| format!("cannot remove {}: {err}", dest.display()))?;
    }
    if tracked {
        registry.save(config_dir)?;
    }
    Ok(format!("removed skill {name}"))
}

pub fn find_manifest(repo_root: &Path) -> Result<PluginManifest, String> {
    let manifest_path = repo_root.join(MANIFEST_FILE);
    if !manifest_path.is_file() {
        return Err(format!(
            "plugin repository has no {MANIFEST_FILE} at its root"
        ));
    }
    let manifest = PluginManifest::load(repo_root)?;
    if let Some(skills) = manifest.skills_dir(repo_root) {
        let skills = skills?;
        if !skills.is_dir() {
            return Err(format!(
                "plugin skills directory `{}` does not exist in the repository",
                skills.display()
            ));
        }
    }
    Ok(manifest)
}

pub fn install_plugin_repo(
    config_dir: &Path,
    url: &str,
    git_ref: Option<&str>,
    force: bool,
) -> Result<InstalledPluginOutcome, String> {
    let (clone, commit) = clone_repo(url, git_ref, "plugin-clone")?;
    let manifest = find_manifest(&clone.path)?;
    install_plugin_tree(
        config_dir,
        &clone.path,
        &manifest,
        url,
        &commit,
        git_ref,
        force,
    )
}

pub fn install_plugin_tree(
    config_dir: &Path,
    source_dir: &Path,
    manifest: &PluginManifest,
    source: &str,
    commit: &str,
    git_ref: Option<&str>,
    force: bool,
) -> Result<InstalledPluginOutcome, String> {
    let mut registry = InstallRegistry::load(config_dir);
    let dest = plugins_root(config_dir).join(&manifest.name);
    let managed = registry.plugins.contains_key(&manifest.name);
    if dest.exists() && !managed && !force {
        return Err(format!(
            "plugin `{}` already exists at {} (pass --force to replace it)",
            manifest.name,
            dest.display()
        ));
    }
    replace_dir(source_dir, &dest, "plugin-copy")?;
    registry.plugins.insert(
        manifest.name.clone(),
        InstalledPlugin {
            source: source.trim().to_string(),
            commit: commit.to_string(),
            enabled: true,
            git_ref: git_ref.map(|value| value.trim().to_string()),
            version: manifest.version.clone(),
        },
    );
    registry.save(config_dir)?;
    Ok(InstalledPluginOutcome {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        source: source.trim().to_string(),
        commit: commit.to_string(),
        installed_dir: dest,
    })
}

pub fn remove_plugin(config_dir: &Path, name: &str) -> Result<String, String> {
    let name = validate_extension_name("plugin", name)?;
    let mut registry = InstallRegistry::load(config_dir);
    let tracked = registry.plugins.remove(&name).is_some();
    let dest = plugins_root(config_dir).join(&name);
    let existed = dest.is_dir();
    if !existed && !tracked {
        return Err(format!("no plugin named `{name}` is installed"));
    }
    if existed {
        fs::remove_dir_all(&dest)
            .map_err(|err| format!("cannot remove {}: {err}", dest.display()))?;
    }
    if tracked {
        registry.save(config_dir)?;
    }
    Ok(format!("removed plugin {name}"))
}

pub fn set_plugin_enabled(config_dir: &Path, name: &str, enabled: bool) -> Result<String, String> {
    let name = validate_extension_name("plugin", name)?;
    let mut registry = InstallRegistry::load(config_dir);
    let Some(record) = registry.plugins.get_mut(&name) else {
        return Err(format!("no plugin named `{name}` is installed"));
    };
    record.enabled = enabled;
    registry.save(config_dir)?;
    let state = if enabled { "enabled" } else { "disabled" };
    Ok(format!("{state} plugin {name}"))
}

pub fn list_plugins(config_dir: &Path) -> Vec<PluginSummary> {
    let registry = InstallRegistry::load(config_dir);
    let mut summaries = Vec::new();
    for (name, record) in &registry.plugins {
        let plugin_dir = plugins_root(config_dir).join(name);
        let manifest = PluginManifest::load(&plugin_dir);
        match manifest {
            Ok(manifest) => {
                let skills_dir = manifest.skills_dir(&plugin_dir).and_then(|dir| match dir {
                    Ok(dir) if dir.is_dir() => Some(dir),
                    _ => None,
                });
                let hook_count = manifest.hook_entries(&plugin_dir).len();
                summaries.push(PluginSummary {
                    name: name.clone(),
                    version: if record.version.is_empty() {
                        manifest.version
                    } else {
                        record.version.clone()
                    },
                    enabled: record.enabled,
                    source: record.source.clone(),
                    commit: record.commit.clone(),
                    skills_dir,
                    hook_count,
                    error: None,
                });
            }
            Err(err) => summaries.push(PluginSummary {
                name: name.clone(),
                version: record.version.clone(),
                enabled: record.enabled,
                source: record.source.clone(),
                commit: record.commit.clone(),
                skills_dir: None,
                hook_count: 0,
                error: Some(err),
            }),
        }
    }
    summaries
}
