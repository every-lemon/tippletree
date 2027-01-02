use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

use tipple_config::{Config, Permission, APP_NAME};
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
    out.push_str(&format!("tipple doctor ({})\n", status.version));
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

fn repair_missing_dirs(paths: &tipple_config::Paths) -> Vec<String> {
    let log_dir = crate::logging::logs_dir(&paths.state_dir);
    let mut fixes = Vec::new();
    for dir in [&paths.state_dir, &paths.sessions_dir, &log_dir] {
        if !dir.is_dir() && std::fs::create_dir_all(dir).is_ok() {
            fixes.push(format!("created {}", dir.display()));
        }
    }
    fixes
}

fn theme_valid(themes: &[&str], name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.eq_ignore_ascii_case("default")
        || themes
            .iter()
            .any(|theme| theme.eq_ignore_ascii_case(trimmed))
}

fn provider_valid(providers: &[&str], name: &str) -> bool {
    providers
        .iter()
        .any(|provider| provider.eq_ignore_ascii_case(name.trim()))
}

fn budget_amount_valid(amount: f64) -> bool {
    amount.is_finite() && amount > 0.0 && amount <= 1_000_000.0
}

fn safe_config_fixes(config: &mut Config) -> Vec<String> {
    let defaults = Config::default();
    let themes = tipple_tui::theme::theme_names();
    let providers = known_providers();
    let mut fixes = Vec::new();

    if !theme_valid(&themes, &config.general.theme) {
        config.general.theme = defaults.general.theme.clone();
        fixes.push(format!("general.theme = {}", config.general.theme));
    }
    if !matches!(
        config
            .general
            .update_channel
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "stable" | "beta" | "nightly"
    ) {
        config.general.update_channel = defaults.general.update_channel.clone();
        fixes.push(format!(
            "general.update_channel = {}",
            config.general.update_channel
        ));
    }
    if config
        .general
        .default_provider
        .as_deref()
        .is_some_and(|provider| {
            !provider.trim().is_empty() && !provider_valid(&providers, provider)
        })
    {
        config.general.default_provider = None;
        fixes.push("general.default_provider cleared".to_string());
    }
    if config.general.max_concurrent == 0 {
        config.general.max_concurrent = defaults.general.max_concurrent;
        fixes.push(format!(
            "general.max_concurrent = {}",
            config.general.max_concurrent
        ));
    }
    if config.release.version_file.trim().is_empty() {
        config.release.version_file = defaults.release.version_file.clone();
        fixes.push(format!(
            "release.version_file = {}",
            config.release.version_file
        ));
    }
    if !matches!(
        config.safeguard.mode.trim().to_ascii_lowercase().as_str(),
        "strict" | "standard" | "off"
    ) {
        config.safeguard.mode = defaults.safeguard.mode.clone();
        fixes.push(format!("safeguard.mode = {}", config.safeguard.mode));
    }
    if !matches!(
        config
            .safeguard
            .egress
            .mode
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "strict" | "standard" | "off"
    ) {
        config.safeguard.egress.mode = defaults.safeguard.egress.mode.clone();
        fixes.push(format!(
            "safeguard.egress.mode = {}",
            config.safeguard.egress.mode
        ));
    }
    if !matches!(
        config.secrets.provider.trim().to_ascii_lowercase().as_str(),
        "" | "auto" | "off" | "none" | "op" | "1password" | "onepassword" | "bw" | "bitwarden"
    ) {
        config.secrets.provider = defaults.secrets.provider.clone();
        fixes.push(format!("secrets.provider = {}", config.secrets.provider));
    }
    if !matches!(
        config.local.runtime.trim().to_ascii_lowercase().as_str(),
        "" | "auto" | "ollama" | "llamacpp" | "llama-cpp" | "llama.cpp" | "llama-server" | "llama"
    ) {
        config.local.runtime = defaults.local.runtime.clone();
        fixes.push(format!("local.runtime = {}", config.local.runtime));
    }
    if config.local.gpu_layers.is_some_and(|layers| layers < -1) {
        config.local.gpu_layers = None;
        fixes.push("local.gpu_layers cleared".to_string());
    }
    if config.local.ctx_size == Some(0) {
        config.local.ctx_size = None;
        fixes.push("local.ctx_size cleared".to_string());
    }
    if config.local.threads == Some(0) {
        config.local.threads = None;
        fixes.push("local.threads cleared".to_string());
    }
    for name in config.providers.keys().cloned().collect::<Vec<_>>() {
        if let Some(provider) = config.providers.get_mut(&name) {
            if provider.max_concurrent == Some(0) {
                provider.max_concurrent = None;
                fixes.push(format!("providers.{name}.max_concurrent cleared"));
            }
            let api = provider.api.trim();
            if !api.is_empty()
                && !matches!(
                    api.to_ascii_lowercase().as_str(),
                    "chat" | "chat_completions" | "responses"
                )
            {
                provider.api = "chat".to_string();
                fixes.push(format!("providers.{name}.api = {}", provider.api));
            }
        }
    }
    for (key, amount) in [
        ("budget.session_usd", &mut config.budget.session_usd),
        ("budget.daily_usd", &mut config.budget.daily_usd),
    ] {
        if amount.is_some_and(|value| !budget_amount_valid(value)) {
            *amount = None;
            fixes.push(format!("{key} cleared"));
        }
    }
    let warn_len = config.budget.warn_at.len();
    config
        .budget
        .warn_at
        .retain(|fraction| fraction.is_finite() && *fraction > 0.0 && *fraction < 1.0);
    if config.budget.warn_at.len() > 8 {
        config.budget.warn_at.truncate(8);
    }
    if config.budget.warn_at.len() != warn_len {
        fixes.push("budget.warn_at cleaned".to_string());
    }
    if !config.compaction.threshold.is_finite()
        || config.compaction.threshold <= 0.0
        || config.compaction.threshold > 1.0
    {
        config.compaction.threshold = defaults.compaction.threshold;
        fixes.push(format!(
            "compaction.threshold = {}",
            config.compaction.threshold
        ));
    }
    if config.subagents.max_turns == 0 {
        config.subagents.max_turns = defaults.subagents.max_turns;
        fixes.push(format!(
            "subagents.max_turns = {}",
            config.subagents.max_turns
        ));
    }
    if config.subagents.max_parallel == 0 {
        config.subagents.max_parallel = defaults.subagents.max_parallel;
        fixes.push(format!(
            "subagents.max_parallel = {}",
            config.subagents.max_parallel
        ));
    }
    if config.subagents.timeout_secs == 0 {
        config.subagents.timeout_secs = defaults.subagents.timeout_secs;
        fixes.push(format!(
            "subagents.timeout_secs = {}",
            config.subagents.timeout_secs
        ));
    }
    if config.ci_watch.poll_interval_secs == 0 {
        config.ci_watch.poll_interval_secs = defaults.ci_watch.poll_interval_secs;
        fixes.push(format!(
            "ci_watch.poll_interval_secs = {}",
            config.ci_watch.poll_interval_secs
        ));
    }
    for (index, hook) in config.hooks.entries.iter_mut().enumerate() {
        if hook.timeout == 0 {
            hook.timeout = tipple_config::hooks::default_hook_timeout();
            fixes.push(format!("hooks.entries[{index}].timeout = {}", hook.timeout));
        }
    }
    for (name, server) in config.mcp.servers.iter_mut() {
        if server.timeout_ms == Some(0) {
            server.timeout_ms = None;
            fixes.push(format!("mcp.servers.{name}.timeout_ms cleared"));
        }
    }
    let severities = &mut config.second_opinion.blocking_severities;
    let severity_len = severities.len();
    severities.retain(|severity| {
        matches!(
            severity.trim().to_ascii_lowercase().as_str(),
            "critical" | "high" | "medium" | "low" | "info"
        )
    });
    if severities.len() != severity_len {
        fixes.push("second_opinion.blocking_severities cleaned".to_string());
    }
    if !matches!(
        config.remote.target.trim().to_ascii_lowercase().as_str(),
        "local" | "docker" | "devcontainer" | "ssh"
    ) {
        config.remote.target = defaults.remote.target.clone();
        fixes.push(format!("remote.target = {}", config.remote.target));
    }
    fixes
}

