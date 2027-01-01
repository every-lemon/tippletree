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
                write!(
                    f,
                    "secret store parse error at {}: {message}",
                    path.display()
                )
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
        let mut child =
            spawn_with_busy_retry(&mut command).map_err(|err| SecretError::Command {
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
        child
            .wait_with_output()
            .map_err(|err| SecretError::Command {
                program: self.binary.display().to_string(),
                message: err.to_string(),
            })
    }
}

const BUSY_SPAWN_ATTEMPTS: u32 = 20;

fn spawn_with_busy_retry(command: &mut Command) -> std::io::Result<std::process::Child> {
    let mut attempt = 0;
    loop {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(err) if is_executable_busy(&err) && attempt < BUSY_SPAWN_ATTEMPTS => {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(5 * u64::from(attempt)));
            }
            Err(err) => return Err(err),
        }
    }
}

fn is_executable_busy(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(26) || err.kind() == std::io::ErrorKind::ExecutableFileBusy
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
                let output = self.run(&["lookup", "service", SERVICE, "account", account], None)?;
                if !output.status.success() {
                    return Ok(None);
                }
                let value = String::from_utf8_lossy(&output.stdout).trim().to_string();
                Ok(if value.is_empty() { None } else { Some(value) })
            }
            KeychainProgram::Security => {
                let output = self.run(
                    &["find-generic-password", "-a", account, "-s", SERVICE, "-w"],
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
                        "store", "--label", &label, "service", SERVICE, "account", account,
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
                &["delete-generic-password", "-a", account, "-s", SERVICE],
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
        assert_eq!(
            reloaded.get("openai").unwrap().as_deref(),
            Some("sk-openai")
        );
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

    #[test]
    fn secret_account_normalizes_provider_names() {
        assert_eq!(secret_account(" Anthropic "), "anthropic");
        assert_eq!(secret_account("OpenAI"), "openai");
        assert_eq!(secret_account(""), "");
        assert_eq!(secret_account("   "), "");
    }

    #[test]
    fn secrets_path_uses_config_dir_without_override() {
        let paths = Paths::resolve(Path::new("/usr/bin/tipple"), &|_: &str| -> Option<String> {
            None
        });
        if std::env::var(SECRETS_FILE_ENV).is_err() {
            assert_eq!(secrets_path(&paths), paths.config_dir.join(SECRETS_FILE));
        }
        assert!(paths.config_dir.ends_with("tippletree") || paths.portable);
    }

    #[test]
    fn file_store_reports_parse_and_io_errors() {
        let path = temp_path("errors");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "not = valid = toml").unwrap();
        let store = FileStore::new(path.clone());
        let error = store.get("anthropic").unwrap_err();
        let message = error.to_string();
        assert!(message.contains("secret store parse error"), "{message}");
        assert!(message.contains("secrets.toml"), "{message}");
        assert!(store.set("anthropic", "sk-ant").is_err());

        let root = temp_path("blocked");
        let root_dir = root.parent().unwrap().to_path_buf();
        fs::create_dir_all(&root_dir).unwrap();
        let blocker = root_dir.join("blocker");
        fs::write(&blocker, "file").unwrap();
        let blocked = FileStore::new(blocker.join("secrets.toml"));
        let error = blocked.set("anthropic", "sk-ant").unwrap_err();
        let message = error.to_string();
        assert!(message.contains("secret store io error"), "{message}");
        let _ = fs::remove_dir_all(&root_dir);
    }

    #[test]
    fn file_store_describes_its_backend_and_path() {
        let path = temp_path("describe");
        let store = FileStore::new(path.clone());
        let description = store.describe();
        assert!(description.starts_with("secure file "), "{description}");
        assert!(description.contains("secrets.toml"));
        assert_eq!(SecretBackendKind::File.label(), "file");
        assert_eq!(SecretBackendKind::Keychain.label(), "keychain");
    }

    #[cfg(unix)]
    fn fake_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn secret_tool_keychain_round_trips_through_the_program() {
        let root = temp_path("secrettool").parent().unwrap().to_path_buf();
        let backing = root.join("value.txt");
        let script = fake_script(
            &root,
            "secret-tool",
            &format!(
                "case \"$1\" in\n  lookup) cat \"{backing}\" 2>/dev/null || exit 1 ;;\n  store) cat > \"{backing}\" ;;\n  clear) test -f \"{backing}\" && rm -f \"{backing}\" ;;\n  *) exit 9 ;;\nesac",
                backing = backing.display()
            ),
        );
        let store = KeychainStore {
            program: KeychainProgram::SecretTool,
            binary: script,
        };
        assert_eq!(store.kind(), SecretBackendKind::Keychain);
        assert!(store.describe().contains("libsecret"));
        assert_eq!(store.get("anthropic").unwrap(), None);
        store.set("anthropic", "sk-ant").unwrap();
        assert_eq!(fs::read_to_string(&backing).unwrap(), "sk-ant");
        assert_eq!(store.get("anthropic").unwrap().as_deref(), Some("sk-ant"));
        assert!(store.remove("anthropic").unwrap());
        assert_eq!(store.get("anthropic").unwrap(), None);
        assert!(!store.remove("anthropic").unwrap());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn security_keychain_round_trips_and_reports_failures() {
        let root = temp_path("security").parent().unwrap().to_path_buf();
        let backing = root.join("value.txt");
        let script = fake_script(
            &root,
            "security",
            &format!(
                "case \"$1\" in\n  find-generic-password) cat \"{backing}\" 2>/dev/null || exit 1 ;;\n  add-generic-password) printf '%s' \"$7\" > \"{backing}\" ;;\n  delete-generic-password) rm -f \"{backing}\" ;;\n  *) exit 9 ;;\nesac",
                backing = backing.display()
            ),
        );
        let store = KeychainStore {
            program: KeychainProgram::Security,
            binary: script,
        };
        assert!(store.describe().contains("macOS Keychain"));
        assert_eq!(store.get("openai").unwrap(), None);
        store.set("openai", "sk-openai").unwrap();
        assert_eq!(store.get("openai").unwrap().as_deref(), Some("sk-openai"));
        assert!(store.remove("openai").unwrap());
        assert_eq!(store.get("openai").unwrap(), None);

        let failing = fake_script(
            &root,
            "failing-secret-tool",
            "cat >/dev/null; echo \"access denied\" >&2; exit 1",
        );
        let store = KeychainStore {
            program: KeychainProgram::SecretTool,
            binary: failing,
        };
        let error = store.set("anthropic", "sk-ant").unwrap_err();
        let message = error.to_string();
        assert!(message.contains("keychain command"), "{message}");
        assert!(message.contains("access denied"), "{message}");
        assert_eq!(store.get("anthropic").unwrap(), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn store_api_key_rejects_empty_provider_and_key() {
        let error = store_api_key("   ", "sk-ant").unwrap_err();
        assert!(error
            .to_string()
            .contains("provider name must not be empty"));
        let error = store_api_key("anthropic", "   ").unwrap_err();
        assert!(error.to_string().contains("API key must not be empty"));
    }

    #[test]
    fn busy_executable_errors_are_retried() {
        assert!(is_executable_busy(&std::io::Error::from_raw_os_error(26)));
        assert!(is_executable_busy(&std::io::Error::new(
            std::io::ErrorKind::ExecutableFileBusy,
            "text file busy"
        )));
        assert!(!is_executable_busy(&std::io::Error::from_raw_os_error(2)));
        assert!(!is_executable_busy(&std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "denied"
        )));
    }

    #[test]
    fn spawn_retry_surfaces_a_missing_binary_immediately() {
        let mut command = Command::new("/nonexistent/tipple-missing-keychain-helper");
        let err = spawn_with_busy_retry(&mut command).expect_err("missing binary");
        assert!(!is_executable_busy(&err));
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    }
}
