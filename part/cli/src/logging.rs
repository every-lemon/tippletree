use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use tipple_config::Config;

pub const DEFAULT_MAX_BYTES: u64 = 5 * 1024 * 1024;
pub const DEFAULT_BACKUPS: usize = 3;
const CRASH_LOG_TAIL_BYTES: usize = 8 * 1024;
pub const MAX_CRASH_REPORTS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Off = 0,
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
}

impl LogLevel {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" => Some(Self::Off),
            "error" => Some(Self::Error),
            "warn" | "warning" => Some(Self::Warn),
            "info" => Some(Self::Info),
            "debug" | "trace" => Some(Self::Debug),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
        }
    }
}

pub struct Logger {
    path: PathBuf,
    level: LogLevel,
    max_bytes: u64,
    backups: usize,
    secrets: Vec<String>,
}

impl Logger {
    pub fn new(path: PathBuf, level: LogLevel, max_bytes: u64, backups: usize) -> Self {
        Self {
            path,
            level,
            max_bytes,
            backups,
            secrets: crash_secrets(&Config::default()),
        }
    }

    pub fn with_secrets(mut self, secrets: Vec<String>) -> Self {
        self.secrets = secrets;
        self
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn log(&self, level: LogLevel, target: &str, message: &str) {
        if self.level == LogLevel::Off || level == LogLevel::Off || level > self.level {
            return;
        }
        let timestamp = format_timestamp(SystemTime::now());
        let line = format!(
            "{timestamp} {:<5} {}: {}\n",
            level.label(),
            scrub_secrets(target, &self.secrets),
            scrub_secrets(message, &self.secrets)
        );
        if let Some(parent) = self.path.parent() {
            if fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        if let Ok(metadata) = fs::metadata(&self.path) {
            if metadata.len() + line.len() as u64 > self.max_bytes {
                rotate(&self.path, self.backups);
            }
        }
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

fn rotate(path: &Path, backups: usize) {
    if backups == 0 {
        let _ = fs::remove_file(path);
        return;
    }
    let backup_path = |index: usize| -> PathBuf {
        let mut name = path.as_os_str().to_os_string();
        name.push(format!(".{index}"));
        PathBuf::from(name)
    };
    let oldest = backup_path(backups);
    let _ = fs::remove_file(&oldest);
    for index in (1..backups).rev() {
        let from = backup_path(index);
        let to = backup_path(index + 1);
        if from.exists() {
            let _ = fs::rename(&from, &to);
        }
    }
    if path.exists() {
        let _ = fs::rename(path, backup_path(1));
    }
}

fn format_timestamp(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let secs = duration.as_secs() as i64;
    let millis = duration.subsec_millis();
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

fn env_secret_names() -> Vec<String> {
    let mut names: Vec<String> = tipple_provider::known_providers()
        .iter()
        .map(|provider| tipple_config::env_var_for_provider(provider))
        .collect();
    for extra in [
        "GITHUB_TOKEN",
        "GH_TOKEN",
        "TIPPLE_TREE_API_KEY",
        "TIPPLETREE_API_KEY",
    ] {
        if !names.iter().any(|name| name == extra) {
            names.push(extra.to_string());
        }
    }
    names
}

pub fn known_secrets(config: &Config) -> Vec<String> {
    let mut secrets: Vec<String> = Vec::new();
    for name in env_secret_names() {
        if let Ok(value) = std::env::var(&name) {
            push_secret(&mut secrets, &value);
        }
    }
    for entry in config.providers.values() {
        if let Some(key) = &entry.api_key {
            push_secret(&mut secrets, key);
        }
    }
    secrets
}

fn push_secret(secrets: &mut Vec<String>, value: &str) {
    let trimmed = value.trim();
    if trimmed.len() >= 4 && !secrets.iter().any(|existing| existing == trimmed) {
        secrets.push(trimmed.to_string());
    }
}

fn is_sensitive_env_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "CREDENTIAL",
        "AUTH",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
}

pub fn crash_secrets(config: &Config) -> Vec<String> {
    let mut secrets = known_secrets(config);
    for (name, value) in std::env::vars() {
        if is_sensitive_env_name(&name) && value.trim().len() >= 8 {
            push_secret(&mut secrets, &value);
        }
    }
    secrets
}

pub fn scrub_secrets(text: &str, secrets: &[String]) -> String {
    let mut out = text.to_string();
    for secret in secrets {
        if secret.len() >= 4 && out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[REDACTED]");
        }
    }
    scrub_bearer_tokens(&out)
}

fn scrub_bearer_tokens(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(index) = rest.find("Bearer ") {
        let (before, after) = rest.split_at(index + "Bearer ".len());
        out.push_str(before);
        let token_end = after
            .find(|ch: char| ch.is_whitespace() || ch == '"' || ch == '\'' || ch == ',')
            .unwrap_or(after.len());
        if token_end > 0 {
            out.push_str("[REDACTED]");
        }
        rest = &after[token_end..];
    }
    out.push_str(rest);
    out
}

static GLOBAL_LOGGER: OnceLock<Mutex<Option<Logger>>> = OnceLock::new();

fn global_slot() -> &'static Mutex<Option<Logger>> {
    GLOBAL_LOGGER.get_or_init(|| Mutex::new(None))
}

pub fn logs_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("logs")
}

pub fn default_log_file(state_dir: &Path) -> PathBuf {
    logs_dir(state_dir).join("tippletree.log")
}

pub fn resolve_log_file(config: &Config, state_dir: &Path) -> PathBuf {
    match config
        .general
        .log_file
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(value) => {
            let path = PathBuf::from(value);
            if path.is_absolute() {
                path
            } else {
                std::env::current_dir()
                    .unwrap_or_else(|_| PathBuf::from("."))
                    .join(path)
            }
        }
        None => default_log_file(state_dir),
    }
}

