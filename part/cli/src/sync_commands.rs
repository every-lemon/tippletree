use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tipple_config::Paths;

use crate::sync_hub::{hash_text, PutOutcome};

use crate::{Output, SyncAction, SyncArgs};

const SETTINGS_PREFIX: &str = "settings/";
const SESSIONS_PREFIX: &str = "sessions/";
const POLICY_PREFIX: &str = "policy/";
const STATE_FILE: &str = "sync-state.json";
const CONFLICT_SUFFIX: &str = ".sync-conflict";
const REDACTED: &str = "<redacted>";
const SECRET_KEYS: [&str; 5] = [
    "api_key",
    "bearer_token",
    "github_token",
    "linear_api_key",
    "web_search_api_key",
];
const SECRET_TABLES: [&str; 2] = ["env", "headers"];
const SECRET_PATHS: [&str; 1] = ["sync_server.token"];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncState {
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub synced_at_ms: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStatus {
    pub path: String,
    pub state: String,
    pub last_synced_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusReport {
    pub remote: String,
    pub branch: String,
    pub clone: String,
    pub local_files: usize,
    pub remote_files: usize,
    pub pending_pull: Vec<String>,
    pub pending_push: Vec<String>,
    pub last_synced: usize,
    pub files: Vec<FileStatus>,
}

impl StatusReport {
    fn text(&self) -> String {
        let mut text = format!(
            "remote: {}\nbranch: {}\nclone: {}\nlocal files: {}\nremote files: {}\npending pull: {}\npending push: {}\nlast synced files: {}",
            self.remote,
            self.branch,
            self.clone,
            self.local_files,
            self.remote_files,
            self.pending_pull.len(),
            self.pending_push.len(),
            self.last_synced
        );
        for item in &self.pending_pull {
            text.push_str(&format!("\n  pull {item}"));
        }
        for item in &self.pending_push {
            text.push_str(&format!("\n  push {item}"));
        }
        text
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncReport {
    pub remote: String,
    pub branch: String,
    pub pulled: Vec<String>,
    pub pushed: Vec<String>,
    pub unchanged: usize,
    pub conflicts: Vec<String>,
}

impl SyncReport {
    fn text(&self) -> String {
        let mut text = format!(
            "remote: {} (branch {})\npulled: {}\npushed: {}\nunchanged: {}\nconflicts: {}",
            self.remote,
            self.branch,
            self.pulled.len(),
            self.pushed.len(),
            self.unchanged,
            self.conflicts.len()
        );
        for (label, items) in [("pulled", &self.pulled), ("pushed", &self.pushed)] {
            for item in items {
                text.push_str(&format!("\n  {label} {item}"));
            }
        }
        for item in &self.conflicts {
            text.push_str(&format!(
                "\n  conflict {item} (local kept, remote copy saved)"
            ));
        }
        text
    }
}

struct SyncContext {
    paths: Paths,
    remote: String,
    branch: String,
    include_settings: bool,
    include_sessions: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Pull,
    Push,
    Both,
}

impl Direction {
    fn allows_up(self) -> bool {
        !matches!(self, Direction::Pull)
    }

    fn allows_down(self) -> bool {
        !matches!(self, Direction::Push)
    }
}

pub fn sync_command(args: SyncArgs) -> Output {
    let paths = tipple_config::paths();
    let config = tipple_config::load().unwrap_or_default();
    let action = args.action.unwrap_or(SyncAction::Run);
    match &action {
        SyncAction::Remote { url } => return set_remote(&paths, url),
        SyncAction::Serve {
            port,
            token,
            storage,
        } => return serve_hub(*port, token.clone(), storage.clone()),
        SyncAction::Connect {
            url,
            token,
            workspace,
        } => return connect_hub(&paths, url, token, workspace.clone()),
        SyncAction::Upload => return hub_upload(&paths, &config),
        SyncAction::Download => return hub_download(&paths, &config),
        SyncAction::Records => return hub_records(&paths, &config, args.json),
        SyncAction::Conflicts => return hub_conflicts(&paths, &config, args.json),
        _ => {}
    }
    match sync_backend(&config) {
        SyncBackend::Hub => return hub_command(&paths, &config, action, args.json),
        SyncBackend::None => {
            return Output::error(
                "tipple sync: no sync backend configured; run `tipple sync remote <git-url>` or `tipple sync connect <url> <token>` first"
                    .to_string(),
            )
        }
        SyncBackend::Git => {}
    }
    let remote = config.sync.remote.clone().unwrap_or_default();
    let mut context = SyncContext {
        paths,
        remote: remote.trim().to_string(),
        branch: config.sync.branch.clone(),
        include_settings: config.sync.settings,
        include_sessions: config.sync.sessions,
    };
    if context.branch.trim().is_empty() {
        context.branch = "main".to_string();
    }
    match action {
        SyncAction::Status => match status_report(&context) {
            Ok(report) => {
                if args.json {
                    emit_json(&report)
                } else {
                    Output::ok(format!("{}\n", report.text()))
                }
            }
            Err(err) => Output::error(format!("tipple sync: {err}")),
        },
        SyncAction::Pull | SyncAction::Push | SyncAction::Run => {
            let direction = match action {
                SyncAction::Pull => Direction::Pull,
                SyncAction::Push => Direction::Push,
                _ => Direction::Both,
            };
            match run_sync(&context, direction) {
                Ok(report) => {
                    if direction.allows_down() && !report.pulled.is_empty() {
                        let _ = tipple_session::SessionStore::from_paths(&context.paths).reindex();
                    }
                    if args.json {
                        emit_json(&report)
                    } else {
                        Output::ok(report.text())
                    }
                }
                Err(err) => Output::error(format!("tipple sync: {err}")),
            }
        }
        SyncAction::Remote { .. }
        | SyncAction::Serve { .. }
        | SyncAction::Connect { .. }
        | SyncAction::Upload
        | SyncAction::Download
        | SyncAction::Records
        | SyncAction::Conflicts => Output::error("tipple sync: unreachable".to_string()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SyncBackend {
    Git,
    Hub,
    None,
}

fn sync_backend(config: &tipple_config::Config) -> SyncBackend {
    let git = config
        .sync
        .remote
        .as_deref()
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    let hub = config
        .sync_server
        .url
        .as_deref()
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false);
    if git {
        SyncBackend::Git
    } else if hub {
        SyncBackend::Hub
    } else {
        SyncBackend::None
    }
}

fn hub_records(paths: &Paths, config: &tipple_config::Config, json: bool) -> Output {
    let client = match hub_client(paths) {
        Ok(client) => client,
        Err(err) => return Output::error(format!("tipple sync records: {err}")),
    };
    let workspace = config.sync_server.workspace.clone();
    crate::with_runtime(async move {
        let records = match client.records().await {
            Ok(records) => records,
            Err(err) => return Output::error(format!("tipple sync records: {err}")),
        };
        if json {
            let payload = serde_json::json!({ "workspace": workspace, "records": records });
            return Output::ok(format!("{payload}\n"));
        }
        if records.is_empty() {
            return Output::ok(format!("no records in workspace {workspace}\n"));
        }
        let mut text = format!("workspace: {workspace}\nrecords: {}\n", records.len());
        for record in &records {
            text.push_str(&format!(
                "  {} v{} updated {} {}\n",
                record.path,
                record.version,
                record.updated_at,
                record.hash.chars().take(12).collect::<String>()
            ));
        }
        Output::ok(text)
    })
}

fn hub_conflicts(paths: &Paths, config: &tipple_config::Config, json: bool) -> Output {
    let client = match hub_client(paths) {
        Ok(client) => client,
        Err(err) => return Output::error(format!("tipple sync conflicts: {err}")),
    };
    let workspace = config.sync_server.workspace.clone();
    crate::with_runtime(async move {
        let conflicts = match client.conflicts().await {
            Ok(conflicts) => conflicts,
            Err(err) => return Output::error(format!("tipple sync conflicts: {err}")),
        };
        if json {
            let payload = serde_json::json!({ "workspace": workspace, "conflicts": conflicts });
            return Output::ok(format!("{payload}\n"));
        }
        if conflicts.is_empty() {
            return Output::ok(format!("no conflicts recorded in workspace {workspace}\n"));
        }
        let mut text = format!("workspace: {workspace}\nconflicts: {}\n", conflicts.len());
        for entry in &conflicts {
            text.push_str(&format!(
                "  {} at {} base v{} hub v{}\n",
                entry.path, entry.at, entry.base_version, entry.hub_version
            ));
        }
        Output::ok(text)
    })
}

fn hub_command(
    paths: &Paths,
    config: &tipple_config::Config,
    action: SyncAction,
    json: bool,
) -> Output {
    match action {
        SyncAction::Pull => hub_download(paths, config),
        SyncAction::Push => hub_upload(paths, config),
        SyncAction::Run => {
            let down = hub_download(paths, config);
            if down.code != 0 {
                return down;
            }
            let up = hub_upload(paths, config);
            if up.code != 0 {
                return up;
            }
            Output::ok(format!("{}{}", down.stdout, up.stdout))
        }
        SyncAction::Status => hub_status(paths, config, json),
        _ => Output::error("tipple sync: unreachable".to_string()),
    }
}

fn hub_status(paths: &Paths, config: &tipple_config::Config, json: bool) -> Output {
    let client = match hub_client(paths) {
        Ok(client) => client,
        Err(err) => return Output::error(format!("tipple sync status: {err}")),
    };
    let ctx = hub_context(paths, config);
    let local = match collect_local(&ctx) {
        Ok(local) => local,
        Err(err) => return Output::error(format!("tipple sync status: {err}")),
    };
    let url = config.sync_server.url.clone().unwrap_or_default();
    let workspace = config.sync_server.workspace.clone();
    crate::with_runtime(async move {
        let remote = match client.records().await {
            Ok(records) => records,
            Err(err) => return Output::error(format!("tipple sync status: {err}")),
        };
        let mut pending_upload = Vec::new();
        for (rel, bytes) in &local {
            let content = String::from_utf8_lossy(bytes).into_owned();
            let same = remote
                .iter()
                .any(|record| &record.path == rel && record.content == content);
            if !same {
                pending_upload.push(rel.clone());
            }
        }
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let (project_rel, project_file) = project_memory_record(&cwd);
        let mut pending_download = Vec::new();
        for record in &remote {
            let same = if record.path == project_rel {
                fs::read_to_string(&project_file)
                    .map(|text| text == record.content)
                    .unwrap_or(false)
            } else if local_target(&ctx.paths, &record.path).is_none() {
                continue;
            } else {
                local
                    .get(&record.path)
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned() == record.content)
                    .unwrap_or(false)
            };
            if !same {
                pending_download.push(record.path.clone());
            }
        }
        if json {
            let payload = serde_json::json!({
                "backend": "hub",
                "url": url,
                "workspace": workspace,
                "local_files": local.len(),
                "remote_files": remote.len(),
                "pending_upload": pending_upload,
                "pending_download": pending_download,
            });
            return Output::ok(format!("{payload}\n"));
        }
        let mut text = format!(
            "backend: hub\nurl: {url}\nworkspace: {workspace}\nlocal files: {}\nremote records: {}\npending upload: {}\npending download: {}\n",
            local.len(),
            remote.len(),
            pending_upload.len(),
            pending_download.len()
        );
        for item in &pending_upload {
            text.push_str(&format!("  upload {item}\n"));
        }
        for item in &pending_download {
            text.push_str(&format!("  download {item}\n"));
        }
        Output::ok(text)
    })
}

fn project_root(cwd: &Path) -> PathBuf {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output();
    if let Ok(output) = output {
        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !text.is_empty() {
                return PathBuf::from(text);
            }
        }
    }
    cwd.to_path_buf()
}

fn project_key(root: &Path) -> String {
    let name = root
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("project");
    let mut key = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            key.push(character.to_ascii_lowercase());
        } else if !key.is_empty() && !key.ends_with('-') {
            key.push('-');
        }
    }
    let trimmed = key.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "project".to_string()
    } else {
        trimmed
    }
}

fn project_memory_record(cwd: &Path) -> (String, PathBuf) {
    let root = project_root(cwd);
    let rel = format!("projects/{}/memory.md", project_key(&root));
    (rel, root.join(".tippletree").join("memory.md"))
}

fn serve_hub(port: u16, token: Option<String>, storage: Option<PathBuf>) -> Output {
    let token = token
        .or_else(|| std::env::var("TIPPLETREE_SYNC_TOKEN").ok())
        .unwrap_or_default();
    if token.trim().is_empty() {
        return Output::error(
            "tipple sync serve: a token is required (--token or TIPPLETREE_SYNC_TOKEN)".to_string(),
        );
    }
    let storage = storage.unwrap_or_else(|| tipple_config::paths().state_dir.join("hub"));
    crate::with_runtime(async move {
        match crate::sync_hub::serve(port, token, storage).await {
            Ok(()) => Output::ok(String::new()),
            Err(err) => Output::error(format!("tipple sync serve: {err}")),
        }
    })
}

fn connect_hub(paths: &Paths, url: &str, token: &str, workspace: Option<String>) -> Output {
    let trimmed_url = url.trim();
    if trimmed_url.is_empty() {
        return Output::usage("tipple sync connect: hub url is empty".to_string());
    }
    if token.trim().is_empty() {
        return Output::usage("tipple sync connect: hub token is empty".to_string());
    }
    let mut config = tipple_config::load_from(&paths.config_file).unwrap_or_default();
    config.sync_server.url = Some(trimmed_url.to_string());
    config.sync_server.token = Some(token.trim().to_string());
    if let Some(workspace) = workspace.filter(|value| !value.trim().is_empty()) {
        config.sync_server.workspace = workspace.trim().to_string();
    }
    match tipple_config::save_to(&config, &paths.config_file) {
        Ok(()) => Output::ok(format!(
            "sync hub set to {trimmed_url} (workspace {})\n",
            config.sync_server.workspace
        )),
        Err(err) => Output::error(format!("tipple sync connect: {err}")),
    }
}

fn hub_token(config: &tipple_config::Config, lookup: &dyn Fn(&str) -> Option<String>) -> String {
    lookup("TIPPLETREE_SYNC_TOKEN")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            config
                .sync_server
                .token
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default()
}

fn hub_client(paths: &Paths) -> Result<crate::sync_hub::HubClient, String> {
    let config = tipple_config::load_from(&paths.config_file).unwrap_or_default();
    let url = config
        .sync_server
        .url
        .clone()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| {
            "no sync hub configured; run `tipple sync connect <url> <token>` first".to_string()
        })?;
    let token = hub_token(&config, &|key| std::env::var(key).ok());
    if token.is_empty() {
        return Err("no sync hub token configured".to_string());
    }
    crate::sync_hub::HubClient::new(&url, &token, &config.sync_server.workspace)
}

