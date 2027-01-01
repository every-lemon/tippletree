use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::Config;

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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct WorkspaceMember {
    name: String,
    role: WorkspaceRole,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct MembersFile {
    members: Vec<WorkspaceMember>,
}

pub fn workspace_role(workspace_root: &Path, user: &str) -> Result<Option<WorkspaceRole>, String> {
    let path = workspace_root.join("members.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    let members: MembersFile = toml::from_str(&text)
        .map_err(|err| format!("{}: invalid members file: {err}", path.display()))?;
    if members.members.is_empty() {
        return Ok(None);
    }
    match members
        .members
        .iter()
        .find(|member| member.name.eq_ignore_ascii_case(user))
    {
        Some(member) => Ok(Some(member.role)),
        None => Err(format!("user `{user}` is not a member of this workspace")),
    }
}

pub fn workspace_user(config: &Config) -> Option<String> {
    if let Ok(user) = std::env::var("TIPPLE_WORKSPACE_USER") {
        let user = user.trim();
        if !user.is_empty() {
            return Some(user.to_string());
        }
    }
    if let Some(user) = config
        .workspace
        .user
        .as_deref()
        .map(str::trim)
        .filter(|user| !user.is_empty())
    {
        return Some(user.to_string());
    }
    for key in ["USER", "USERNAME", "LOGNAME"] {
        if let Ok(user) = std::env::var(key) {
            let user = user.trim();
            if !user.is_empty() {
                return Some(user.to_string());
            }
        }
    }
    None
}

pub fn ensure_workspace_role(
    config: &Config,
    required: WorkspaceRole,
    action: &str,
) -> Result<(), String> {
    let Some(root) = config
        .workspace
        .path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    else {
        return Ok(());
    };
    let Some(user) = workspace_user(config) else {
        return Ok(());
    };
    match workspace_role(Path::new(root), &user)? {
        Some(role) if role < required => Err(format!(
            "user `{user}` has role {} in this workspace; {action} requires {}",
            role.as_str(),
            required.as_str()
        )),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct EnvGuard {
        previous: Option<String>,
    }

    impl EnvGuard {
        fn clear() -> Self {
            let guard = Self {
                previous: std::env::var("TIPPLE_WORKSPACE_USER").ok(),
            };
            std::env::remove_var("TIPPLE_WORKSPACE_USER");
            guard
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var("TIPPLE_WORKSPACE_USER", value),
                None => std::env::remove_var("TIPPLE_WORKSPACE_USER"),
            }
        }
    }

    fn env_lock() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn workspace(name: &str, members: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-config-workspace-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        if !members.is_empty() {
            std::fs::write(dir.join("members.toml"), members).unwrap();
        }
        dir
    }

    #[test]
    fn resolves_roles_and_enforces_required_level() {
        let _lock = env_lock();
        let _env = EnvGuard::clear();
        let dir = workspace(
            "roles",
            "[[members]]\nname = \"alice\"\nrole = \"owner\"\n[[members]]\nname = \"bob\"\nrole = \"viewer\"\n",
        );
        assert_eq!(
            workspace_role(&dir, "ALICE").unwrap(),
            Some(WorkspaceRole::Owner)
        );
        assert_eq!(
            workspace_role(&dir, "bob").unwrap(),
            Some(WorkspaceRole::Viewer)
        );
        assert!(workspace_role(&dir, "mallory")
            .unwrap_err()
            .contains("not a member"));
        let mut config = Config::default();
        config.workspace.path = Some(dir.display().to_string());
        config.workspace.user = Some("bob".to_string());
        let denied =
            ensure_workspace_role(&config, WorkspaceRole::Editor, "committing").unwrap_err();
        assert!(denied.contains("requires editor"), "{denied}");
        assert!(ensure_workspace_role(&config, WorkspaceRole::Viewer, "reading").is_ok());
        config.workspace.user = Some("alice".to_string());
        assert!(ensure_workspace_role(&config, WorkspaceRole::Owner, "managing").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn role_parsing_display_ordering_and_serde() {
        assert_eq!(WorkspaceRole::parse(" OWNER "), Some(WorkspaceRole::Owner));
        assert_eq!(WorkspaceRole::parse("editor"), Some(WorkspaceRole::Editor));
        assert_eq!(WorkspaceRole::parse("viewer"), Some(WorkspaceRole::Viewer));
        assert_eq!(WorkspaceRole::parse("admin"), None);
        assert_eq!(WorkspaceRole::Owner.as_str(), "owner");
        assert_eq!(WorkspaceRole::Editor.as_str(), "editor");
        assert_eq!(WorkspaceRole::Viewer.as_str(), "viewer");
        assert!(WorkspaceRole::Viewer < WorkspaceRole::Editor);
        assert!(WorkspaceRole::Editor < WorkspaceRole::Owner);
        assert_eq!(
            serde_json::to_string(&WorkspaceRole::Editor).unwrap(),
            "\"editor\""
        );
        assert_eq!(
            serde_json::from_str::<WorkspaceRole>("\"viewer\"").unwrap(),
            WorkspaceRole::Viewer
        );
    }

    #[test]
    fn missing_and_empty_members_files_return_none() {
        let dir = workspace("missing", "");
        assert_eq!(workspace_role(&dir, "alice").unwrap(), None);
        std::fs::write(dir.join("members.toml"), "members = []\n").unwrap();
        assert_eq!(workspace_role(&dir, "alice").unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_members_file_and_unreadable_member_path_report_errors() {
        let dir = workspace("invalid", "[[members]\nname = \"alice\"\n");
        let error = workspace_role(&dir, "alice").unwrap_err();
        assert!(error.contains("invalid members file"), "{error}");
        let dir2 = workspace("unreadable", "");
        std::fs::create_dir_all(dir2.join("members.toml")).unwrap();
        let error = workspace_role(&dir2, "alice").unwrap_err();
        assert!(error.contains("members.toml"), "{error}");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&dir2);
    }

    #[test]
    fn workspace_user_prefers_env_then_config_then_system_user() {
        let _lock = env_lock();
        let _env = EnvGuard::clear();
        let mut config = Config::default();
        config.workspace.user = Some("  config-user  ".to_string());
        let current = std::env::var("TIPPLE_WORKSPACE_USER").ok();
        std::env::set_var("TIPPLE_WORKSPACE_USER", " env-user ");
        assert_eq!(workspace_user(&config).as_deref(), Some("env-user"));
        std::env::set_var("TIPPLE_WORKSPACE_USER", "   ");
        assert_eq!(workspace_user(&config).as_deref(), Some("config-user"));
        match current {
            Some(value) => std::env::set_var("TIPPLE_WORKSPACE_USER", value),
            None => std::env::remove_var("TIPPLE_WORKSPACE_USER"),
        }
        config.workspace.user = None;
        assert!(workspace_user(&config).is_some() || std::env::var("USER").is_err());
    }

    #[test]
    fn ensure_role_allows_unmanaged_workspace_paths() {
        let config = Config::default();
        assert!(ensure_workspace_role(&config, WorkspaceRole::Owner, "anything").is_ok());
        let mut config = Config::default();
        config.workspace.path = Some("   ".to_string());
        assert!(ensure_workspace_role(&config, WorkspaceRole::Owner, "anything").is_ok());
    }

    #[test]
    fn legacy_workspaces_without_members_are_allowed() {
        let dir = workspace("legacy", "");
        let mut config = Config::default();
        config.workspace.path = Some(dir.display().to_string());
        config.workspace.user = Some("anyone".to_string());
        assert!(ensure_workspace_role(&config, WorkspaceRole::Owner, "anything").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
