use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::profiles::{load_detailed_from, profiles_dir, project_profile_candidates, LoadedConfig};
use crate::{paths, Config, Paths};

#[derive(Debug, Clone, PartialEq)]
pub enum ReloadOutcome {
    Unchanged,
    Reloaded(Box<LoadedConfig>),
    Invalid(String),
}

type FileStamp = Option<(u64, u64, Option<SystemTime>)>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint(Vec<(PathBuf, u64, u64, Option<SystemTime>)>);

pub struct ConfigWatcher {
    paths: Paths,
    cwd: PathBuf,
    last: Config,
    last_profile: Option<String>,
    last_print: Option<Fingerprint>,
    last_error: Option<String>,
}

impl ConfigWatcher {
    pub fn new() -> Self {
        let paths = paths();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self::with_paths(paths, cwd)
    }

    pub fn with_paths(paths: Paths, cwd: PathBuf) -> Self {
        match load_detailed_from(&paths, &cwd, &|key| std::env::var(key).ok()) {
            Ok(loaded) => Self {
                paths,
                cwd,
                last: loaded.config,
                last_profile: loaded.profile,
                last_print: None,
                last_error: None,
            },
            Err(err) => Self {
                paths,
                cwd,
                last: Config::default(),
                last_profile: None,
                last_print: None,
                last_error: Some(err.to_string()),
            },
        }
    }

    pub fn seeded(paths: Paths, cwd: PathBuf, config: Config) -> Self {
        let mut watcher = Self {
            paths,
            cwd,
            last: config,
            last_profile: None,
            last_print: None,
            last_error: None,
        };
        watcher.last_print = Some(watcher.fingerprint());
        watcher
    }

    pub fn current(&self) -> &Config {
        &self.last
    }

    pub fn poll(&mut self) -> ReloadOutcome {
        let print = self.fingerprint();
        if self.last_print.as_ref() == Some(&print) {
            return ReloadOutcome::Unchanged;
        }
        self.last_print = Some(print);
        self.reload()
    }

    pub fn reload(&mut self) -> ReloadOutcome {
        match load_detailed_from(&self.paths, &self.cwd, &|key| std::env::var(key).ok()) {
            Ok(loaded) => {
                self.last_error = None;
                if loaded.config == self.last && loaded.profile == self.last_profile {
                    return ReloadOutcome::Unchanged;
                }
                self.last = loaded.config.clone();
                self.last_profile = loaded.profile.clone();
                ReloadOutcome::Reloaded(Box::new(loaded))
            }
            Err(err) => {
                let message = err.to_string();
                if self.last_error.as_deref() == Some(message.as_str()) {
                    ReloadOutcome::Unchanged
                } else {
                    self.last_error = Some(message.clone());
                    ReloadOutcome::Invalid(message)
                }
            }
        }
    }