fn hub_context(paths: &Paths, config: &tipple_config::Config) -> SyncContext {
    SyncContext {
        paths: paths.clone(),
        remote: String::new(),
        branch: String::new(),
        include_settings: config.sync.settings,
        include_sessions: config.sync.sessions,
    }
}

fn hub_upload(paths: &Paths, config: &tipple_config::Config) -> Output {
    let client = match hub_client(paths) {
        Ok(client) => client,
        Err(err) => return Output::error(format!("tipple sync upload: {err}")),
    };
    let local = match collect_local(&hub_context(paths, config)) {
        Ok(local) => local,
        Err(err) => return Output::error(format!("tipple sync upload: {err}")),
    };
    let state_file = state_path(paths);
    crate::with_runtime(async move {
        let remote = match client.records().await {
            Ok(records) => records,
            Err(err) => return Output::error(format!("tipple sync upload: {err}")),
        };
        let mut state = load_state(&state_file);
        let mut uploaded = Vec::new();
        let mut unchanged = 0;
        let mut conflicts = Vec::new();
        for (rel, bytes) in &local {
            let content = String::from_utf8_lossy(bytes).into_owned();
            let existing = remote.iter().find(|record| &record.path == rel);
            if existing
                .map(|record| record.content == content)
                .unwrap_or(false)
            {
                mark_synced(&mut state, rel, hash_bytes(bytes));
                unchanged += 1;
                continue;
            }
            let base = existing.map(|record| record.version);
            match client.put(rel, &content, base).await {
                Ok(PutOutcome::Stored(_)) => {
                    mark_synced(&mut state, rel, hash_bytes(bytes));
                    uploaded.push(rel.clone());
                }
                Ok(PutOutcome::Conflict(record)) => {
                    conflicts.push(format!("{rel} (hub version {} kept)", record.version));
                }
                Err(err) => return Output::error(format!("tipple sync upload: {err}")),
            }
        }
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let (project_rel, project_file) = project_memory_record(&cwd);
        if let Ok(content) = fs::read_to_string(&project_file) {
            let existing = remote.iter().find(|record| record.path == project_rel);
            if existing
                .map(|record| record.content == content)
                .unwrap_or(false)
            {
                mark_synced(&mut state, &project_rel, hash_text(&content));
                unchanged += 1;
            } else {
                let base = existing.map(|record| record.version);
                match client.put(&project_rel, &content, base).await {
                    Ok(PutOutcome::Stored(_)) => {
                        mark_synced(&mut state, &project_rel, hash_text(&content));
                        uploaded.push(project_rel.clone());
                    }
                    Ok(PutOutcome::Conflict(record)) => {
                        conflicts.push(format!(
                            "{project_rel} (hub version {} kept)",
                            record.version
                        ));
                    }
                    Err(err) => return Output::error(format!("tipple sync upload: {err}")),
                }
            }
        }
        if let Err(err) = save_state(&state_file, &state) {
            return Output::error(format!("tipple sync upload: {err}"));
        }
        let mut text = format!(
            "uploaded: {}\nunchanged: {}\nconflicts: {}\n",
            uploaded.len(),
            unchanged,
            conflicts.len()
        );
        for item in &uploaded {
            text.push_str(&format!("  uploaded {item}\n"));
        }
        for item in &conflicts {
            text.push_str(&format!("  conflict {item}\n"));
        }
        Output::ok(text)
    })
}