pub fn resolve_level(flag: Option<&str>, config: &Config) -> LogLevel {
    let raw = flag
        .map(str::to_string)
        .or_else(|| config.general.log_level.clone())
        .unwrap_or_else(|| "off".to_string());
    LogLevel::parse(&raw).unwrap_or(LogLevel::Off)
}

pub fn init(level: LogLevel, path: PathBuf, config: &Config) -> Option<PathBuf> {
    if level == LogLevel::Off {
        if let Ok(mut slot) = global_slot().lock() {
            *slot = None;
        }
        return None;
    }
    let logger = Logger {
        path: path.clone(),
        level,
        max_bytes: DEFAULT_MAX_BYTES,
        backups: DEFAULT_BACKUPS,
        secrets: crash_secrets(config),
    };
    if let Ok(mut slot) = global_slot().lock() {
        *slot = Some(logger);
    }
    Some(path)
}

pub fn init_from_config(flag: Option<&str>, config: &Config, state_dir: &Path) -> Option<PathBuf> {
    let level = resolve_level(flag, config);
    let path = resolve_log_file(config, state_dir);
    init(level, path, config)
}

pub fn log(level: LogLevel, target: &str, message: &str) {
    if let Ok(slot) = global_slot().lock() {
        if let Some(logger) = slot.as_ref() {
            logger.log(level, target, message);
        }
    }
}

pub fn error(target: &str, message: impl AsRef<str>) {
    log(LogLevel::Error, target, message.as_ref());
}

pub fn warn(target: &str, message: impl AsRef<str>) {
    log(LogLevel::Warn, target, message.as_ref());
}

pub fn info(target: &str, message: impl AsRef<str>) {
    log(LogLevel::Info, target, message.as_ref());
}

pub fn debug(target: &str, message: impl AsRef<str>) {
    log(LogLevel::Debug, target, message.as_ref());
}

pub fn platform_label() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

static ENV_ASSIGNMENT: OnceLock<Option<Regex>> = OnceLock::new();
static SECRET_TOKEN: OnceLock<Option<Regex>> = OnceLock::new();
static PATH_TOKEN: OnceLock<Option<Regex>> = OnceLock::new();

fn env_assignment_pattern() -> Option<&'static Regex> {
    ENV_ASSIGNMENT
        .get_or_init(|| Regex::new(r"\b([A-Z][A-Z0-9_]{2,})=([^\s]+)").ok())
        .as_ref()
}

