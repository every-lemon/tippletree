use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::Paths;

pub const SECRETS_FILE: &str = "secrets.toml";
pub const KEYCHAIN_ENV: &str = "TIPPLETREE_KEYCHAIN";
pub const SECRETS_FILE_ENV: &str = "TIPPLETREE_SECRETS_FILE";
pub const KEYCHAIN_PROGRAM_ENV: &str = "TIPPLETREE_KEYCHAIN_PROGRAM";
const SERVICE: &str = "tippletree";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretBackendKind {
    Keychain,
    File,
}

impl SecretBackendKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Keychain => "keychain",
            Self::File => "file",
        }
    }
}

#[derive(Debug)]
pub enum SecretError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Command {
        program: String,
        message: String,
    },
    Parse {
        path: PathBuf,
        message: String,
    },
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "secret store io error at {}: {source}", path.display())
            }
            Self::Command { program, message } => {
                write!(f, "keychain command `{program}` failed: {message}")
            }
            Self::Parse { path, message } => {
                write!(f, "secret store parse error at {}: {message}", path.display())
            }
        }
    }
}

impl std::error::Error for SecretError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

pub trait SecretStore {
    fn kind(&self) -> SecretBackendKind;
    fn describe(&self) -> String;
    fn get(&self, account: &str) -> Result<Option<String>, SecretError>;
    fn set(&self, account: &str, value: &str) -> Result<(), SecretError>;
    fn remove(&self, account: &str) -> Result<bool, SecretError>;
}

pub fn secret_account(provider: &str) -> String {
    provider.trim().to_ascii_lowercase()
}

pub fn secrets_path(paths: &Paths) -> PathBuf {
    if let Ok(value) = std::env::var(SECRETS_FILE_ENV) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    paths.config_dir.join(SECRETS_FILE)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SecretsFile {
    #[serde(default)]
    secrets: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct FileStore {
    path: PathBuf,
}

impl FileStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn from_paths(paths: &Paths) -> Self {
        Self::new(secrets_path(paths))
    }

    fn load(&self) -> Result<SecretsFile, SecretError> {
        match fs::read_to_string(&self.path) {
            Ok(contents) => toml::from_str(&contents).map_err(|err| SecretError::Parse {
                path: self.path.clone(),
                message: err.to_string(),
            }),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(SecretsFile::default()),
            Err(source) => Err(SecretError::Io {
                path: self.path.clone(),
                source,
            }),
        }
    }

    fn save(&self, file: &SecretsFile) -> Result<(), SecretError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|source| SecretError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
            restrict_permissions(parent, 0o700);
        }
        let contents = toml::to_string_pretty(file).map_err(|err| SecretError::Parse {
            path: self.path.clone(),
            message: err.to_string(),
        })?;
        write_private(&self.path, contents.as_bytes())
    }
}

impl SecretStore for FileStore {
    fn kind(&self) -> SecretBackendKind {
        SecretBackendKind::File
    }

    fn describe(&self) -> String {
        format!("secure file {}", self.path.display())
    }

    fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        let file = self.load()?;
        Ok(file.secrets.get(account).cloned())
    }

    fn set(&self, account: &str, value: &str) -> Result<(), SecretError> {
        let mut file = self.load()?;
        file.secrets.insert(account.to_string(), value.to_string());
        self.save(&file)
    }

    fn remove(&self, account: &str) -> Result<bool, SecretError> {
        let mut file = self.load()?;
        let removed = file.secrets.remove(account).is_some();
        if removed {
            self.save(&file)?;
        }
        Ok(removed)
    }
}

#[cfg(unix)]
fn restrict_permissions(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
}

#[cfg(not(unix))]
fn restrict_permissions(_path: &Path, _mode: u32) {}