fn hub_download(paths: &Paths, config: &tipple_config::Config) -> Output {
    let client = match hub_client(paths) {
        Ok(client) => client,
        Err(err) => return Output::error(format!("tipple sync download: {err}")),
    };
    let ctx = hub_context(paths, config);
    let local = match collect_local(&ctx) {
        Ok(local) => local,
        Err(err) => return Output::error(format!("tipple sync download: {err}")),
    };
    let state_file = state_path(paths);
    crate::with_runtime(async move {
        let records = match client.records().await {
            Ok(records) => records,
            Err(err) => return Output::error(format!("tipple sync download: {err}")),
        };
        let mut state = load_state(&state_file);
        let mut pulled = Vec::new();
        let mut unchanged = 0;
        let mut conflicts = Vec::new();
        for record in &records {
            let Some(target) = local_target(&ctx.paths, &record.path) else {
                continue;
            };
            let local_text = local
                .get(&record.path)
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned());
            if local_text.as_deref() == Some(record.content.as_str()) {
                state
                    .files
                    .insert(record.path.clone(), hash_text(&record.content));
                unchanged += 1;
                continue;
            }
            let local_hash = local_text.as_deref().map(hash_text);
            let last = state.files.get(&record.path).cloned();
            if local_text.is_none() || last.is_some() && last == local_hash {
                if let Err(err) = write_local_file(&ctx, &record.path, record.content.as_bytes()) {
                    return Output::error(format!("tipple sync download: {err}"));
                }
                state
                    .files
                    .insert(record.path.clone(), hash_text(&record.content));
                pulled.push(record.path.clone());
            } else {
                let conflict_path = conflict_target(&target);
                if let Err(err) = write_atomic(&conflict_path, record.content.as_bytes()) {
                    return Output::error(format!(
                        "tipple sync download: {}: {err}",
                        conflict_path.display()
                    ));
                }
                conflicts.push(record.path.clone());
            }
        }
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let (project_rel, project_file) = project_memory_record(&cwd);
        if let Some(record) = records.iter().find(|record| record.path == project_rel) {
            let local_text = fs::read_to_string(&project_file).ok();
            if local_text.as_deref() == Some(record.content.as_str()) {
                state
                    .files
                    .insert(project_rel.clone(), hash_text(&record.content));
                unchanged += 1;
            } else {
                let local_hash = local_text.as_deref().map(hash_text);
                let last = state.files.get(&project_rel).cloned();
                if local_text.is_none() || last.is_some() && last == local_hash {
                    if let Some(parent) = project_file.parent() {
                        if let Err(err) = fs::create_dir_all(parent) {
                            return Output::error(format!(
                                "tipple sync download: {}: {err}",
                                parent.display()
                            ));
                        }
                    }
                    if let Err(err) = write_atomic(&project_file, record.content.as_bytes()) {
                        return Output::error(format!(
                            "tipple sync download: {}: {err}",
                            project_file.display()
                        ));
                    }
                    state
                        .files
                        .insert(project_rel.clone(), hash_text(&record.content));
                    pulled.push(project_rel.clone());
                } else {
                    let conflict_path = conflict_target(&project_file);
                    if let Err(err) = write_atomic(&conflict_path, record.content.as_bytes()) {
                        return Output::error(format!(
                            "tipple sync download: {}: {err}",
                            conflict_path.display()
                        ));
                    }
                    conflicts.push(project_rel.clone());
                }
            }
        }
        if let Err(err) = save_state(&state_file, &state) {
            return Output::error(format!("tipple sync download: {err}"));
        }
        if pulled.iter().any(|path| path.starts_with(SESSIONS_PREFIX)) {
            let _ = tipple_session::SessionStore::from_paths(&ctx.paths).reindex();
        }
        let mut text = format!(
            "pulled: {}\nunchanged: {}\nconflicts: {}\n",
            pulled.len(),
            unchanged,
            conflicts.len()
        );
        for item in &pulled {
            text.push_str(&format!("  pulled {item}\n"));
        }
        for item in &conflicts {
            text.push_str(&format!(
                "  conflict {item} (local kept, remote copy saved)\n"
            ));
        }
        Output::ok(text)
    })
}

