use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use tipple_config::{Permission, APP_NAME};
use tipple_provider::known_providers;

pub struct DoctorStatus {
    pub version: String,
    pub config_path: String,
    pub config_portable: bool,
    pub config_exists: bool,
    pub config_error: Option<String>,
    pub config_issues: Vec<String>,
    pub providers: Vec<(String, String)>,
    pub tools_default: String,
    pub budget_session: Option<f64>,
    pub budget_daily: Option<f64>,
    pub state_dir: String,
    pub state_writable: bool,
    pub sessions_dir: String,
    pub sessions_writable: bool,
    pub log_dir: String,
    pub log_writable: bool,
    pub last_crash: Option<String>,
    pub update_reachable: Option<bool>,
    pub session_index_sessions: usize,
    pub session_index_documents: usize,
    pub session_index_terms: usize,
    pub truecolor: bool,
    pub mouse: bool,
    pub term: String,
}

impl DoctorStatus {
    pub fn healthy(&self) -> bool {
        self.config_error.is_none()
            && self.config_issues.is_empty()
            && self.state_writable
            && self.sessions_writable
            && self.log_writable
    }
}

fn ok_line(flag: bool) -> &'static str {
    if flag {
        "[ok]"
    } else {
        "[fail]"
    }
}

pub fn format_doctor(status: &DoctorStatus) -> String {
    let mut out = String::new();
    out.push_str(&format!("tippletree doctor ({})\n", status.version));
    let config_flag = if status.config_error.is_some() {
        "[fail]"
    } else {
        "[ok]"
    };
    match &status.config_error {
        Some(err) => out.push_str(&format!(
            "{config_flag} config: {} ({err})\n",
            status.config_path
        )),
        None => out.push_str(&format!(
            "{config_flag} config: {} (portable: {}, exists: {})\n",
            status.config_path,
            if status.config_portable { "yes" } else { "no" },
            if status.config_exists { "yes" } else { "no" }
        )),
    }
    for issue in &status.config_issues {
        out.push_str(&format!("[fail] config check: {issue}\n"));
    }
    for (provider, source) in &status.providers {
        let flag = if source == "not set" {
            "[warn]"
        } else {
            "[ok]"
        };
        out.push_str(&format!("{flag} provider {provider}: {source}\n"));
    }
    out.push_str(&format!(
        "{} state dir: {} ({})\n",
        ok_line(status.state_writable),
        status.state_dir,
        if status.state_writable {
            "writable"
        } else {
            "not writable"
        }
    ));
    out.push_str(&format!(
        "[ok] sandbox: tools default {}, built-in exec policy\n",
        status.tools_default
    ));
    out.push_str(&format!(
        "{} sessions dir: {} ({})\n",
        ok_line(status.sessions_writable),
        status.sessions_dir,
        if status.sessions_writable {
            "writable"
        } else {
            "not writable"
        }
    ));
    out.push_str(&format!(
        "{} log dir: {} ({})\n",
        ok_line(status.log_writable),
        status.log_dir,
        if status.log_writable {
            "writable"
        } else {
            "not writable"
        }
    ));
    out.push_str(&format!(
        "[info] session index: {} sessions, {} documents, {} terms (rebuild with `tipple sessions reindex`)\n",
        status.session_index_sessions,
        status.session_index_documents,
        status.session_index_terms
    ));
    match &status.last_crash {
        Some(crash) => out.push_str(&format!("[warn] last crash: {crash}\n")),
        None => out.push_str("[info] last crash: none\n"),
    }
    let budget_line = match (status.budget_session, status.budget_daily) {
        (None, None) => "no caps configured".to_string(),
        (session, daily) => {
            let mut parts: Vec<String> = Vec::new();
            if let Some(cap) = session {
                parts.push(format!("session ${cap:.4}"));
            }
            if let Some(cap) = daily {
                parts.push(format!("daily ${cap:.4}"));
            }
            parts.join(" · ")
        }
    };
    out.push_str(&format!("[info] budget: {budget_line}\n"));
    let update_line = match status.update_reachable {
        Some(true) => "api.github.com reachable".to_string(),
        Some(false) => {
            "api.github.com unreachable (offline-safe; update will fail cleanly)".to_string()
        }
        None => "not checked".to_string(),
    };
    out.push_str(&format!("[info] update channel: {update_line}\n"));
    out.push_str(&format!(
        "[info] terminal: truecolor {}, mouse capable {}, TERM={}\n",
        if status.truecolor { "yes" } else { "no" },
        if status.mouse { "yes" } else { "no" },
        if status.term.is_empty() {
            "(unset)"
        } else {
            status.term.as_str()
        }
    ));
    out.push_str(&format!(
        "result: {}\n",
        if status.healthy() {
            "healthy"
        } else {
            "problems found"
        }
    ));
    out
}

