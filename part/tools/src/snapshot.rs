use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const SKIPPED_DIRS: [&str; 10] = [
    ".git",
    "node_modules",
    "target",
    ".tipple",
    ".venv",
    "__pycache__",
    ".next",
    "dist",
    "build",
    ".cache",
];

static SNAPSHOT_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotMeta {
    pub id: String,
    pub session: String,
    pub label: String,
    pub created_at: u64,
    pub workspace: String,
    pub file_count: usize,
    pub total_bytes: u64,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotLimits {
    pub max_files: usize,
    pub max_bytes: u64,
}

impl Default for SnapshotLimits {
    fn default() -> Self {
        Self {
            max_files: 2000,
            max_bytes: 50 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    pub id: String,
    pub restored: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct SnapshotStore {
    root: PathBuf,
}

impl SnapshotStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn default_state() -> Self {
        let paths = tipple_config::paths();
        Self::new(paths.state_dir.join("snapshots"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn create(
        &self,
        workspace: &Path,
        label: &str,
        session: Option<&str>,
        limits: &SnapshotLimits,
    ) -> Result<SnapshotMeta, String> {
        let id = next_snapshot_id();
        let snapshot_dir = self.root.join(&id);
        let files_dir = snapshot_dir.join("files");
        fs::create_dir_all(&files_dir).map_err(|err| format!("snapshot io error: {err}"))?;
        let mut collected = Vec::new();
        collect_files(workspace, workspace, &mut collected);
        collected.sort();
        let mut file_count = 0usize;
        let mut total_bytes = 0u64;
        let mut truncated = false;
        for relative in collected {
            let source = workspace.join(&relative);
            let Ok(metadata) = fs::metadata(&source) else {
                continue;
            };
            if file_count >= limits.max_files
                || total_bytes.saturating_add(metadata.len()) > limits.max_bytes
            {
                truncated = true;
                continue;
            }
            let target = files_dir.join(&relative);
            if let Some(parent) = target.parent() {
                if let Err(err) = fs::create_dir_all(parent) {
                    return Err(format!("snapshot io error: {err}"));
                }
            }
            if let Err(err) = fs::copy(&source, &target) {
                return Err(format!("snapshot io error: {err}"));
            }
            file_count += 1;
            total_bytes = total_bytes.saturating_add(metadata.len());
        }
        let meta = SnapshotMeta {
            id,
            session: session.unwrap_or("local").to_string(),
            label: label.chars().take(160).collect(),
            created_at: now_millis(),
            workspace: workspace.to_string_lossy().to_string(),
            file_count,
            total_bytes,
            truncated,
        };
        let meta_path = snapshot_dir.join("meta.json");
        let contents = serde_json::to_string_pretty(&meta).map_err(|err| err.to_string())?;
        fs::write(&meta_path, contents).map_err(|err| format!("snapshot io error: {err}"))?;
        Ok(meta)
    }

    pub fn list(&self) -> Vec<SnapshotMeta> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut snapshots: Vec<SnapshotMeta> = entries
            .filter_map(|entry| entry.ok())
            .filter_map(|entry| fs::read_to_string(entry.path().join("meta.json")).ok())
            .filter_map(|contents| serde_json::from_str::<SnapshotMeta>(&contents).ok())
            .collect();
        snapshots.sort_by(|left, right| {
            left.created_at
                .cmp(&right.created_at)
                .then_with(|| left.id.cmp(&right.id))
        });
        snapshots
    }

    pub fn latest(&self) -> Option<SnapshotMeta> {
        self.list().pop()
    }

    pub fn meta(&self, id: &str) -> Result<SnapshotMeta, String> {
        validate_id(id)?;
        let path = self.root.join(id).join("meta.json");
        let contents =
            fs::read_to_string(&path).map_err(|err| format!("snapshot {id} not found: {err}"))?;
        serde_json::from_str(&contents).map_err(|err| format!("snapshot {id} is corrupt: {err}"))
    }

    pub fn restore(&self, id: &str, workspace: &Path) -> Result<RestoreReport, String> {
        let meta = self.meta(id)?;
        let files_dir = self.root.join(&meta.id).join("files");
        let mut snapshot_files = Vec::new();
        collect_files(&files_dir, &files_dir, &mut snapshot_files);
        snapshot_files.sort();
        let mut current_files = Vec::new();
        collect_files(workspace, workspace, &mut current_files);
        current_files.sort();
        let mut removed = Vec::new();
        for relative in &current_files {
            if !snapshot_files.contains(relative) {
                let target = workspace.join(relative);
                if fs::remove_file(&target).is_ok() {
                    removed.push(relative.to_string_lossy().to_string());
                }
            }
        }
        let mut restored = Vec::new();
        for relative in &snapshot_files {
            let source = files_dir.join(relative);
            let target = workspace.join(relative);
            if let Ok(meta) = fs::symlink_metadata(&target) {
                if meta.file_type().is_symlink() {
                    return Err(format!(
                        "cannot restore {}: target is a symlink",
                        relative.display()
                    ));
                }
            }
            let same = match (fs::read(&source), fs::read(&target)) {
                (Ok(left), Ok(right)) => left == right,
                _ => false,
            };
            if same {
                continue;
            }
            let content = fs::read(&source).map_err(|err| format!("snapshot io error: {err}"))?;
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|err| format!("snapshot io error: {err}"))?;
                let root = fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
                let resolved = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
                if !resolved.starts_with(&root) {
                    return Err(format!(
                        "cannot restore {}: target is outside the workspace",
                        relative.display()
                    ));
                }
            }
            tipple_sandbox::write_file_no_follow(&target, &content)
                .map_err(|err| format!("snapshot io error: {err}"))?;
            restored.push(relative.to_string_lossy().to_string());
        }
        prune_empty_dirs(workspace, workspace);
        Ok(RestoreReport {
            id: meta.id,
            restored,
            removed,
        })
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        validate_id(id)?;
        let path = self.root.join(id);
        if !path.exists() {
            return Err(format!("snapshot {id} not found"));
        }
        fs::remove_dir_all(&path).map_err(|err| format!("snapshot io error: {err}"))
    }
}

pub fn is_risky_command(command: &str) -> bool {
    let lower = command.to_ascii_lowercase();
    let tokens = [
        "rm ",
        "rmdir",
        "mv ",
        "git reset",
        "git clean",
        "git checkout",
        "git restore",
        "git rebase",
        "git merge",
        "git stash",
        "git apply",
        "dd ",
        "truncate",
        "chmod",
        "chown",
        "npm install",
        "npm ci",
        "npm uninstall",
        "npm update",
        "pnpm install",
        "pnpm update",
        "yarn install",
        "yarn add",
        "pip install",
        "uv pip",
        "cargo update",
        "cargo fix",
        "cargo install",
        "gofmt -w",
        "rustfmt",
        "shred",
        "mkfs",
        "unlink",
    ];
    tokens.iter().any(|token| lower.contains(token))
}

fn next_snapshot_id() -> String {
    let counter = SNAPSHOT_COUNTER.fetch_add(1, Ordering::SeqCst);
    format!(
        "{:x}-{:04x}-{:02x}",
        now_millis(),
        std::process::id() & 0xffff,
        counter & 0xff
    )
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || !id.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '-' || character == '_'
        })
    {
        return Err(format!("invalid snapshot id: {id}"));
    }
    Ok(())
}

fn collect_files(root: &Path, current: &Path, collected: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        if metadata.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if SKIPPED_DIRS.contains(&name.as_ref()) {
                continue;
            }
            collect_files(root, &path, collected);
        } else if metadata.is_file() {
            if let Ok(relative) = path.strip_prefix(root) {
                collected.push(relative.to_path_buf());
            }
        }
    }
}