fn emit_json<T: Serialize>(report: &T) -> Output {
    match serde_json::to_string_pretty(report) {
        Ok(text) => Output::ok(format!("{text}\n")),
        Err(err) => Output::error(format!("tipple sync: {err}")),
    }
}

fn set_remote(paths: &Paths, url: &str) -> Output {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Output::usage("tipple sync: remote url is empty".to_string());
    }
    let mut config = tipple_config::load_from(&paths.config_file).unwrap_or_default();
    config.sync.remote = Some(trimmed.to_string());
    match tipple_config::save_to(&config, &paths.config_file) {
        Ok(()) => Output::ok(format!("sync remote set to {trimmed}\n")),
        Err(err) => Output::error(format!("tipple sync: {err}")),
    }
}

fn sync_repo_dir(paths: &Paths) -> PathBuf {
    paths.state_dir.join("sync")
}

fn state_path(paths: &Paths) -> PathBuf {
    paths.state_dir.join(STATE_FILE)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn mark_synced(state: &mut SyncState, rel: &str, hash: String) {
    state.files.insert(rel.to_string(), hash);
    state.synced_at_ms.insert(rel.to_string(), now_ms());
}

fn load_state(path: &Path) -> SyncState {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

static TMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("{}: no parent directory", path.display()))?;
    fs::create_dir_all(parent).map_err(|err| format!("{}: {err}", parent.display()))?;
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let counter = TMP_FILE_COUNTER.fetch_add(1, Ordering::SeqCst);
    let tmp = parent.join(format!(".{name}.{}.{counter}.tmp", std::process::id()));
    if let Err(err) = fs::write(&tmp, bytes) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{}: {err}", tmp.display()));
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("{}: {err}", path.display()));
    }
    Ok(())
}

fn save_state(path: &Path, state: &SyncState) -> Result<(), String> {
    let text = serde_json::to_string_pretty(state).map_err(|err| err.to_string())?;
    write_atomic(path, text.as_bytes())
}

fn hash_bytes(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[cfg(test)]
fn context(paths: &Paths, remote: &str, branch: &str) -> SyncContext {
    SyncContext {
        paths: paths.clone(),
        remote: remote.to_string(),
        branch: branch.to_string(),
        include_settings: true,
        include_sessions: true,
    }
}

fn run_sync(ctx: &SyncContext, direction: Direction) -> Result<SyncReport, String> {
    let dir = sync_repo_dir(&ctx.paths);
    ensure_repo(&ctx.remote, &ctx.branch, &dir)?;
    let mut report = reconcile(ctx, &dir, direction)?;
    report.remote = ctx.remote.clone();
    report.branch = ctx.branch.clone();
    if direction.allows_up() && !report.pushed.is_empty() {
        commit_and_push(&dir, &ctx.branch)?;
    }
    Ok(report)
}

fn status_report(ctx: &SyncContext) -> Result<StatusReport, String> {
    let dir = sync_repo_dir(&ctx.paths);
    let local = collect_local(ctx)?;
    let repo = collect_repo(&dir, ctx);
    let state = load_state(&state_path(&ctx.paths));
    let mut pending_pull = Vec::new();
    let mut pending_push = Vec::new();
    let mut files = Vec::new();
    for rel in local.keys().chain(repo.keys()).collect::<BTreeSet<_>>() {
        let local_hash = local.get(rel).map(|bytes| hash_bytes(bytes));
        let repo_hash = repo.get(rel).map(|bytes| hash_bytes(bytes));
        let last = state.files.get(rel);
        let kind = if local_hash == repo_hash {
            "synced"
        } else {
            match (&local_hash, &repo_hash) {
                (Some(_), None) => "pending_push",
                (None, Some(_)) => "pending_pull",
                (Some(hash), Some(_)) if last == Some(hash) => "pending_pull",
                (Some(_), Some(remote_hash)) if last == Some(remote_hash) => "pending_push",
                (Some(_), Some(_)) => "conflict",
                (None, None) => continue,
            }
        };
        match kind {
            "pending_pull" => pending_pull.push(rel.clone()),
            "pending_push" => pending_push.push(rel.clone()),
            _ => {}
        }
        files.push(FileStatus {
            path: rel.clone(),
            state: kind.to_string(),
            last_synced_ms: state.synced_at_ms.get(rel).copied(),
        });
    }
    Ok(StatusReport {
        remote: ctx.remote.clone(),
        branch: ctx.branch.clone(),
        clone: dir.display().to_string(),
        local_files: local.len(),
        remote_files: repo.len(),
        pending_pull,
        pending_push,
        last_synced: state.files.len(),
        files,
    })
}

fn reconcile(ctx: &SyncContext, dir: &Path, direction: Direction) -> Result<SyncReport, String> {
    let local = collect_local(ctx)?;
    let repo = collect_repo(dir, ctx);
    let state_file = state_path(&ctx.paths);
    let mut state = load_state(&state_file);
    let mut report = SyncReport::default();
    let mut names: BTreeSet<String> = BTreeSet::new();
    names.extend(local.keys().cloned());
    names.extend(repo.keys().cloned());
    for rel in names {
        let local_bytes = local.get(&rel);
        let repo_bytes = repo.get(&rel);
        let local_hash = local_bytes.map(|bytes| hash_bytes(bytes));
        let repo_hash = repo_bytes.map(|bytes| hash_bytes(bytes));
        if local_hash == repo_hash {
            if let Some(hash) = local_hash {
                mark_synced(&mut state, &rel, hash);
                report.unchanged += 1;
            }
            continue;
        }
        let last = state.files.get(&rel).cloned();
        enum Action {
            Up,
            Down,
            Conflict,
            Idle,
        }
        let action = match (&local_hash, &repo_hash) {
            (Some(_), None) => Action::Up,
            (None, Some(_)) => Action::Down,
            (Some(hash), Some(_)) if last.as_deref() == Some(hash.as_str()) => Action::Down,
            (Some(_), Some(remote_hash)) if last.as_deref() == Some(remote_hash.as_str()) => {
                Action::Up
            }
            (Some(_), Some(_)) => Action::Conflict,
            (None, None) => Action::Idle,
        };
        match action {
            Action::Idle => {}
            Action::Up => {
                if direction.allows_up() {
                    let bytes = local
                        .get(&rel)
                        .ok_or_else(|| format!("missing local file {rel}"))?;
                    write_repo_file(dir, &rel, bytes)?;
                    if let Some(hash) = local_hash {
                        mark_synced(&mut state, &rel, hash);
                    }
                    report.pushed.push(rel);
                }
            }
            Action::Down => {
                if direction.allows_down() {
                    let bytes = repo
                        .get(&rel)
                        .ok_or_else(|| format!("missing remote file {rel}"))?;
                    write_local_file(ctx, &rel, bytes)?;
                    if let Some(hash) = repo_hash {
                        mark_synced(&mut state, &rel, hash);
                    }
                    report.pulled.push(rel);
                }
            }
            Action::Conflict => {
                if direction.allows_down() {
                    let bytes = repo
                        .get(&rel)
                        .ok_or_else(|| format!("missing remote file {rel}"))?;
                    if let Some(target) = local_target(&ctx.paths, &rel) {
                        let conflict_path = conflict_target(&target);
                        write_atomic(&conflict_path, bytes)?;
                    }
                }
                if direction.allows_up() {
                    let bytes = local
                        .get(&rel)
                        .ok_or_else(|| format!("missing local file {rel}"))?;
                    write_repo_file(dir, &rel, bytes)?;
                    if let Some(hash) = local_hash {
                        mark_synced(&mut state, &rel, hash);
                    }
                    report.pushed.push(rel.clone());
                }
                report.conflicts.push(rel);
            }
        }
    }
    save_state(&state_file, &state)?;
    Ok(report)
}

fn conflict_target(target: &Path) -> PathBuf {
    let mut name = target
        .file_name()
        .map(|value| value.to_os_string())
        .unwrap_or_default();
    name.push(CONFLICT_SUFFIX);
    target.with_file_name(name)
}

fn write_repo_file(dir: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    let target = safe_join(dir, rel)?;
    write_atomic(&target, bytes)
}

fn write_local_file(ctx: &SyncContext, rel: &str, bytes: &[u8]) -> Result<(), String> {
    let Some(target) = local_target(&ctx.paths, rel) else {
        return Ok(());
    };
    if rel == "settings/config.toml" {
        let local_text = fs::read_to_string(&target).unwrap_or_default();
        let remote_text = String::from_utf8_lossy(bytes).into_owned();
        let merged = merge_config_text(&local_text, &remote_text)?;
        return write_atomic(&target, merged.as_bytes());
    }
    write_atomic(&target, bytes)
}

fn safe_join(root: &Path, rel: &str) -> Result<PathBuf, String> {
    let mut target = root.to_path_buf();
    for part in rel.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(format!("refusing sync path {rel}"));
        }
        target.push(part);
    }
    Ok(target)
}