fn permission_label(permission: Permission) -> &'static str {
    match permission {
        Permission::Allow => "allow",
        Permission::Ask => "ask",
        Permission::Deny => "deny",
    }
}

fn check_dir_writable(dir: &std::path::Path) -> bool {
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".doctor-probe-{}", std::process::id()));
    match std::fs::write(&probe, b"ok") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn check_update_reachable() -> Option<bool> {
    let timeout = Duration::from_millis(1200);
    let addrs = ("api.github.com", 443).to_socket_addrs().ok()?;
    for addr in addrs {
        if TcpStream::connect_timeout(&addr, timeout).is_ok() {
            return Some(true);
        }
    }
    Some(false)
}

fn config_error_lines(config: &tipple_config::Config) -> Vec<String> {
    let themes = tipple_tui::theme::theme_names();
    crate::config_commands::validate_config(
        config,
        &themes,
        known_providers(),
        &crate::editor_program_exists,
    )
    .into_iter()
    .filter(|issue| issue.severity == crate::config_commands::Severity::Error)
    .map(|issue| issue.line())
    .collect()
}

pub fn collect_doctor() -> DoctorStatus {
    let paths = tipple_config::paths();
    let config_exists = paths.config_file.is_file();
    let (config, config_error) = match tipple_config::load_from(&paths.config_file) {
        Ok(config) => (config, None),
        Err(err) => (tipple_config::Config::default(), Some(err.to_string())),
    };
    let config_issues = if config_error.is_none() {
        config_error_lines(&config)
    } else {
        Vec::new()
    };
    let providers = known_providers()
        .iter()
        .map(|provider| {
            let env_var = tipple_config::env_var_for_provider(provider);
            let env_set = std::env::var(&env_var)
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false);
            let config_set = config
                .providers
                .get(*provider)
                .and_then(|entry| entry.api_key.as_deref())
                .map(|key| !key.trim().is_empty())
                .unwrap_or(false);
            let source = if env_set {
                format!("env ({env_var})")
            } else if config_set {
                "config".to_string()
            } else {
                "not set".to_string()
            };
            ((*provider).to_string(), source)
        })
        .collect();
    let term = std::env::var("TERM").unwrap_or_default();
    let colorterm = std::env::var("COLORTERM")
        .unwrap_or_default()
        .to_ascii_lowercase();
    let truecolor = colorterm.contains("truecolor")
        || colorterm.contains("24bit")
        || term.to_ascii_lowercase().contains("direct");
    let log_dir = crate::logging::logs_dir(&paths.state_dir);
    let index = tipple_session::SessionStore::from_paths(&paths).read_index_stats();
    DoctorStatus {
        version: tipple_core::version_string(),
        config_path: paths.config_file.display().to_string(),
        config_portable: paths.portable,
        config_exists,
        config_error,
        config_issues,
        providers,
        tools_default: permission_label(config.tools.default).to_string(),
        budget_session: config.budget.session_usd,
        budget_daily: config.budget.daily_usd,
        state_dir: paths.state_dir.display().to_string(),
        state_writable: check_dir_writable(&paths.state_dir),
        sessions_dir: paths.sessions_dir.display().to_string(),
        sessions_writable: check_dir_writable(&paths.sessions_dir),
        log_dir: log_dir.display().to_string(),
        log_writable: check_dir_writable(&log_dir),
        last_crash: crate::logging::last_crash_file(&paths.state_dir)
            .map(|path| path.display().to_string()),
        update_reachable: check_update_reachable(),
        session_index_sessions: index.sessions,
        session_index_documents: index.documents,
        session_index_terms: index.terms,
        truecolor,
        mouse: !term.is_empty() && term != "dumb",
        term,
    }
}

