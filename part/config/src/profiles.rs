use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::{load_from, Config, ConfigError, Paths};

pub const PROFILES_DIR: &str = "profiles";
pub const PROJECT_DIR: &str = ".tippletree";
pub const PROJECT_PROFILE_FILE: &str = "profile";
pub const PROFILE_ENV: &str = "TIPPLETREE_PROFILE";
pub const SAFE_MODE_ENV: &str = "TIPPLE_SAFE_MODE";
pub const SAFE_MODE_MARKER: &str = "safe-mode";

pub fn safe_mode_requested(cwd: &Path, lookup: &dyn Fn(&str) -> Option<String>) -> bool {
    if let Some(value) = lookup(SAFE_MODE_ENV) {
        let lowered = value.trim().to_ascii_lowercase();
        if matches!(lowered.as_str(), "1" | "true" | "yes" | "on") {
            return true;
        }
    }
    let marker = Path::new(PROJECT_DIR).join(SAFE_MODE_MARKER);
    for ancestor in cwd.ancestors() {
        if ancestor.join(&marker).is_file() {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadedConfig {
    pub config: Config,
    pub config_path: PathBuf,
    pub profile: Option<String>,
    pub project_profile: Option<PathBuf>,
}

pub fn profiles_dir(paths: &Paths) -> PathBuf {
    paths.config_dir.join(PROFILES_DIR)
}

pub fn valid_profile_name(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 || trimmed.starts_with('.') {
        return false;
    }
    trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn profile_path(paths: &Paths, name: &str) -> PathBuf {
    profiles_dir(paths).join(format!("{}.toml", name.trim()))
}

pub fn list_profiles(paths: &Paths) -> Vec<String> {
    let Ok(entries) = fs::read_dir(profiles_dir(paths)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some("toml") {
                return None;
            }
            let stem = path.file_stem().and_then(|stem| stem.to_str())?;
            if valid_profile_name(stem) {
                Some(stem.to_string())
            } else {
                None
            }
        })
        .collect();
    names.sort();
    names
}

pub fn find_project_profile(cwd: &Path) -> Option<PathBuf> {
    cwd.ancestors()
        .map(|dir| dir.join(PROJECT_DIR).join(PROJECT_PROFILE_FILE))
        .find(|candidate| candidate.is_file())
}

pub fn project_profile_candidates(cwd: &Path) -> Vec<PathBuf> {
    cwd.ancestors()
        .map(|dir| dir.join(PROJECT_DIR).join(PROJECT_PROFILE_FILE))
        .collect()
}

pub fn read_project_profile(path: &Path) -> Option<String> {
    let contents = fs::read_to_string(path).ok()?;
    let name = contents.trim().to_string();
    if name.is_empty() || is_disabled_value(&name) {
        None
    } else {
        Some(name)
    }
}

fn is_disabled_value(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "none" | "off" | "default"
    )
}

pub fn resolve_active_profile(
    config: &Config,
    cwd: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> (Option<String>, Option<PathBuf>) {
    if let Some(value) = lookup(PROFILE_ENV) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            if is_disabled_value(trimmed) {
                return (None, None);
            }
            return (Some(trimmed.to_string()), None);
        }
    }
    if let Some(path) = find_project_profile(cwd) {
        match read_project_profile(&path) {
            Some(name) => return (Some(name), Some(path)),
            None => return (None, Some(path)),
        }
    }
    let configured = config
        .general
        .profile
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty() && !is_disabled_value(name))
        .map(str::to_string);
    (configured, None)
}

