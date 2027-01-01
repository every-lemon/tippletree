use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const ENVIRONMENT_DIR: &str = ".tippletree";
pub const ENVIRONMENT_FILE: &str = "environment.toml";
pub const DEFAULT_WORKDIR: &str = "/workspace";
pub const DEFAULT_TIMEOUT_MS: u64 = 120_000;
pub const MIN_TIMEOUT_MS: u64 = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnvironmentSpec {
    pub image: Option<String>,
    pub dockerfile: Option<String>,
    pub compose: Option<String>,
    pub service: Option<String>,
    pub container: Option<String>,
    pub workdir: String,
    pub env: BTreeMap<String, String>,
    pub mounts: Vec<String>,
    pub network: Option<String>,
    pub extra_args: Vec<String>,
    pub timeout_ms: u64,
}

impl Default for EnvironmentSpec {
    fn default() -> Self {
        Self {
            image: None,
            dockerfile: None,
            compose: None,
            service: None,
            container: None,
            workdir: DEFAULT_WORKDIR.to_string(),
            env: BTreeMap::new(),
            mounts: Vec::new(),
            network: None,
            extra_args: Vec::new(),
            timeout_ms: DEFAULT_TIMEOUT_MS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentFile {
    pub path: PathBuf,
    pub root: PathBuf,
    pub spec: EnvironmentSpec,
}

fn trimmed(value: &Option<String>) -> Option<&str> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

impl EnvironmentSpec {
    pub fn kind(&self) -> &'static str {
        if trimmed(&self.container).is_some() {
            "container"
        } else if trimmed(&self.compose).is_some() {
            "compose"
        } else if trimmed(&self.dockerfile).is_some() {
            "dockerfile"
        } else {
            "image"
        }
    }

    pub fn image_name(&self) -> Option<&str> {
        trimmed(&self.image)
    }

    pub fn dockerfile_path(&self) -> Option<&str> {
        trimmed(&self.dockerfile)
    }

    pub fn compose_path(&self) -> Option<&str> {
        trimmed(&self.compose)
    }

    pub fn service_name(&self) -> Option<&str> {
        trimmed(&self.service)
    }

    pub fn existing_container(&self) -> Option<&str> {
        trimmed(&self.container)
    }

    pub fn workdir_path(&self) -> &str {
        let workdir = self.workdir.trim();
        if workdir.is_empty() {
            DEFAULT_WORKDIR
        } else {
            workdir
        }
    }

    pub fn issues(&self) -> Vec<String> {
        let mut issues = Vec::new();
        let sources = [
            trimmed(&self.image).map(|_| "image"),
            trimmed(&self.dockerfile).map(|_| "dockerfile"),
            trimmed(&self.compose).map(|_| "compose"),
            trimmed(&self.container).map(|_| "container"),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
        if sources.is_empty() {
            issues.push("one of image, dockerfile, compose, or container must be set".to_string());
        } else if sources.len() > 1 {
            issues.push(format!(
                "set only one of image, dockerfile, compose, or container (found {})",
                sources.join(", ")
            ));
        }
        if trimmed(&self.service).is_some() && trimmed(&self.compose).is_none() {
            issues.push("service is only valid with compose".to_string());
        }
        if trimmed(&self.compose).is_some() && trimmed(&self.service).is_none() {
            issues.push("compose requires service".to_string());
        }
        if !self.workdir.trim().is_empty() && !self.workdir.trim().starts_with('/') {
            issues.push(format!(
                "workdir must be an absolute path inside the container, got `{}`",
                self.workdir.trim()
            ));
        }
        if self.timeout_ms < MIN_TIMEOUT_MS {
            issues.push(format!(
                "timeout_ms must be at least {MIN_TIMEOUT_MS}, got {}",
                self.timeout_ms
            ));
        }
        for key in self.env.keys() {
            if key.trim().is_empty() {
                issues.push("env keys must not be empty".to_string());
            }
        }
        for mount in &self.mounts {
            if mount.trim().is_empty() {
                issues.push("mounts must not contain empty entries".to_string());
            }
        }
        issues
    }

    pub fn validate(&self) -> Result<(), String> {
        let issues = self.issues();
        if issues.is_empty() {
            Ok(())
        } else {
            Err(issues.join("; "))
        }
    }
}

pub fn parse_environment(content: &str) -> Result<EnvironmentSpec, String> {
    let spec: EnvironmentSpec = toml::from_str(content).map_err(|err| err.to_string())?;
    spec.validate()?;
    Ok(spec)
}

pub fn load_environment_file(path: &Path) -> Result<EnvironmentSpec, String> {
    let content =
        fs::read_to_string(path).map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    parse_environment(&content).map_err(|err| format!("{}: {err}", path.display()))
}

pub fn find_environment_file(cwd: &Path) -> Option<PathBuf> {
    for ancestor in cwd.ancestors() {
        let candidate = ancestor.join(ENVIRONMENT_DIR).join(ENVIRONMENT_FILE);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn discover_environment(cwd: &Path) -> Result<Option<EnvironmentFile>, String> {
    let Some(path) = find_environment_file(cwd) else {
        return Ok(None);
    };
    let spec = load_environment_file(&path)?;
    let root = path
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| cwd.to_path_buf());
    Ok(Some(EnvironmentFile { path, root, spec }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_image_environment_with_defaults() {
        let spec = parse_environment("image = \"rust:1.93\"\n").unwrap();
        assert_eq!(spec.kind(), "image");
        assert_eq!(spec.image_name(), Some("rust:1.93"));
        assert_eq!(spec.workdir_path(), "/workspace");
        assert_eq!(spec.timeout_ms, DEFAULT_TIMEOUT_MS);
    }

    #[test]
    fn parses_compose_environment_with_env_and_mounts() {
        let spec = parse_environment(
            "compose = \"docker-compose.yml\"\nservice = \"app\"\nworkdir = \"/src\"\nmounts = [\"/tmp:/tmp\"]\ntimeout_ms = 5000\n\n[env]\nRUST_BACKTRACE = \"1\"\n",
        )
        .unwrap();
        assert_eq!(spec.kind(), "compose");
        assert_eq!(spec.compose_path(), Some("docker-compose.yml"));
        assert_eq!(spec.service_name(), Some("app"));
        assert_eq!(
            spec.env.get("RUST_BACKTRACE").map(String::as_str),
            Some("1")
        );
        assert_eq!(spec.mounts, vec!["/tmp:/tmp".to_string()]);
        assert_eq!(spec.timeout_ms, 5000);
    }

    #[test]
    fn rejects_unknown_keys_and_typos() {
        let err = parse_environment("imagee = \"rust\"\n").unwrap_err();
        assert!(err.contains("unknown field"), "{err}");
    }

    #[test]
    fn rejects_missing_or_conflicting_sources() {
        let missing = parse_environment("workdir = \"/src\"\n").unwrap_err();
        assert!(missing.contains("one of image"), "{missing}");
        let conflicting = parse_environment("image = \"rust\"\ncompose = \"x.yml\"\n").unwrap_err();
        assert!(conflicting.contains("set only one of"), "{conflicting}");
    }

    #[test]
    fn rejects_compose_without_service_and_relative_workdir() {
        let no_service = parse_environment("compose = \"docker-compose.yml\"\n").unwrap_err();
        assert!(
            no_service.contains("compose requires service"),
            "{no_service}"
        );
        let relative = parse_environment("image = \"rust\"\nworkdir = \"src\"\n").unwrap_err();
        assert!(
            relative.contains("workdir must be an absolute path"),
            "{relative}"
        );
        let timeout = parse_environment("image = \"rust\"\ntimeout_ms = 10\n").unwrap_err();
        assert!(
            timeout.contains("timeout_ms must be at least 100"),
            "{timeout}"
        );
    }

    #[test]
    fn discovers_nearest_environment_from_subdirectory() {
        let root = std::env::temp_dir().join(format!(
            "tipple-environment-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let nested = root.join("crates").join("app");
        fs::create_dir_all(root.join(ENVIRONMENT_DIR)).unwrap();
        fs::create_dir_all(&nested).unwrap();
        fs::write(
            root.join(ENVIRONMENT_DIR).join(ENVIRONMENT_FILE),
            "image = \"alpine:3.20\"\n",
        )
        .unwrap();
        let found = discover_environment(&nested).unwrap().unwrap();
        assert_eq!(found.root, root.clone());
        assert_eq!(found.spec.image_name(), Some("alpine:3.20"));
        let _ = fs::remove_dir_all(&root);
    }
}