pub fn run() -> (String, i32) {
    let status = collect_doctor();
    let code = if status.healthy() { 0 } else { 1 };
    let _ = APP_NAME;
    (format_doctor(&status), code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_status() -> DoctorStatus {
        DoctorStatus {
            version: "tippletree 0.0.1".to_string(),
            config_path: "/home/u/.config/tippletree/config.toml".to_string(),
            config_portable: false,
            config_exists: true,
            config_error: None,
            config_issues: Vec::new(),
            providers: vec![
                ("anthropic".to_string(), "config".to_string()),
                ("openai".to_string(), "not set".to_string()),
            ],
            tools_default: "ask".to_string(),
            budget_session: None,
            budget_daily: None,
            state_dir: "/home/u/.local/state/tippletree".to_string(),
            state_writable: true,
            sessions_dir: "/home/u/.local/state/tippletree/sessions".to_string(),
            sessions_writable: true,
            log_dir: "/home/u/.local/state/tippletree/logs".to_string(),
            log_writable: true,
            last_crash: None,
            update_reachable: Some(true),
            session_index_sessions: 2,
            session_index_documents: 5,
            session_index_terms: 9,
            truecolor: true,
            mouse: true,
            term: "xterm-256color".to_string(),
        }
    }

    #[test]
    fn healthy_report_lists_all_sections() {
        let status = sample_status();
        assert!(status.healthy());
        let report = format_doctor(&status);
        assert!(report.contains("tippletree doctor"));
        assert!(report.contains("config: /home/u/.config/tippletree/config.toml"));
        assert!(report.contains("portable: no"));
        assert!(report.contains("[ok] provider anthropic: config"));
        assert!(report.contains("[warn] provider openai: not set"));
        assert!(report.contains("state dir"));
        assert!(report.contains("writable"));
        assert!(report.contains("sandbox: tools default ask"));
        assert!(report.contains("log dir: /home/u/.local/state/tippletree/logs"));
        assert!(report.contains("session index: 2 sessions, 5 documents, 9 terms"));
        assert!(report.contains("last crash: none"));
        assert!(report.contains("api.github.com reachable"));
        assert!(report.contains("truecolor yes"));
        assert!(report.contains("result: healthy"));
    }

    #[test]
    fn broken_state_marks_unhealthy() {
        let mut status = sample_status();
        status.state_writable = false;
        assert!(!status.healthy());
        let report = format_doctor(&status);
        assert!(report.contains("[fail] state dir"));
        assert!(report.contains("result: problems found"));
    }

    #[test]
    fn unwritable_sessions_or_log_dir_marks_unhealthy() {
        let mut status = sample_status();
        status.sessions_writable = false;
        assert!(!status.healthy());
        let report = format_doctor(&status);
        assert!(report.contains("[fail] sessions dir"));
        assert!(report.contains("not writable"));

        let mut status = sample_status();
        status.log_writable = false;
        assert!(!status.healthy());
        let report = format_doctor(&status);
        assert!(report.contains("[fail] log dir"));
        assert!(report.contains("result: problems found"));
    }

    #[test]
    fn writable_check_reports_failure_for_a_path_below_a_file() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-doctor-probe-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("blocker");
        std::fs::write(&blocker, b"x").unwrap();
        assert!(!check_dir_writable(&blocker.join("nested")));
        assert!(check_dir_writable(&dir.join("ok")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn config_error_is_fatal() {
        let mut status = sample_status();
        status.config_error = Some("parse error".to_string());
        assert!(!status.healthy());
        let report = format_doctor(&status);
        assert!(report.contains("[fail] config"));
        assert!(report.contains("parse error"));
    }

    #[test]
    fn config_validation_errors_mark_unhealthy() {
        let mut status = sample_status();
        status.config_issues = vec![
            "error: budget.session_usd: budget amount must be a positive finite number, got -5"
                .to_string(),
        ];
        assert!(!status.healthy());
        let report = format_doctor(&status);
        assert!(report.contains("[fail] config check: error: budget.session_usd"));
        assert!(report.contains("result: problems found"));
    }

    #[test]
    fn invalid_budget_and_provider_values_are_caught_by_the_doctor() {
        let mut config = tipple_config::Config::default();
        config.budget.session_usd = Some(-5.0);
        config.budget.warn_at = vec![1.5];
        config.providers.insert(
            "not-a-provider".to_string(),
            tipple_config::ProviderConfig::default(),
        );
        let issues = config_error_lines(&config);
        assert!(
            issues
                .iter()
                .any(|line| line.contains("budget.session_usd")),
            "{issues:?}"
        );
        assert!(
            issues.iter().any(|line| line.contains("budget.warn_at[0]")),
            "{issues:?}"
        );
        assert!(
            issues
                .iter()
                .any(|line| line.contains("providers.not-a-provider")),
            "{issues:?}"
        );
        assert!(
            !config_error_lines(&tipple_config::Config::default())
                .iter()
                .any(|line| line.contains("budget.") || line.contains("providers.")),
            "default config must not report budget or provider errors"
        );
    }

    #[test]
    fn last_crash_is_reported_when_present() {
        let mut status = sample_status();
        status.last_crash = Some("/home/u/.local/state/tippletree/logs/crash-1.log".to_string());
        let report = format_doctor(&status);
        assert!(
            report.contains("[warn] last crash: /home/u/.local/state/tippletree/logs/crash-1.log")
        );
    }

    #[test]
    fn offline_update_is_reported_without_failing() {
        let mut status = sample_status();
        status.update_reachable = Some(false);
        assert!(status.healthy());
        let report = format_doctor(&status);
        assert!(report.contains("offline-safe"));
    }
    #[test]
    fn configured_budget_caps_are_reported() {
        let mut status = sample_status();
        assert!(format_doctor(&status).contains("budget: no caps configured"));
        status.budget_session = Some(1.0);
        status.budget_daily = Some(5.5);
        let report = format_doctor(&status);
        assert!(report.contains("budget: session $1.0000 · daily $5.5000"));
        status.budget_daily = None;
        assert!(format_doctor(&status).contains("budget: session $1.0000"));
    }
}