fn prune_empty_dirs(root: &Path, current: &Path) {
    let Ok(entries) = fs::read_dir(current) else {
        return;
    };
    for entry in entries.filter_map(|entry| entry.ok()) {
        let path = entry.path();
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_dir() {
            continue;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if SKIPPED_DIRS.contains(&name.as_ref()) {
            continue;
        }
        prune_empty_dirs(root, &path);
        if fs::read_dir(&path)
            .map(|mut entries| entries.next().is_none())
            .unwrap_or(false)
        {
            let _ = fs::remove_dir(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tipple-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn creates_lists_and_restores_snapshot() {
        let base = temp_dir("snapshot-roundtrip");
        let workspace = base.join("workspace");
        fs::create_dir_all(workspace.join("src")).unwrap();
        fs::write(workspace.join("src/lib.rs"), "original\n").unwrap();
        fs::write(workspace.join("notes.txt"), "keep\n").unwrap();
        let store = SnapshotStore::new(base.join("snapshots"));
        let meta = store
            .create(
                &workspace,
                "before risky command",
                Some("sess"),
                &SnapshotLimits::default(),
            )
            .unwrap();
        assert_eq!(meta.file_count, 2);
        assert_eq!(store.list().len(), 1);
        assert_eq!(store.latest().unwrap().id, meta.id);
        fs::write(workspace.join("src/lib.rs"), "changed\n").unwrap();
        fs::write(workspace.join("new.txt"), "added\n").unwrap();
        let report = store.restore(&meta.id, &workspace).unwrap();
        assert_eq!(report.restored, vec!["src/lib.rs"]);
        assert_eq!(report.removed, vec!["new.txt"]);
        assert_eq!(
            fs::read_to_string(workspace.join("src/lib.rs")).unwrap(),
            "original\n"
        );
        assert!(!workspace.join("new.txt").exists());
        store.delete(&meta.id).unwrap();
        assert!(store.list().is_empty());
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn restore_refuses_to_write_through_a_symlink() {
        use std::os::unix::fs::symlink;
        let base = temp_dir("snapshot-symlink");
        let workspace = base.join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("notes.txt"), "original\n").unwrap();
        let store = SnapshotStore::new(base.join("snapshots"));
        let meta = store
            .create(&workspace, "before", None, &SnapshotLimits::default())
            .unwrap();
        let outside = base.join("outside.txt");
        fs::write(&outside, "untouched\n").unwrap();
        fs::remove_file(workspace.join("notes.txt")).unwrap();
        symlink(&outside, workspace.join("notes.txt")).unwrap();
        let error = store.restore(&meta.id, &workspace).unwrap_err();
        assert!(error.contains("snapshot io error"), "{error}");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "untouched\n");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn snapshot_skips_build_directories_and_respects_limits() {
        let base = temp_dir("snapshot-limits");
        let workspace = base.join("workspace");
        fs::create_dir_all(workspace.join("target")).unwrap();
        fs::create_dir_all(workspace.join(".git")).unwrap();
        fs::write(workspace.join("target/big.bin"), "ignored").unwrap();
        fs::write(workspace.join(".git/HEAD"), "ignored").unwrap();
        fs::write(workspace.join("a.txt"), "one").unwrap();
        fs::write(workspace.join("b.txt"), "two").unwrap();
        let store = SnapshotStore::new(base.join("snapshots"));
        let limits = SnapshotLimits {
            max_files: 1,
            max_bytes: 1024,
        };
        let meta = store.create(&workspace, "limited", None, &limits).unwrap();
        assert_eq!(meta.file_count, 1);
        assert!(meta.truncated);
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn restore_refuses_a_symlinked_target() {
        let base = temp_dir("snapshot-symlink");
        let workspace = base.join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        fs::write(workspace.join("notes.txt"), "original\n").unwrap();
        let store = SnapshotStore::new(base.join("snapshots"));
        let meta = store
            .create(&workspace, "before", None, &SnapshotLimits::default())
            .unwrap();
        let outside = base.join("outside.txt");
        fs::write(&outside, "keep\n").unwrap();
        fs::remove_file(workspace.join("notes.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, workspace.join("notes.txt")).unwrap();
        let error = store.restore(&meta.id, &workspace).unwrap_err();
        assert!(error.contains("symlink"), "{error}");
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep\n");
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn detects_risky_commands() {
        assert!(is_risky_command("rm -rf build"));
        assert!(is_risky_command("git reset --hard HEAD~1"));
        assert!(is_risky_command("cargo update"));
        assert!(!is_risky_command("ls -la"));
        assert!(!is_risky_command("cargo test"));
    }
}