#[cfg(unix)]
fn write_private(path: &Path, contents: &[u8]) -> Result<(), SecretError> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|source| SecretError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    file.write_all(contents).map_err(|source| SecretError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    restrict_permissions(path, 0o600);
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, contents: &[u8]) -> Result<(), SecretError> {
    fs::write(path, contents).map_err(|source| SecretError::Io {
        path: path.to_path_buf(),
        source,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeychainProgram {
    SecretTool,
    Security,
}

#[derive(Debug, Clone)]
pub struct KeychainStore {
    program: KeychainProgram,
    binary: PathBuf,
}

impl KeychainStore {
    pub fn detect() -> Option<Self> {
        if let Ok(value) = std::env::var(KEYCHAIN_PROGRAM_ENV) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                let binary = find_in_path(trimmed)?;
                let program = if trimmed.ends_with("security") {
                    KeychainProgram::Security
                } else {
                    KeychainProgram::SecretTool
                };
                return Some(Self { program, binary });
            }
        }
        if let Some(binary) = find_in_path("secret-tool") {
            return Some(Self {
                program: KeychainProgram::SecretTool,
                binary,
            });
        }
        if cfg!(target_os = "macos") {
            if let Some(binary) = find_in_path("security") {
                return Some(Self {
                    program: KeychainProgram::Security,
                    binary,
                });
            }
        }
        None
    }

    pub fn available() -> bool {
        Self::detect().is_some()
    }

    fn run(&self, args: &[&str], input: Option<&str>) -> Result<std::process::Output, SecretError> {
        let mut command = Command::new(&self.binary);
        command
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|err| SecretError::Command {
            program: self.binary.display().to_string(),
            message: err.to_string(),
        })?;
        if let Some(value) = input {
            if let Some(mut stdin) = child.stdin.take() {
                stdin
                    .write_all(value.as_bytes())
                    .map_err(|err| SecretError::Command {
                        program: self.binary.display().to_string(),
                        message: err.to_string(),
                    })?;
            }
        }
        child.wait_with_output().map_err(|err| SecretError::Command {
            program: self.binary.display().to_string(),
            message: err.to_string(),
        })
    }
}

impl SecretStore for KeychainStore {
    fn kind(&self) -> SecretBackendKind {
        SecretBackendKind::Keychain
    }

    fn describe(&self) -> String {
        match self.program {
            KeychainProgram::SecretTool => "system keychain (libsecret)".to_string(),
            KeychainProgram::Security => "system keychain (macOS Keychain)".to_string(),
        }
    }

    fn get(&self, account: &str) -> Result<Option<String>, SecretError> {
        match self.program {
            KeychainProgram::SecretTool => {
                let output = self.run(
                    &["lookup", "service", SERVICE, "account", account],
                    None,
                )?;
                if !output.status.success() {
                    return Ok(None);
                }
                let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
                Ok(if value.is_empty() { None } else { Some(value) })
            }
            KeychainProgram::Security => {
                let output = self.run(
                    &[
                        "find-generic-password",
                        "-a",
                        account,
                        "-s",
                        SERVICE,
                        "-w",
                    ],
                    None,
                )?;
                if !output.status.success() {
                    return Ok(None);
                }
                let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
                Ok(if value.is_empty() { None } else { Some(value) })
            }
        }
    }

    fn set(&self, account: &str, value: &str) -> Result<(), SecretError> {
        let output = match self.program {
            KeychainProgram::SecretTool => {
                let label = format!("TippleTree API key ({account})");
                self.run(
                    &[
                        "store",
                        "--label",
                        &label,
                        "service",
                        SERVICE,
                        "account",
                        account,
                    ],
                    Some(value),
                )?
            }
            KeychainProgram::Security => self.run(
                &[
                    "add-generic-password",
                    "-a",
                    account,
                    "-s",
                    SERVICE,
                    "-w",
                    value,
                    "-U",
                ],
                None,
            )?,
        };
        if output.status.success() {
            Ok(())
        } else {
            Err(SecretError::Command {
                program: self.binary.display().to_string(),
                message: String::from_utf8_lossy(&output.stderr).trim().to_string(),
            })
        }
    }