fn merge_values(base: &mut toml::Value, overlay: &toml::Value) {
    match (base, overlay) {
        (toml::Value::Table(base_table), toml::Value::Table(overlay_table)) => {
            for (key, value) in overlay_table {
                match base_table.get_mut(key) {
                    Some(existing) => merge_values(existing, value),
                    None => {
                        base_table.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (base, overlay) => {
            *base = overlay.clone();
        }
    }
}

pub fn apply_profile(base: &Config, paths: &Paths, name: &str) -> Result<Config, ConfigError> {
    let name = name.trim();
    if !valid_profile_name(name) {
        return Err(ConfigError::Profile {
            name: name.to_string(),
            path: profile_path(paths, name),
            message: "invalid profile name (use letters, digits, `-`, or `_`)".to_string(),
        });
    }
    let path = profile_path(paths, name);
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let available = list_profiles(paths);
            let hint = if available.is_empty() {
                "no profiles exist yet (create one with `tipple config profile create <name>`)"
                    .to_string()
            } else {
                format!("available profiles: {}", available.join(", "))
            };
            return Err(ConfigError::Profile {
                name: name.to_string(),
                path,
                message: format!("profile not found; {hint}"),
            });
        }
        Err(source) => {
            return Err(ConfigError::Io { path, source });
        }
    };
    let overlay: toml::Value = toml::from_str(&contents).map_err(|err| ConfigError::Profile {
        name: name.to_string(),
        path: path.clone(),
        message: format!("parse error: {err}"),
    })?;
    if !overlay.is_table() {
        return Err(ConfigError::Profile {
            name: name.to_string(),
            path,
            message: "profile must be a TOML table of config overrides".to_string(),
        });
    }
    let mut merged =
        toml::Value::try_from(base).map_err(|err| ConfigError::Serialize(err.to_string()))?;
    merge_values(&mut merged, &overlay);
    merged
        .try_into::<Config>()
        .map_err(|err| ConfigError::Profile {
            name: name.to_string(),
            path,
            message: format!("invalid settings: {err}"),
        })
}

pub fn load_detailed_from(
    paths: &Paths,
    cwd: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<LoadedConfig, ConfigError> {
    let base = load_from(&paths.config_file)?;
    let (profile, project_profile) = resolve_active_profile(&base, cwd, lookup);
    let mut config = match &profile {
        Some(name) => apply_profile(&base, paths, name)?,
        None => base,
    };
    if safe_mode_requested(cwd, lookup) {
        config.safe_mode.enabled = true;
    }
    let policy = config.policy.clone();
    policy.apply(&mut config);
    Ok(LoadedConfig {
        config,
        config_path: paths.config_file.clone(),
        profile,
        project_profile,
    })
}

pub fn save_profile(paths: &Paths, name: &str, config: &Config) -> Result<PathBuf, ConfigError> {
    let name = name.trim();
    if !valid_profile_name(name) {
        return Err(ConfigError::Profile {
            name: name.to_string(),
            path: profile_path(paths, name),
            message: "invalid profile name (use letters, digits, `-`, or `_`)".to_string(),
        });
    }
    let path = profile_path(paths, name);
    crate::save_to(config, &path)?;
    Ok(path)
}

pub fn write_project_profile(cwd: &Path, name: &str) -> io::Result<PathBuf> {
    let dir = cwd.join(PROJECT_DIR);
    fs::create_dir_all(&dir)?;
    let path = dir.join(PROJECT_PROFILE_FILE);
    fs::write(&path, format!("{}\n", name.trim()))?;
    Ok(path)
}

pub fn clear_project_profile(cwd: &Path) -> io::Result<bool> {
    let path = cwd.join(PROJECT_DIR).join(PROJECT_PROFILE_FILE);
    match fs::remove_file(&path) {
        Ok(()) => Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root = std::env::temp_dir().join(format!(
            "tipple-profiles-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("config")).unwrap();
        fs::create_dir_all(root.join("state")).unwrap();
        fs::create_dir_all(root.join("work")).unwrap();
        root
    }

    fn test_paths(root: &Path) -> Paths {
        let config_dir = root.join("config").join("tippletree");
        let state_dir = root.join("state").join("tippletree");
        Paths {
            portable: false,
            config_file: config_dir.join("config.toml"),
            config_dir,
            state_dir: state_dir.clone(),
            sessions_dir: state_dir.join("sessions"),
            update_staging_dir: state_dir.join("update"),
        }
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn overlay_merges_tables_and_keeps_base_values() {
        let root = temp_root("merge");
        let paths = test_paths(&root);
        fs::create_dir_all(paths.config_dir.join(PROFILES_DIR)).unwrap();
        fs::write(
            &paths.config_file,
            "[general]\ntheme = \"forest\"\ndefault_model = \"base-model\"\n[budget]\ndaily_usd = 5.0\n",
        )
        .unwrap();
        fs::write(
            profile_path(&paths, "work"),
            "[general]\ndefault_model = \"work-model\"\n[budget]\nsession_usd = 1.5\n",
        )
        .unwrap();
        let base = load_from(&paths.config_file).unwrap();
        let merged = apply_profile(&base, &paths, "work").unwrap();
        assert_eq!(merged.general.theme, "forest");
        assert_eq!(merged.general.default_model.as_deref(), Some("work-model"));
        assert_eq!(merged.budget.daily_usd, Some(5.0));
        assert_eq!(merged.budget.session_usd, Some(1.5));
    }

    #[test]
    fn project_selection_overrides_config_profile() {
        let root = temp_root("select");
        let paths = test_paths(&root);
        fs::create_dir_all(paths.config_dir.join(PROFILES_DIR)).unwrap();
        fs::write(&paths.config_file, "[general]\nprofile = \"home\"\n").unwrap();
        fs::write(
            profile_path(&paths, "home"),
            "[general]\ntheme = \"light\"\n",
        )
        .unwrap();
        fs::write(
            profile_path(&paths, "work"),
            "[general]\ntheme = \"dark\"\n",
        )
        .unwrap();
        let work = root.join("work").join("repo");
        fs::create_dir_all(work.join(".tippletree")).unwrap();
        fs::write(work.join(".tippletree").join("profile"), "work\n").unwrap();
        let loaded = load_detailed_from(&paths, &work, &no_env).unwrap();
        assert_eq!(loaded.profile.as_deref(), Some("work"));
        assert_eq!(loaded.config.general.theme, "dark");
        let empty = root.join("work");
        let loaded = load_detailed_from(&paths, &empty, &no_env).unwrap();
        assert_eq!(loaded.profile.as_deref(), Some("home"));
        assert_eq!(loaded.config.general.theme, "light");
    }

    #[test]
    fn env_profile_overrides_and_none_disables() {
        let root = temp_root("env");
        let paths = test_paths(&root);
        fs::create_dir_all(paths.config_dir.join(PROFILES_DIR)).unwrap();
        fs::write(&paths.config_file, "[general]\nprofile = \"home\"\n").unwrap();
        fs::write(
            profile_path(&paths, "home"),
            "[general]\ntheme = \"light\"\n",
        )
        .unwrap();
        fs::write(
            profile_path(&paths, "studio"),
            "[general]\ntheme = \"sunset\"\n",
        )
        .unwrap();
        let cwd = root.join("work");
        let lookup = |key: &str| {
            if key == PROFILE_ENV {
                Some("studio".to_string())
            } else {
                None
            }
        };
        let loaded = load_detailed_from(&paths, &cwd, &lookup).unwrap();
        assert_eq!(loaded.profile.as_deref(), Some("studio"));
        assert_eq!(loaded.config.general.theme, "sunset");
        let disabled = |key: &str| {
            if key == PROFILE_ENV {
                Some("none".to_string())
            } else {
                None
            }
        };
        let loaded = load_detailed_from(&paths, &cwd, &disabled).unwrap();
        assert_eq!(loaded.profile, None);
        assert_eq!(loaded.config.general.theme, "tippletree");
    }

    #[test]
    fn missing_and_invalid_profiles_report_clear_errors() {
        let root = temp_root("errors");
        let paths = test_paths(&root);
        fs::create_dir_all(paths.config_dir.join(PROFILES_DIR)).unwrap();
        let base = Config::default();
        let missing = apply_profile(&base, &paths, "ghost").unwrap_err();
        assert!(missing.to_string().contains("profile not found"));
        fs::write(profile_path(&paths, "broken"), "[general\ntheme = ").unwrap();
        let broken = apply_profile(&base, &paths, "broken").unwrap_err();
        assert!(broken.to_string().contains("parse error"));
        assert!(valid_profile_name("work"));
        assert!(!valid_profile_name("../escape"));
        assert!(!valid_profile_name(""));
    }

    #[test]
    fn lists_and_writes_project_selection() {
        let root = temp_root("list");
        let paths = test_paths(&root);
        fs::create_dir_all(paths.config_dir.join(PROFILES_DIR)).unwrap();
        fs::write(profile_path(&paths, "work"), "[general]\n").unwrap();
        fs::write(profile_path(&paths, "home"), "[general]\n").unwrap();
        fs::write(profiles_dir(&paths).join("notes.txt"), "ignore").unwrap();
        assert_eq!(
            list_profiles(&paths),
            vec!["home".to_string(), "work".to_string()]
        );
        let cwd = root.join("work");
        let path = write_project_profile(&cwd, "home").unwrap();
        assert_eq!(read_project_profile(&path).as_deref(), Some("home"));
        assert!(clear_project_profile(&cwd).unwrap());
        assert!(!clear_project_profile(&cwd).unwrap());
    }

    #[test]
    fn safe_mode_env_and_marker_enable_safe_mode() {
        let root = temp_root("safe");
        let paths = test_paths(&root);
        let cwd = root.join("work").join("repo");
        fs::create_dir_all(cwd.join(PROJECT_DIR)).unwrap();
        let loaded = load_detailed_from(&paths, &cwd, &no_env).unwrap();
        assert!(!loaded.config.safe_mode.enabled);
        fs::write(cwd.join(PROJECT_DIR).join(SAFE_MODE_MARKER), "").unwrap();
        let loaded = load_detailed_from(&paths, &cwd, &no_env).unwrap();
        assert!(loaded.config.safe_mode.enabled);
        fs::remove_file(cwd.join(PROJECT_DIR).join(SAFE_MODE_MARKER)).unwrap();
        let enabled = |key: &str| {
            if key == SAFE_MODE_ENV {
                Some("1".to_string())
            } else {
                None
            }
        };
        let loaded = load_detailed_from(&paths, &cwd, &enabled).unwrap();
        assert!(loaded.config.safe_mode.enabled);
        let disabled = |key: &str| {
            if key == SAFE_MODE_ENV {
                Some("off".to_string())
            } else {
                None
            }
        };
        let loaded = load_detailed_from(&paths, &cwd, &disabled).unwrap();
        assert!(!loaded.config.safe_mode.enabled);
    }
}