    fn fingerprint(&self) -> Fingerprint {
        let mut entries: Vec<(PathBuf, FileStamp)> = Vec::new();
        let config_file = &self.paths.config_file;
        entries.push((config_file.clone(), file_stamp(config_file)));
        let dir = profiles_dir(&self.paths);
        if let Ok(read_dir) = std::fs::read_dir(&dir) {
            let mut files: Vec<PathBuf> = read_dir
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .collect();
            files.sort();
            for path in files {
                entries.push((path.clone(), file_stamp(&path)));
            }
        }
        for candidate in project_profile_candidates(&self.cwd) {
            entries.push((candidate.clone(), file_stamp(&candidate)));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries.dedup_by(|a, b| a.0 == b.0);
        Fingerprint(
            entries
                .into_iter()
                .map(|(path, stamp)| {
                    let (len, hash, modified) = stamp.unwrap_or((u64::MAX, 0, None));
                    (path, len, hash, modified)
                })
                .collect(),
        )
    }
}

impl Default for ConfigWatcher {
    fn default() -> Self {
        Self::new()
    }
}

fn file_stamp(path: &Path) -> FileStamp {
    let meta = std::fs::metadata(path).ok()?;
    let contents = std::fs::read(path).unwrap_or_default();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in contents {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    Some((meta.len(), hash, meta.modified().ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_paths(label: &str) -> (PathBuf, Paths) {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("tipple-reload-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let config_dir = root.join("config").join("tippletree");
        let state_dir = root.join("state").join("tippletree");
        fs::create_dir_all(&config_dir).unwrap();
        fs::create_dir_all(root.join("work")).unwrap();
        let paths = Paths {
            portable: false,
            config_file: config_dir.join("config.toml"),
            config_dir,
            state_dir: state_dir.clone(),
            sessions_dir: state_dir.join("sessions"),
            update_staging_dir: state_dir.join("update"),
        };
        (root, paths)
    }

    #[test]
    fn watcher_reports_unchanged_reloaded_and_invalid() {
        let (root, paths) = temp_paths("outcomes");
        fs::write(&paths.config_file, "[general]\ntheme = \"forest\"\n").unwrap();
        let cwd = root.join("work");
        let mut watcher = ConfigWatcher::with_paths(paths.clone(), cwd.clone());
        assert_eq!(watcher.poll(), ReloadOutcome::Unchanged);

        fs::write(&paths.config_file, "[general]\ntheme = \"dark\"\n").unwrap();
        let bumped = SystemTime::now() + Duration::from_secs(1);
        let _ = filetime_set(&paths.config_file, bumped);
        match watcher.poll() {
            ReloadOutcome::Reloaded(loaded) => assert_eq!(loaded.config.general.theme, "dark"),
            other => panic!("expected reload, got {other:?}"),
        }
        assert_eq!(watcher.poll(), ReloadOutcome::Unchanged);

        fs::write(&paths.config_file, "[general\ntheme = ").unwrap();
        let _ = filetime_set(&paths.config_file, bumped + Duration::from_secs(1));
        match watcher.poll() {
            ReloadOutcome::Invalid(message) => assert!(message.contains("parse")),
            other => panic!("expected invalid, got {other:?}"),
        }
        assert_eq!(watcher.poll(), ReloadOutcome::Unchanged);
        assert_eq!(watcher.current().general.theme, "dark");

        fs::write(&paths.config_file, "[general]\ntheme = \"light\"\n").unwrap();
        let _ = filetime_set(&paths.config_file, bumped + Duration::from_secs(2));
        match watcher.poll() {
            ReloadOutcome::Reloaded(loaded) => assert_eq!(loaded.config.general.theme, "light"),
            other => panic!("expected reload, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn watcher_notices_profile_selection_changes() {
        let (root, paths) = temp_paths("profile");
        fs::write(&paths.config_file, "[general]\ntheme = \"forest\"\n").unwrap();
        fs::create_dir_all(profiles_dir(&paths)).unwrap();
        fs::write(
            profiles_dir(&paths).join("night.toml"),
            "[general]\ntheme = \"dark\"\n",
        )
        .unwrap();
        let cwd = root.join("work");
        let mut watcher = ConfigWatcher::with_paths(paths.clone(), cwd.clone());
        assert_eq!(watcher.poll(), ReloadOutcome::Unchanged);
        crate::profiles::write_project_profile(&cwd, "night").unwrap();
        let bumped = SystemTime::now() + Duration::from_secs(1);
        let _ = filetime_set(&cwd.join(".tippletree").join("profile"), bumped);
        match watcher.poll() {
            ReloadOutcome::Reloaded(loaded) => {
                assert_eq!(loaded.profile.as_deref(), Some("night"));
                assert_eq!(loaded.config.general.theme, "dark");
            }
            other => panic!("expected reload, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn with_paths_surfaces_invalid_config_as_default_and_dedupes_error() {
        let (root, paths) = temp_paths("invalid-start");
        fs::write(&paths.config_file, "[general\ntheme = ").unwrap();
        let cwd = root.join("work");
        let mut watcher = ConfigWatcher::with_paths(paths.clone(), cwd.clone());
        assert_eq!(
            watcher.current().general.theme,
            crate::Config::default().general.theme
        );
        assert_eq!(watcher.poll(), ReloadOutcome::Unchanged);
        fs::write(&paths.config_file, "[general]\ntheme = \"dark\"\n").unwrap();
        let bumped = SystemTime::now() + Duration::from_secs(1);
        let _ = filetime_set(&paths.config_file, bumped);
        match watcher.poll() {
            ReloadOutcome::Reloaded(loaded) => assert_eq!(loaded.config.general.theme, "dark"),
            other => panic!("expected reload, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn seeded_watcher_tracks_file_creation_and_missing_stamp() {
        let (root, paths) = temp_paths("seeded");
        let cwd = root.join("work");
        assert_eq!(file_stamp(&paths.config_file), None);
        let mut watcher = ConfigWatcher::seeded(paths.clone(), cwd, Config::default());
        assert_eq!(watcher.poll(), ReloadOutcome::Unchanged);
        fs::write(&paths.config_file, "[general]\ntheme = \"forest\"\n").unwrap();
        match watcher.poll() {
            ReloadOutcome::Reloaded(loaded) => assert_eq!(loaded.config.general.theme, "forest"),
            other => panic!("expected reload, got {other:?}"),
        }
        assert_eq!(watcher.poll(), ReloadOutcome::Unchanged);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn same_length_same_mtime_config_change_is_reloaded() {
        let (root, paths) = temp_paths("same-stamp");
        fs::write(&paths.config_file, "[general]\ntheme = \"forest\"\n").unwrap();
        let cwd = root.join("work");
        let mut watcher = ConfigWatcher::with_paths(paths.clone(), cwd.clone());
        assert_eq!(watcher.poll(), ReloadOutcome::Unchanged);
        let original_time = fs::metadata(&paths.config_file)
            .unwrap()
            .modified()
            .unwrap();
        fs::write(&paths.config_file, "[general]\ntheme = \"sunset\"\n").unwrap();
        let _ = filetime_set(&paths.config_file, original_time);
        match watcher.poll() {
            ReloadOutcome::Reloaded(loaded) => assert_eq!(loaded.config.general.theme, "sunset"),
            other => panic!("expected reload, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }

    fn filetime_set(path: &Path, time: SystemTime) -> std::io::Result<()> {
        let file = fs::OpenOptions::new().write(true).open(path)?;
        file.set_modified(time)?;
        thread::sleep(Duration::from_millis(1));
        Ok(())
    }
}