fn local_target(paths: &Paths, rel: &str) -> Option<PathBuf> {
    if let Some(rest) = rel.strip_prefix(POLICY_PREFIX) {
        if rest.is_empty() || rest.contains('/') || rest == "." || rest == ".." {
            return None;
        }
        return Some(
            paths
                .config_dir
                .join(tipple_config::policy_layers::POLICY_DIR)
                .join(rest),
        );
    }
    if let Some(rest) = rel.strip_prefix(SESSIONS_PREFIX) {
        if rest.contains('/') {
            return None;
        }
        return Some(paths.sessions_dir.join(rest));
    }
    let rest = rel.strip_prefix(SETTINGS_PREFIX)?;
    if rest == "config.toml" {
        return Some(paths.config_file.clone());
    }
    let mut target = paths.config_dir.clone();
    for part in rest.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return None;
        }
        target.push(part);
    }
    Some(target)
}

fn collect_local(ctx: &SyncContext) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut files = BTreeMap::new();
    if ctx.include_settings {
        let config_dir = &ctx.paths.config_dir;
        if ctx.paths.config_file.is_file() {
            let text = fs::read_to_string(&ctx.paths.config_file)
                .map_err(|err| format!("{}: {err}", ctx.paths.config_file.display()))?;
            let redacted = redact_config_text(&text);
            files.insert("settings/config.toml".to_string(), redacted.into_bytes());
        }
        for name in ["tui.toml", "memory.md"] {
            let path = config_dir.join(name);
            if let Ok(bytes) = fs::read(&path) {
                files.insert(format!("settings/{name}"), bytes);
            }
        }
        for dir in ["agents", "commands", "skills"] {
            collect_dir(
                &config_dir.join(dir),
                &format!("settings/{dir}"),
                &mut files,
            );
        }
        let policy_dir = config_dir.join(tipple_config::policy_layers::POLICY_DIR);
        collect_dir(&policy_dir, POLICY_PREFIX.trim_end_matches('/'), &mut files);
    }
    if ctx.include_sessions {
        if let Ok(entries) = fs::read_dir(&ctx.paths.sessions_dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|value| value.to_str()) != Some("jsonl") {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                    continue;
                };
                if name.ends_with(CONFLICT_SUFFIX) {
                    continue;
                }
                if let Ok(bytes) = fs::read(&path) {
                    files.insert(format!("{SESSIONS_PREFIX}{name}"), bytes);
                }
            }
        }
    }
    Ok(files)
}

fn collect_dir(dir: &Path, prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if name.ends_with(CONFLICT_SUFFIX) {
            continue;
        }
        let rel = format!("{prefix}/{name}");
        if path.is_dir() {
            collect_dir(&path, &rel, out);
        } else if let Ok(bytes) = fs::read(&path) {
            out.insert(rel, bytes);
        }
    }
}

fn collect_repo(dir: &Path, ctx: &SyncContext) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    if dir.is_dir() {
        for prefix in [SETTINGS_PREFIX, SESSIONS_PREFIX, POLICY_PREFIX] {
            if prefix == SESSIONS_PREFIX && !ctx.include_sessions {
                continue;
            }
            if prefix != SESSIONS_PREFIX && !ctx.include_settings {
                continue;
            }
            let root = dir.join(prefix.trim_end_matches('/'));
            collect_repo_dir(&root, prefix.trim_end_matches('/'), &mut files);
        }
    }
    files
}

