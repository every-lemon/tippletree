use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveSession {
    pub session_id: String,
    pub pid: u32,
    pub host: String,
    pub provider: String,
    pub model: String,
    pub agent: String,
    pub status: String,
    pub transport: String,
    pub url: Option<String>,
    pub token: Option<String>,
    pub cwd: String,
    pub updated_at: u64,
    pub attached_clients: usize,
}

pub fn hostname() -> String {
    if let Ok(name) = fs::read_to_string("/etc/hostname") {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    std::env::var("HOSTNAME")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

pub fn live_dir() -> PathBuf {
    tipple_config::paths().state_dir.join("live-sessions")
}

pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    Path::new(&format!("/proc/{pid}")).exists()
}

fn entry_path(dir: &Path, session_id: &str) -> PathBuf {
    let safe: String = session_id
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    dir.join(format!("{safe}.json"))
}

pub fn publish_in(dir: &Path, entry: &LiveSession) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|err| err.to_string())?;
    let path = entry_path(dir, &entry.session_id);
    let body = serde_json::to_string_pretty(entry).map_err(|err| err.to_string())?;
    fs::write(&path, body).map_err(|err| err.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if entry.token.is_some() { 0o600 } else { 0o644 };
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(mode));
    }
    Ok(())
}

pub fn remove_in(dir: &Path, session_id: &str) {
    let _ = fs::remove_file(entry_path(dir, session_id));
}

pub fn list_in(dir: &Path) -> Vec<LiveSession> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Vec::new(),
    };
    let host = hostname();
    let mut live = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json") {
            continue;
        }
        let Ok(body) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(session) = serde_json::from_str::<LiveSession>(&body) else {
            continue;
        };
        if session.host == host && !pid_alive(session.pid) {
            let _ = fs::remove_file(&path);
            continue;
        }
        live.push(session);
    }
    live.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    live
}

pub fn publish(entry: &LiveSession) -> Result<(), String> {
    publish_in(&live_dir(), entry)
}

pub fn remove(session_id: &str) {
    remove_in(&live_dir(), session_id);
}

pub fn list() -> Vec<LiveSession> {
    list_in(&live_dir())
}

pub fn get(session_id: &str) -> Option<LiveSession> {
    list()
        .into_iter()
        .find(|session| session.session_id == session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "tipple-live-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn entry(id: &str, pid: u32, updated_at: u64) -> LiveSession {
        LiveSession {
            session_id: id.to_string(),
            pid,
            host: hostname(),
            provider: "openai".to_string(),
            model: "gpt-5".to_string(),
            agent: "general".to_string(),
            status: "idle".to_string(),
            transport: "web".to_string(),
            url: Some("http://127.0.0.1:8787".to_string()),
            token: None,
            cwd: "/tmp".to_string(),
            updated_at,
            attached_clients: 0,
        }
    }

    #[test]
    fn publish_list_and_remove_round_trip() {
        let dir = temp_dir("roundtrip");
        publish_in(&dir, &entry("a", std::process::id(), 10)).unwrap();
        publish_in(&dir, &entry("b", std::process::id(), 20)).unwrap();
        let listed = list_in(&dir);
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].session_id, "b");
        remove_in(&dir, "b");
        assert_eq!(list_in(&dir).len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn dead_local_sessions_are_pruned() {
        let dir = temp_dir("prune");
        publish_in(&dir, &entry("dead", u32::MAX, 10)).unwrap();
        publish_in(&dir, &entry("alive", std::process::id(), 20)).unwrap();
        let listed = list_in(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].session_id, "alive");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn entry_path_sanitizes_session_ids() {
        let dir = Path::new("/tmp/live");
        assert_eq!(entry_path(dir, "sess-1_ok"), dir.join("sess-1_ok.json"));
        let escaped = entry_path(dir, "../etc/passwd");
        assert_eq!(escaped.parent(), Some(dir));
        assert_eq!(escaped.file_name().unwrap(), "___etc_passwd.json");
    }

    #[cfg(unix)]
    #[test]
    fn publish_in_sets_private_permissions_for_token_entries() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("perms");
        let mut with_token = entry("tok", std::process::id(), 10);
        with_token.token = Some("secret".to_string());
        publish_in(&dir, &with_token).unwrap();
        publish_in(&dir, &entry("open", std::process::id(), 20)).unwrap();
        let private = fs::metadata(dir.join("tok.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(private, 0o600);
        let open = fs::metadata(dir.join("open.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(open, 0o644);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_files_and_foreign_hosts_are_skipped_or_kept() {
        let dir = temp_dir("parse");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("broken.json"), "{not json").unwrap();
        fs::write(dir.join("notes.txt"), "ignored").unwrap();
        let mut remote = entry("remote", u32::MAX, 5);
        remote.host = "some-other-host".to_string();
        publish_in(&dir, &remote).unwrap();
        let listed = list_in(&dir);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].session_id, "remote");
        assert!(dir.join("broken.json").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn list_in_missing_directory_returns_empty() {
        let dir = temp_dir("missing");
        assert!(list_in(&dir).is_empty());
    }
}
