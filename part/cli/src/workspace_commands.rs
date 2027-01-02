use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tipple_config::{MemoryPaths, MemoryScope, MemoryStore, Paths, Permission};

use crate::{Output, WorkspaceAction, WorkspaceArgs, WorkspaceMembersAction};

const MANIFEST: &str = "workspace.toml";
const MEMORY_FILE: &str = "memory.md";
const PERMISSIONS_FILE: &str = "permissions.toml";
const MEMBERS_FILE: &str = "members.toml";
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceRole {
    Viewer,
    Editor,
    Owner,
}

impl WorkspaceRole {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "owner" => Some(Self::Owner),
            "editor" => Some(Self::Editor),
            "viewer" => Some(Self::Viewer),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Editor => "editor",
            Self::Viewer => "viewer",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WorkspaceMember {
    name: String,
    role: WorkspaceRole,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct MembersFile {
    members: Vec<WorkspaceMember>,
}

impl MembersFile {
    fn find(&self, name: &str) -> Option<&WorkspaceMember> {
        self.members
            .iter()
            .find(|member| member.name.eq_ignore_ascii_case(name))
    }

    fn owner_count(&self) -> usize {
        self.members
            .iter()
            .filter(|member| member.role == WorkspaceRole::Owner)
            .count()
    }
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
        WorkspaceAction::Members { action } => match action {
            Some(WorkspaceMembersAction::Add { name, role }) => member_add(&paths, &name, &role),
            Some(WorkspaceMembersAction::Set { name, role }) => member_set(&paths, &name, &role),
            Some(WorkspaceMembersAction::Remove { name }) => member_remove(&paths, &name),
            None => member_list(&paths),
        },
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

fn acting_user(paths: &Paths) -> Result<String, String> {
    if let Ok(user) = env::var("TIPPLE_WORKSPACE_USER") {
        let user = user.trim();
        if !user.is_empty() {
            return Ok(user.to_string());
        }
    }
    let config = tipple_config::load_from(&paths.config_file).unwrap_or_default();
    if let Some(user) = config
        .workspace
        .user
        .as_deref()
        .map(str::trim)
        .filter(|user| !user.is_empty())
    {
        return Ok(user.to_string());
    }
    for key in ["USER", "USERNAME", "LOGNAME"] {
        if let Ok(user) = env::var(key) {
            let user = user.trim();
            if !user.is_empty() {
                return Ok(user.to_string());
            }
        }
    }
    Err(
        "cannot determine the workspace user; set [workspace] user or TIPPLE_WORKSPACE_USER"
            .to_string(),
    )
}

fn role_for(root: &Path, user: &str) -> Result<WorkspaceRole, String> {
    let members = read_members(root)?;
    if members.members.is_empty() {
        return Ok(WorkspaceRole::Owner);
    }
    match members.find(user) {
        Some(member) => Ok(member.role),
        None => Err(format!(
            "user `{user}` is not a member of this workspace (ask an owner to run `tipple workspace members add {user} viewer`)"
        )),
    }
}

fn authorize(
    paths: &Paths,
    required: WorkspaceRole,
    action: &str,
) -> Result<(PathBuf, String, WorkspaceRole), String> {
    let root = workspace_root(paths)?;
    let user = acting_user(paths)?;
    let role = role_for(&root, &user)?;
    if role < required {
        return Err(format!(
            "user `{user}` has role {} in this workspace; {action} requires {}",
            role.as_str(),
            required.as_str()
        ));
    }
    Ok((root, user, role))
}

fn validate_member_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("member name is empty".to_string());
    }
    if !name.chars().all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '.' | '_' | '@' | '-')
    }) {
        return Err(format!(
            "invalid member name `{name}` (use letters, digits, dots, underscores, @, or hyphens)"
        ));
    }
    Ok(name.to_string())
}

fn parse_role(value: &str) -> Result<WorkspaceRole, String> {
    WorkspaceRole::parse(value).ok_or_else(|| {
        format!(
            "`{}` is not a role (use owner, editor, or viewer)",
            value.trim()
        )
    })
}