    fn remove(&self, account: &str) -> Result<bool, SecretError> {
        let output = match self.program {
            KeychainProgram::SecretTool => {
                self.run(&["clear", "service", SERVICE, "account", account], None)?
            }
            KeychainProgram::Security => self.run(
                &[
                    "delete-generic-password",
                    "-a",
                    account,
                    "-s",
                    SERVICE,
                ],
                None,
            )?,
        };
        Ok(output.status.success())
    }
}

fn find_in_path(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

fn keychain_disabled() -> bool {
    match std::env::var(KEYCHAIN_ENV) {
        Ok(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "off" | "file" | "0" | "false" | "no" | "disabled" | "never"
        ),
        Err(_) => false,
    }
}

pub fn default_store_for(paths: &Paths) -> Box<dyn SecretStore> {
    if !keychain_disabled() {
        if let Some(store) = KeychainStore::detect() {
            return Box::new(store);
        }
    }
    Box::new(FileStore::from_paths(paths))
}

pub fn default_store() -> Box<dyn SecretStore> {
    default_store_for(&crate::paths())
}

pub fn lookup_api_key_in(
    store: &dyn SecretStore,
    provider: &str,
) -> Result<Option<String>, SecretError> {
    let account = secret_account(provider);
    if account.is_empty() {
        return Ok(None);
    }
    Ok(store
        .get(&account)?
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty()))
}

pub fn lookup_api_key(provider: &str) -> Option<String> {
    let store = default_store();
    lookup_api_key_in(store.as_ref(), provider).ok().flatten()
}

pub fn store_api_key(provider: &str, key: &str) -> Result<SecretBackendKind, SecretError> {
    let account = secret_account(provider);
    if account.is_empty() {
        return Err(SecretError::Command {
            program: "tippletree".to_string(),
            message: "provider name must not be empty".to_string(),
        });
    }
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return Err(SecretError::Command {
            program: "tippletree".to_string(),
            message: "API key must not be empty".to_string(),
        });
    }
    let store = default_store();
    store.set(&account, trimmed)?;
    Ok(store.kind())
}

pub fn delete_api_key(provider: &str) -> Result<bool, SecretError> {
    let store = default_store();
    store.remove(&secret_account(provider))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_path(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-secrets-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir.join("secrets.toml")
    }

    #[test]
    fn file_store_round_trips_keys() {
        let path = temp_path("roundtrip");
        let store = FileStore::new(path.clone());
        assert_eq!(store.get("anthropic").unwrap(), None);
        store.set("anthropic", "sk-ant").unwrap();
        store.set("openai", "sk-openai").unwrap();
        assert_eq!(store.get("anthropic").unwrap().as_deref(), Some("sk-ant"));
        let reloaded = FileStore::new(path.clone());
        assert_eq!(reloaded.get("openai").unwrap().as_deref(), Some("sk-openai"));
        assert!(reloaded.remove("anthropic").unwrap());
        assert!(!reloaded.remove("anthropic").unwrap());
        assert_eq!(reloaded.get("anthropic").unwrap(), None);
        assert_eq!(reloaded.kind(), SecretBackendKind::File);
        let _ = fs::remove_dir_all(path.parent().unwrap_or(Path::new("/")));
    }

    #[cfg(unix)]
    #[test]
    fn file_store_restricts_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let path = temp_path("perms");
        let store = FileStore::new(path.clone());
        store.set("anthropic", "sk-ant").unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        let _ = fs::remove_dir_all(path.parent().unwrap_or(Path::new("/")));
    }

    #[test]
    fn lookup_trims_and_ignores_empty_keys() {
        let path = temp_path("lookup");
        let store = FileStore::new(path.clone());
        store.set("anthropic", "  sk-ant  ").unwrap();
        store.set("empty", "   ").unwrap();
        assert_eq!(
            lookup_api_key_in(&store, "Anthropic").unwrap().as_deref(),
            Some("sk-ant")
        );
        assert_eq!(lookup_api_key_in(&store, "empty").unwrap(), None);
        assert_eq!(lookup_api_key_in(&store, "").unwrap(), None);
        let _ = fs::remove_dir_all(path.parent().unwrap_or(Path::new("/")));
    }
}
