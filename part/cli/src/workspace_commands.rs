use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tipple_config::{MemoryPaths, MemoryScope, MemoryStore, Paths, Permission};

use crate::{Output, WorkspaceAction, WorkspaceArgs};

const MANIFEST: &str = "workspace.toml";
const MEMORY_FILE: &str = "memory.md";
const PERMISSIONS_FILE: &str = "permissions.toml";
const SESSIONS_DIR: &str = "sessions";
const MAX_MEMORY_ENTRIES: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Manifest {
    name: String,
    description: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct SharedPermissions {
    default: Option<String>,
    permissions: BTreeMap<String, String>,
}

pub fn workspace_command(args: WorkspaceArgs) -> Output {
    let paths = tipple_config::paths();
    match args.action.unwrap_or(WorkspaceAction::Status) {
        WorkspaceAction::Init { name, dir } => init(&paths, &name, dir),
        WorkspaceAction::Status => status(&paths),
        WorkspaceAction::Share { session } => share(&paths, &session),
        WorkspaceAction::Sessions { import } => {
            if import {
                import_sessions(&paths)
            } else {
                list_sessions(&paths)
            }
        }
        WorkspaceAction::Memory { add } => match add {
            Some(text) => memory_add(&paths, &text),
            None => memory_list(&paths),
        },
        WorkspaceAction::Permissions { tool, level } => match (tool, level) {
            (Some(tool), Some(level)) => permissions_set(&paths, &tool, &level),
            (None, None) => permissions_show(&paths),
            _ => Output::error(
                "tipple workspace: give both a tool name and a level (allow, ask, or deny)"
                    .to_string(),
            ),
        },
        WorkspaceAction::Apply => apply(&paths),
    }
}

fn workspace_root(paths: &Paths) -> Result<PathBuf, String> {
    let config = tipple_config::load_from(&paths.config_file).unwrap_or_default();
    match config.workspace.path {
        Some(value) if !value.trim().is_empty() => Ok(PathBuf::from(value.trim())),
        _ => Err(
            "no team workspace configured; run `tipple workspace init <name>` first".to_string(),
        ),
    }
}

fn init(paths: &Paths, name: &str, dir: Option<PathBuf>) -> Output {
    let name = name.trim();
    if name.is_empty() {
        return Output::error("tipple workspace: workspace name is empty".to_string());
    }
    let root = dir.unwrap_or_else(|| paths.state_dir.join("workspaces").join(slug(name)));
    if let Err(err) = fs::create_dir_all(root.join(SESSIONS_DIR)) {
        return Output::error(format!("tipple workspace: {}: {err}", root.display()));
    }
    let manifest_path = root.join(MANIFEST);
    if !manifest_path.is_file() {
        let manifest = Manifest {
            name: name.to_string(),
            description: String::new(),
        };
        if let Err(err) = write_manifest(&manifest_path, &manifest) {
            return Output::error(format!("tipple workspace: {err}"));
        }
    }
    for file in [MEMORY_FILE, PERMISSIONS_FILE] {
        let path = root.join(file);
        if !path.is_file() {
            if let Err(err) = fs::write(&path, "") {
                return Output::error(format!("tipple workspace: {}: {err}", path.display()));
            }
        }
    }
    let mut config = tipple_config::load_from(&paths.config_file).unwrap_or_default();
    config.workspace.path = Some(root.display().to_string());
    if let Err(err) = tipple_config::save_to(&config, &paths.config_file) {
        return Output::error(format!("tipple workspace: {err}"));
    }
    Output::ok(format!("team workspace {name} at {}\n", root.display()))
}

fn status(paths: &Paths) -> Output {
    let root = match workspace_root(paths) {
        Ok(root) => root,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let manifest = read_manifest(&root);
    let sessions = shared_session_ids(&root);
    let memory = read_memory(&root);
    let permissions = read_permissions(&root);
    let mut text = format!(
        "workspace: {}\npath: {}\nsessions: {}\nmemory entries: {}\nshared permissions: {}",
        if manifest.name.is_empty() {
            "(unnamed)".to_string()
        } else {
            manifest.name.clone()
        },
        root.display(),
        sessions.len(),
        memory.len(),
        permissions.permissions.len()
    );
    if !manifest.description.trim().is_empty() {
        text.push_str(&format!("\ndescription: {}", manifest.description.trim()));
    }
    for id in &sessions {
        text.push_str(&format!("\n  session {id}"));
    }
    for entry in &memory {
        text.push_str(&format!("\n  memory {entry}"));
    }
    for (tool, level) in &permissions.permissions {
        text.push_str(&format!("\n  permission {tool} = {level}"));
    }
    if let Some(default) = &permissions.default {
        text.push_str(&format!("\n  permission default = {default}"));
    }
    Output::ok(format!("{text}\n"))
}

fn share(paths: &Paths, session: &str) -> Output {
    let root = match workspace_root(paths) {
        Ok(root) => root,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let id = session.trim();
    if id.is_empty()
        || !id.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
    {
        return Output::error(format!("tipple workspace: invalid session id `{id}`"));
    }
    let source = paths.sessions_dir.join(format!("{id}.jsonl"));
    let bytes = match fs::read(&source) {
        Ok(bytes) => bytes,
        Err(err) => {
            return Output::error(format!(
                "tipple workspace: session {id} not found at {}: {err}",
                source.display()
            ))
        }
    };
    let target_dir = root.join(SESSIONS_DIR);
    if let Err(err) = fs::create_dir_all(&target_dir) {
        return Output::error(format!("tipple workspace: {}: {err}", target_dir.display()));
    }
    let target = target_dir.join(format!("{id}.jsonl"));
    match fs::write(&target, bytes) {
        Ok(()) => Output::ok(format!("shared session {id} in {}\n", target.display())),
        Err(err) => Output::error(format!("tipple workspace: {}: {err}", target.display())),
    }
}

fn list_sessions(paths: &Paths) -> Output {
    let root = match workspace_root(paths) {
        Ok(root) => root,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let ids = shared_session_ids(&root);
    if ids.is_empty() {
        return Output::ok("no shared sessions\n".to_string());
    }
    let mut text = String::new();
    for id in ids {
        text.push_str(&format!("{id}\n"));
    }
    Output::ok(text)
}

fn import_sessions(paths: &Paths) -> Output {
    let root = match workspace_root(paths) {
        Ok(root) => root,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    match copy_shared_sessions(paths, &root) {
        Ok(imported) => {
            if !imported.is_empty() {
                let _ = tipple_session::SessionStore::from_paths(paths).reindex();
            }
            if imported.is_empty() {
                Output::ok("no new shared sessions\n".to_string())
            } else {
                let mut text = format!("imported {} shared sessions", imported.len());
                for id in imported {
                    text.push_str(&format!("\n  {id}"));
                }
                Output::ok(format!("{text}\n"))
            }
        }
        Err(err) => Output::error(format!("tipple workspace: {err}")),
    }
}

fn copy_shared_sessions(paths: &Paths, root: &Path) -> Result<Vec<String>, String> {
    let mut imported = Vec::new();
    let dir = root.join(SESSIONS_DIR);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Ok(imported);
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let target = paths.sessions_dir.join(name);
        if target.exists() {
            continue;
        }
        fs::create_dir_all(&paths.sessions_dir)
            .map_err(|err| format!("{}: {err}", paths.sessions_dir.display()))?;
        fs::copy(&path, &target).map_err(|err| format!("{}: {err}", target.display()))?;
        imported.push(name.trim_end_matches(".jsonl").to_string());
    }
    imported.sort();
    Ok(imported)
}

fn memory_list(paths: &Paths) -> Output {
    let root = match workspace_root(paths) {
        Ok(root) => root,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let entries = read_memory(&root);
    if entries.is_empty() {
        return Output::ok("no shared memory entries\n".to_string());
    }
    let mut text = String::new();
    for (index, entry) in entries.iter().enumerate() {
        text.push_str(&format!("{}. {entry}\n", index + 1));
    }
    Output::ok(text)
}

fn memory_add(paths: &Paths, text: &str) -> Output {
    let root = match workspace_root(paths) {
        Ok(root) => root,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let entry = text.trim().trim_start_matches('-').trim().to_string();
    if entry.is_empty() {
        return Output::error("tipple workspace: memory entry is empty".to_string());
    }
    let mut entries = read_memory(&root);
    if entries.iter().any(|existing| existing == &entry) {
        return Output::ok(format!("shared memory entry already present: {entry}\n"));
    }
    if entries.len() >= MAX_MEMORY_ENTRIES {
        return Output::error(format!(
            "tipple workspace: shared memory is full (max {MAX_MEMORY_ENTRIES} entries)"
        ));
    }
    entries.push(entry.clone());
    match write_memory(&root, &entries) {
        Ok(()) => Output::ok(format!("added to shared memory: {entry}\n")),
        Err(err) => Output::error(format!("tipple workspace: {err}")),
    }
}

fn permissions_show(paths: &Paths) -> Output {
    let root = match workspace_root(paths) {
        Ok(root) => root,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let shared = read_permissions(&root);
    if shared.permissions.is_empty() && shared.default.is_none() {
        return Output::ok("no shared permissions\n".to_string());
    }
    let mut text = String::new();
    if let Some(default) = &shared.default {
        text.push_str(&format!("default: {default}\n"));
    }
    for (tool, level) in &shared.permissions {
        text.push_str(&format!("{tool}: {level}\n"));
    }
    Output::ok(text)
}

fn permissions_set(paths: &Paths, tool: &str, level: &str) -> Output {
    let root = match workspace_root(paths) {
        Ok(root) => root,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let tool = tool.trim();
    if tool.is_empty() {
        return Output::error("tipple workspace: tool name is empty".to_string());
    }
    let normalized = level.trim().to_ascii_lowercase();
    if parse_permission(&normalized).is_none() {
        return Output::error(format!(
            "tipple workspace: `{level}` is not a permission (use allow, ask, or deny)"
        ));
    }
    let mut shared = read_permissions(&root);
    if tool == "default" {
        shared.default = Some(normalized.clone());
    } else {
        shared
            .permissions
            .insert(tool.to_string(), normalized.clone());
    }
    match write_permissions(&root, &shared) {
        Ok(()) => Output::ok(format!("shared permission {tool} = {normalized}\n")),
        Err(err) => Output::error(format!("tipple workspace: {err}")),
    }
}

fn apply(paths: &Paths) -> Output {
    let root = match workspace_root(paths) {
        Ok(root) => root,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let imported = match copy_shared_sessions(paths, &root) {
        Ok(imported) => imported,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    if !imported.is_empty() {
        let _ = tipple_session::SessionStore::from_paths(paths).reindex();
    }
    let store = MemoryStore::new(MemoryPaths {
        global: paths.config_dir.join(MEMORY_FILE),
        project: paths.config_dir.join("project-memory.md"),
    });
    let mut added_memory = 0;
    let mut memory_errors = Vec::new();
    let existing: Vec<String> = store
        .list_scope(MemoryScope::Global)
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.text)
        .collect();
    for entry in read_memory(&root) {
        if existing.contains(&entry) {
            continue;
        }
        match store.add(MemoryScope::Global, &entry) {
            Ok(_) => added_memory += 1,
            Err(err) => memory_errors.push(format!("{entry}: {err}")),
        }
    }
    let shared = read_permissions(&root);
    let mut applied_permissions = 0;
    let mut config = tipple_config::load_from(&paths.config_file).unwrap_or_default();
    for (tool, level) in &shared.permissions {
        if let Some(permission) = parse_permission(level) {
            config.tools.permissions.insert(tool.clone(), permission);
            applied_permissions += 1;
        }
    }
    if let Some(default) = shared.default.as_deref().and_then(parse_permission) {
        config.tools.default = default;
        applied_permissions += 1;
    }
    if applied_permissions > 0 {
        if let Err(err) = tipple_config::save_to(&config, &paths.config_file) {
            return Output::error(format!("tipple workspace: {err}"));
        }
    }
    let mut text = format!(
        "imported sessions: {}\nshared memory entries: {}\nshared permissions applied: {}\n",
        imported.len(),
        added_memory,
        applied_permissions
    );
    for id in imported {
        text.push_str(&format!("  session {id}\n"));
    }
    for error in memory_errors {
        text.push_str(&format!("  memory skipped: {error}\n"));
    }
    Output::ok(text)
}

fn parse_permission(value: &str) -> Option<Permission> {
    match value.trim().to_ascii_lowercase().as_str() {
        "allow" => Some(Permission::Allow),
        "ask" => Some(Permission::Ask),
        "deny" => Some(Permission::Deny),
        _ => None,
    }
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            out.push(character.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "team".to_string()
    } else {
        trimmed
    }
}

fn read_manifest(root: &Path) -> Manifest {
    fs::read_to_string(root.join(MANIFEST))
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_manifest(path: &Path, manifest: &Manifest) -> Result<(), String> {
    let text = toml::to_string_pretty(manifest).map_err(|err| err.to_string())?;
    fs::write(path, text).map_err(|err| format!("{}: {err}", path.display()))
}

fn shared_session_ids(root: &Path) -> Vec<String> {
    let mut ids = Vec::new();
    if let Ok(entries) = fs::read_dir(root.join(SESSIONS_DIR)) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|value| value.to_str()) != Some("jsonl") {
                continue;
            }
            if let Some(name) = path.file_name().and_then(|value| value.to_str()) {
                ids.push(name.trim_end_matches(".jsonl").to_string());
            }
        }
    }
    ids.sort();
    ids
}

fn read_memory(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join(MEMORY_FILE))
        .unwrap_or_default()
        .lines()
        .map(|line| line.trim().trim_start_matches('-').trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

fn write_memory(root: &Path, entries: &[String]) -> Result<(), String> {
    let mut text = String::new();
    for entry in entries {
        text.push_str(&format!("- {entry}\n"));
    }
    let path = root.join(MEMORY_FILE);
    fs::write(&path, text).map_err(|err| format!("{}: {err}", path.display()))
}

fn read_permissions(root: &Path) -> SharedPermissions {
    fs::read_to_string(root.join(PERMISSIONS_FILE))
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

fn write_permissions(root: &Path, shared: &SharedPermissions) -> Result<(), String> {
    let text = toml::to_string_pretty(shared).map_err(|err| err.to_string())?;
    let path = root.join(PERMISSIONS_FILE);
    fs::write(&path, text).map_err(|err| format!("{}: {err}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_paths(name: &str) -> Paths {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "tipple-workspace-{name}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let config_dir = root.join("config");
        let state_dir = root.join("state");
        let sessions_dir = state_dir.join("sessions");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(&sessions_dir).unwrap();
        Paths {
            portable: false,
            config_file: config_dir.join("config.toml"),
            config_dir,
            sessions_dir,
            update_staging_dir: state_dir.join("update"),
            state_dir,
        }
    }

    fn sample_paths(name: &str) -> (Paths, PathBuf) {
        let paths = temp_paths(name);
        let dir = paths.state_dir.join("shared");
        fs::create_dir_all(dir.join(SESSIONS_DIR)).unwrap();
        write_manifest(
            &dir.join(MANIFEST),
            &Manifest {
                name: "acme".to_string(),
                description: String::new(),
            },
        )
        .unwrap();
        fs::write(dir.join(MEMORY_FILE), "- shared tip\n").unwrap();
        fs::write(
            dir.join(PERMISSIONS_FILE),
            "default = \"ask\"\n[permissions]\nwrite = \"allow\"\n",
        )
        .unwrap();
        let mut config = tipple_config::Config::default();
        config.workspace.path = Some(dir.display().to_string());
        tipple_config::save_to(&config, &paths.config_file).unwrap();
        (paths, dir)
    }

    #[test]
    fn slug_normalizes_names() {
        assert_eq!(slug("Acme Platform Team"), "acme-platform-team");
        assert_eq!(slug("!!!"), "team");
    }

    #[test]
    fn init_writes_layout_and_config() {
        let paths = temp_paths("init");
        let output = init(&paths, "Acme Team", None);
        assert_eq!(output.code, 0, "{}", output.stderr);
        let root = paths.state_dir.join("workspaces").join("acme-team");
        assert!(root.join(SESSIONS_DIR).is_dir());
        assert!(root.join(MEMORY_FILE).is_file());
        assert!(root.join(PERMISSIONS_FILE).is_file());
        let config = tipple_config::load_from(&paths.config_file).unwrap();
        assert_eq!(
            config.workspace.path.as_deref(),
            Some(root.display().to_string().as_str())
        );
    }

    #[test]
    fn share_copies_a_local_session_into_the_workspace() {
        let (paths, dir) = sample_paths("share");
        fs::write(paths.sessions_dir.join("abc123.jsonl"), "{}\n").unwrap();
        let output = share(&paths, "abc123");
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert_eq!(
            fs::read_to_string(dir.join(SESSIONS_DIR).join("abc123.jsonl")).unwrap(),
            "{}\n"
        );
        assert_eq!(share(&paths, "missing").code, 1);
    }

    #[test]
    fn import_pulls_shared_sessions_once() {
        let (paths, dir) = sample_paths("import");
        fs::write(dir.join(SESSIONS_DIR).join("shared1.jsonl"), "{}\n").unwrap();
        let imported = copy_shared_sessions(&paths, &dir).unwrap();
        assert_eq!(imported, vec!["shared1".to_string()]);
        assert!(paths.sessions_dir.join("shared1.jsonl").is_file());
        let again = copy_shared_sessions(&paths, &dir).unwrap();
        assert!(again.is_empty());
    }

    #[test]
    fn memory_entries_round_trip() {
        let (paths, dir) = sample_paths("memory");
        let output = memory_add(&paths, "always run the formatter");
        assert_eq!(output.code, 0, "{}", output.stderr);
        let entries = read_memory(&dir);
        assert_eq!(
            entries,
            vec![
                "shared tip".to_string(),
                "always run the formatter".to_string()
            ]
        );
        let duplicate = memory_add(&paths, "shared tip");
        assert_eq!(duplicate.code, 0);
        assert_eq!(read_memory(&dir).len(), 2);
    }

    #[test]
    fn permissions_set_validates_levels() {
        let (paths, dir) = sample_paths("permissions");
        assert_eq!(permissions_set(&paths, "shell", "deny").code, 0);
        assert_eq!(permissions_set(&paths, "shell", "sometimes").code, 1);
        let shared = read_permissions(&dir);
        assert_eq!(
            shared.permissions.get("shell").map(String::as_str),
            Some("deny")
        );
        assert_eq!(
            shared.permissions.get("write").map(String::as_str),
            Some("allow")
        );
    }

    #[test]
    fn permissions_survive_tool_names_outside_bare_toml_keys() {
        let (paths, dir) = sample_paths("dotted");
        assert_eq!(permissions_set(&paths, "shell", "deny").code, 0);
        assert_eq!(permissions_set(&paths, "mcp.search.web", "allow").code, 0);
        assert_eq!(permissions_set(&paths, "default", "allow").code, 0);
        let shared = read_permissions(&dir);
        assert_eq!(
            shared.permissions.get("shell").map(String::as_str),
            Some("deny")
        );
        assert_eq!(
            shared.permissions.get("mcp.search.web").map(String::as_str),
            Some("allow")
        );
        assert_eq!(shared.default.as_deref(), Some("allow"));
        let text = fs::read_to_string(dir.join(PERMISSIONS_FILE)).unwrap();
        assert!(toml::from_str::<SharedPermissions>(&text).is_ok(), "{text}");
        assert_eq!(apply(&paths).code, 0);
        let config = tipple_config::load_from(&paths.config_file).unwrap();
        assert_eq!(
            config.tools.permissions.get("mcp.search.web"),
            Some(&Permission::Allow)
        );
        assert_eq!(config.tools.default, Permission::Allow);
    }

    #[test]
    fn apply_merges_memory_permissions_and_sessions() {
        let (paths, dir) = sample_paths("apply");
        fs::write(dir.join(SESSIONS_DIR).join("team1.jsonl"), "{}\n").unwrap();
        let output = apply(&paths);
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(paths.sessions_dir.join("team1.jsonl").is_file());
        let store = MemoryStore::new(MemoryPaths {
            global: paths.config_dir.join(MEMORY_FILE),
            project: paths.config_dir.join("project-memory.md"),
        });
        let entries = store.list_scope(MemoryScope::Global).unwrap();
        assert!(entries.iter().any(|entry| entry.text == "shared tip"));
        let config = tipple_config::load_from(&paths.config_file).unwrap();
        assert_eq!(
            config.tools.permissions.get("write"),
            Some(&Permission::Allow)
        );
        assert_eq!(config.tools.default, Permission::Ask);
    }
}