fn read_members(root: &Path) -> Result<MembersFile, String> {
    let path = root.join(MEMBERS_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(MembersFile::default()),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    toml::from_str(&text).map_err(|err| format!("{}: invalid members file: {err}", path.display()))
}

fn write_members(root: &Path, members: &MembersFile) -> Result<(), String> {
    let text = toml::to_string_pretty(members).map_err(|err| err.to_string())?;
    let path = root.join(MEMBERS_FILE);
    fs::write(&path, text).map_err(|err| format!("{}: {err}", path.display()))
}

fn init(paths: &Paths, name: &str, dir: Option<PathBuf>) -> Output {
    let name = name.trim();
    if name.is_empty() {
        return Output::usage("tipple workspace: workspace name is empty".to_string());
    }
    let user = match acting_user(paths) {
        Ok(user) => user,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let root = match dir {
        Some(dir) => match std::path::absolute(&dir) {
            Ok(path) => path,
            Err(err) => {
                return Output::error(format!(
                    "tipple workspace: cannot resolve {}: {err}",
                    dir.display()
                ))
            }
        },
        None => paths.state_dir.join("workspaces").join(slug(name)),
    };
    if root.join(MEMBERS_FILE).is_file() {
        let role = match role_for(&root, &user) {
            Ok(role) => role,
            Err(err) => return Output::error(format!("tipple workspace: {err}")),
        };
        if role < WorkspaceRole::Owner {
            return Output::error(format!(
                "tipple workspace: user `{user}` has role {} in this workspace; re-initializing an existing workspace requires owner",
                role.as_str()
            ));
        }
    }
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
    if !root.join(MEMBERS_FILE).is_file() {
        let members = MembersFile {
            members: vec![WorkspaceMember {
                name: user.clone(),
                role: WorkspaceRole::Owner,
            }],
        };
        if let Err(err) = write_members(&root, &members) {
            return Output::error(format!("tipple workspace: {err}"));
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
    let (root, user, role) = match authorize(paths, WorkspaceRole::Viewer, "viewing the workspace")
    {
        Ok(context) => context,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let manifest = read_manifest(&root);
    let sessions = shared_session_ids(&root);
    let memory = read_memory(&root);
    let permissions = read_permissions(&root);
    let mut text = format!(
        "workspace: {}\npath: {}\nuser: {} ({})\nsessions: {}\nmemory entries: {}\nshared permissions: {}",
        if manifest.name.is_empty() {
            "(unnamed)".to_string()
        } else {
            manifest.name.clone()
        },
        root.display(),
        user,
        role.as_str(),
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
    let (root, _user, _role) = match authorize(paths, WorkspaceRole::Editor, "sharing a session") {
        Ok(context) => context,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let id = session.trim();
    if id.is_empty()
        || !id.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
    {
        return Output::usage(format!("tipple workspace: invalid session id `{id}`"));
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
    let (root, _user, _role) =
        match authorize(paths, WorkspaceRole::Viewer, "listing shared sessions") {
            Ok(context) => context,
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
    let (root, _user, _role) =
        match authorize(paths, WorkspaceRole::Viewer, "importing shared sessions") {
            Ok(context) => context,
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
    let (root, _user, _role) =
        match authorize(paths, WorkspaceRole::Viewer, "listing shared memory") {
            Ok(context) => context,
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
    let (root, _user, _role) = match authorize(paths, WorkspaceRole::Editor, "adding shared memory")
    {
        Ok(context) => context,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let entry = text.trim().trim_start_matches('-').trim().to_string();
    if entry.is_empty() {
        return Output::usage("tipple workspace: memory entry is empty".to_string());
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
    let (root, _user, _role) =
        match authorize(paths, WorkspaceRole::Viewer, "showing shared permissions") {
            Ok(context) => context,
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
    let (root, _user, _role) =
        match authorize(paths, WorkspaceRole::Owner, "setting shared permissions") {
            Ok(context) => context,
            Err(err) => return Output::error(format!("tipple workspace: {err}")),
        };
    let tool = tool.trim();
    if tool.is_empty() {
        return Output::usage("tipple workspace: tool name is empty".to_string());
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
    let (root, _user, _role) =
        match authorize(paths, WorkspaceRole::Viewer, "applying the workspace") {
            Ok(context) => context,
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
    let missing: Vec<String> = read_memory(&root)
        .into_iter()
        .filter(|entry| !existing.contains(entry))
        .collect();
    match store.add_many(MemoryScope::Global, &missing) {
        Ok(results) => {
            for (entry, result) in missing.iter().zip(results) {
                match result {
                    Ok(_) => added_memory += 1,
                    Err(err) => memory_errors.push(format!("{entry}: {err}")),
                }
            }
        }
        Err(err) => memory_errors.push(format!("global memory: {err}")),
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

fn member_list(paths: &Paths) -> Output {
    let (root, user, _role) =
        match authorize(paths, WorkspaceRole::Viewer, "listing workspace members") {
            Ok(context) => context,
            Err(err) => return Output::error(format!("tipple workspace: {err}")),
        };
    let members = match read_members(&root) {
        Ok(members) => members,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    if members.members.is_empty() {
        return Output::ok(
            "no workspace members recorded; the workspace acts as single-user with the current user as owner\n"
                .to_string(),
        );
    }
    let mut text = String::new();
    for member in &members.members {
        text.push_str(&format!(
            "{}\t{}{}\n",
            member.name,
            member.role.as_str(),
            if member.name.eq_ignore_ascii_case(&user) {
                "\t(you)"
            } else {
                ""
            }
        ));
    }
    Output::ok(text)
}

fn member_add(paths: &Paths, name: &str, role: &str) -> Output {
    let (root, user, _role) =
        match authorize(paths, WorkspaceRole::Owner, "managing workspace members") {
            Ok(context) => context,
            Err(err) => return Output::error(format!("tipple workspace: {err}")),
        };
    let name = match validate_member_name(name) {
        Ok(name) => name,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let role = match parse_role(role) {
        Ok(role) => role,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let mut members = match read_members(&root) {
        Ok(members) => members,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    if let Some(existing) = members.find(&name) {
        return Output::error(format!(
            "tipple workspace: member `{name}` already exists as {}; use `tipple workspace members set {name} <role>`",
            existing.role.as_str()
        ));
    }
    if members.members.is_empty() && !name.eq_ignore_ascii_case(&user) {
        members.members.push(WorkspaceMember {
            name: user,
            role: WorkspaceRole::Owner,
        });
    }
    members.members.push(WorkspaceMember {
        name: name.clone(),
        role,
    });
    match write_members(&root, &members) {
        Ok(()) => Output::ok(format!("added member {name} as {}\n", role.as_str())),
        Err(err) => Output::error(format!("tipple workspace: {err}")),
    }
}

fn member_set(paths: &Paths, name: &str, role: &str) -> Output {
    let (root, _user, _role) =
        match authorize(paths, WorkspaceRole::Owner, "managing workspace members") {
            Ok(context) => context,
            Err(err) => return Output::error(format!("tipple workspace: {err}")),
        };
    let name = match validate_member_name(name) {
        Ok(name) => name,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let role = match parse_role(role) {
        Ok(role) => role,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let mut members = match read_members(&root) {
        Ok(members) => members,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let Some(index) = members
        .members
        .iter()
        .position(|member| member.name.eq_ignore_ascii_case(&name))
    else {
        return Output::error(format!("tipple workspace: member `{name}` not found"));
    };
    let current = members.members[index].role;
    if current == role {
        return Output::ok(format!("member {name} is already {}\n", role.as_str()));
    }
    if current == WorkspaceRole::Owner && role != WorkspaceRole::Owner && members.owner_count() <= 1
    {
        return Output::error(
            "tipple workspace: cannot change the last owner; promote another member to owner first"
                .to_string(),
        );
    }
    members.members[index].role = role;
    match write_members(&root, &members) {
        Ok(()) => Output::ok(format!("changed member {name} to {}\n", role.as_str())),
        Err(err) => Output::error(format!("tipple workspace: {err}")),
    }
}

fn member_remove(paths: &Paths, name: &str) -> Output {
    let (root, _user, _role) =
        match authorize(paths, WorkspaceRole::Owner, "managing workspace members") {
            Ok(context) => context,
            Err(err) => return Output::error(format!("tipple workspace: {err}")),
        };
    let name = match validate_member_name(name) {
        Ok(name) => name,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let mut members = match read_members(&root) {
        Ok(members) => members,
        Err(err) => return Output::error(format!("tipple workspace: {err}")),
    };
    let Some(index) = members
        .members
        .iter()
        .position(|member| member.name.eq_ignore_ascii_case(&name))
    else {
        return Output::error(format!("tipple workspace: member `{name}` not found"));
    };
    if members.members[index].role == WorkspaceRole::Owner && members.owner_count() <= 1 {
        return Output::error(
            "tipple workspace: cannot remove the last owner; promote another member to owner first"
                .to_string(),
        );
    }
    let removed = members.members.remove(index);
    match write_members(&root, &members) {
        Ok(()) => Output::ok(format!("removed member {}\n", removed.name)),
        Err(err) => Output::error(format!("tipple workspace: {err}")),
    }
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
        config.workspace.user = Some("alice".to_string());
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
        let mut config = tipple_config::Config::default();
        config.workspace.user = Some("alice".to_string());
        tipple_config::save_to(&config, &paths.config_file).unwrap();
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
    fn init_stores_a_relative_dir_as_an_absolute_path() {
        let paths = temp_paths("init-relative");
        let mut config = tipple_config::Config::default();
        config.workspace.user = Some("alice".to_string());
        tipple_config::save_to(&config, &paths.config_file).unwrap();
        let relative = PathBuf::from("target").join(format!(
            "tipple-workspace-relative-{}",
            std::process::id()
        ));
        let absolute = std::env::current_dir().unwrap().join(&relative);
        let _ = fs::remove_dir_all(&absolute);
        let output = init(&paths, "Relative Team", Some(relative));
        assert_eq!(output.code, 0, "{}", output.stderr);
        let config = tipple_config::load_from(&paths.config_file).unwrap();
        let configured = config.workspace.path.unwrap();
        assert!(Path::new(&configured).is_absolute(), "{configured}");
        assert_eq!(PathBuf::from(configured), absolute);
        assert!(absolute.join(MANIFEST).is_file());
        let _ = fs::remove_dir_all(&absolute);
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

    fn set_user(paths: &Paths, user: &str) {
        let mut config = tipple_config::load_from(&paths.config_file).unwrap_or_default();
        config.workspace.user = Some(user.to_string());
        tipple_config::save_to(&config, &paths.config_file).unwrap();
    }

    fn write_roles(dir: &Path, members: &[(&str, &str)]) {
        let members = MembersFile {
            members: members
                .iter()
                .map(|(name, role)| WorkspaceMember {
                    name: name.to_string(),
                    role: parse_role(role).unwrap(),
                })
                .collect(),
        };
        write_members(dir, &members).unwrap();
    }

    #[test]
    fn init_seeds_the_acting_user_as_owner() {
        let paths = temp_paths("init-owner");
        let mut config = tipple_config::Config::default();
        config.workspace.user = Some("alice".to_string());
        tipple_config::save_to(&config, &paths.config_file).unwrap();
        let output = init(&paths, "Acme", None);
        assert_eq!(output.code, 0, "{}", output.stderr);
        let root = paths.state_dir.join("workspaces").join("acme");
        let members = read_members(&root).unwrap();
        assert_eq!(
            members.members,
            vec![WorkspaceMember {
                name: "alice".to_string(),
                role: WorkspaceRole::Owner,
            }]
        );
    }

    #[test]
    fn roles_are_enforced_on_reads_and_writes() {
        let (paths, dir) = sample_paths("roles");
        write_roles(
            &dir,
            &[("alice", "owner"), ("bob", "editor"), ("carol", "viewer")],
        );
        fs::write(paths.sessions_dir.join("abc123.jsonl"), "{}\n").unwrap();

        set_user(&paths, "carol");
        assert_eq!(memory_list(&paths).code, 0);
        let denied = memory_add(&paths, "viewer cannot write");
        assert_eq!(denied.code, 1);
        assert!(
            denied.stderr.contains("requires editor"),
            "{}",
            denied.stderr
        );
        let denied = share(&paths, "abc123");
        assert_eq!(denied.code, 1);
        assert!(
            denied.stderr.contains("requires editor"),
            "{}",
            denied.stderr
        );
        let denied = permissions_set(&paths, "shell", "allow");
        assert_eq!(denied.code, 1);
        assert!(
            denied.stderr.contains("requires owner"),
            "{}",
            denied.stderr
        );

        set_user(&paths, "bob");
        assert_eq!(memory_add(&paths, "editor can write").code, 0);
        assert_eq!(share(&paths, "abc123").code, 0);
        let denied = permissions_set(&paths, "shell", "allow");
        assert_eq!(denied.code, 1);
        assert!(
            denied.stderr.contains("requires owner"),
            "{}",
            denied.stderr
        );
        let denied = member_add(&paths, "dave", "viewer");
        assert_eq!(denied.code, 1);
        assert!(
            denied.stderr.contains("requires owner"),
            "{}",
            denied.stderr
        );

        set_user(&paths, "alice");
        assert_eq!(permissions_set(&paths, "shell", "deny").code, 0);
        assert_eq!(member_add(&paths, "dave", "viewer").code, 0);
        let err = member_add(&paths, "dave", "editor").stderr;
        assert!(err.contains("already exists"), "{err}");
        assert_eq!(member_set(&paths, "dave", "editor").code, 0);
        let listed = member_list(&paths);
        assert_eq!(listed.code, 0);
        assert!(listed.stdout.contains("dave\teditor"), "{}", listed.stdout);
    }

    #[test]
    fn non_members_are_denied_every_workspace_action() {
        let (paths, dir) = sample_paths("outsider");
        write_roles(&dir, &[("alice", "owner")]);
        set_user(&paths, "mallory");
        for output in [
            status(&paths),
            list_sessions(&paths),
            memory_list(&paths),
            permissions_show(&paths),
            apply(&paths),
            member_list(&paths),
        ] {
            assert_eq!(output.code, 1);
            assert!(output.stderr.contains("not a member"), "{}", output.stderr);
        }
        assert_eq!(memory_add(&paths, "nope").code, 1);
        assert_eq!(share(&paths, "abc").code, 1);
    }

    #[test]
    fn the_last_owner_cannot_be_removed_or_demoted() {
        let (paths, dir) = sample_paths("last-owner");
        write_roles(&dir, &[("alice", "owner"), ("bob", "editor")]);
        set_user(&paths, "alice");
        let demote = member_set(&paths, "alice", "editor");
        assert_eq!(demote.code, 1);
        assert!(demote.stderr.contains("last owner"), "{}", demote.stderr);
        let remove = member_remove(&paths, "alice");
        assert_eq!(remove.code, 1);
        assert!(remove.stderr.contains("last owner"), "{}", remove.stderr);
        assert_eq!(member_set(&paths, "bob", "owner").code, 0);
        assert_eq!(member_remove(&paths, "alice").code, 0);
        let missing = member_remove(&paths, "alice");
        assert_eq!(missing.code, 1);
        assert!(
            missing.stderr.contains("not a member"),
            "{}",
            missing.stderr
        );
    }

    #[test]
    fn first_member_add_keeps_the_acting_owner() {
        let (paths, dir) = sample_paths("bootstrap");
        set_user(&paths, "alice");
        assert_eq!(member_add(&paths, "bob", "viewer").code, 0);
        let members = read_members(&dir).unwrap();
        assert_eq!(
            members.members,
            vec![
                WorkspaceMember {
                    name: "alice".to_string(),
                    role: WorkspaceRole::Owner,
                },
                WorkspaceMember {
                    name: "bob".to_string(),
                    role: WorkspaceRole::Viewer,
                },
            ]
        );
    }

    #[test]
    fn invalid_roles_and_member_names_are_rejected() {
        let (paths, dir) = sample_paths("invalid-members");
        set_user(&paths, "alice");
        assert_eq!(
            member_add(&paths, "bob", "admin").code,
            1,
            "unknown roles fail"
        );
        assert_eq!(member_add(&paths, "bad name", "viewer").code, 1);
        fs::write(
            dir.join(MEMBERS_FILE),
            "[[members]]\nname = \"bob\"\nrole = \"admin\"\n",
        )
        .unwrap();
        let output = member_list(&paths);
        assert_eq!(output.code, 1);
        assert!(
            output.stderr.contains("invalid members file"),
            "{}",
            output.stderr
        );
    }

    #[test]
    fn viewer_writes_are_denied_everywhere_and_shared_files_stay_unchanged() {
        let (paths, dir) = sample_paths("viewer-write");
        write_roles(
            &dir,
            &[("alice", "owner"), ("bob", "editor"), ("carol", "viewer")],
        );
        fs::write(paths.sessions_dir.join("abc123.jsonl"), "{}\n").unwrap();
        set_user(&paths, "carol");

        let memory_before = fs::read_to_string(dir.join(MEMORY_FILE)).unwrap();
        let permissions_before = fs::read_to_string(dir.join(PERMISSIONS_FILE)).unwrap();
        let members_before = fs::read_to_string(dir.join(MEMBERS_FILE)).unwrap();

        let attempts = [
            share(&paths, "abc123"),
            memory_add(&paths, "viewer writes memory"),
            permissions_set(&paths, "shell", "allow"),
            member_add(&paths, "dave", "owner"),
            member_set(&paths, "bob", "owner"),
            member_remove(&paths, "bob"),
        ];
        for output in attempts {
            assert_eq!(output.code, 1, "stderr: {}", output.stderr);
            assert!(
                output.stderr.contains("requires"),
                "stderr: {}",
                output.stderr
            );
        }
        assert_eq!(
            fs::read_to_string(dir.join(MEMORY_FILE)).unwrap(),
            memory_before
        );
        assert_eq!(
            fs::read_to_string(dir.join(PERMISSIONS_FILE)).unwrap(),
            permissions_before
        );
        assert_eq!(
            fs::read_to_string(dir.join(MEMBERS_FILE)).unwrap(),
            members_before
        );
        assert!(!dir.join(SESSIONS_DIR).join("abc123.jsonl").exists());
        assert_eq!(status(&paths).code, 0);
        assert_eq!(memory_list(&paths).code, 0);
        assert_eq!(permissions_show(&paths).code, 0);
    }

    #[test]
    fn editor_cannot_escalate_to_owner_paths() {
        let (paths, dir) = sample_paths("editor-escalation");
        write_roles(&dir, &[("alice", "owner"), ("bob", "editor")]);
        set_user(&paths, "bob");
        let members_before = fs::read_to_string(dir.join(MEMBERS_FILE)).unwrap();

        let permissions = permissions_set(&paths, "shell", "allow");
        assert_eq!(permissions.code, 1);
        assert!(
            permissions.stderr.contains("requires owner"),
            "{}",
            permissions.stderr
        );
        for output in [
            member_add(&paths, "bob", "owner"),
            member_set(&paths, "bob", "owner"),
            member_remove(&paths, "alice"),
        ] {
            assert_eq!(output.code, 1);
            assert!(
                output.stderr.contains("requires owner"),
                "{}",
                output.stderr
            );
        }
        let reinit = init(&paths, "acme", Some(dir.clone()));
        assert_eq!(reinit.code, 1);
        assert!(
            reinit.stderr.contains("requires owner"),
            "{}",
            reinit.stderr
        );
        assert_eq!(
            fs::read_to_string(dir.join(MEMBERS_FILE)).unwrap(),
            members_before
        );
        assert_eq!(share(&paths, "missing").code, 1);
        assert_eq!(memory_add(&paths, "editor can add memory").code, 0);
    }

    #[test]
    fn owner_reinitializing_an_existing_workspace_is_allowed() {
        let (paths, dir) = sample_paths("owner-reinit");
        write_roles(&dir, &[("alice", "owner"), ("bob", "editor")]);
        set_user(&paths, "alice");
        let output = init(&paths, "acme", Some(dir.clone()));
        assert_eq!(output.code, 0, "{}", output.stderr);
        let members = read_members(&dir).unwrap();
        assert_eq!(members.members.len(), 2);
    }
}
