use std::collections::BTreeMap;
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

fn staging_dir_for(dest: &Path, label: &str) -> PathBuf {
    let parent = dest.parent().unwrap_or_else(|| Path::new("."));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    parent.join(format!(".tipple-{label}-{}-{nanos}", std::process::id()))
}

fn replace_dir(staged_src: &Path, dest: &Path, label: &str) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let staging = staging_dir_for(dest, &format!("{label}-dst"));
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

fn canonical_key<'a, V>(entries: &'a BTreeMap<String, V>, name: &str) -> Option<&'a String> {
    entries
        .keys()
        .find(|key| key.as_str().eq_ignore_ascii_case(name))
}

fn prune_empty_root(root: &Path) {
    let empty = fs::read_dir(root)
        .map(|mut entries| entries.next().is_none())
        .unwrap_or(false);
    if empty {
        let _ = fs::remove_dir(root);
    }
}

fn remove_stale_dir(label: &str, path: &Path, keep: &Path) -> Result<(), String> {
    if !path.is_dir() {
        return Ok(());
    }
    if let (Ok(stale), Ok(kept)) = (fs::canonicalize(path), fs::canonicalize(keep)) {
        if stale == kept {
            return Ok(());
        }
    }
    fs::remove_dir_all(path)
        .map_err(|err| format!("cannot remove stale {label} at {}: {err}", path.display()))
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
    let mut registry = InstallRegistry::load_checked(config_dir)?;
    let mut seen: Vec<String> = Vec::new();
    for skill in &discovered {
        let name = validate_extension_name("skill", &skill.definition.name)?;
        if seen.iter().any(|other| other.eq_ignore_ascii_case(&name)) {
            return Err(format!("repository defines two skills named `{name}`"));
        }
        seen.push(name.clone());
        let dest = skills_root(config_dir).join(&name);
        let managed = canonical_key(&registry.skills, &name).is_some();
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
        let existing = canonical_key(&registry.skills, &name).cloned();
        replace_dir(&skill.root, &dest, "skill-copy")?;
        if let Some(key) = existing.as_deref().filter(|key| *key != &name) {
            remove_stale_dir(
                &format!("skill `{key}`"),
                &skills_root(config_dir).join(key),
                &dest,
            )?;
            registry.skills.remove(key);
        }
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
    let registry = match InstallRegistry::load_checked(config_dir) {
        Ok(registry) => registry,
        Err(err) => return vec![Err(err)],
    };
    let targets: Vec<(String, InstalledSkill)> = match name {
        Some(name) => match validate_extension_name("skill", name) {
            Ok(name) => {
                let tracked = canonical_key(&registry.skills, &name).and_then(|key| {
                    registry
                        .skills
                        .get(key)
                        .map(|record| (key.clone(), record.clone()))
                });
                match tracked {
                    Some(pair) => vec![pair],
                    None => {
                        return vec![Err(format!(
                            "skill `{name}` is not tracked as installed (add it with `tipple skills add <url>`)"
                        ))]
                    }
                }
            }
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
        .find(|skill| skill.definition.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| {
            format!(
                "repository {} no longer defines skill `{name}`",
                record.source
            )
        })?;
    let updated_name = validate_extension_name("skill", &skill.definition.name)?;
    let dest = skills_root(config_dir).join(&updated_name);
    replace_dir(&skill.root, &dest, "skill-copy")?;
    if updated_name != name {
        remove_stale_dir(
            &format!("skill `{name}`"),
            &skills_root(config_dir).join(name),
            &dest,
        )?;
    }
    let mut registry = InstallRegistry::load_checked(config_dir)?;
    if updated_name != name {
        registry.skills.remove(name);
    }
    registry.skills.insert(
        updated_name.clone(),
        InstalledSkill {
            source: record.source.clone(),
            commit: commit.clone(),
            git_ref: record.git_ref.clone(),
        },
    );
    registry.save(config_dir)?;
    Ok(InstalledSkillOutcome {
        name: updated_name,
        description: skill.definition.description,
        source: record.source.clone(),
        commit,
        installed_dir: dest,
    })
}

pub fn remove_skill(config_dir: &Path, name: &str) -> Result<String, String> {
    let name = validate_extension_name("skill", name)?;
    let mut registry = InstallRegistry::load_checked(config_dir)?;
    let tracked = canonical_key(&registry.skills, &name).cloned();
    let installed = tracked.clone().unwrap_or_else(|| name.clone());
    let dest = skills_root(config_dir).join(&installed);
    let existed = dest.is_dir();
    if !existed && tracked.is_none() {
        return Err(format!("no skill named `{name}` is installed"));
    }
    if existed {
        fs::remove_dir_all(&dest)
            .map_err(|err| format!("cannot remove {}: {err}", dest.display()))?;
        prune_empty_root(&skills_root(config_dir));
    }
    if let Some(key) = tracked {
        registry.skills.remove(&key);
        registry.save(config_dir)?;
    }
    Ok(format!("removed skill {installed}"))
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
    let mut registry = InstallRegistry::load_checked(config_dir)?;
    let dest = plugins_root(config_dir).join(&manifest.name);
    let existing = canonical_key(&registry.plugins, &manifest.name).cloned();
    let managed = existing.is_some();
    let was_enabled = existing
        .as_deref()
        .and_then(|key| registry.plugins.get(key))
        .map(|record| record.enabled)
        .unwrap_or(true);
    if dest.exists() && !managed && !force {
        return Err(format!(
            "plugin `{}` already exists at {} (pass --force to replace it)",
            manifest.name,
            dest.display()
        ));
    }
    replace_dir(source_dir, &dest, "plugin-copy")?;
    if let Some(key) = existing.as_deref().filter(|key| *key != &manifest.name) {
        remove_stale_dir(
            &format!("plugin `{key}`"),
            &plugins_root(config_dir).join(key),
            &dest,
        )?;
        registry.plugins.remove(key);
    }
    registry.plugins.insert(
        manifest.name.clone(),
        InstalledPlugin {
            source: source.trim().to_string(),
            commit: commit.to_string(),
            enabled: was_enabled,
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
    let mut registry = InstallRegistry::load_checked(config_dir)?;
    let tracked = canonical_key(&registry.plugins, &name).cloned();
    let installed = tracked.clone().unwrap_or_else(|| name.clone());
    let dest = plugins_root(config_dir).join(&installed);
    let existed = dest.is_dir();
    if !existed && tracked.is_none() {
        return Err(format!("no plugin named `{name}` is installed"));
    }
    if existed {
        fs::remove_dir_all(&dest)
            .map_err(|err| format!("cannot remove {}: {err}", dest.display()))?;
        prune_empty_root(&plugins_root(config_dir));
    }
    if let Some(key) = tracked {
        registry.plugins.remove(&key);
        registry.save(config_dir)?;
    }
    Ok(format!("removed plugin {installed}"))
}

pub fn set_plugin_enabled(config_dir: &Path, name: &str, enabled: bool) -> Result<String, String> {
    let name = validate_extension_name("plugin", name)?;
    let mut registry = InstallRegistry::load_checked(config_dir)?;
    let Some(key) = canonical_key(&registry.plugins, &name).cloned() else {
        return Err(format!("no plugin named `{name}` is installed"));
    };
    let Some(record) = registry.plugins.get_mut(&key) else {
        return Err(format!("no plugin named `{name}` is installed"));
    };
    record.enabled = enabled;
    registry.save(config_dir)?;
    let state = if enabled { "enabled" } else { "disabled" };
    Ok(format!("{state} plugin {key}"))
}

pub fn list_plugins(config_dir: &Path) -> Result<Vec<PluginSummary>, String> {
    let registry = InstallRegistry::load_checked(config_dir)?;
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
    Ok(summaries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tipple-install-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn stages_replacement_beside_the_destination() {
        let root = temp_root("staging");
        let dest = root.join("config").join("plugins").join("demo");
        let staging = staging_dir_for(&dest, "plugin-copy-dst");
        assert_eq!(staging.parent(), dest.parent());
        assert!(staging
            .file_name()
            .map(|name| name
                .to_string_lossy()
                .starts_with(".tipple-plugin-copy-dst-"))
            .unwrap_or(false));

        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("file.txt"), "payload").unwrap();
        replace_dir(&source, &dest, "plugin-copy").unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("file.txt")).unwrap(),
            "payload"
        );
        let leftovers: Vec<PathBuf> = fs::read_dir(dest.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .map(|name| name.to_string_lossy().starts_with(".tipple-"))
                    .unwrap_or(false)
            })
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");

        fs::write(source.join("file.txt"), "updated").unwrap();
        replace_dir(&source, &dest, "plugin-copy").unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("file.txt")).unwrap(),
            "updated"
        );
        let _ = fs::remove_dir_all(&root);
    }

    fn write_skill(dir: &Path, name: &str) {
        fs::create_dir_all(dir).unwrap();
        fs::write(
            dir.join("SKILL.md"),
            format!("---\nname: {name}\ndescription: {name} skill\n---\nUse {name}.\n"),
        )
        .unwrap();
    }

    #[test]
    fn discovers_a_root_skill_file_and_sorted_skill_directories() {
        let root = temp_root("discover");
        let single = root.join("single");
        write_skill(&single, "single");
        let found = discover_skills(&single).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].definition.name, "single");

        let repo = root.join("multi");
        write_skill(&repo.join("skills/beta"), "beta");
        write_skill(&repo.join("skills/alpha"), "alpha");
        fs::create_dir_all(repo.join("skills/not-a-skill")).unwrap();
        let found = discover_skills(&repo).unwrap();
        let names: Vec<&str> = found
            .iter()
            .map(|skill| skill.definition.name.as_str())
            .collect();
        assert_eq!(names, vec!["alpha", "beta"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discovery_reports_a_repository_without_any_skill() {
        let root = temp_root("no-skills");
        fs::create_dir_all(root.join("docs")).unwrap();
        let error = discover_skills(&root).err().unwrap();
        assert!(error.contains("no SKILL.md found"), "{error}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn installs_lists_toggles_and_removes_a_plugin_tree() {
        let root = temp_root("plugin");
        let config = root.join("config");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join(MANIFEST_FILE),
            "name = \"demo\"\nversion = \"0.1.0\"\ndescription = \"demo plugin\"\nskills = \"skills\"\n",
        )
        .unwrap();
        write_skill(&source.join("skills/demo"), "demo");

        let manifest = find_manifest(&source).unwrap();
        let outcome =
            install_plugin_tree(&config, &source, &manifest, "local", "abc123", None, false)
                .unwrap();
        assert_eq!(outcome.name, "demo");
        assert!(outcome.installed_dir.join(MANIFEST_FILE).is_file());

        let listed = list_plugins(&config).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "demo");
        assert!(listed[0].enabled);
        assert_eq!(listed[0].commit, "abc123");

        set_plugin_enabled(&config, "demo", false).unwrap();
        assert!(!list_plugins(&config).unwrap()[0].enabled);

        remove_plugin(&config, "demo").unwrap();
        assert!(list_plugins(&config).unwrap().is_empty());
        assert!(!outcome.installed_dir.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plugin_lookups_ignore_name_case_for_enable_and_remove() {
        let root = temp_root("plugin-case");
        let config = root.join("config");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join(MANIFEST_FILE),
            "name = \"Rust-Review\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let manifest = find_manifest(&source).unwrap();
        let outcome =
            install_plugin_tree(&config, &source, &manifest, "local", "abc", None, false).unwrap();
        assert_eq!(outcome.name, "Rust-Review");

        set_plugin_enabled(&config, "rust-review", false).unwrap();
        assert!(!list_plugins(&config).unwrap()[0].enabled);

        let removed = remove_plugin(&config, "rust-review").unwrap();
        assert_eq!(removed, "removed plugin Rust-Review");
        assert!(!outcome.installed_dir.exists());
        assert!(
            !plugins_root(&config).exists(),
            "empty plugins directory was left behind"
        );
        assert!(list_plugins(&config).unwrap().is_empty());
        assert!(remove_plugin(&config, "rust-review").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_one_of_two_plugins_keeps_the_plugins_root() {
        let root = temp_root("plugin-root");
        let config = root.join("config");
        for name in ["alpha", "beta"] {
            let source = root.join(name);
            fs::create_dir_all(&source).unwrap();
            fs::write(
                source.join(MANIFEST_FILE),
                format!("name = \"{name}\"\nversion = \"0.1.0\"\n"),
            )
            .unwrap();
            let manifest = find_manifest(&source).unwrap();
            install_plugin_tree(&config, &source, &manifest, "local", "abc", None, false).unwrap();
        }

        remove_plugin(&config, "alpha").unwrap();
        assert!(plugins_root(&config).join("beta").is_dir());
        let listed = list_plugins(&config).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "beta");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn skill_remove_ignores_name_case() {
        let root = temp_root("skill-case");
        let config = root.join("config");
        let dir = skills_root(&config).join("Rust-Review");
        write_skill(&dir, "Rust-Review");
        let mut registry = InstallRegistry::load(&config);
        registry.skills.insert(
            "Rust-Review".to_string(),
            InstalledSkill {
                source: "local".to_string(),
                commit: "abc".to_string(),
                git_ref: None,
            },
        );
        registry.save(&config).unwrap();

        let removed = remove_skill(&config, "rust-review").unwrap();
        assert_eq!(removed, "removed skill Rust-Review");
        assert!(!dir.exists());
        assert!(
            !skills_root(&config).exists(),
            "empty skills directory was left behind"
        );
        assert!(InstallRegistry::load(&config).skills.is_empty());
        assert!(remove_skill(&config, "rust-review").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reinstalling_with_a_differently_cased_name_replaces_the_old_directory() {
        let root = temp_root("plugin-variant");
        let config = root.join("config");
        let first = root.join("first");
        fs::create_dir_all(&first).unwrap();
        fs::write(
            first.join(MANIFEST_FILE),
            "name = \"rust-review\"\nversion = \"1.0.0\"\n",
        )
        .unwrap();
        fs::write(first.join("old-file.txt"), "old").unwrap();
        let manifest = find_manifest(&first).unwrap();
        let outcome =
            install_plugin_tree(&config, &first, &manifest, "local", "v1", None, false).unwrap();
        set_plugin_enabled(&config, "rust-review", false).unwrap();

        let second = root.join("second");
        fs::create_dir_all(&second).unwrap();
        fs::write(
            second.join(MANIFEST_FILE),
            "name = \"Rust-Review\"\nversion = \"1.2.0\"\n",
        )
        .unwrap();
        let manifest = find_manifest(&second).unwrap();
        let updated =
            install_plugin_tree(&config, &second, &manifest, "local", "v2", None, true).unwrap();
        assert_eq!(updated.name, "Rust-Review");
        assert!(
            !outcome.installed_dir.exists(),
            "old plugin directory survived the update"
        );
        assert!(updated.installed_dir.join(MANIFEST_FILE).is_file());
        let listed = list_plugins(&config).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "Rust-Review");
        assert_eq!(listed[0].version, "1.2.0");
        assert!(
            !listed[0].enabled,
            "disabled state should survive the rename"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_to_replace_an_unmanaged_plugin_directory_without_force() {
        let root = temp_root("unmanaged");
        let config = root.join("config");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join(MANIFEST_FILE),
            "name = \"demo\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let manifest = find_manifest(&source).unwrap();
        let dest = plugins_root(&config).join("demo");
        fs::create_dir_all(&dest).unwrap();

        let error = install_plugin_tree(&config, &source, &manifest, "local", "abc", None, false)
            .unwrap_err();
        assert!(error.contains("--force"), "{error}");

        install_plugin_tree(&config, &source, &manifest, "local", "abc", None, true).unwrap();
        assert!(dest.join(MANIFEST_FILE).is_file());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reinstalling_a_plugin_preserves_its_disabled_state() {
        let root = temp_root("reinstall");
        let config = root.join("config");
        let source = root.join("source");
        fs::create_dir_all(&source).unwrap();
        fs::write(
            source.join(MANIFEST_FILE),
            "name = \"demo\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        let manifest = find_manifest(&source).unwrap();
        install_plugin_tree(&config, &source, &manifest, "local", "abc", None, false).unwrap();
        set_plugin_enabled(&config, "demo", false).unwrap();
        install_plugin_tree(&config, &source, &manifest, "local", "def", None, true).unwrap();
        let listed = list_plugins(&config).unwrap();
        assert_eq!(listed.len(), 1);
        assert!(
            !listed[0].enabled,
            "reinstall must keep disabled plugins disabled"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn manifest_lookup_rejects_a_repository_without_one() {
        let root = temp_root("no-manifest");
        let error = find_manifest(&root).err().unwrap();
        assert!(error.contains(MANIFEST_FILE), "{error}");
        let _ = fs::remove_dir_all(&root);
    }
}