fn collect_repo_dir(dir: &Path, prefix: &str, out: &mut BTreeMap<String, Vec<u8>>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if name == ".git" || name.ends_with(CONFLICT_SUFFIX) {
            continue;
        }
        let rel = format!("{prefix}/{name}");
        if path.is_dir() {
            collect_repo_dir(&path, &rel, out);
        } else if let Ok(bytes) = fs::read(&path) {
            out.insert(rel, bytes);
        }
    }
}

fn redact_config_text(text: &str) -> String {
    let Ok(value) = toml::from_str::<toml::Value>(text) else {
        return String::new();
    };
    let redacted = redact_value(value, "");
    toml::to_string_pretty(&redacted).unwrap_or_default()
}

fn redact_value(value: toml::Value, prefix: &str) -> toml::Value {
    match value {
        toml::Value::Table(table) => {
            let mut out = toml::map::Map::new();
            for (key, child) in table {
                let path = join_path(prefix, &key);
                if is_secret_path(&key, &path) {
                    out.insert(key, toml::Value::String(REDACTED.to_string()));
                } else if SECRET_TABLES.contains(&key.as_str()) {
                    out.insert(key, redact_all_values(child));
                } else {
                    out.insert(key, redact_value(child, &path));
                }
            }
            toml::Value::Table(out)
        }
        toml::Value::Array(items) => toml::Value::Array(
            items
                .into_iter()
                .map(|item| redact_value(item, prefix))
                .collect(),
        ),
        other => other,
    }
}

fn join_path(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_string()
    } else {
        format!("{prefix}.{key}")
    }
}

fn is_secret_path(key: &str, path: &str) -> bool {
    SECRET_KEYS.contains(&key) || SECRET_PATHS.contains(&path)
}

fn redact_all_values(value: toml::Value) -> toml::Value {
    match value {
        toml::Value::Table(table) => toml::Value::Table(
            table
                .into_iter()
                .map(|(key, child)| (key, redact_all_values(child)))
                .collect(),
        ),
        toml::Value::Array(items) => {
            toml::Value::Array(items.into_iter().map(redact_all_values).collect())
        }
        _ => toml::Value::String(REDACTED.to_string()),
    }
}

fn merge_config_text(local: &str, remote: &str) -> Result<String, String> {
    let mut local_value: toml::Value = toml::from_str(local)
        .map_err(|err| format!("local config.toml is not valid TOML: {err}"))?;
    let remote_value: toml::Value = toml::from_str(remote)
        .map_err(|err| format!("remote config.toml is not valid TOML: {err}"))?;
    merge_tables(&mut local_value, &remote_value, "");
    toml::to_string_pretty(&local_value).map_err(|err| err.to_string())
}