fn secret_token_pattern() -> Option<&'static Regex> {
    SECRET_TOKEN
        .get_or_init(|| {
            Regex::new(
                r"\b(?:gh[pousr]_[A-Za-z0-9]{8,}|github_pat_[A-Za-z0-9_]{16,}|sk-[A-Za-z0-9_-]{8,}|AKIA[0-9A-Z]{12,}|xox[abprs]-[A-Za-z0-9-]{8,}|AIza[0-9A-Za-z_-]{16,})",
            )
            .ok()
        })
        .as_ref()
}

fn path_token_pattern() -> Option<&'static Regex> {
    PATH_TOKEN
        .get_or_init(|| Regex::new(r#"(?:^|[\s(\["'=])((?:/|~/)[^\s"'`),;\]]+)"#).ok())
        .as_ref()
}

pub fn redact_crash_text(text: &str, workspace: Option<&Path>, secrets: &[String]) -> String {
    let scrubbed = scrub_secrets(text, secrets);
    let assignments = match env_assignment_pattern() {
        Some(pattern) => pattern.replace_all(&scrubbed, "$1=[REDACTED]").into_owned(),
        None => scrubbed,
    };
    let tokens = match secret_token_pattern() {
        Some(pattern) => pattern.replace_all(&assignments, "[REDACTED]").into_owned(),
        None => assignments,
    };
    scrub_outside_paths(&tokens, workspace)
}

fn scrub_outside_paths(text: &str, workspace: Option<&Path>) -> String {
    let Some(pattern) = path_token_pattern() else {
        return text.to_string();
    };
    let workspace = workspace
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok());
    pattern
        .replace_all(text, |caps: &regex::Captures| {
            let whole = caps.get(0).map(|item| item.as_str()).unwrap_or_default();
            let path = caps.get(1).map(|item| item.as_str()).unwrap_or_default();
            let inside = workspace
                .as_deref()
                .map(|root| Path::new(path).starts_with(root))
                .unwrap_or(false);
            if inside || path.is_empty() {
                whole.to_string()
            } else {
                format!("{}[path]", &whole[..whole.len() - path.len()])
            }
        })
        .into_owned()
}

pub fn write_crash_report(
    state_dir: &Path,
    log_path: Option<&Path>,
    message: &str,
    location: Option<&str>,
    backtrace: Option<&str>,
) -> Option<PathBuf> {
    let dir = logs_dir(state_dir);
    fs::create_dir_all(&dir).ok()?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let mut path = dir.join(format!("crash-{stamp}.log"));
    if path.exists() {
        path = dir.join(format!("crash-{stamp}-{}.log", std::process::id()));
    }
    let mut report = String::new();
    report.push_str("TippleTree crash report\n");
    report.push_str(&format!("version: {}\n", tipple_core::version_string()));
    report.push_str(&format!("platform: {}\n", platform_label()));
    report.push_str(&format!("time: {}\n", format_timestamp(SystemTime::now())));
    report.push_str(&format!("location: {}\n", location.unwrap_or("unknown")));
    report.push_str(&format!("message: {}\n", message));
    if let Some(backtrace) = backtrace.filter(|text| !text.trim().is_empty()) {
        report.push_str("\nbacktrace:\n");
        report.push_str(backtrace.trim_end());
        report.push('\n');
    }
    let log_file = log_path
        .map(Path::to_path_buf)
        .unwrap_or_else(|| default_log_file(state_dir));
    let tail = read_log_tail(&log_file, CRASH_LOG_TAIL_BYTES);
    report.push_str("\nrecent log tail:\n");
    if tail.trim().is_empty() {
        report.push_str("(no log output)\n");
    } else {
        report.push_str(tail.trim_end());
        report.push('\n');
    }
    let config = tipple_config::load().unwrap_or_default();
    let secrets = crash_secrets(&config);
    let workspace = std::env::current_dir().ok();
    let redacted = redact_crash_text(&report, workspace.as_deref(), &secrets);
    fs::write(&path, redacted).ok()?;
    prune_crash_reports(&dir, MAX_CRASH_REPORTS);
    Some(path)
}