fn repair_config_file(path: &Path) -> Result<Vec<String>, String> {
    let mut config = tipple_config::load_from(path).map_err(|err| err.to_string())?;
    let fixes = safe_config_fixes(&mut config);
    if fixes.is_empty() {
        return Ok(fixes);
    }
    tipple_config::save_to(&config, path).map_err(|err| err.to_string())?;
    Ok(fixes)
}

pub fn run(fix: bool) -> (String, i32) {
    let mut fixes = Vec::new();
    if fix {
        let paths = tipple_config::paths();
        fixes.extend(repair_missing_dirs(&paths));
        if paths.config_file.is_file() {
            match repair_config_file(&paths.config_file) {
                Ok(applied) => fixes.extend(applied),
                Err(err) => fixes.push(format!("config unchanged: {err}")),
            }
        }
    }
    let status = collect_doctor();
    let code = if status.healthy() { 0 } else { 1 };
    let mut report = format_doctor(&status);
    if fix {
        if fixes.is_empty() {
            report.push_str("fixes: no safe changes needed\n");
        } else {
            report.push_str("fixed:\n");
            for fix in fixes {
                report.push_str(&format!("  {fix}\n"));
            }
        }
    } else if !status.healthy() {
        report.push_str(
            "hint: run `tipple doctor --fix` to repair safe config issues and create missing state directories\n",
        );
    }
    let _ = APP_NAME;
    (report, code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_status() -> DoctorStatus {
        DoctorStatus {
            version: "tipple 0.0.1".to_string(),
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
        assert!(report.contains("tipple doctor"));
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

    #[test]
    fn safe_config_fixes_repair_invalid_values() {
        let mut config = Config::default();
        let defaults = Config::default();
        config.general.theme = "missing-theme".to_string();
        config.general.update_channel = "fresh".to_string();
        config.general.default_provider = Some("missing-provider".to_string());
        config.general.max_concurrent = 0;
        config.release.version_file = "  ".to_string();
        config.safeguard.mode = "loose".to_string();
        config.safeguard.egress.mode = "loose".to_string();
        config.secrets.provider = "postit".to_string();
        config.local.runtime = "mystery".to_string();
        config.local.gpu_layers = Some(-2);
        config.local.ctx_size = Some(0);
        config.local.threads = Some(0);
        let mut provider = tipple_config::ProviderConfig::default();
        provider.api = "bogus".to_string();
        provider.max_concurrent = Some(0);
        config.providers.insert("openai".to_string(), provider);
        config.budget.session_usd = Some(-5.0);
        config.budget.daily_usd = Some(0.0);
        config.budget.warn_at = vec![0.0, 1.5, 0.5];
        config.compaction.threshold = 1.5;
        config.subagents.max_turns = 0;
        config.subagents.max_parallel = 0;
        config.subagents.timeout_secs = 0;
        config.ci_watch.poll_interval_secs = 0;
        let mut hook = tipple_config::HookEntry::default();
        hook.command = "true".to_string();
        hook.timeout = 0;
        config.hooks.entries.push(hook);
        config.second_opinion.blocking_severities = vec!["bogus".to_string(), "high".to_string()];
        config.remote.target = "cloud".to_string();

        let fixes = safe_config_fixes(&mut config);
        assert!(!fixes.is_empty());
        assert_eq!(config.general.theme, defaults.general.theme);
        assert_eq!(config.general.update_channel, "stable");
        assert!(config.general.default_provider.is_none());
        assert_eq!(
            config.general.max_concurrent,
            defaults.general.max_concurrent
        );
        assert_eq!(config.release.version_file, defaults.release.version_file);
        assert_eq!(config.safeguard.mode, defaults.safeguard.mode);
        assert_eq!(config.safeguard.egress.mode, defaults.safeguard.egress.mode);
        assert_eq!(config.secrets.provider, defaults.secrets.provider);
        assert_eq!(config.local.runtime, defaults.local.runtime);
        assert!(config.local.gpu_layers.is_none());
        assert!(config.local.ctx_size.is_none());
        assert!(config.local.threads.is_none());
        let provider = &config.providers["openai"];
        assert_eq!(provider.api, "chat");
        assert!(provider.max_concurrent.is_none());
        assert!(config.budget.session_usd.is_none());
        assert!(config.budget.daily_usd.is_none());
        assert_eq!(config.budget.warn_at, vec![0.5]);
        assert_eq!(config.compaction.threshold, defaults.compaction.threshold);
        assert_eq!(config.subagents.max_turns, defaults.subagents.max_turns);
        assert_eq!(
            config.subagents.max_parallel,
            defaults.subagents.max_parallel
        );
        assert_eq!(
            config.subagents.timeout_secs,
            defaults.subagents.timeout_secs
        );
        assert_eq!(
            config.ci_watch.poll_interval_secs,
            defaults.ci_watch.poll_interval_secs
        );
        assert_eq!(
            config.hooks.entries[0].timeout,
            tipple_config::hooks::default_hook_timeout()
        );
        assert_eq!(
            config.second_opinion.blocking_severities,
            vec!["high".to_string()]
        );
        assert_eq!(config.remote.target, defaults.remote.target);
        assert!(
            config_error_lines(&config).is_empty(),
            "{:?}",
            config_error_lines(&config)
        );
    }

    #[test]
    fn repair_config_file_writes_safe_fixes_once() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-doctor-fix-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        let mut config = Config::default();
        config.general.update_channel = "fresh".to_string();
        tipple_config::save_to(&config, &path).unwrap();
        let fixes = repair_config_file(&path).unwrap();
        assert!(fixes
            .iter()
            .any(|line| line.contains("general.update_channel")));
        let loaded = tipple_config::load_from(&path).unwrap();
        assert_eq!(loaded.general.update_channel, "stable");
        assert!(repair_config_file(&path).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
