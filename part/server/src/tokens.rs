use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceToken {
    pub id: String,
    pub workspace: String,
    #[serde(default)]
    pub name: Option<String>,
    pub hash: String,
    pub created_at: u64,
    #[serde(default)]
    pub revoked_at: Option<u64>,
}

impl WorkspaceToken {
    pub fn revoked(&self) -> bool {
        self.revoked_at.is_some()
    }

    pub fn summary(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "workspace": self.workspace,
            "name": self.name,
            "createdAt": self.created_at,
            "revokedAt": self.revoked_at,
            "revoked": self.revoked(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct IssuedToken {
    pub id: String,
    pub token: String,
    pub workspace: String,
    pub name: Option<String>,
    pub created_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct TokenFile {
    #[serde(default)]
    tokens: Vec<WorkspaceToken>,
}

pub struct WorkspaceTokenStore {
    path: PathBuf,
}

impl WorkspaceTokenStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn load(&self) -> Result<Vec<WorkspaceToken>, String> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(format!("{}: {err}", self.path.display())),
        };
        if text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let file: TokenFile = serde_json::from_str(&text)
            .map_err(|err| format!("{}: invalid token store: {err}", self.path.display()))?;
        Ok(file.tokens)
    }

    fn save(&self, tokens: &[WorkspaceToken]) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("{}: {err}", parent.display()))?;
        }
        let body = serde_json::to_string_pretty(&TokenFile {
            tokens: tokens.to_vec(),
        })
        .map_err(|err| err.to_string())?;
        std::fs::write(&self.path, format!("{body}\n"))
            .map_err(|err| format!("{}: {err}", self.path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn list(&self) -> Result<Vec<WorkspaceToken>, String> {
        self.load()
    }

    pub fn issue(&self, workspace: &str, name: Option<&str>) -> Result<IssuedToken, String> {
        let workspace = workspace.trim();
        if workspace.is_empty() {
            return Err("a workspace path is required".to_string());
        }
        let mut tokens = self.load()?;
        let secret = crate::web::generate_token();
        let id = secret[..12].to_string();
        let token = format!("ttw-{secret}");
        let created_at = now_secs();
        tokens.push(WorkspaceToken {
            id: id.clone(),
            workspace: workspace.to_string(),
            name: name
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string),
            hash: hash_token(&token),
            created_at,
            revoked_at: None,
        });
        self.save(&tokens)?;
        Ok(IssuedToken {
            id,
            token,
            workspace: workspace.to_string(),
            name: name.map(str::to_string),
            created_at,
        })
    }

    pub fn revoke(&self, id: &str) -> Result<WorkspaceToken, String> {
        let mut tokens = self.load()?;
        let Some(entry) = tokens.iter_mut().find(|token| token.id == id) else {
            return Err(format!("no workspace token with id {id}"));
        };
        if entry.revoked_at.is_none() {
            entry.revoked_at = Some(now_secs());
            let updated = entry.clone();
            let all = tokens.clone();
            self.save(&all)?;
            return Ok(updated);
        }
        Ok(entry.clone())
    }

    pub fn lookup(&self, token: &str) -> Result<Option<WorkspaceToken>, String> {
        let candidate = hash_token(token);
        let tokens = self.load()?;
        Ok(tokens
            .into_iter()
            .find(|entry| !entry.revoked() && entry.hash == candidate))
    }
}

pub fn hash_token(token: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(name: &str) -> (WorkspaceTokenStore, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "tipple-workspace-tokens-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        (WorkspaceTokenStore::new(dir.join("tokens.json")), dir)
    }

    #[test]
    fn issued_tokens_redeem_until_revoked() {
        let (store, dir) = store("redeem");
        let issued = store.issue("/tmp/workspace-a", Some("laptop")).unwrap();
        assert!(issued.token.starts_with("ttw-"));
        let found = store
            .lookup(&issued.token)
            .unwrap()
            .expect("token resolves");
        assert_eq!(found.workspace, "/tmp/workspace-a");
        assert_eq!(found.name.as_deref(), Some("laptop"));
        assert!(!found.revoked());

        let revoked = store.revoke(&issued.id).unwrap();
        assert!(revoked.revoked());
        assert!(store.lookup(&issued.token).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tokens_are_stored_hashed_and_scoped_to_their_workspace() {
        let (store, dir) = store("hashed");
        let issued = store.issue("/tmp/workspace-a", None).unwrap();
        let stored = std::fs::read_to_string(store.path()).unwrap();
        assert!(!stored.contains(&issued.token));
        assert!(stored.contains(&hash_token(&issued.token)));

        let other = store.issue("/tmp/workspace-b", None).unwrap();
        let found = store.lookup(&other.token).unwrap().expect("token resolves");
        assert_eq!(found.workspace, "/tmp/workspace-b");
        assert_ne!(issued.id, other.id);
        assert!(store.lookup("ttw-not-a-real-token").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn revoking_an_unknown_id_is_an_error() {
        let (store, dir) = store("unknown");
        let err = store.revoke("missing").unwrap_err();
        assert!(err.contains("no workspace token"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