fn read_log_tail(path: &Path, max_bytes: usize) -> String {
    let Ok(mut file) = fs::File::open(path) else {
        return String::new();
    };
    let len = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let start = len.saturating_sub(max_bytes as u64);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return String::new();
    }
    let mut buffer = Vec::new();
    if file.read_to_end(&mut buffer).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&buffer).into_owned()
}

fn prune_crash_reports(dir: &Path, keep: usize) {
    let mut reports = crash_files_in(dir);
    if reports.len() <= keep {
        return;
    }
    for path in reports.split_off(keep) {
        let _ = fs::remove_file(path);
    }
}

pub fn crash_files(state_dir: &Path) -> Vec<PathBuf> {
    crash_files_in(&logs_dir(state_dir))
}

fn crash_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut crashes: Vec<PathBuf> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| {
                    path.is_file()
                        && path
                            .file_name()
                            .and_then(|name| name.to_str())
                            .map(|name| name.starts_with("crash-") && name.ends_with(".log"))
                            .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    crashes.sort();
    crashes.reverse();
    crashes
}

pub fn last_crash_file(state_dir: &Path) -> Option<PathBuf> {
    crash_files(state_dir).into_iter().next()
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic payload".to_string()
    }
}

pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let reported =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| report_panic(info)))
                .unwrap_or(false);
        if !reported {
            previous(info);
        }
    }));
}