fn merge_tables(local: &mut toml::Value, remote: &toml::Value, prefix: &str) {
    let (Some(local_table), Some(remote_table)) = (local.as_table_mut(), remote.as_table()) else {
        return;
    };
    for (key, remote_child) in remote_table {
        let path = join_path(prefix, key);
        if is_secret_path(key, &path) || SECRET_TABLES.contains(&key.as_str()) {
            continue;
        }
        match local_table.get_mut(key) {
            Some(local_child) => {
                if remote_child.is_table() {
                    merge_tables(local_child, remote_child, &path);
                } else {
                    *local_child = remote_child.clone();
                }
            }
            None => {
                local_table.insert(key.clone(), redact_value(remote_child.clone(), &path));
            }
        }
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|err| format!("git {}: {err}", args.join(" ")))?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn ensure_repo(remote: &str, branch: &str, dir: &Path) -> Result<(), String> {
    if !dir.join(".git").is_dir() {
        fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        git(dir, &["init"])?;
    }
    let remotes = git(dir, &["remote"]).unwrap_or_default();
    if remotes.lines().any(|line| line.trim() == "origin") {
        git(dir, &["remote", "set-url", "origin", remote])?;
    } else {
        git(dir, &["remote", "add", "origin", remote])?;
    }
    let heads = git(dir, &["ls-remote", "--heads", "origin", branch]).unwrap_or_default();
    if heads.trim().is_empty() {
        let _ = git(dir, &["checkout", "-B", branch]);
        return Ok(());
    }
    git(dir, &["fetch", "origin", branch])?;
    git(
        dir,
        &["checkout", "-B", branch, &format!("origin/{branch}")],
    )?;
    Ok(())
}

fn commit_and_push(dir: &Path, branch: &str) -> Result<(), String> {
    git(dir, &["add", "-A"])?;
    let status = git(dir, &["status", "--porcelain"])?;
    if !status.trim().is_empty() {
        git(
            dir,
            &["commit", "-m", "Sync tippletree settings and sessions"],
        )?;
    }
    git(dir, &["push", "origin", branch]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_root(name: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("tipple-sync-{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn org_policy_records_round_trip_through_the_sync_dir() {
        let root = temp_root("policy");
        let ctx = test_context(&root, "unused");
        let text = "[policy]\npreset = \"strict\"\n\n[[policy.rules]]\nname = \"no-env\"\naction = \"read\"\npattern = \"**/.env\"\ndecision = \"deny\"\n";
        let policy_path = ctx.paths.config_dir.join("policy").join("org.toml");
        fs::create_dir_all(policy_path.parent().unwrap()).unwrap();
        fs::write(&policy_path, text).unwrap();
        let local = collect_local(&ctx).unwrap();
        assert_eq!(
            local.get("policy/org.toml").map(|bytes| bytes.as_slice()),
            Some(text.as_bytes())
        );

        let other = temp_root("policy-other");
        let other_ctx = test_context(&other, "unused");
        write_local_file(&other_ctx, "policy/org.toml", text.as_bytes()).unwrap();
        let written = other_ctx.paths.config_dir.join("policy").join("org.toml");
        assert_eq!(fs::read_to_string(&written).unwrap(), text);
        assert!(local_target(&other_ctx.paths, "policy/../escape.toml").is_none());
        assert!(local_target(&other_ctx.paths, "policy/nested/org.toml").is_none());
    }

    #[test]
    fn org_policy_records_pull_from_and_settle_in_the_repo() {
        let root = temp_root("policy-repo");
        let ctx = test_context(&root, "unused");
        let dir = root.join("repo");
        fs::create_dir_all(dir.join("policy")).unwrap();
        let text = "[policy]\npreset = \"strict\"\n";
        fs::write(dir.join("policy").join("org.toml"), text).unwrap();
        let report = reconcile(&ctx, &dir, Direction::Pull).unwrap();
        assert_eq!(report.pulled, vec!["policy/org.toml".to_string()]);
        assert_eq!(
            fs::read_to_string(ctx.paths.config_dir.join("policy").join("org.toml")).unwrap(),
            text
        );
        let report = reconcile(&ctx, &dir, Direction::Both).unwrap();
        assert!(report.pushed.is_empty());
        assert_eq!(report.unchanged, 1);
    }

    #[test]
    fn status_report_lists_each_file_with_state_and_last_sync_time() {
        let root = temp_root("status-files");
        let ctx = test_context(&root, "unused");
        let dir = sync_repo_dir(&ctx.paths);
        fs::create_dir_all(dir.join("settings")).unwrap();
        fs::write(dir.join("settings").join("memory.md"), "from the hub\n").unwrap();
        fs::write(ctx.paths.config_dir.join("tui.toml"), "theme = \"dark\"\n").unwrap();

        let report = status_report(&ctx).unwrap();
        let pulled = report
            .files
            .iter()
            .find(|file| file.path == "settings/memory.md")
            .expect("remote-only file is listed");
        assert_eq!(pulled.state, "pending_pull");
        assert_eq!(pulled.last_synced_ms, None);
        let pushed = report
            .files
            .iter()
            .find(|file| file.path == "settings/tui.toml")
            .expect("local-only file is listed");
        assert_eq!(pushed.state, "pending_push");
        assert_eq!(pushed.last_synced_ms, None);
        assert!(report
            .pending_pull
            .contains(&"settings/memory.md".to_string()));
        assert!(report
            .pending_push
            .contains(&"settings/tui.toml".to_string()));

        reconcile(&ctx, &dir, Direction::Both).unwrap();
        let report = status_report(&ctx).unwrap();
        for path in ["settings/memory.md", "settings/tui.toml"] {
            let file = report
                .files
                .iter()
                .find(|file| file.path == path)
                .unwrap_or_else(|| panic!("{path} is listed"));
            assert_eq!(file.state, "synced");
            assert!(
                file.last_synced_ms.unwrap_or(0) > 0,
                "{path} should carry a sync timestamp"
            );
        }
        assert!(report.pending_pull.is_empty());
        assert!(report.pending_push.is_empty());

        let payload = serde_json::to_value(&report).unwrap();
        let files = payload["files"].as_array().expect("files is an array");
        assert!(files.iter().any(|file| file["state"] == "synced"));
        assert!(files[0]["path"].is_string());
    }

    #[test]
    fn status_report_marks_a_remote_side_edit_as_pending_pull() {
        let root = temp_root("status-conflict");
        let ctx = test_context(&root, "unused");
        let dir = sync_repo_dir(&ctx.paths);
        fs::create_dir_all(dir.join("settings")).unwrap();
        fs::write(dir.join("settings").join("memory.md"), "one\n").unwrap();
        reconcile(&ctx, &dir, Direction::Both).unwrap();

        fs::write(dir.join("settings").join("memory.md"), "two\n").unwrap();
        let report = status_report(&ctx).unwrap();
        let file = report
            .files
            .iter()
            .find(|file| file.path == "settings/memory.md")
            .unwrap();
        assert_eq!(file.state, "pending_pull");
        assert!(file.last_synced_ms.is_some());

        fs::write(ctx.paths.config_dir.join("memory.md"), "local edit\n").unwrap();
        let report = status_report(&ctx).unwrap();
        let file = report
            .files
            .iter()
            .find(|file| file.path == "settings/memory.md")
            .unwrap();
        assert_eq!(file.state, "conflict");
    }

    #[test]
    fn write_atomic_replaces_a_file_without_leaving_temp_files() {
        let root = temp_root("atomic");
        let target = root.join("nested").join("config.toml");
        write_atomic(&target, b"first\n").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "first\n");
        write_atomic(&target, b"second\n").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "second\n");
        let leftovers: Vec<String> = fs::read_dir(target.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name != "config.toml")
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
    }

    fn fake_paths(root: &Path) -> Paths {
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

    fn test_context(root: &Path, remote: &str) -> SyncContext {
        context(&fake_paths(root), remote, "main")
    }

    fn git_available() -> bool {
        Command::new("git")
            .arg("--version")
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn redacts_provider_keys_in_synced_config() {
        let text =
            "[providers.anthropic]\napi_key = \"sk-secret\"\n\n[general]\ntheme = \"dark\"\n";
        let redacted = redact_config_text(text);
        assert!(!redacted.contains("sk-secret"));
        assert!(redacted.contains(REDACTED));
        assert!(redacted.contains("dark"));
    }

    #[test]
    fn redacts_mcp_env_and_headers() {
        let text = "[mcp.servers.github]\ncommand = \"gh\"\nbearer_token = \"tok-1\"\n[mcp.servers.github.env]\nGITHUB_TOKEN = \"ghp_secret\"\n";
        let redacted = redact_config_text(text);
        assert!(!redacted.contains("tok-1"));
        assert!(!redacted.contains("ghp_secret"));
        assert!(redacted.contains("github"));
    }

    #[test]
    fn redacts_the_hub_token_in_synced_config() {
        let text = "[sync_server]\nurl = \"http://hub.local:8787\"\ntoken = \"hub-secret\"\nworkspace = \"team\"\n";
        let redacted = redact_config_text(text);
        assert!(!redacted.contains("hub-secret"));
        assert!(redacted.contains(REDACTED));
        assert!(redacted.contains("http://hub.local:8787"));
        assert!(redacted.contains("team"));
    }

    #[test]
    fn merge_keeps_the_local_hub_token() {
        let local = "[sync_server]\nurl = \"http://moved.local:8787\"\ntoken = \"hub-secret\"\n";
        let remote = "[sync_server]\nurl = \"http://hub.local:8787\"\ntoken = \"<redacted>\"\nworkspace = \"team\"\n";
        let merged = merge_config_text(local, remote).unwrap();
        assert!(merged.contains("hub-secret"));
        assert!(!merged.contains("<redacted>"));
        assert!(merged.contains("http://hub.local:8787"));
        assert!(merged.contains("team"));
    }

    #[test]
    fn env_sync_token_overrides_the_stored_hub_token() {
        let mut config = tipple_config::Config::default();
        config.sync_server.token = Some("stored-token".to_string());
        assert_eq!(
            hub_token(&config, &|key| {
                assert_eq!(key, "TIPPLETREE_SYNC_TOKEN");
                Some("env-token".to_string())
            }),
            "env-token"
        );
        assert_eq!(
            hub_token(&config, &|_| Some("   ".to_string())),
            "stored-token"
        );
        assert_eq!(hub_token(&config, &|_| None), "stored-token");
        let empty = tipple_config::Config::default();
        assert_eq!(hub_token(&empty, &|_| None), "");
        assert_eq!(
            hub_token(&empty, &|_| Some(" env-token ".to_string())),
            "env-token"
        );
    }

    #[test]
    fn merge_keeps_local_secrets_and_takes_remote_settings() {
        let local =
            "[providers.anthropic]\napi_key = \"sk-secret\"\n\n[general]\ntheme = \"light\"\n";
        let remote =
            "[providers.anthropic]\napi_key = \"<redacted>\"\n\n[general]\ntheme = \"dark\"\n";
        let merged = merge_config_text(local, remote).unwrap();
        assert!(merged.contains("sk-secret"));
        assert!(merged.contains("dark"));
    }

    #[test]
    fn pushes_new_local_files_into_the_repo() {
        let root = temp_root("push");
        let ctx = test_context(&root, "unused");
        fs::write(ctx.paths.config_dir.join("memory.md"), "- remember\n").unwrap();
        let dir = root.join("repo");
        fs::create_dir_all(&dir).unwrap();
        let report = reconcile(&ctx, &dir, Direction::Both).unwrap();
        assert_eq!(report.pushed, vec!["settings/memory.md".to_string()]);
        assert_eq!(
            fs::read_to_string(dir.join("settings/memory.md")).unwrap(),
            "- remember\n"
        );
        fs::write(ctx.paths.sessions_dir.join("s1.jsonl"), "{}\n").unwrap();
        let report = reconcile(&ctx, &dir, Direction::Both).unwrap();
        assert_eq!(report.pushed, vec!["sessions/s1.jsonl".to_string()]);
        assert!(ctx.include_settings);
    }

    #[test]
    fn pulls_new_remote_files_into_place() {
        let root = temp_root("pull");
        let ctx = test_context(&root, "unused");
        let dir = root.join("repo");
        fs::create_dir_all(dir.join("settings/agents")).unwrap();
        fs::write(dir.join("settings/agents/reviewer.md"), "review\n").unwrap();
        fs::write(dir.join("settings/memory.md"), "- remote note\n").unwrap();
        fs::create_dir_all(dir.join("sessions")).unwrap();
        fs::write(dir.join("sessions/remote.jsonl"), "{}\n").unwrap();
        let report = reconcile(&ctx, &dir, Direction::Pull).unwrap();
        assert!(report.pulled.contains(&"settings/memory.md".to_string()));
        assert_eq!(
            fs::read_to_string(ctx.paths.config_dir.join("agents/reviewer.md")).unwrap(),
            "review\n"
        );
        assert_eq!(
            fs::read_to_string(ctx.paths.sessions_dir.join("remote.jsonl")).unwrap(),
            "{}\n"
        );
    }

    #[test]
    fn remote_change_wins_when_local_is_untouched() {
        let root = temp_root("down");
        let ctx = test_context(&root, "unused");
        let dir = root.join("repo");
        fs::create_dir_all(dir.join("settings")).unwrap();
        fs::write(dir.join("settings/memory.md"), "v1\n").unwrap();
        reconcile(&ctx, &dir, Direction::Both).unwrap();
        fs::write(dir.join("settings/memory.md"), "v2\n").unwrap();
        let report = reconcile(&ctx, &dir, Direction::Both).unwrap();
        assert_eq!(report.pulled, vec!["settings/memory.md".to_string()]);
        assert_eq!(
            fs::read_to_string(ctx.paths.config_dir.join("memory.md")).unwrap(),
            "v2\n"
        );
    }

    #[test]
    fn concurrent_edits_keep_local_and_save_a_conflict_copy() {
        let root = temp_root("conflict");
        let ctx = test_context(&root, "unused");
        let dir = root.join("repo");
        fs::create_dir_all(dir.join("settings")).unwrap();
        fs::write(dir.join("settings/memory.md"), "v1\n").unwrap();
        reconcile(&ctx, &dir, Direction::Both).unwrap();
        fs::write(dir.join("settings/memory.md"), "remote v2\n").unwrap();
        fs::write(ctx.paths.config_dir.join("memory.md"), "local v2\n").unwrap();
        let report = reconcile(&ctx, &dir, Direction::Both).unwrap();
        assert_eq!(report.conflicts, vec!["settings/memory.md".to_string()]);
        assert_eq!(
            fs::read_to_string(ctx.paths.config_dir.join("memory.md")).unwrap(),
            "local v2\n"
        );
        assert_eq!(
            fs::read_to_string(ctx.paths.config_dir.join("memory.md.sync-conflict")).unwrap(),
            "remote v2\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("settings/memory.md")).unwrap(),
            "local v2\n"
        );
    }

    #[test]
    fn rejects_paths_that_escape_the_root() {
        assert!(safe_join(Path::new("/tmp"), "../evil").is_err());
        assert!(safe_join(Path::new("/tmp"), "settings/../evil").is_err());
        assert!(safe_join(Path::new("/tmp"), "settings/memory.md").is_ok());
    }

    #[test]
    fn project_memory_records_are_keyed_by_directory() {
        let root = temp_root("project-memory")
            .join("My Repo!")
            .join(".tippletree");
        fs::create_dir_all(&root).unwrap();
        let repo_root = root.parent().unwrap().to_path_buf();
        fs::create_dir_all(repo_root.join(".git")).unwrap();
        let (rel, file) = project_memory_record(&repo_root);
        assert!(!rel.is_empty());
        assert!(rel.ends_with("/memory.md"));
        assert!(rel.starts_with("projects/"));
        assert!(file.ends_with(".tippletree/memory.md"));
        assert_eq!(project_key(Path::new("/tmp/My Repo!")), "my-repo");
        assert_eq!(project_key(Path::new("/")), "project");
    }

    #[test]
    fn sync_backend_prefers_the_git_remote() {
        let mut config = tipple_config::Config::default();
        assert_eq!(sync_backend(&config), SyncBackend::None);
        config.sync_server.url = Some("http://hub:8787".to_string());
        assert_eq!(sync_backend(&config), SyncBackend::Hub);
        config.sync.remote = Some("git@example:sync.git".to_string());
        assert_eq!(sync_backend(&config), SyncBackend::Git);
        config.sync.remote = Some("  ".to_string());
        assert_eq!(sync_backend(&config), SyncBackend::Hub);
    }

    #[test]
    fn git_round_trip_syncs_two_machines() {
        if !git_available() {
            return;
        }
        std::env::set_var("GIT_AUTHOR_NAME", "Tipple Test");
        std::env::set_var("GIT_AUTHOR_EMAIL", "test@example.com");
        std::env::set_var("GIT_COMMITTER_NAME", "Tipple Test");
        std::env::set_var("GIT_COMMITTER_EMAIL", "test@example.com");
        let root = temp_root("git");
        let bare = root.join("remote.git");
        fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "--bare", "--initial-branch", "main"]).unwrap();
        let url = bare.to_string_lossy().into_owned();

        let machine_a = test_context(&root.join("a"), &url);
        fs::write(machine_a.paths.config_dir.join("memory.md"), "- from a\n").unwrap();
        fs::write(
            &machine_a.paths.config_file,
            "[providers.anthropic]\napi_key = \"sk-secret\"\n",
        )
        .unwrap();
        let report = run_sync(&machine_a, Direction::Both).unwrap();
        assert!(!report.pushed.is_empty());
        assert!(report.conflicts.is_empty());

        let machine_b = test_context(&root.join("b"), &url);
        let report = run_sync(&machine_b, Direction::Both).unwrap();
        assert!(report.pulled.contains(&"settings/memory.md".to_string()));
        assert_eq!(
            fs::read_to_string(machine_b.paths.config_dir.join("memory.md")).unwrap(),
            "- from a\n"
        );
        assert!(!fs::read_to_string(machine_b.paths.config_file)
            .unwrap()
            .contains("sk-secret"));
    }
}