fn report_panic(info: &std::panic::PanicHookInfo<'_>) -> bool {
    let state_dir = tipple_config::paths().state_dir;
    let config = tipple_config::load().unwrap_or_default();
    let log_path = resolve_log_file(&config, &state_dir);
    let message = panic_message(info.payload());
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()));
    let Some(path) = write_crash_report(
        &state_dir,
        Some(log_path.as_path()),
        &message,
        location.as_deref(),
        Some(backtrace.as_str()),
    ) else {
        return false;
    };
    let secrets = crash_secrets(&config);
    let workspace = std::env::current_dir().ok();
    let safe_message = redact_crash_text(&message, workspace.as_deref(), &secrets);
    let safe_location = redact_crash_text(
        location.as_deref().unwrap_or("unknown"),
        workspace.as_deref(),
        &secrets,
    );
    let thread = std::thread::current();
    let name = thread.name().unwrap_or("unnamed").to_string();
    let mut stderr = std::io::stderr().lock();
    let _ = writeln!(
        stderr,
        "tipple: panic in thread '{name}' at {safe_location}: {safe_message}\ntipple: crash report written to {}",
        path.display()
    );
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-logging-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn scrubs_known_secrets_and_bearer_tokens() {
        let secrets = vec![
            "sk-super-secret-value".to_string(),
            "ghp_abcdef123456".to_string(),
        ];
        let line = "request headers Authorization: Bearer tok12345 key=sk-super-secret-value other=ghp_abcdef123456";
        let cleaned = scrub_secrets(line, &secrets);
        assert!(!cleaned.contains("sk-super-secret-value"));
        assert!(!cleaned.contains("ghp_abcdef123456"));
        assert!(!cleaned.contains("tok12345"));
        assert!(cleaned.contains("[REDACTED]"));
        assert!(cleaned.contains("Authorization: Bearer [REDACTED]"));
    }

    #[test]
    fn log_lines_are_structured_scrubbed_and_level_filtered() {
        let dir = temp_dir("structured");
        let path = dir.join("logs").join("tippletree.log");
        let logger = Logger::new(path.clone(), LogLevel::Info, DEFAULT_MAX_BYTES, 3)
            .with_secrets(vec!["topsecretvalue".to_string()]);
        logger.log(LogLevel::Debug, "tipple", "debug should be filtered");
        logger.log(LogLevel::Info, "cli", "using key topsecretvalue");
        logger.log(
            LogLevel::Error,
            "core",
            "failed Authorization: Bearer abcdef",
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("debug should be filtered"));
        assert!(text.contains("INFO"));
        assert!(text.contains("ERROR"));
        assert!(text.contains("cli:"));
        assert!(!text.contains("topsecretvalue"));
        assert!(!text.contains("abcdef"));
        let first = text.lines().next().unwrap();
        assert!(first.starts_with("20"));
        assert!(first.contains('T'));
        assert!(first.ends_with("[REDACTED]"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotation_keeps_bounded_backups() {
        let dir = temp_dir("rotate");
        let path = dir.join("logs").join("tippletree.log");
        let logger = Logger::new(path.clone(), LogLevel::Debug, 120, 3);
        for index in 0..20 {
            logger.log(
                LogLevel::Info,
                "rotate",
                &format!("line number {index} with padding to force rotation"),
            );
        }
        assert!(path.exists());
        assert!(path.with_file_name("tippletree.log.1").exists());
        assert!(path.with_file_name("tippletree.log.2").exists());
        assert!(path.with_file_name("tippletree.log.3").exists());
        assert!(!path.with_file_name("tippletree.log.4").exists());
        let sizes: Vec<u64> = [
            path.clone(),
            path.with_file_name("tippletree.log.1"),
            path.with_file_name("tippletree.log.2"),
            path.with_file_name("tippletree.log.3"),
        ]
        .iter()
        .map(|file| fs::metadata(file).unwrap().len())
        .collect();
        assert!(sizes.iter().all(|size| *size <= 400));
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("line number 19"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_report_contains_context_and_log_tail() {
        let dir = temp_dir("crash");
        let logs = dir.join("logs");
        fs::create_dir_all(&logs).unwrap();
        let log_path = logs.join("tippletree.log");
        fs::write(
            &log_path,
            "2027-01-01T00:00:00.000Z INFO  cli: recent log line\n",
        )
        .unwrap();
        let report_path = write_crash_report(
            &dir,
            Some(&log_path),
            "boom message",
            Some("src/main.rs:10:5"),
            Some("   0: tipple_cli::run\n   1: main"),
        )
        .unwrap();
        let report = fs::read_to_string(&report_path).unwrap();
        assert!(report_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("crash-"));
        assert!(report.contains("TippleTree crash report"));
        assert!(report.contains("version: tippletree"));
        assert!(report.contains(&format!("platform: {}", platform_label())));
        assert!(report.contains("location: src/main.rs:10:5"));
        assert!(report.contains("message: boom message"));
        assert!(report.contains("recent log line"));
        assert!(report.contains("backtrace:"));
        assert!(report.contains("tipple_cli::run"));
        assert_eq!(last_crash_file(&dir), Some(report_path));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn log_scrubber_redacts_sensitive_env_values() {
        std::env::set_var("TIPPLE_TEST_LOG_SECRET_KEY", "log-secret-value-123");
        let dir = temp_dir("env-secret");
        let path = dir.join("logs").join("tippletree.log");
        let logger = Logger::new(path.clone(), LogLevel::Info, DEFAULT_MAX_BYTES, 3);
        logger.log(
            LogLevel::Info,
            "cli",
            "provider call failed with log-secret-value-123 in the body",
        );
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("log-secret-value-123"), "{text}");
        assert!(text.contains("[REDACTED]"), "{text}");
        std::env::remove_var("TIPPLE_TEST_LOG_SECRET_KEY");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_secrets_include_sensitive_env_values() {
        std::env::set_var("TIPPLE_TEST_CRASH_SECRET_TOKEN", "tok-super-secret-value");
        std::env::set_var("TIPPLE_TEST_BENIGN_NOTE", "not-a-secret-value");
        let secrets = crash_secrets(&Config::default());
        assert!(secrets
            .iter()
            .any(|value| value == "tok-super-secret-value"));
        assert!(!secrets.iter().any(|value| value == "not-a-secret-value"));
        let cleaned = redact_crash_text(
            "request failed with tok-super-secret-value in the body",
            None,
            &secrets,
        );
        assert!(!cleaned.contains("tok-super-secret-value"));
        assert!(cleaned.contains("[REDACTED]"));
        std::env::remove_var("TIPPLE_TEST_CRASH_SECRET_TOKEN");
        std::env::remove_var("TIPPLE_TEST_BENIGN_NOTE");
    }

    #[test]
    fn crash_text_redacts_tokens_and_env_assignments() {
        let text = "panic at \n  OPENAI_API_KEY=abc123def456\n  token ghp_abcdef1234567890\n  key sk-ant-api03-abcdefgh\n  aws AKIAIOSFODNN7EXAMPLE\n  slack xoxb-12345678-abcdef\n  Bearer zzz-token-value\n  plain ghp_only_partial";
        let cleaned = redact_crash_text(text, None, &[]);
        assert!(!cleaned.contains("abc123def456"));
        assert!(cleaned.contains("OPENAI_API_KEY=[REDACTED]"));
        assert!(!cleaned.contains("ghp_abcdef1234567890"));
        assert!(!cleaned.contains("sk-ant-api03-abcdefgh"));
        assert!(!cleaned.contains("AKIAIOSFODNN7EXAMPLE"));
        assert!(!cleaned.contains("xoxb-12345678-abcdef"));
        assert!(!cleaned.contains("zzz-token-value"));
        assert!(cleaned.contains("ghp_only_partial"));
    }

    #[test]
    fn crash_text_redacts_paths_outside_the_workspace() {
        let workspace = PathBuf::from("/work/proj");
        let text = "at /work/proj/part/cli/src/lib.rs:10:5\nat /home/alice/.ssh/id_rsa:2:1\nat ~/.config/tippletree/config.toml\nsee https://example.com/a/b for details";
        let cleaned = redact_crash_text(text, Some(&workspace), &[]);
        assert!(cleaned.contains("/work/proj/part/cli/src/lib.rs:10:5"));
        assert!(!cleaned.contains("/home/alice"));
        assert!(!cleaned.contains(".ssh/id_rsa"));
        assert!(!cleaned.contains(".config/tippletree"));
        assert!(cleaned.contains("[path]"));
        assert!(cleaned.contains("https://example.com/a/b"));
    }

    #[test]
    fn old_crash_reports_are_pruned_to_a_bounded_list() {
        let dir = temp_dir("prune");
        let logs = dir.join("logs");
        fs::create_dir_all(&logs).unwrap();
        for index in 0..25u64 {
            fs::write(
                logs.join(format!("crash-{:013}.log", 1_700_000_000_000 + index)),
                "old report",
            )
            .unwrap();
        }
        let report_path =
            write_crash_report(&dir, None, "boom", Some("src/main.rs:1:1"), None).unwrap();
        let remaining = crash_files(&dir);
        assert_eq!(remaining.len(), MAX_CRASH_REPORTS);
        assert_eq!(remaining[0], report_path);
        assert!(!remaining
            .iter()
            .any(|path| path == &logs.join("crash-1700000000000.log")));
        assert!(remaining
            .iter()
            .any(|path| path == &logs.join("crash-1700000000006.log")));
    }

    #[test]
    fn log_tail_reads_only_the_last_bytes_of_a_large_log() {
        let dir = temp_dir("tail");
        let path = dir.join("tippletree.log");
        let mut contents = String::new();
        for index in 0..2000 {
            contents.push_str(&format!("line {index:04} padding padding padding\n"));
        }
        fs::write(&path, &contents).unwrap();
        let tail = read_log_tail(&path, 32);
        assert_eq!(tail.len(), 32);
        assert!(tail.ends_with("padding padding padding\n"), "{tail}");
        assert!(contents.ends_with(&tail));
        assert_eq!(read_log_tail(&path, contents.len() + 10), contents);
        assert!(read_log_tail(&dir.join("missing.log"), 32).is_empty());
    }

    #[test]
    fn level_resolution_prefers_flag_and_handles_off() {
        let mut config = Config::default();
        config.general.log_level = Some("debug".to_string());
        assert_eq!(resolve_level(None, &config), LogLevel::Debug);
        assert_eq!(resolve_level(Some("warn"), &config), LogLevel::Warn);
        assert_eq!(resolve_level(Some("off"), &config), LogLevel::Off);
        config.general.log_level = None;
        assert_eq!(resolve_level(None, &config), LogLevel::Off);
        assert_eq!(LogLevel::parse("INFO"), Some(LogLevel::Info));
        assert_eq!(LogLevel::parse("nope"), None);
    }
}
