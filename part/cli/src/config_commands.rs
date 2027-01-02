use std::path::Path;

use glob::Pattern;
use tipple_config::{
    profiles, Config, LspServerConfig, Permission, ProviderConfig, CONFIG_VERSION,
};
use tipple_tui::fileopen::EditorCommand;
use tipple_tui::keymap::{preset, Chord, Keymap, ACTIONS, PRESETS};

use crate::{Output, ProfileAction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigIssue {
    pub severity: Severity,
    pub key: String,
    pub message: String,
}

impl ConfigIssue {
    fn error(key: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Error,
            key: key.into(),
            message: message.into(),
        }
    }

    fn warning(key: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            severity: Severity::Warning,
            key: key.into(),
            message: message.into(),
        }
    }

    pub fn line(&self) -> String {
        let label = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        format!("{label}: {}: {}", self.key, self.message)
    }
}

fn provider_known(providers: &[&str], name: &str) -> bool {
    providers
        .iter()
        .any(|known| known.eq_ignore_ascii_case(name.trim()))
}

fn theme_known(themes: &[&str], name: &str) -> bool {
    let trimmed = name.trim();
    trimmed.eq_ignore_ascii_case("default")
        || themes
            .iter()
            .any(|known| known.eq_ignore_ascii_case(trimmed))
}

pub fn validate_config(
    config: &Config,
    themes: &[&str],
    providers: &[&str],
    editor_exists: &dyn Fn(&str) -> bool,
) -> Vec<ConfigIssue> {
    let mut issues = Vec::new();

    if config.config_version > CONFIG_VERSION {
        issues.push(ConfigIssue::warning(
            "config_version",
            format!(
                "config version {} is newer than supported version {CONFIG_VERSION}",
                config.config_version
            ),
        ));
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
        issues.push(ConfigIssue::error(
            "general.update_channel",
            format!(
                "unknown update channel `{}` (use stable, beta, or nightly)",
                config.general.update_channel
            ),
        ));
    }

    if config.release.version_file.trim().is_empty() {
        issues.push(ConfigIssue::error(
            "release.version_file",
            "release version file must not be empty",
        ));
    }

    if !matches!(
        config.safeguard.mode.trim().to_ascii_lowercase().as_str(),
        "strict" | "standard" | "off"
    ) {
        issues.push(ConfigIssue::error(
            "safeguard.mode",
            format!(
                "unknown safeguard mode '{}' (use strict, standard, or off)",
                config.safeguard.mode
            ),
        ));
    }

    for (index, rule) in config.policy.rules.iter().enumerate() {
        let key = format!("policy.rules[{index}]");
        if let Err(err) = tipple_sandbox::PolicyRule::from_config(rule) {
            issues.push(ConfigIssue::error(key, err));
        }
    }

    for (index, entry) in config.policy.shell_allowlist.iter().enumerate() {
        let key = format!("policy.shell_allowlist[{index}]");
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            issues.push(ConfigIssue::error(key, "allowlist entry must not be empty"));
            continue;
        }
        if let Err(err) = Pattern::new(trimmed) {
            issues.push(ConfigIssue::error(
                key,
                format!("invalid allowlist pattern `{trimmed}`: {err}"),
            ));
        }
    }

    for (team_name, team) in &config.teams {
        if team_name.trim().is_empty() {
            issues.push(ConfigIssue::error("teams", "team name must not be empty"));
            continue;
        }
        if team.members.is_empty() {
            issues.push(ConfigIssue::error(
                format!("teams.{team_name}"),
                "team has no members (add [[teams.<name>.members]])",
            ));
            continue;
        }
        let mut seen: Vec<String> = Vec::new();
        for (index, member) in team.members.iter().enumerate() {
            let key = format!("teams.{team_name}.members[{index}]");
            if member.name.trim().is_empty() {
                issues.push(ConfigIssue::error(
                    key,
                    "team member name must not be empty",
                ));
                continue;
            }
            let lowered = member.name.trim().to_ascii_lowercase();
            if seen.contains(&lowered) {
                issues.push(ConfigIssue::error(
                    key.clone(),
                    format!("duplicate team member name '{}'", member.name),
                ));
            } else {
                seen.push(lowered);
            }
            if member.max_turns == Some(0) {
                issues.push(ConfigIssue::error(key, "max_turns must be at least 1"));
            }
        }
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
        issues.push(ConfigIssue::error(
            "safeguard.egress.mode",
            format!(
                "unknown safeguard egress mode '{}' (use strict, standard, or off)",
                config.safeguard.egress.mode
            ),
        ));
    }
    for pattern in &config.safeguard.egress.secret_patterns {
        if regex::Regex::new(pattern).is_err() {
            issues.push(ConfigIssue::error(
                "safeguard.egress.secret_patterns",
                format!("invalid secret pattern '{pattern}'"),
            ));
        }
    }

    if !matches!(
        config.secrets.provider.trim().to_ascii_lowercase().as_str(),
        "" | "auto" | "off" | "none" | "op" | "1password" | "onepassword" | "bw" | "bitwarden"
    ) {
        issues.push(ConfigIssue::error(
            "secrets.provider",
            format!(
                "unknown secret manager `{}` (use auto, onepassword, bitwarden, or off)",
                config.secrets.provider
            ),
        ));
    }
    for (provider, reference) in &config.secrets.refs {
        if let Err(err) = tipple_config::parse_reference(reference) {
            issues.push(ConfigIssue::error(format!("secrets.refs.{provider}"), err));
        }
    }

    if !matches!(
        config.local.runtime.trim().to_ascii_lowercase().as_str(),
        "" | "auto" | "ollama" | "llamacpp" | "llama-cpp" | "llama.cpp" | "llama-server" | "llama"
    ) {
        issues.push(ConfigIssue::error(
            "local.runtime",
            format!(
                "unknown local runtime `{}` (use ollama or llamacpp)",
                config.local.runtime
            ),
        ));
    }
    if let Some(layers) = config.local.gpu_layers {
        if layers < -1 {
            issues.push(ConfigIssue::error(
                "local.gpu_layers",
                format!("gpu layers must be -1 (all layers) or a non-negative count, got {layers}"),
            ));
        }
    }
    if let Some(ctx) = config.local.ctx_size {
        if ctx == 0 {
            issues.push(ConfigIssue::error(
                "local.ctx_size",
                "context size must be greater than 0",
            ));
        }
    }
    if let Some(threads) = config.local.threads {
        if threads == 0 {
            issues.push(ConfigIssue::error(
                "local.threads",
                "thread count must be greater than 0",
            ));
        }
    }
    if config.local.gpu_layers.is_some()
        && tipple_provider::local::resolve_runtime(config)
            == tipple_provider::local::LocalRuntime::Ollama
    {
        issues.push(ConfigIssue::warning(
            "local.gpu_layers",
            "gpu layers apply to the llamacpp runtime; Ollama selects GPU layers itself",
        ));
    }

    if let Some(provider) = config
        .general
        .default_provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if !provider_known(providers, provider) {
            issues.push(ConfigIssue::error(
                "general.default_provider",
                format!(
                    "unknown provider `{provider}` (known: {})",
                    providers.join(", ")
                ),
            ));
        }
    }

    if config.general.max_concurrent == 0 {
        issues.push(ConfigIssue::error(
            "general.max_concurrent",
            "concurrency limit must be at least 1, got 0",
        ));
    }
    for (name, provider) in &config.providers {
        if provider.max_concurrent == Some(0) {
            issues.push(ConfigIssue::error(
                format!("providers.{name}.max_concurrent"),
                "concurrency limit must be at least 1, got 0",
            ));
        }
        if let Some(base_url) = provider
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            if let Err(err) = tipple_provider::validate_base_url(base_url) {
                issues.push(ConfigIssue::error(
                    format!("providers.{name}.base_url"),
                    err,
                ));
            }
        }
    }

    for name in config.providers.keys() {
        if !provider_known(providers, name) {
            issues.push(ConfigIssue::error(
                format!("providers.{name}"),
                format!(
                    "unknown provider `{name}` (known: {})",
                    providers.join(", ")
                ),
            ));
        }
    }

    for (key, value) in [
        ("budget.session_usd", config.budget.session_usd),
        ("budget.daily_usd", config.budget.daily_usd),
    ] {
        if let Some(amount) = value {
            if !amount.is_finite() || amount <= 0.0 || amount > 1_000_000.0 {
                issues.push(ConfigIssue::error(
                    key,
                    format!("budget amount must be a positive finite number, got {amount}"),
                ));
            }
        }
    }
    if config.budget.warn_at.len() > 8 {
        issues.push(ConfigIssue::error(
            "budget.warn_at",
            format!(
                "at most 8 alert thresholds are supported, got {}",
                config.budget.warn_at.len()
            ),
        ));
    }
    for (index, fraction) in config.budget.warn_at.iter().enumerate() {
        if !fraction.is_finite() || *fraction <= 0.0 || *fraction >= 1.0 {
            issues.push(ConfigIssue::error(
                format!("budget.warn_at[{index}]"),
                format!("alert threshold must be a fraction between 0 and 1, got {fraction}"),
            ));
        }
    }
    if let Some(fraction) = config.budget.ask_at {
        if !fraction.is_finite() || fraction <= 0.0 || fraction >= 1.0 {
            issues.push(ConfigIssue::error(
                "budget.ask_at",
                format!("ask threshold must be a fraction between 0 and 1, got {fraction}"),
            ));
        }
    }
    if let (Some(session), Some(daily)) = (config.budget.session_usd, config.budget.daily_usd) {
        if session.is_finite()
            && daily.is_finite()
            && session > 0.0
            && daily > 0.0
            && daily < session
        {
            issues.push(ConfigIssue::warning(
                "budget.daily_usd",
                format!(
                    "daily budget {daily} is lower than session budget {session}; sessions will stop at the daily cap"
                ),
            ));
        }
    }

    let mut bound_chords: Vec<(String, String)> = Vec::new();
    if let Some(name) = config.keys.get("preset") {
        match preset(name) {
            Some(found) => {
                for (action, text) in found.bindings {
                    if !config.keys.contains_key(*action) {
                        if let Ok(chord) = Chord::parse(text) {
                            bound_chords.push(((*action).to_string(), chord.display()));
                        }
                    }
                }
            }
            None => issues.push(ConfigIssue::warning(
                "keys.preset",
                format!("unknown keybinding preset `{name}`; using defaults"),
            )),
        }
    }
    for (action, text) in &config.keys {
        let key = format!("keys.{action}");
        if action == "preset" {
            continue;
        }
        if !ACTIONS.iter().any(|spec| spec.name == action) {
            issues.push(ConfigIssue::warning(
                key,
                format!("unknown keybinding action `{action}`"),
            ));
            continue;
        }
        match Chord::parse(text) {
            Ok(chord) => {
                let display = chord.display();
                if let Some((other, _)) = bound_chords
                    .iter()
                    .find(|(_, existing)| existing.eq_ignore_ascii_case(&display))
                {
                    issues.push(ConfigIssue::warning(
                        key,
                        format!("key chord `{display}` conflicts with `{other}`"),
                    ));
                } else {
                    bound_chords.push((action.clone(), display));
                }
            }
            Err(err) => issues.push(ConfigIssue::error(key, format!("invalid key chord: {err}"))),
        }
    }

    for (tool, rules) in &config.tools.rules {
        let key = format!("tools.rules.{tool}");
        for pattern in rules.keys() {
            if pattern.trim().is_empty() {
                issues.push(ConfigIssue::error(key.clone(), "empty glob pattern"));
                continue;
            }
            if let Err(err) = Pattern::new(pattern) {
                issues.push(ConfigIssue::error(
                    key.clone(),
                    format!("invalid glob pattern `{pattern}`: {err}"),
                ));
            }
        }
    }

    for (index, entry) in config.tools.diagnostics.entries.iter().enumerate() {
        let key = format!("tools.diagnostics.entries[{index}].glob");
        if entry.glob.trim().is_empty() {
            issues.push(ConfigIssue::error(
                key,
                "diagnostics entry is missing a glob",
            ));
        } else if let Err(err) = Pattern::new(&entry.glob) {
            issues.push(ConfigIssue::error(
                key,
                format!("invalid glob pattern `{}`: {err}", entry.glob),
            ));
        }
        if entry.command.trim().is_empty() {
            issues.push(ConfigIssue::error(
                format!("tools.diagnostics.entries[{index}].command"),
                "diagnostics entry is missing a command",
            ));
        }
    }

    for (name, database) in &config.databases {
        if database.url.trim().is_empty() {
            issues.push(ConfigIssue::error(
                format!("databases.{name}.url"),
                "database connection needs a url",
            ));
        }
    }

    if config.subagents.max_turns == 0 {
        issues.push(ConfigIssue::error(
            "subagents.max_turns",
            "max turns must be at least 1",
        ));
    }
    if config.subagents.max_parallel == 0 {
        issues.push(ConfigIssue::error(
            "subagents.max_parallel",
            "max parallel subagents must be at least 1",
        ));
    }
    if config.subagents.timeout_secs == 0 {
        issues.push(ConfigIssue::error(
            "subagents.timeout_secs",
            "subagent timeout must be at least 1 second",
        ));
    }

    if config.ci_watch.enabled && config.ci_watch.poll_interval_secs == 0 {
        issues.push(ConfigIssue::error(
            "ci_watch.poll_interval_secs",
            "poll interval must be at least 1 second",
        ));
    }

    if config.routing.enabled {
        let mut references: Vec<(String, String)> = Vec::new();
        if let Some(tier) = config
            .routing
            .default_tier
            .as_deref()
            .map(str::trim)
            .filter(|tier| !tier.is_empty())
        {
            references.push(("routing.default_tier".to_string(), tier.to_string()));
        }
        for (role, tier) in &config.routing.role_tiers {
            references.push((format!("routing.role_tiers.{role}"), tier.clone()));
        }
        for (tool, tier) in &config.routing.tool_tiers {
            references.push((format!("routing.tool_tiers.{tool}"), tier.clone()));
        }
        for (key, tier) in references {
            let name = tier.trim();
            if name.is_empty() || !config.routing.tiers.contains_key(name) {
                issues.push(ConfigIssue::error(
                    key,
                    format!("unknown routing tier `{tier}` (define it as [routing.tiers.{name}])"),
                ));
            }
        }
    }

    for (index, server) in config.lsp.servers.iter().enumerate() {
        let key = format!("lsp.servers[{index}]");
        if server.command.trim().is_empty() {
            issues.push(ConfigIssue::error(
                format!("{key}.command"),
                "LSP server needs a command",
            ));
        }
        if !server
            .extensions
            .iter()
            .any(|extension| !extension.trim().trim_start_matches('.').is_empty())
        {
            issues.push(ConfigIssue::error(
                format!("{key}.extensions"),
                "LSP server needs at least one file extension",
            ));
        }
    }

    if !config.compaction.threshold.is_finite()
        || config.compaction.threshold <= 0.0
        || config.compaction.threshold > 1.0
    {
        issues.push(ConfigIssue::error(
            "compaction.threshold",
            format!(
                "compaction threshold must be a fraction between 0 and 1, got {}",
                config.compaction.threshold
            ),
        ));
    }

    for (index, hook) in config.hooks.entries.iter().enumerate() {
        let key = format!("hooks.entries[{index}]");
        if hook.command.trim().is_empty() {
            issues.push(ConfigIssue::error(
                format!("{key}.command"),
                "hook command must not be empty",
            ));
        }
        if hook.timeout == 0 {
            issues.push(ConfigIssue::error(
                format!("{key}.timeout"),
                "hook timeout must be at least 1 ms",
            ));
        }
    }

    for (name, provider) in &config.providers {
        let api = provider.api.trim();
        if api.is_empty() {
            continue;
        }
        if !matches!(
            api.to_ascii_lowercase().as_str(),
            "chat" | "chat_completions" | "responses"
        ) {
            issues.push(ConfigIssue::error(
                format!("providers.{name}.api"),
                format!("unknown api mode `{api}` (use chat or responses)"),
            ));
        }
    }

    for (name, server) in &config.mcp.servers {
        if name.trim().is_empty() {
            issues.push(ConfigIssue::error(
                "mcp.servers",
                "MCP server name must not be empty",
            ));
            continue;
        }
        let key = format!("mcp.servers.{name}");
        if server.is_http() {
            let url = server.url.trim();
            if url.is_empty() {
                issues.push(ConfigIssue::error(
                    format!("{key}.url"),
                    "http MCP server needs a url",
                ));
            } else if !url.starts_with("http://") && !url.starts_with("https://") {
                issues.push(ConfigIssue::error(
                    format!("{key}.url"),
                    format!("MCP server url must start with http:// or https://, got `{url}`"),
                ));
            }
        } else if server.command.trim().is_empty() {
            issues.push(ConfigIssue::error(
                format!("{key}.command"),
                "MCP server needs a command or a url",
            ));
        }
        if server.timeout_ms == Some(0) {
            issues.push(ConfigIssue::error(
                format!("{key}.timeout_ms"),
                "timeout must be greater than 0",
            ));
        }
    }

    for (index, server) in config.lsp.servers.iter().enumerate() {
        let key = format!("lsp.servers[{index}]");
        if server.command.trim().is_empty() {
            issues.push(ConfigIssue::error(
                format!("{key}.command"),
                "LSP server needs a command",
            ));
        }
        let usable_extension = server
            .extensions
            .iter()
            .any(|extension| !extension.trim().trim_start_matches('.').is_empty());
        if !usable_extension {
            issues.push(ConfigIssue::error(
                format!("{key}.extensions"),
                "LSP server needs at least one file extension",
            ));
        }
    }

    if config.subagents.max_turns == 0 {
        issues.push(ConfigIssue::error(
            "subagents.max_turns",
            "subagent max_turns must be at least 1",
        ));
    }
    if config.subagents.max_parallel == 0 {
        issues.push(ConfigIssue::error(
            "subagents.max_parallel",
            "subagent max_parallel must be at least 1",
        ));
    }
    if config.subagents.timeout_secs == 0 {
        issues.push(ConfigIssue::error(
            "subagents.timeout_secs",
            "subagent timeout_secs must be at least 1",
        ));
    }

    if let Some(provider) = config
        .second_opinion
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if !provider_known(providers, provider) {
            issues.push(ConfigIssue::error(
                "second_opinion.provider",
                format!(
                    "unknown provider `{provider}` (known: {})",
                    providers.join(", ")
                ),
            ));
        }
    }

    for severity in &config.second_opinion.blocking_severities {
        if !matches!(
            severity.trim().to_ascii_lowercase().as_str(),
            "critical" | "high" | "medium" | "low" | "info"
        ) {
            issues.push(ConfigIssue::error(
                "second_opinion.blocking_severities",
                format!(
                    "unknown severity `{severity}` (expected critical, high, medium, low, or info)"
                ),
            ));
        }
    }

    if !theme_known(themes, &config.general.theme) {
        issues.push(ConfigIssue::error(
            "general.theme",
            format!(
                "unknown theme `{}` (available: {})",
                config.general.theme,
                themes.join(", ")
            ),
        ));
    }

    let remote_target = config.remote.target.trim().to_ascii_lowercase();
    if !matches!(
        remote_target.as_str(),
        "local" | "docker" | "devcontainer" | "ssh"
    ) {
        issues.push(ConfigIssue::error(
            "remote.target",
            format!(
                "unknown target `{}` (expected local, docker, devcontainer, or ssh)",
                config.remote.target
            ),
        ));
    }
    if remote_target == "docker" {
        let has_image = config
            .remote
            .docker
            .image
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        let has_container = config
            .remote
            .docker
            .container
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false);
        if !has_image && !has_container {
            issues.push(ConfigIssue::error(
                "remote.docker.image",
                "docker target needs remote.docker.image or remote.docker.container",
            ));
        }
    }
    if remote_target == "ssh" {
        match config.remote.active_ssh() {
            Ok(ssh) => {
                let has_host = ssh
                    .host
                    .as_deref()
                    .map(|value| !value.trim().is_empty())
                    .unwrap_or(false);
                if !has_host {
                    issues.push(ConfigIssue::error(
                        "remote.ssh.host",
                        "ssh target needs remote.ssh.host",
                    ));
                }
            }
            Err(message) => issues.push(ConfigIssue::error("remote.ssh_profile", message)),
        }
    }
    if let Some(profile) = config
        .remote
        .ssh_profile
        .as_deref()
        .map(str::trim)
        .filter(|profile| !profile.is_empty())
    {
        if !config.remote.ssh_profiles.contains_key(profile) {
            let available = config
                .remote
                .ssh_profiles
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let suffix = if available.is_empty() {
                "no profiles under remote.ssh_profiles".to_string()
            } else {
                format!("available: {available}")
            };
            if !issues.iter().any(|issue| issue.key == "remote.ssh_profile") {
                issues.push(ConfigIssue::error(
                    "remote.ssh_profile",
                    format!("remote.ssh_profile `{profile}` is not defined ({suffix})"),
                ));
            }
        }
    }
    if config.remote.ssh.port == Some(0) {
        issues.push(ConfigIssue::error(
            "remote.ssh.port",
            "ssh port must be between 1 and 65535, got 0",
        ));
    }
    for (name, profile) in &config.remote.ssh_profiles {
        if profile.port == Some(0) {
            issues.push(ConfigIssue::error(
                format!("remote.ssh_profiles.{name}.port"),
                "ssh port must be between 1 and 65535, got 0",
            ));
        }
    }
    if config.remote.docker.workdir.trim().is_empty() {
        issues.push(ConfigIssue::error(
            "remote.docker.workdir",
            "container working directory must not be empty",
        ));
    }
    if config.release.changelog_file.trim().is_empty() {
        issues.push(ConfigIssue::error(
            "release.changelog_file",
            "release changelog file must not be empty",
        ));
    }

    let backend = config.semantic_search.backend.trim().to_ascii_lowercase();
    if !matches!(backend.as_str(), "auto" | "fallback" | "ollama" | "openai") {
        issues.push(ConfigIssue::error(
            "semantic_search.backend",
            format!(
                "unknown backend `{}` (expected auto, fallback, ollama, or openai)",
                config.semantic_search.backend
            ),
        ));
    }
    if config.semantic_search.chunk_lines < 5 {
        issues.push(ConfigIssue::error(
            "semantic_search.chunk_lines",
            format!(
                "must be at least 5, got {}",
                config.semantic_search.chunk_lines
            ),
        ));
    }
    if config.semantic_search.max_file_bytes < 1024 {
        issues.push(ConfigIssue::error(
            "semantic_search.max_file_bytes",
            format!(
                "must be at least 1024, got {}",
                config.semantic_search.max_file_bytes
            ),
        ));
    }
    if config.semantic_search.max_results == 0 {
        issues.push(ConfigIssue::error(
            "semantic_search.max_results",
            "must be at least 1",
        ));
    }
    if config.semantic_search.timeout_ms < 100 {
        issues.push(ConfigIssue::error(
            "semantic_search.timeout_ms",
            format!(
                "must be at least 100, got {}",
                config.semantic_search.timeout_ms
            ),
        ));
    }

    if let Some(editor) = &config.general.editor {
        match EditorCommand::from_setting(editor) {
            None => issues.push(ConfigIssue::error(
                "general.editor",
                "editor command is empty",
            )),
            Some(command) if !editor_exists(&command.program) => issues.push(ConfigIssue::error(
                "general.editor",
                format!("editor program `{}` was not found on PATH", command.program),
            )),
            _ => {}
        }
    }

    issues
}

pub fn has_errors(issues: &[ConfigIssue]) -> bool {
    issues.iter().any(|issue| issue.severity == Severity::Error)
}

pub fn format_validation_report(
    path: &Path,
    exists: bool,
    config: &Config,
    issues: &[ConfigIssue],
) -> String {
    let errors = issues
        .iter()
        .filter(|issue| issue.severity == Severity::Error)
        .count();
    let warnings = issues.len() - errors;
    let mut out = String::new();
    out.push_str(&format!("config: {}\n", path.display()));
    out.push_str(&format!(
        "exists: {}\n",
        if exists {
            "yes"
        } else {
            "no (defaults in use)"
        }
    ));
    out.push_str(&format!("version: {}\n", config.config_version));
    for issue in issues {
        out.push_str(&format!("{}\n", issue.line()));
    }
    if errors == 0 && warnings == 0 {
        out.push_str("config is valid\n");
    } else if errors == 0 {
        out.push_str(&format!(
            "config is valid with {warnings} warning{}\n",
            if warnings == 1 { "" } else { "s" }
        ));
    } else {
        out.push_str(&format!(
            "config validation failed: {errors} error{}, {warnings} warning{}\n",
            if errors == 1 { "" } else { "s" },
            if warnings == 1 { "" } else { "s" }
        ));
    }
    out
}

pub fn unknown_key_issues(contents: &str) -> Vec<ConfigIssue> {
    tipple_config::unknown_config_keys(contents)
        .into_iter()
        .map(|key| ConfigIssue::warning(key, "unknown config key (ignored)"))
        .collect()
}

pub fn redacted_config(config: &Config) -> Config {
    let mut redacted = config.clone();
    for provider in redacted.providers.values_mut() {
        if provider.api_key.is_some() {
            provider.api_key = Some("<redacted>".to_string());
        }
    }
    if redacted.tools.web_search.api_key.is_some() {
        redacted.tools.web_search.api_key = Some("<redacted>".to_string());
    }
    if redacted.issues.github_token.is_some() {
        redacted.issues.github_token = Some("<redacted>".to_string());
    }
    if redacted.issues.linear_api_key.is_some() {
        redacted.issues.linear_api_key = Some("<redacted>".to_string());
    }
    if redacted.sync_server.token.is_some() {
        redacted.sync_server.token = Some("<redacted>".to_string());
    }
    for database in redacted.databases.values_mut() {
        database.url = tipple_tools::db::redact_url(&database.url);
    }
    for server in redacted.mcp.servers.values_mut() {
        if server.bearer_token.is_some() {
            server.bearer_token = Some("<redacted>".to_string());
        }
        for value in server.env.values_mut() {
            *value = "<redacted>".to_string();
        }
        for value in server.headers.values_mut() {
            *value = "<redacted>".to_string();
        }
    }
    redacted
}

pub fn format_config_list(config: &Config) -> String {
    let config = &redacted_config(config);
    let value = match toml::Value::try_from(config) {
        Ok(value) => value,
        Err(err) => return format!("tipple config: {err}\n"),
    };
    let mut entries = Vec::new();
    flatten_config_value(&value, &mut Vec::new(), &mut entries);
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = String::new();
    for (key, value) in entries {
        if value_needs_redaction(&key, &value) {
            out.push_str(&format!("{key} = <redacted>\n"));
        } else {
            out.push_str(&format!("{key} = {value}\n"));
        }
    }
    out
}

pub fn format_config_list_json(config: &Config) -> String {
    let config = &redacted_config(config);
    let value = match toml::Value::try_from(config) {
        Ok(value) => value,
        Err(err) => {
            return format!(
                "{{\"error\": \"{}\"}}\n",
                err.to_string().replace('"', "\\\"")
            )
        }
    };
    let mut entries = Vec::new();
    flatten_config_value(&value, &mut Vec::new(), &mut entries);
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut map = serde_json::Map::new();
    for (key, value) in entries {
        let value = if value_needs_redaction(&key, &value) {
            "<redacted>".to_string()
        } else {
            value
        };
        map.insert(key, serde_json::Value::String(value));
    }
    let mut out = serde_json::to_string_pretty(&serde_json::Value::Object(map))
        .unwrap_or_else(|_| "{}".to_string());
    out.push('\n');
    out
}

pub fn format_validation_json(
    path: &Path,
    exists: bool,
    config: &Config,
    issues: &[ConfigIssue],
) -> String {
    let errors = issues
        .iter()
        .filter(|issue| issue.severity == Severity::Error)
        .count();
    let warnings = issues.len() - errors;
    let issues_json: Vec<serde_json::Value> = issues
        .iter()
        .map(|issue| {
            serde_json::json!({
                "severity": match issue.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                },
                "key": issue.key,
                "message": issue.message,
            })
        })
        .collect();
    let payload = serde_json::json!({
        "config": path.display().to_string(),
        "exists": exists,
        "version": config.config_version,
        "valid": errors == 0,
        "errors": errors,
        "warnings": warnings,
        "issues": issues_json,
    });
    let mut out = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    out.push('\n');
    out
}

pub fn config_value_for_key(config: &Config, key: &str) -> Result<String, String> {
    let value = toml::Value::try_from(config).map_err(|err| err.to_string())?;
    let mut current = &value;
    for segment in key.trim().trim_matches('.').split('.') {
        if segment.is_empty() {
            continue;
        }
        let Some(table) = current.as_table() else {
            return Err(format!("unknown config key `{key}`"));
        };
        let Some(next) = table.get(segment) else {
            return Err(format!("unknown config key `{key}`"));
        };
        current = next;
    }
    if current.is_table() {
        return Err(format!("`{key}` is a table, not a scalar config key"));
    }
    Ok(render_config_value(current))
}

fn flatten_config_value(
    value: &toml::Value,
    path: &mut Vec<String>,
    entries: &mut Vec<(String, String)>,
) {
    if let Some(table) = value.as_table() {
        for (key, child) in table {
            path.push(key.clone());
            flatten_config_value(child, path, entries);
            path.pop();
        }
        return;
    }
    if !path.is_empty() {
        entries.push((path.join("."), render_config_value(value)));
    }
}

fn render_config_value(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => text.clone(),
        toml::Value::Integer(number) => number.to_string(),
        toml::Value::Float(number) => number.to_string(),
        toml::Value::Boolean(value) => value.to_string(),
        toml::Value::Datetime(value) => value.to_string(),
        toml::Value::Array(items) => {
            let rendered: Vec<String> = items.iter().map(render_config_value).collect();
            format!("[{}]", rendered.join(", "))
        }
        toml::Value::Table(_) => String::new(),
    }
}

fn value_needs_redaction(path: &str, value: &str) -> bool {
    if value.is_empty() || !key_is_secret(path) {
        return false;
    }
    if value == "true" || value == "false" {
        return false;
    }
    !value.starts_with('[')
}

fn key_is_secret(path: &str) -> bool {
    let key = path.rsplit('.').next().unwrap_or(path).to_ascii_lowercase();
    key.contains("api_key")
        || key.contains("apikey")
        || key.contains("api-key")
        || key.contains("token")
        || key.contains("password")
        || key.contains("secret")
        || key.contains("credential")
}

pub fn format_config_show(config: &Config) -> String {
    let redacted = redacted_config(config);
    toml::to_string_pretty(&redacted).unwrap_or_else(|_| String::new())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigDiffRow {
    pub key: String,
    pub value: String,
    pub default: String,
    pub source: String,
    pub changed: bool,
}

fn flatten_config_map(config: &Config) -> std::collections::BTreeMap<String, String> {
    let redacted = redacted_config(config);
    let mut entries = Vec::new();
    if let Ok(value) = toml::Value::try_from(&redacted) {
        flatten_config_value(&value, &mut Vec::new(), &mut entries);
    }
    entries
        .into_iter()
        .map(|(key, value)| {
            let value = if value_needs_redaction(&key, &value) {
                "<redacted>".to_string()
            } else {
                value
            };
            (key, value)
        })
        .collect()
}

pub fn config_diff_rows(layers: &[(String, Config)], effective: &Config) -> Vec<ConfigDiffRow> {
    let maps: Vec<std::collections::BTreeMap<String, String>> = layers
        .iter()
        .map(|(_, config)| flatten_config_map(config))
        .collect();
    let defaults = maps.first().cloned().unwrap_or_default();
    let mut rows = Vec::new();
    for (key, value) in flatten_config_map(effective) {
        let mut source = layers
            .first()
            .map(|(label, _)| label.clone())
            .unwrap_or_else(|| "default".to_string());
        for index in 1..maps.len() {
            let current = maps[index].get(&key);
            if current.is_some() && current != maps[index - 1].get(&key) {
                source = layers[index].0.clone();
            }
        }
        let default = defaults.get(&key).cloned().unwrap_or_default();
        let changed = value != default;
        rows.push(ConfigDiffRow {
            key,
            value,
            default,
            source,
            changed,
        });
    }
    rows
}

pub fn format_config_diff(rows: &[ConfigDiffRow]) -> String {
    let mut out = String::new();
    for row in rows {
        if row.changed {
            out.push_str(&format!(
                "{} = {} (default: {}) [{}]\n",
                row.key, row.value, row.default, row.source
            ));
        } else {
            out.push_str(&format!("{} = {} [{}]\n", row.key, row.value, row.source));
        }
    }
    out
}

pub fn format_config_diff_json(
    path: &Path,
    profile: Option<&str>,
    rows: &[ConfigDiffRow],
) -> String {
    let entries: Vec<serde_json::Value> = rows
        .iter()
        .map(|row| {
            serde_json::json!({
                "key": row.key,
                "value": row.value,
                "default": row.default,
                "source": row.source,
                "changed": row.changed,
            })
        })
        .collect();
    let payload = serde_json::json!({
        "config": path.display().to_string(),
        "profile": profile,
        "entries": entries,
    });
    let mut out = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    out.push('\n');
    out
}

pub fn config_diff(
    paths: &tipple_config::Paths,
    cwd: &Path,
    lookup: &dyn Fn(&str) -> Option<String>,
    json: bool,
) -> Result<String, String> {
    let mut layers: Vec<(String, Config)> = vec![("default".to_string(), Config::default())];
    let base = tipple_config::load_from(&paths.config_file).map_err(|err| err.to_string())?;
    layers.push((
        format!("user ({})", paths.config_file.display()),
        base.clone(),
    ));
    let (profile, _) = profiles::resolve_active_profile(&base, cwd, lookup);
    let mut current = base.clone();
    if let Some(name) = profile.as_deref() {
        let profiled =
            profiles::apply_profile(&base, paths, name).map_err(|err| err.to_string())?;
        layers.push((format!("profile:{name}"), profiled.clone()));
        current = profiled;
    }
    if profiles::safe_mode_requested(cwd, lookup) && !current.safe_mode.enabled {
        let mut next = current.clone();
        next.safe_mode.enabled = true;
        layers.push(("safe-mode".to_string(), next.clone()));
        current = next;
    }
    let mut effective = current.clone();
    let policy = effective.policy.clone();
    policy.apply(&mut effective);
    if effective != current {
        layers.push((
            format!("policy:{}", policy.preset.label()),
            effective.clone(),
        ));
    }
    let rows = config_diff_rows(&layers, &effective);
    Ok(if json {
        format_config_diff_json(&paths.config_file, profile.as_deref(), &rows)
    } else {
        format_config_diff(&rows)
    })
}

fn is_unset(value: &str) -> bool {
    let lowered = value.trim().to_ascii_lowercase();
    lowered.is_empty() || lowered == "none" || lowered == "unset"
}

fn parse_bool(key: &str, value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Ok(true),
        "false" | "no" | "off" | "0" => Ok(false),
        _ => Err(format!("{key}: expected true or false, got `{value}`")),
    }
}

fn parse_usize(key: &str, value: &str, minimum: usize) -> Result<usize, String> {
    let parsed: usize = value
        .trim()
        .parse()
        .map_err(|_| format!("{key}: expected an integer, got `{value}`"))?;
    if parsed < minimum {
        return Err(format!("{key}: must be at least {minimum}, got {parsed}"));
    }
    Ok(parsed)
}

fn parse_thresholds(key: &str, value: &str) -> Result<Vec<f64>, String> {
    if is_unset(value) {
        return Ok(vec![0.8]);
    }
    let mut parsed: Vec<f64> = Vec::new();
    for part in value.split(',') {
        let fraction: f64 = part
            .trim()
            .parse()
            .map_err(|_| format!("{key}: expected comma-separated fractions, got `{value}`"))?;
        if !fraction.is_finite() || fraction <= 0.0 || fraction >= 1.0 {
            return Err(format!(
                "{key}: thresholds must be between 0 and 1, got `{part}`"
            ));
        }
        if !parsed
            .iter()
            .any(|existing| (*existing - fraction).abs() < f64::EPSILON)
        {
            parsed.push(fraction);
        }
    }
    if parsed.is_empty() {
        return Err(format!("{key}: expected at least one threshold"));
    }
    if parsed.len() > 8 {
        return Err(format!("{key}: at most 8 thresholds are supported"));
    }
    parsed.sort_by(f64::total_cmp);
    Ok(parsed)
}

fn parse_amount(key: &str, value: &str) -> Result<Option<f64>, String> {
    if is_unset(value) {
        return Ok(None);
    }
    let parsed: f64 = value
        .trim()
        .parse()
        .map_err(|_| format!("{key}: expected a number, got `{value}`"))?;
    if !parsed.is_finite() || parsed <= 0.0 || parsed > 1_000_000.0 {
        return Err(format!(
            "{key}: expected a positive finite amount, got `{value}`"
        ));
    }
    Ok(Some(parsed))
}

pub fn apply_config_set(
    config: &mut Config,
    key: &str,
    value: &str,
    themes: &[&str],
    providers: &[&str],
) -> Result<String, String> {
    let key = key.trim();
    let value = value.trim();
    match key {
        "general.model" | "general.default_model" => {
            if is_unset(value) {
                config.general.default_model = None;
                Ok("general.default_model = (unset)".to_string())
            } else {
                config.general.default_model = Some(value.to_string());
                Ok(format!("general.default_model = {value}"))
            }
        }
        "general.default_provider" => {
            if is_unset(value) {
                config.general.default_provider = None;
                Ok("general.default_provider = (unset)".to_string())
            } else if !provider_known(providers, value) {
                Err(format!(
                    "general.default_provider: unknown provider `{value}` (known: {})",
                    providers.join(", ")
                ))
            } else {
                config.general.default_provider = Some(value.to_ascii_lowercase());
                Ok(format!(
                    "general.default_provider = {}",
                    value.to_ascii_lowercase()
                ))
            }
        }
        "general.theme" | "tui.theme" => {
            if !theme_known(themes, value) {
                Err(format!(
                    "general.theme: unknown theme `{value}` (available: {})",
                    themes.join(", ")
                ))
            } else {
                let theme = value.to_ascii_lowercase();
                config.general.theme = theme.clone();
                Ok(format!("general.theme = {theme}"))
            }
        }
        "remote.target" => {
            let lowered = value.to_ascii_lowercase();
            if !matches!(
                lowered.as_str(),
                "local" | "docker" | "devcontainer" | "ssh"
            ) {
                Err(format!(
                    "remote.target: expected local, docker, devcontainer, or ssh, got `{value}`"
                ))
            } else {
                config.remote.target = lowered.clone();
                Ok(format!("remote.target = {lowered}"))
            }
        }
        "remote.workspace" => {
            if is_unset(value) {
                config.remote.workspace = None;
                Ok("remote.workspace = (unset)".to_string())
            } else {
                config.remote.workspace = Some(value.to_string());
                Ok(format!("remote.workspace = {value}"))
            }
        }
        "remote.docker.image" => {
            if is_unset(value) {
                config.remote.docker.image = None;
                Ok("remote.docker.image = (unset)".to_string())
            } else {
                config.remote.docker.image = Some(value.to_string());
                Ok(format!("remote.docker.image = {value}"))
            }
        }
        "remote.docker.container" => {
            if is_unset(value) {
                config.remote.docker.container = None;
                Ok("remote.docker.container = (unset)".to_string())
            } else {
                config.remote.docker.container = Some(value.to_string());
                Ok(format!("remote.docker.container = {value}"))
            }
        }
        "remote.docker.workdir" => {
            if value.trim().is_empty() {
                Err("remote.docker.workdir: must not be empty".to_string())
            } else {
                config.remote.docker.workdir = value.to_string();
                Ok(format!("remote.docker.workdir = {value}"))
            }
        }
        "remote.docker.network" => {
            if is_unset(value) {
                config.remote.docker.network = None;
                Ok("remote.docker.network = (unset)".to_string())
            } else {
                config.remote.docker.network = Some(value.to_string());
                Ok(format!("remote.docker.network = {value}"))
            }
        }
        "remote.ssh.host" => {
            if is_unset(value) {
                config.remote.ssh.host = None;
                Ok("remote.ssh.host = (unset)".to_string())
            } else {
                config.remote.ssh.host = Some(value.to_string());
                Ok(format!("remote.ssh.host = {value}"))
            }
        }
        "remote.ssh.user" => {
            if is_unset(value) {
                config.remote.ssh.user = None;
                Ok("remote.ssh.user = (unset)".to_string())
            } else {
                config.remote.ssh.user = Some(value.to_string());
                Ok(format!("remote.ssh.user = {value}"))
            }
        }
        "remote.ssh.port" => {
            if is_unset(value) {
                config.remote.ssh.port = None;
                Ok("remote.ssh.port = (unset)".to_string())
            } else {
                let port: u16 = value.trim().parse().map_err(|_| {
                    format!("remote.ssh.port: expected a port number, got `{value}`")
                })?;
                if port == 0 {
                    return Err("remote.ssh.port: must be between 1 and 65535".to_string());
                }
                config.remote.ssh.port = Some(port);
                Ok(format!("remote.ssh.port = {port}"))
            }
        }
        "remote.ssh.identity" => {
            if is_unset(value) {
                config.remote.ssh.identity = None;
                Ok("remote.ssh.identity = (unset)".to_string())
            } else {
                config.remote.ssh.identity = Some(value.to_string());
                Ok(format!("remote.ssh.identity = {value}"))
            }
        }
        "remote.ssh.remote_root" => {
            if value.trim().is_empty() {
                Err("remote.ssh.remote_root: must not be empty".to_string())
            } else {
                config.remote.ssh.remote_root = value.to_string();
                Ok(format!("remote.ssh.remote_root = {value}"))
            }
        }
        "remote.ssh.sync" => {
            let parsed = parse_bool(key, value)?;
            config.remote.ssh.sync = parsed;
            Ok(format!("remote.ssh.sync = {parsed}"))
        }
        "semantic_search.backend" => {
            let lowered = value.to_ascii_lowercase();
            if !matches!(lowered.as_str(), "auto" | "fallback" | "ollama" | "openai") {
                Err(format!(
                    "semantic_search.backend: expected auto, fallback, ollama, or openai, got `{value}`"
                ))
            } else {
                config.semantic_search.backend = lowered.clone();
                Ok(format!("semantic_search.backend = {lowered}"))
            }
        }
        "semantic_search.base_url" => {
            if is_unset(value) {
                config.semantic_search.base_url = None;
                Ok("semantic_search.base_url = (unset)".to_string())
            } else {
                config.semantic_search.base_url = Some(value.to_string());
                Ok(format!("semantic_search.base_url = {value}"))
            }
        }
        "semantic_search.model" => {
            if is_unset(value) {
                config.semantic_search.model = None;
                Ok("semantic_search.model = (unset)".to_string())
            } else {
                config.semantic_search.model = Some(value.to_string());
                Ok(format!("semantic_search.model = {value}"))
            }
        }
        "semantic_search.max_results" => {
            let parsed = parse_usize(key, value, 1)?;
            config.semantic_search.max_results = parsed;
            Ok(format!("semantic_search.max_results = {parsed}"))
        }
        "semantic_search.chunk_lines" => {
            let parsed = parse_usize(key, value, 5)?;
            config.semantic_search.chunk_lines = parsed;
            Ok(format!("semantic_search.chunk_lines = {parsed}"))
        }
        "general.editor" => {
            if is_unset(value) {
                config.general.editor = None;
                Ok("general.editor = (unset)".to_string())
            } else if EditorCommand::from_setting(value).is_none() {
                Err("general.editor: expected an editor command".to_string())
            } else {
                config.general.editor = Some(value.to_string());
                Ok(format!("general.editor = {value}"))
            }
        }
        "general.check_for_updates" => {
            let parsed = parse_bool(key, value)?;
            config.general.check_for_updates = parsed;
            Ok(format!("general.check_for_updates = {parsed}"))
        }
        "general.offline" => {
            let parsed = parse_bool(key, value)?;
            config.general.offline = parsed;
            Ok(format!("general.offline = {parsed}"))
        }
        "general.update_channel" => {
            let lowered = value.to_ascii_lowercase();
            if !matches!(lowered.as_str(), "stable" | "beta" | "nightly") {
                return Err(format!(
                    "general.update_channel: expected stable, beta, or nightly, got `{value}`"
                ));
            }
            config.general.update_channel = lowered.clone();
            Ok(format!("general.update_channel = {lowered}"))
        }
        "general.max_concurrent" => {
            let parsed = parse_usize(key, value, 1)?;
            config.general.max_concurrent = parsed;
            Ok(format!("general.max_concurrent = {parsed}"))
        }
        "general.log_level" => {
            if is_unset(value) {
                config.general.log_level = None;
                Ok("general.log_level = (unset)".to_string())
            } else {
                let lowered = value.to_ascii_lowercase();
                if !matches!(
                    lowered.as_str(),
                    "error" | "warn" | "info" | "debug" | "off"
                ) {
                    return Err(format!(
                        "general.log_level: expected error, warn, info, debug, or off, got `{value}`"
                    ));
                }
                config.general.log_level = Some(lowered.clone());
                Ok(format!("general.log_level = {lowered}"))
            }
        }
        "general.log_file" => {
            if is_unset(value) {
                config.general.log_file = None;
                Ok("general.log_file = (unset)".to_string())
            } else {
                config.general.log_file = Some(value.to_string());
                Ok(format!("general.log_file = {value}"))
            }
        }
        "budget.session_usd" => {
            let parsed = parse_amount(key, value)?;
            config.budget.session_usd = parsed;
            Ok(format!(
                "budget.session_usd = {}",
                parsed
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "(unset)".to_string())
            ))
        }
        "budget.daily_usd" => {
            let parsed = parse_amount(key, value)?;
            config.budget.daily_usd = parsed;
            Ok(format!(
                "budget.daily_usd = {}",
                parsed
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "(unset)".to_string())
            ))
        }
        "budget.ask_at" => {
            if is_unset(value) {
                config.budget.ask_at = None;
                Ok("budget.ask_at = (unset)".to_string())
            } else {
                let parsed = parse_thresholds(key, value)?;
                if parsed.len() != 1 {
                    return Err(format!("{key}: expected a single fraction between 0 and 1"));
                }
                config.budget.ask_at = Some(parsed[0]);
                Ok(format!("budget.ask_at = {}", parsed[0]))
            }
        }
        "budget.warn_at" => {
            let parsed = parse_thresholds(key, value)?;
            let display = parsed
                .iter()
                .map(|fraction| fraction.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            config.budget.warn_at = parsed;
            Ok(format!("budget.warn_at = {display}"))
        }
        "compaction.enabled" => {
            let parsed = parse_bool(key, value)?;
            config.compaction.enabled = parsed;
            Ok(format!("compaction.enabled = {parsed}"))
        }
        "compaction.threshold" => {
            let parsed: f64 = value
                .trim()
                .parse()
                .map_err(|_| format!("{key}: expected a number between 0 and 1, got `{value}`"))?;
            if !parsed.is_finite() || parsed <= 0.0 || parsed > 1.0 {
                return Err(format!(
                    "{key}: expected a number between 0 and 1, got `{value}`"
                ));
            }
            config.compaction.threshold = parsed;
            Ok(format!("compaction.threshold = {parsed}"))
        }
        "compaction.keep_recent_turns" => {
            let parsed = parse_usize(key, value, 0)?;
            config.compaction.keep_recent_turns = parsed;
            Ok(format!("compaction.keep_recent_turns = {parsed}"))
        }
        "policy.preset" => {
            let parsed = tipple_config::PolicyPreset::parse(value)
                .ok_or_else(|| format!("invalid value for {key}: use strict, balanced, or yolo"))?;
            config.policy.preset = parsed;
            Ok(format!("policy.preset = {}", parsed.label()))
        }
        "audit.enabled" => {
            let parsed = parse_bool(key, value)?;
            config.audit.enabled = parsed;
            Ok(format!("audit.enabled = {parsed}"))
        }
        "audit.path" => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                config.audit.path = None;
                Ok("audit.path = (unset)".to_string())
            } else {
                config.audit.path = Some(trimmed.to_string());
                Ok(format!("audit.path = {trimmed}"))
            }
        }
        "subagents.enabled" => {
            let parsed = parse_bool(key, value)?;
            config.subagents.enabled = parsed;
            Ok(format!("subagents.enabled = {parsed}"))
        }
        "subagents.max_turns" => {
            let parsed = parse_usize(key, value, 1)?;
            config.subagents.max_turns = parsed;
            Ok(format!("subagents.max_turns = {parsed}"))
        }
        "subagents.max_parallel" => {
            let parsed = parse_usize(key, value, 1)?;
            config.subagents.max_parallel = parsed;
            Ok(format!("subagents.max_parallel = {parsed}"))
        }
        "subagents.timeout_secs" => {
            let parsed = parse_usize(key, value, 1)?;
            config.subagents.timeout_secs = parsed as u64;
            Ok(format!("subagents.timeout_secs = {parsed}"))
        }
        "review.enabled" => {
            let parsed = parse_bool(key, value)?;
            config.review.enabled = parsed;
            Ok(format!("review.enabled = {parsed}"))
        }
        "review.auto_approve" => {
            let parsed = parse_bool(key, value)?;
            config.review.auto_approve = parsed;
            Ok(format!("review.auto_approve = {parsed}"))
        }
        "review.context_lines" => {
            let parsed = parse_usize(key, value, 0)?;
            config.review.context_lines = parsed;
            Ok(format!("review.context_lines = {parsed}"))
        }
        "long_session.enabled" => {
            let parsed = parse_bool(key, value)?;
            config.long_session.enabled = parsed;
            Ok(format!("long_session.enabled = {parsed}"))
        }
        "long_session.start_at" => {
            config.long_session.start_at = value.trim().to_string();
            Ok(format!(
                "long_session.start_at = {}",
                config.long_session.start_at
            ))
        }
        "long_session.min_duration_secs" => {
            let parsed = parse_usize(key, value, 0)? as u64;
            config.long_session.min_duration_secs = parsed;
            Ok(format!("long_session.min_duration_secs = {parsed}"))
        }
        "long_session.max_duration_secs" => {
            let parsed = parse_usize(key, value, 1)? as u64;
            config.long_session.max_duration_secs = parsed;
            Ok(format!("long_session.max_duration_secs = {parsed}"))
        }
        "long_session.tick_secs" => {
            let parsed = parse_usize(key, value, 0)? as u64;
            config.long_session.tick_secs = parsed;
            Ok(format!("long_session.tick_secs = {parsed}"))
        }
        "long_session.check_in_every_secs" => {
            let parsed = parse_usize(key, value, 1)? as u64;
            config.long_session.check_in_every_secs = parsed;
            Ok(format!("long_session.check_in_every_secs = {parsed}"))
        }
        "long_session.max_idle_ticks" => {
            let parsed = parse_usize(key, value, 0)?;
            config.long_session.max_idle_ticks = parsed;
            Ok(format!("long_session.max_idle_ticks = {parsed}"))
        }
        "long_session.max_error_ticks" => {
            let parsed = parse_usize(key, value, 0)?;
            config.long_session.max_error_ticks = parsed;
            Ok(format!("long_session.max_error_ticks = {parsed}"))
        }
        "pr_review.enabled" => {
            let parsed = parse_bool(key, value)?;
            config.pr_review.enabled = parsed;
            Ok(format!("pr_review.enabled = {parsed}"))
        }
        "pr_review.auto_apply" => {
            let parsed = parse_bool(key, value)?;
            config.pr_review.auto_apply = parsed;
            Ok(format!("pr_review.auto_apply = {parsed}"))
        }
        "pr_review.max_comments" => {
            let parsed = parse_usize(key, value, 0)?;
            config.pr_review.max_comments = parsed;
            Ok(format!("pr_review.max_comments = {parsed}"))
        }
        "pr_review.ignore_resolved" => {
            let parsed = parse_bool(key, value)?;
            config.pr_review.ignore_resolved = parsed;
            Ok(format!("pr_review.ignore_resolved = {parsed}"))
        }
        "pr_review.request_review" => {
            let parsed = parse_bool(key, value)?;
            config.pr_review.request_review = parsed;
            Ok(format!("pr_review.request_review = {parsed}"))
        }
        "pr_review.ignore_users" => {
            let patterns: Vec<String> = value
                .split(',')
                .map(str::trim)
                .filter(|pattern| !pattern.is_empty() && *pattern != "none")
                .map(str::to_string)
                .collect();
            config.pr_review.ignore_users = patterns.clone();
            Ok(format!("pr_review.ignore_users = {}", patterns.join(", ")))
        }
        "ci_watch.enabled" => {
            let parsed = parse_bool(key, value)?;
            config.ci_watch.enabled = parsed;
            Ok(format!("ci_watch.enabled = {parsed}"))
        }
        "telemetry.enabled" => {
            let parsed = parse_bool(key, value)?;
            config.telemetry.enabled = parsed;
            Ok(format!("telemetry.enabled = {parsed}"))
        }
        "safe_mode.enabled" => {
            let parsed = parse_bool(key, value)?;
            config.safe_mode.enabled = parsed;
            Ok(format!("safe_mode.enabled = {parsed}"))
        }
        "ci_watch.auto_push_fixes" => {
            let parsed = parse_bool(key, value)?;
            config.ci_watch.auto_push_fixes = parsed;
            Ok(format!("ci_watch.auto_push_fixes = {parsed}"))
        }
        "ci_watch.poll_interval_secs" => {
            let parsed = parse_usize(key, value, 0)? as u64;
            config.ci_watch.poll_interval_secs = parsed;
            Ok(format!("ci_watch.poll_interval_secs = {parsed}"))
        }
        "ci_watch.max_attempts" => {
            let parsed = parse_usize(key, value, 0)?;
            config.ci_watch.max_attempts = parsed;
            Ok(format!("ci_watch.max_attempts = {parsed}"))
        }
        "ci_watch.react_to" => {
            let conclusions: Vec<String> = value
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty() && *item != "none")
                .map(|item| item.to_ascii_lowercase())
                .collect();
            config.ci_watch.react_to = conclusions.clone();
            Ok(format!("ci_watch.react_to = {}", conclusions.join(", ")))
        }
        "ci_watch.fix_command" => {
            if is_unset(value) {
                config.ci_watch.fix_command = None;
                Ok("ci_watch.fix_command = (unset)".to_string())
            } else {
                config.ci_watch.fix_command = Some(value.trim().to_string());
                Ok(format!("ci_watch.fix_command = {}", value.trim()))
            }
        }
        "issues.provider" => {
            let provider = value.trim().to_ascii_lowercase();
            if !matches!(provider.as_str(), "github" | "linear") {
                return Err(format!("{key}: expected github or linear, got `{value}`"));
            }
            config.issues.provider = provider.clone();
            Ok(format!("issues.provider = {provider}"))
        }
        "issues.repo" => {
            if is_unset(value) {
                config.issues.repo = None;
                Ok("issues.repo = (unset)".to_string())
            } else {
                config.issues.repo = Some(value.trim().to_string());
                Ok(format!("issues.repo = {}", value.trim()))
            }
        }
        "issues.github_token" => {
            if is_unset(value) {
                config.issues.github_token = None;
                Ok("issues.github_token = (unset)".to_string())
            } else {
                config.issues.github_token = Some(value.trim().to_string());
                Ok("issues.github_token = <redacted>".to_string())
            }
        }
        "issues.linear_api_key" => {
            if is_unset(value) {
                config.issues.linear_api_key = None;
                Ok("issues.linear_api_key = (unset)".to_string())
            } else {
                config.issues.linear_api_key = Some(value.trim().to_string());
                Ok("issues.linear_api_key = <redacted>".to_string())
            }
        }
        "issues.linear_team_id" => {
            if is_unset(value) {
                config.issues.linear_team_id = None;
                Ok("issues.linear_team_id = (unset)".to_string())
            } else {
                config.issues.linear_team_id = Some(value.trim().to_string());
                Ok(format!("issues.linear_team_id = {}", value.trim()))
            }
        }
        "issues.labels" => {
            let labels: Vec<String> = value
                .split(',')
                .map(str::trim)
                .filter(|label| !label.is_empty() && *label != "none")
                .map(str::to_string)
                .collect();
            config.issues.labels = labels.clone();
            Ok(format!("issues.labels = {}", labels.join(", ")))
        }
        "issues.triage.assignees" => {
            let assignees: Vec<String> = value
                .split(',')
                .map(str::trim)
                .filter(|assignee| !assignee.is_empty() && *assignee != "none")
                .map(str::to_string)
                .collect();
            config.issues.triage.assignees = assignees.clone();
            Ok(format!(
                "issues.triage.assignees = {}",
                assignees.join(", ")
            ))
        }
        "issues.triage.duplicate_threshold" => {
            let parsed: f64 = value
                .trim()
                .parse()
                .map_err(|_| format!("{key}: expected a number between 0 and 1, got `{value}`"))?;
            if !parsed.is_finite() || !(0.0..=1.0).contains(&parsed) {
                return Err(format!(
                    "{key}: expected a number between 0 and 1, got `{value}`"
                ));
            }
            config.issues.triage.duplicate_threshold = parsed;
            Ok(format!("issues.triage.duplicate_threshold = {parsed}"))
        }
        "issues.triage.comment" => {
            let parsed = parse_bool(key, value)?;
            config.issues.triage.comment = parsed;
            Ok(format!("issues.triage.comment = {parsed}"))
        }
        "issues.triage.limit" => {
            let parsed = parse_usize(key, value, 0)?;
            config.issues.triage.limit = parsed;
            Ok(format!("issues.triage.limit = {parsed}"))
        }
        "commit.scan_secrets" => {
            let parsed: bool = value
                .trim()
                .parse()
                .map_err(|_| format!("{key}: expected true or false, got `{value}`"))?;
            config.commit.scan_secrets = parsed;
            Ok(format!("commit.scan_secrets = {parsed}"))
        }
        "commit.allow_secrets" => {
            let parsed: bool = value
                .trim()
                .parse()
                .map_err(|_| format!("{key}: expected true or false, got `{value}`"))?;
            config.commit.allow_secrets = parsed;
            Ok(format!("commit.allow_secrets = {parsed}"))
        }
        "commit.stage_all" => {
            let parsed: bool = value
                .trim()
                .parse()
                .map_err(|_| format!("{key}: expected true or false, got `{value}`"))?;
            config.commit.stage_all = parsed;
            Ok(format!("commit.stage_all = {parsed}"))
        }
        "commit.sign" => {
            let parsed: bool = value
                .trim()
                .parse()
                .map_err(|_| format!("{key}: expected true or false, got `{value}`"))?;
            config.commit.sign = parsed;
            Ok(format!("commit.sign = {parsed}"))
        }
        "sessions.auto_prune_days" => {
            if is_unset(value) {
                config.sessions.auto_prune_days = None;
                Ok("sessions.auto_prune_days = (unset)".to_string())
            } else {
                let parsed: u64 = value
                    .trim()
                    .parse()
                    .map_err(|_| format!("{key}: expected an integer, got `{value}`"))?;
                if parsed == 0 {
                    return Err(format!("{key}: must be at least 1, got 0"));
                }
                config.sessions.auto_prune_days = Some(parsed);
                Ok(format!("sessions.auto_prune_days = {parsed}"))
            }
        }
        "tools.default" => {
            let permission = match value.to_ascii_lowercase().as_str() {
                "allow" => Permission::Allow,
                "ask" => Permission::Ask,
                "deny" => Permission::Deny,
                _ => {
                    return Err(format!(
                        "tools.default: expected allow, ask, or deny, got `{value}`"
                    ));
                }
            };
            config.tools.default = permission;
            Ok(format!("tools.default = {}", value.to_ascii_lowercase()))
        }
        _ => {
            if let Some(action) = key.strip_prefix("keys.") {
                let action = action.trim();
                if action == "preset" {
                    let requested = value.trim().to_ascii_lowercase();
                    if requested != "default" && preset(&requested).is_none() {
                        let names: Vec<&str> = PRESETS.iter().map(|preset| preset.name).collect();
                        return Err(format!(
                            "keys.preset: unknown preset `{value}` (available: {}, default)",
                            names.join(", ")
                        ));
                    }
                    config.keys.insert("preset".to_string(), requested.clone());
                    return Ok(format!("keys.preset = {requested}"));
                }
                let spec = ACTIONS
                    .iter()
                    .find(|spec| spec.name == action)
                    .ok_or_else(|| {
                        let names: Vec<&str> = ACTIONS.iter().map(|spec| spec.name).collect();
                        format!("{key}: unknown action (available: {})", names.join(", "))
                    })?;
                let chord = Chord::parse(value)
                    .map_err(|err| format!("{key}: invalid key chord: {err}"))?;
                let display = chord.display();
                let mut candidate_keys = config.keys.clone();
                candidate_keys.insert(spec.name.to_string(), display.clone());
                let candidate = Keymap::from_config(&candidate_keys);
                if !candidate.warnings.is_empty() {
                    let relevant: Vec<&str> = candidate
                        .warnings
                        .iter()
                        .filter(|warning| {
                            warning.contains(spec.name) || warning.contains("conflicts")
                        })
                        .map(String::as_str)
                        .collect();
                    if !relevant.is_empty() {
                        return Err(format!("keys.{action}: {}", relevant.join("; ")));
                    }
                }
                config.keys.insert(spec.name.to_string(), display.clone());
                Ok(format!("keys.{} = {display}", spec.name))
            } else {
                Err(format!("unknown config key `{key}`"))
            }
        }
    }
}

pub fn project_policy_preset_path(cwd: &Path) -> Option<std::path::PathBuf> {
    let path = tipple_config::find_project_policy(cwd)?;
    let contents = std::fs::read_to_string(&path).ok()?;
    let overlay = tipple_config::parse_policy_overlay(&contents).ok()?;
    overlay.preset.map(|_| path)
}

pub fn set_project_policy_preset(path: &Path, preset: &str) -> Result<(), String> {
    let contents = std::fs::read_to_string(path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    let mut document: toml::Value = toml::from_str(&contents).map_err(|err| err.to_string())?;
    let Some(root) = document.as_table_mut() else {
        return Err("project policy must be a TOML table".to_string());
    };
    if !root.contains_key("policy") {
        root.insert("policy".to_string(), toml::Value::Table(toml::Table::new()));
    }
    let Some(policy) = root.get_mut("policy") else {
        return Err("project policy is missing [policy]".to_string());
    };
    let Some(policy_table) = policy.as_table_mut() else {
        return Err("project policy must be a TOML table under [policy]".to_string());
    };
    policy_table.insert(
        "preset".to_string(),
        toml::Value::String(preset.to_string()),
    );
    let rendered = toml::to_string_pretty(&document).map_err(|err| err.to_string())?;
    std::fs::write(path, rendered).map_err(|err| format!("cannot write {}: {err}", path.display()))
}

fn profile_error(message: String) -> Output {
    Output {
        stdout: String::new(),
        stderr: format!("tipple config profile: {message}\n"),
        code: 1,
    }
}

fn profile_ok(stdout: String) -> Output {
    Output {
        stdout,
        stderr: String::new(),
        code: 0,
    }
}

fn update_profile_scalar(
    path: &Path,
    key: &str,
    value: &str,
    themes: &[&str],
    providers: &[&str],
) -> Result<String, String> {
    update_sparse_config(path, key, value, themes, providers, true, "profile")
}

pub fn update_user_config(
    path: &Path,
    key: &str,
    value: &str,
    themes: &[&str],
    providers: &[&str],
) -> Result<String, String> {
    update_sparse_config(path, key, value, themes, providers, false, "config")
}

pub fn unset_config_key(path: &Path, key: &str, json: bool) -> Output {
    let key = key.trim();
    let segments: Vec<String> = key
        .split('.')
        .map(str::trim)
        .filter(|segment| !segment.is_empty())
        .map(str::to_string)
        .collect();
    if segments.is_empty() {
        return unset_output(json, key, false, Some("config key is empty"), path);
    }
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return unset_output(
                json,
                key,
                false,
                Some(&format!("{} does not exist", path.display())),
                path,
            );
        }
        Err(err) => {
            return unset_output(
                json,
                key,
                false,
                Some(&format!("{}: {err}", path.display())),
                path,
            );
        }
    };
    let mut root: toml::Value = match toml::from_str(&contents) {
        Ok(value) => value,
        Err(err) => {
            return unset_output(
                json,
                key,
                false,
                Some(&format!("{}: {err}", path.display())),
                path,
            );
        }
    };
    if !remove_toml_path(&mut root, &segments) {
        return unset_output(
            json,
            key,
            false,
            Some(&format!("`{key}` is not set in {}", path.display())),
            path,
        );
    }
    let rendered = match toml::to_string_pretty(&root) {
        Ok(rendered) => rendered,
        Err(err) => return unset_output(json, key, false, Some(&err.to_string()), path),
    };
    if let Err(err) = std::fs::write(path, rendered) {
        return unset_output(
            json,
            key,
            false,
            Some(&format!("{}: {err}", path.display())),
            path,
        );
    }
    unset_output(json, key, true, None, path)
}

fn unset_output(json: bool, key: &str, removed: bool, error: Option<&str>, path: &Path) -> Output {
    if json {
        let mut payload = serde_json::json!({
            "key": key,
            "removed": removed,
            "path": path.display().to_string(),
        });
        if let Some(error) = error {
            payload["error"] = serde_json::Value::String(error.to_string());
        }
        return Output {
            stdout: format!(
                "{}\n",
                serde_json::to_string_pretty(&payload).unwrap_or_default()
            ),
            stderr: String::new(),
            code: if removed { 0 } else { 1 },
        };
    }
    match error {
        Some(error) => Output {
            stdout: String::new(),
            stderr: format!("tipple config unset: {error}\n"),
            code: 1,
        },
        None => Output::ok(format!("{key} = (unset)\n")),
    }
}

fn update_sparse_config(
    path: &Path,
    key: &str,
    value: &str,
    themes: &[&str],
    providers: &[&str],
    clear_profile: bool,
    label: &str,
) -> Result<String, String> {
    let before = tipple_config::load_from(path).map_err(|err| err.to_string())?;
    let contents = match std::fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
    };
    let mut overlay: toml::Value = if contents.trim().is_empty() {
        toml::Value::Table(toml::Table::new())
    } else {
        toml::from_str(&contents).map_err(|err| err.to_string())?
    };
    if !overlay.is_table() {
        return Err(format!("{label} must be a TOML table"));
    }
    let mut after = before.clone();
    let changed = apply_config_set(&mut after, key, value, themes, providers)?;
    if clear_profile {
        after.general.profile = None;
    }
    let before_value = toml::Value::try_from(&before).map_err(|err| err.to_string())?;
    let after_value = toml::Value::try_from(&after).map_err(|err| err.to_string())?;
    let mut changes = Vec::new();
    collect_toml_changes(&before_value, &after_value, &mut Vec::new(), &mut changes);
    for (change_path, new_value) in changes {
        match new_value {
            Some(value) => set_toml_path(&mut overlay, &change_path, value),
            None => {
                remove_toml_path(&mut overlay, &change_path);
            }
        }
    }
    let rendered = toml::to_string_pretty(&overlay).map_err(|err| err.to_string())?;
    std::fs::write(path, rendered)
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    Ok(changed)
}

fn collect_toml_changes(
    before: &toml::Value,
    after: &toml::Value,
    path: &mut Vec<String>,
    changes: &mut Vec<(Vec<String>, Option<toml::Value>)>,
) {
    match (before, after) {
        (toml::Value::Table(before_table), toml::Value::Table(after_table)) => {
            for (key, before_value) in before_table {
                match after_table.get(key) {
                    Some(after_value) if after_value != before_value => {
                        path.push(key.clone());
                        collect_toml_changes(before_value, after_value, path, changes);
                        path.pop();
                    }
                    None => {
                        let mut removed = path.clone();
                        removed.push(key.clone());
                        changes.push((removed, None));
                    }
                    _ => {}
                }
            }
            for (key, after_value) in after_table {
                if !before_table.contains_key(key) {
                    let mut added = path.clone();
                    added.push(key.clone());
                    changes.push((added, Some(after_value.clone())));
                }
            }
        }
        _ if before != after => changes.push((path.clone(), Some(after.clone()))),
        _ => {}
    }
}

fn set_toml_path(root: &mut toml::Value, path: &[String], value: toml::Value) {
    let Some((last, parents)) = path.split_last() else {
        *root = value;
        return;
    };
    let mut current = root;
    for key in parents {
        if !current.is_table() {
            *current = toml::Value::Table(toml::Table::new());
        }
        let Some(table) = current.as_table_mut() else {
            return;
        };
        if !table.contains_key(key) {
            table.insert(key.clone(), toml::Value::Table(toml::Table::new()));
        }
        let Some(next) = table.get_mut(key) else {
            return;
        };
        current = next;
    }
    if !current.is_table() {
        *current = toml::Value::Table(toml::Table::new());
    }
    if let Some(table) = current.as_table_mut() {
        table.insert(last.clone(), value);
    }
}

fn remove_toml_path(root: &mut toml::Value, path: &[String]) -> bool {
    let Some((last, parents)) = path.split_last() else {
        return false;
    };
    let mut current = root;
    for key in parents {
        let Some(next) = current.as_table_mut().and_then(|table| table.get_mut(key)) else {
            return false;
        };
        current = next;
    }
    match current.as_table_mut() {
        Some(table) => table.remove(last).is_some(),
        None => false,
    }
}

pub fn profile_command(action: Option<ProfileAction>) -> Output {
    let paths = tipple_config::paths();
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let base = match tipple_config::load_from(&paths.config_file) {
        Ok(config) => config,
        Err(err) => return profile_error(err.to_string()),
    };
    let active = tipple_config::load_detailed_from(&paths, &cwd, &|key| std::env::var(key).ok())
        .ok()
        .and_then(|loaded| loaded.profile);
    match action {
        None | Some(ProfileAction::List) => {
            let names = profiles::list_profiles(&paths);
            if names.is_empty() {
                return profile_ok(
                    "no profiles configured (create one with `tipple config profile create <name>`)\n"
                        .to_string(),
                );
            }
            let mut out = String::new();
            for name in names {
                let marker = if active.as_deref() == Some(name.as_str()) {
                    "*"
                } else {
                    " "
                };
                out.push_str(&format!(
                    "{marker} {name} ({})\n",
                    profiles::profile_path(&paths, &name).display()
                ));
            }
            profile_ok(out)
        }
        Some(ProfileAction::Show { name }) => {
            if !profiles::valid_profile_name(&name) {
                return profile_error(format!("invalid profile name `{name}`"));
            }
            let path = profiles::profile_path(&paths, &name);
            match std::fs::read_to_string(&path) {
                Ok(contents) => profile_ok(contents),
                Err(err) => profile_error(format!("cannot read {}: {err}", path.display())),
            }
        }
        Some(ProfileAction::Create { name, force }) => {
            if !profiles::valid_profile_name(&name) {
                return profile_error(format!(
                    "invalid profile name `{name}` (use letters, digits, `-`, or `_`)"
                ));
            }
            let path = profiles::profile_path(&paths, &name);
            if path.exists() && !force {
                return profile_error(format!(
                    "profile `{name}` already exists at {} (pass --force to overwrite)",
                    path.display()
                ));
            }
            let detailed = match tipple_config::load_detailed_from(&paths, &cwd, &|key| {
                std::env::var(key).ok()
            }) {
                Ok(loaded) => loaded,
                Err(err) => return profile_error(err.to_string()),
            };
            let mut snapshot = detailed.config;
            snapshot.general.profile = None;
            match profiles::save_profile(&paths, &name, &snapshot) {
                Ok(saved) => profile_ok(format!("created profile {name} at {}\n", saved.display())),
                Err(err) => profile_error(err.to_string()),
            }
        }
        Some(ProfileAction::Use { name, global }) => {
            if let Err(err) = profiles::apply_profile(&base, &paths, &name) {
                return profile_error(err.to_string());
            }
            if global {
                let mut updated = base;
                updated.general.profile = Some(name.clone());
                if let Err(err) = tipple_config::save_to(&updated, &paths.config_file) {
                    return profile_error(err.to_string());
                }
                let cleared = profiles::clear_project_profile(&cwd).unwrap_or(false);
                let suffix = if cleared {
                    " (cleared the project override in .tippletree/profile)"
                } else {
                    ""
                };
                profile_ok(format!("default profile set to {name}{suffix}\n"))
            } else {
                match profiles::write_project_profile(&cwd, &name) {
                    Ok(path) => profile_ok(format!(
                        "active profile for this project: {name} ({})\n",
                        path.display()
                    )),
                    Err(err) => profile_error(format!("failed to write project profile: {err}")),
                }
            }
        }
        Some(ProfileAction::Off { global }) => {
            if global {
                let mut updated = base;
                let had = updated.general.profile.take().is_some();
                if let Err(err) = tipple_config::save_to(&updated, &paths.config_file) {
                    return profile_error(err.to_string());
                }
                if had {
                    profile_ok("default profile cleared\n".to_string())
                } else {
                    profile_ok("no default profile was set\n".to_string())
                }
            } else {
                match profiles::clear_project_profile(&cwd) {
                    Ok(true) => profile_ok(format!(
                        "cleared the project profile in {}\n",
                        cwd.join(profiles::PROJECT_DIR)
                            .join(profiles::PROJECT_PROFILE_FILE)
                            .display()
                    )),
                    Ok(false) => profile_ok("no project profile was set\n".to_string()),
                    Err(err) => profile_error(format!("failed to clear project profile: {err}")),
                }
            }
        }
        Some(ProfileAction::Delete { name }) => {
            if !profiles::valid_profile_name(&name) {
                return profile_error(format!("invalid profile name `{name}`"));
            }
            let path = profiles::profile_path(&paths, &name);
            if let Err(err) = std::fs::remove_file(&path) {
                return profile_error(format!("cannot delete {}: {err}", path.display()));
            }
            let mut cleared_project = false;
            for candidate in profiles::project_profile_candidates(&cwd) {
                if profiles::read_project_profile(&candidate).as_deref() == Some(name.as_str()) {
                    match std::fs::remove_file(&candidate) {
                        Ok(()) => cleared_project = true,
                        Err(err) => {
                            return profile_error(format!(
                                "deleted profile {name}, but could not clear {}: {err}",
                                candidate.display()
                            ));
                        }
                    }
                }
            }
            let mut cleared_global = false;
            if base.general.profile.as_deref() == Some(name.as_str()) {
                let mut updated = base;
                updated.general.profile = None;
                if let Err(err) = tipple_config::save_to(&updated, &paths.config_file) {
                    return profile_error(format!(
                        "deleted profile {name}, but could not clear the global default: {err}"
                    ));
                }
                cleared_global = true;
            }
            let suffix = match (cleared_project, cleared_global) {
                (true, true) => " (cleared project and global selections)",
                (true, false) => " (cleared project selection)",
                (false, true) => " (cleared global default)",
                (false, false) => "",
            };
            profile_ok(format!("deleted profile {name}{suffix}\n"))
        }
        Some(ProfileAction::Set { name, key, value }) => {
            if !profiles::valid_profile_name(&name) {
                return profile_error(format!("invalid profile name `{name}`"));
            }
            let path = profiles::profile_path(&paths, &name);
            if !path.is_file() {
                return profile_error(format!("profile `{name}` not found at {}", path.display()));
            }
            let themes = tipple_tui::theme::theme_names();
            match update_profile_scalar(
                &path,
                &key,
                &value,
                &themes,
                tipple_provider::known_providers(),
            ) {
                Ok(changed) => profile_ok(format!("{changed} in profile {name}\n")),
                Err(err) => profile_error(err),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_config::{HookEntry, HookEvent, McpServerConfig};
    use tipple_provider::known_providers;

    const THEMES: &[&str] = &[
        "dark",
        "light",
        "high-contrast",
        "forest",
        "tippletree",
        "sunset",
    ];

    fn providers_ok(_: &str) -> bool {
        true
    }

    #[test]
    fn unknown_top_level_keys_are_reported_as_warnings() {
        let issues = unknown_key_issues(
            "config_version = 1\n[tool]\ndefault = \"allow\"\n\n[general]\ntheme = \"dark\"\n",
        );
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].key, "tool");
        assert_eq!(issues[0].severity, Severity::Warning);
        assert!(issues[0].line().contains("unknown config key"));
        assert!(unknown_key_issues("[general]\ntheme = \"dark\"\n").is_empty());
    }

    #[test]
    fn profile_set_preserves_sparse_overlay_and_only_changes_requested_key() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-profile-set-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("work.toml");
        std::fs::write(
            &path,
            "[general]\ntheme = \"forest\"\n\n[budget]\nsession_usd = 2.5\n",
        )
        .unwrap();

        update_profile_scalar(
            &path,
            "general.default_model",
            "gpt-5",
            THEMES,
            known_providers(),
        )
        .unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let raw: toml::Value = toml::from_str(&written).unwrap();
        assert_eq!(raw["general"]["theme"].as_str(), Some("forest"));
        assert_eq!(raw["budget"]["session_usd"].as_float(), Some(2.5));
        assert_eq!(raw["general"]["default_model"].as_str(), Some("gpt-5"));
        assert!(raw.get("config_version").is_none());
        assert!(raw.get("providers").is_none());

        update_profile_scalar(
            &path,
            "general.default_model",
            "unset",
            THEMES,
            known_providers(),
        )
        .unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let raw: toml::Value = toml::from_str(&written).unwrap();
        assert_eq!(raw["general"]["theme"].as_str(), Some("forest"));
        assert_eq!(raw["budget"]["session_usd"].as_float(), Some(2.5));
        assert!(raw["general"].get("default_model").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn set_accepts_keybinding_presets() {
        let mut config = Config::default();
        apply_config_set(&mut config, "keys.preset", "vim", THEMES, known_providers()).unwrap();
        assert_eq!(config.keys.get("preset").map(String::as_str), Some("vim"));
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        assert!(issues.iter().all(|issue| issue.key != "keys.preset"));
        let err = apply_config_set(
            &mut config,
            "keys.preset",
            "nope",
            THEMES,
            known_providers(),
        )
        .unwrap_err();
        assert!(err.contains("unknown preset"));
        let mut bad = Config::default();
        bad.keys.insert("preset".to_string(), "nope".to_string());
        let issues = validate_config(&bad, THEMES, known_providers(), &providers_ok);
        assert!(issues
            .iter()
            .any(|issue| issue.key == "keys.preset" && issue.message.contains("unknown")));
    }

    #[test]
    fn default_config_validates_cleanly() {
        let config = Config::default();
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        assert!(issues.is_empty(), "unexpected issues: {issues:?}");
    }

    #[test]
    fn rejects_an_empty_release_version_file() {
        let mut config = Config::default();
        config.release.version_file = "  ".to_string();
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let reported: Vec<_> = issues
            .iter()
            .filter(|issue| issue.key == "release.version_file")
            .collect();
        assert_eq!(reported.len(), 1, "{issues:?}");
        assert!(
            reported[0].message.contains("must not be empty"),
            "{issues:?}"
        );
    }

    #[test]
    fn rejects_an_empty_release_changelog_file() {
        let mut config = Config::default();
        config.release.changelog_file = "  ".to_string();
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        assert!(
            issues
                .iter()
                .any(|issue| issue.key == "release.changelog_file"
                    && issue.message.contains("must not be empty")),
            "{issues:?}"
        );
    }

    #[test]
    fn validation_reports_each_invalid_value_with_key_paths() {
        let mut config = Config::default();
        config.general.default_provider = Some("nope".to_string());
        config
            .providers
            .insert("madeup".to_string(), Default::default());
        config.budget.session_usd = Some(-5.0);
        config.budget.daily_usd = Some(0.0);
        config.budget.warn_at = vec![0.8, 1.5];
        config.keys.insert("quit".to_string(), "ctrl+".to_string());
        config
            .keys
            .insert("not_an_action".to_string(), "ctrl+z".to_string());
        config
            .tools
            .rules
            .entry("shell".to_string())
            .or_default()
            .insert("[".to_string(), Permission::Allow);
        config.general.theme = "missing-theme".to_string();
        config.general.update_channel = "hourly".to_string();
        config.general.editor = Some("definitely-not-a-real-editor-xyz".to_string());

        let issues = validate_config(&config, THEMES, known_providers(), &|_| false);
        let lines: Vec<String> = issues.iter().map(ConfigIssue::line).collect();
        let joined = lines.join("\n");
        assert!(joined.contains("error: general.default_provider: unknown provider"));
        assert!(joined.contains("error: providers.madeup: unknown provider"));
        assert!(joined.contains("error: budget.session_usd:"));
        assert!(joined.contains("error: budget.daily_usd:"));
        assert!(joined.contains("error: budget.warn_at[1]:"));
        assert!(joined.contains("error: keys.quit: invalid key chord"));
        assert!(joined.contains("warning: keys.not_an_action: unknown keybinding action"));
        assert!(joined.contains("error: tools.rules.shell: invalid glob pattern"));
        assert!(joined.contains("error: general.theme: unknown theme"));
        assert!(joined.contains("error: general.update_channel:"));
        assert!(joined.contains("error: general.editor: editor program"));
        assert!(has_errors(&issues));
    }

    #[test]
    fn validation_rejects_zero_concurrency_limits() {
        let mut config = Config::default();
        config.general.max_concurrent = 0;
        config
            .providers
            .insert("anthropic".to_string(), Default::default());
        if let Some(provider) = config.providers.get_mut("anthropic") {
            provider.max_concurrent = Some(0);
        }
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: general.max_concurrent: concurrency limit must be at least 1")
        );
        assert!(joined.contains("error: providers.anthropic.max_concurrent:"));
        assert!(has_errors(&issues));
    }

    #[test]
    fn validation_rejects_invalid_provider_base_urls() {
        let mut config = Config::default();
        config.providers.insert(
            "openai".to_string(),
            tipple_config::ProviderConfig {
                base_url: Some("not a url".to_string()),
                ..Default::default()
            },
        );
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: providers.openai.base_url: invalid base_url"),
            "{joined}"
        );
        config.providers.get_mut("openai").unwrap().base_url =
            Some("http://localhost:11434/v1".to_string());
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        assert!(issues
            .iter()
            .all(|issue| issue.key != "providers.openai.base_url"));
        config.providers.get_mut("openai").unwrap().base_url =
            Some("ftp://example.com".to_string());
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        assert!(issues
            .iter()
            .any(|issue| issue.key == "providers.openai.base_url"
                && issue.message.contains("http or https")));
    }

    #[test]
    fn validation_checks_secret_manager_settings() {
        let mut config = Config::default();
        config.secrets.provider = "vault".to_string();
        config.secrets.refs.insert(
            "anthropic".to_string(),
            "op://Private/Anthropic/credential".to_string(),
        );
        config
            .secrets
            .refs
            .insert("openai".to_string(), "plain-token".to_string());
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("error: secrets.provider: unknown secret manager"));
        assert!(joined.contains("error: secrets.refs.openai: unsupported secret reference"));
        assert!(!joined.contains("secrets.refs.anthropic"));
    }

    #[test]
    fn validation_checks_release_version_file() {
        let mut config = Config::default();
        assert!(
            !validate_config(&config, THEMES, known_providers(), &providers_ok)
                .iter()
                .any(|issue| issue.key == "release.version_file")
        );

        config.release.version_file = "  ".to_string();
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: release.version_file: release version file must not be empty"),
            "{joined}"
        );

        config.release.version_file = "Cargo.toml".to_string();
        assert!(
            !validate_config(&config, THEMES, known_providers(), &providers_ok)
                .iter()
                .any(|issue| issue.key == "release.version_file")
        );
    }

    #[test]
    fn validation_checks_ssh_ports() {
        let mut config = Config::default();
        assert!(
            !validate_config(&config, THEMES, known_providers(), &providers_ok)
                .iter()
                .any(|issue| issue.key.contains(".port") && issue.key.contains("ssh"))
        );

        config.remote.ssh.port = Some(0);
        config.remote.ssh_profiles.insert(
            "prod".to_string(),
            tipple_config::SshRemoteConfig {
                port: Some(0),
                ..Default::default()
            },
        );
        config.remote.ssh_profiles.insert(
            "good".to_string(),
            tipple_config::SshRemoteConfig {
                port: Some(2222),
                ..Default::default()
            },
        );
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: remote.ssh.port: ssh port must be between 1 and 65535, got 0"),
            "{joined}"
        );
        assert!(
            joined.contains(
                "error: remote.ssh_profiles.prod.port: ssh port must be between 1 and 65535, got 0"
            ),
            "{joined}"
        );
        assert!(!joined.contains("remote.ssh_profiles.good"), "{joined}");
    }

    #[test]
    fn validation_checks_subagent_limits() {
        let mut config = Config::default();
        assert!(
            !validate_config(&config, THEMES, known_providers(), &providers_ok)
                .iter()
                .any(|issue| issue.key.starts_with("subagents."))
        );

        config.subagents.max_turns = 0;
        config.subagents.max_parallel = 0;
        config.subagents.timeout_secs = 0;
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(joined.contains("error: subagents.max_turns"), "{joined}");
        assert!(joined.contains("error: subagents.max_parallel"), "{joined}");
        assert!(joined.contains("error: subagents.timeout_secs"), "{joined}");
    }

    #[test]
    fn validation_checks_database_urls() {
        let mut config = Config::default();
        config
            .databases
            .insert("empty".to_string(), Default::default());
        config.databases.insert(
            "blank".to_string(),
            tipple_config::DatabaseConfig {
                url: "   ".to_string(),
                read_only: true,
            },
        );
        config.databases.insert(
            "good".to_string(),
            tipple_config::DatabaseConfig {
                url: "sqlite:///tmp/example.db".to_string(),
                read_only: true,
            },
        );
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: databases.empty.url: database connection needs a url"),
            "{joined}"
        );
        assert!(
            joined.contains("error: databases.blank.url: database connection needs a url"),
            "{joined}"
        );
        assert!(!joined.contains("databases.good"), "{joined}");
    }

    #[test]
    fn validation_checks_ci_watch_poll_interval() {
        let mut config = Config::default();
        assert!(
            !validate_config(&config, THEMES, known_providers(), &providers_ok)
                .iter()
                .any(|issue| issue.key == "ci_watch.poll_interval_secs")
        );

        config.ci_watch.poll_interval_secs = 0;
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        assert!(
            issues
                .iter()
                .any(|issue| issue.key == "ci_watch.poll_interval_secs"
                    && issue.message.contains("at least 1 second")),
            "{issues:?}"
        );

        config.ci_watch.enabled = false;
        assert!(
            !validate_config(&config, THEMES, known_providers(), &providers_ok)
                .iter()
                .any(|issue| issue.key == "ci_watch.poll_interval_secs")
        );
    }

    #[test]
    fn validation_checks_routing_tier_references() {
        let mut config = Config::default();
        config
            .routing
            .tiers
            .insert("fast".to_string(), Default::default());
        config
            .routing
            .role_tiers
            .insert("coder".to_string(), "fast".to_string());
        config
            .routing
            .role_tiers
            .insert("reviewer".to_string(), "missing".to_string());
        config
            .routing
            .tool_tiers
            .insert("shell".to_string(), "ghost".to_string());
        config.routing.default_tier = Some("absent".to_string());
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: routing.default_tier: unknown routing tier `absent`"),
            "{joined}"
        );
        assert!(
            joined.contains("error: routing.role_tiers.reviewer: unknown routing tier `missing`"),
            "{joined}"
        );
        assert!(
            joined.contains("error: routing.tool_tiers.shell: unknown routing tier `ghost`"),
            "{joined}"
        );
        assert!(!joined.contains("routing.role_tiers.coder"), "{joined}");

        let mut disabled = config.clone();
        disabled.routing.enabled = false;
        let issues = validate_config(&disabled, THEMES, known_providers(), &providers_ok);
        assert!(!issues.iter().any(|issue| issue.key.starts_with("routing.")));
    }

    #[test]
    fn validation_checks_lsp_servers() {
        let mut config = Config::default();
        config.lsp.servers.push(tipple_config::LspServerConfig {
            command: "  ".to_string(),
            args: Vec::new(),
            extensions: vec!["rs".to_string()],
            env: Default::default(),
        });
        config.lsp.servers.push(tipple_config::LspServerConfig {
            command: "rust-analyzer".to_string(),
            args: Vec::new(),
            extensions: vec![" . ".to_string()],
            env: Default::default(),
        });
        config.lsp.servers.push(tipple_config::LspServerConfig {
            command: "rust-analyzer".to_string(),
            args: Vec::new(),
            extensions: vec!["rs".to_string()],
            env: Default::default(),
        });
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: lsp.servers[0].command: LSP server needs a command"),
            "{joined}"
        );
        assert!(
            joined.contains(
                "error: lsp.servers[1].extensions: LSP server needs at least one file extension"
            ),
            "{joined}"
        );
        assert!(!joined.contains("lsp.servers[2]"), "{joined}");
    }

    #[test]
    fn validation_checks_compaction_threshold() {
        let mut config = Config::default();
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        assert!(!issues
            .iter()
            .any(|issue| issue.key == "compaction.threshold"));

        config.compaction.threshold = 1.5;
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains(
                "error: compaction.threshold: compaction threshold must be a fraction between 0 and 1"
            ),
            "{joined}"
        );

        config.compaction.threshold = 0.0;
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        assert!(issues
            .iter()
            .any(|issue| issue.key == "compaction.threshold"));

        config.compaction.threshold = 1.0;
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        assert!(!issues
            .iter()
            .any(|issue| issue.key == "compaction.threshold"));
    }

    #[test]
    fn validation_checks_hooks_entries() {
        let mut config = Config::default();
        config.hooks.entries.push(HookEntry {
            event: HookEvent::PreToolUse,
            matcher: "*".to_string(),
            command: "   ".to_string(),
            timeout: 250,
        });
        config.hooks.entries.push(HookEntry {
            event: HookEvent::AgentStop,
            matcher: String::new(),
            command: "true".to_string(),
            timeout: 0,
        });
        config.hooks.entries.push(HookEntry {
            event: HookEvent::PostToolUse,
            matcher: String::new(),
            command: "true".to_string(),
            timeout: 1_000,
        });
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: hooks.entries[0].command: hook command must not be empty"),
            "{joined}"
        );
        assert!(
            joined.contains("error: hooks.entries[1].timeout: hook timeout must be at least 1 ms"),
            "{joined}"
        );
        assert!(!joined.contains("hooks.entries[2]"), "{joined}");
    }

    #[test]
    fn validation_checks_mcp_server_endpoints() {
        let mut config = Config::default();
        config
            .mcp
            .servers
            .insert("empty".to_string(), McpServerConfig::default());
        config.mcp.servers.insert(
            "http-no-url".to_string(),
            McpServerConfig {
                transport: "http".to_string(),
                ..Default::default()
            },
        );
        config.mcp.servers.insert(
            "bad-url".to_string(),
            McpServerConfig {
                transport: "http".to_string(),
                url: "ftp://example.test".to_string(),
                ..Default::default()
            },
        );
        config.mcp.servers.insert(
            "zero-timeout".to_string(),
            McpServerConfig {
                command: "npx".to_string(),
                timeout_ms: Some(0),
                ..Default::default()
            },
        );
        config.mcp.servers.insert(
            "good".to_string(),
            McpServerConfig {
                command: "gh".to_string(),
                ..Default::default()
            },
        );
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined
                .contains("error: mcp.servers.empty.command: MCP server needs a command or a url"),
            "{joined}"
        );
        assert!(
            joined.contains("error: mcp.servers.http-no-url.url: http MCP server needs a url"),
            "{joined}"
        );
        assert!(
            joined.contains("error: mcp.servers.bad-url.url: MCP server url must start with"),
            "{joined}"
        );
        assert!(
            joined.contains("error: mcp.servers.zero-timeout.timeout_ms:"),
            "{joined}"
        );
        assert!(!joined.contains("mcp.servers.good"), "{joined}");
    }

    #[test]
    fn validation_checks_lsp_server_entries() {
        let mut config = Config::default();
        config.lsp.servers = vec![
            LspServerConfig {
                command: "   ".to_string(),
                extensions: vec!["rs".to_string()],
                ..Default::default()
            },
            LspServerConfig {
                command: "rust-analyzer".to_string(),
                extensions: Vec::new(),
                ..Default::default()
            },
            LspServerConfig {
                command: "pyright-langserver".to_string(),
                extensions: vec![" . ".to_string(), "".to_string()],
                ..Default::default()
            },
            LspServerConfig {
                command: "gopls".to_string(),
                extensions: vec!["go".to_string()],
                ..Default::default()
            },
        ];
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: lsp.servers[0].command: LSP server needs a command"),
            "{joined}"
        );
        assert!(
            joined.contains(
                "error: lsp.servers[1].extensions: LSP server needs at least one file extension"
            ),
            "{joined}"
        );
        assert!(
            joined.contains("error: lsp.servers[2].extensions:"),
            "{joined}"
        );
        assert!(!joined.contains("lsp.servers[3]"), "{joined}");
        assert!(!joined.contains("lsp.servers[0].extensions"), "{joined}");
    }

    #[test]
    fn validation_rejects_unknown_provider_api_modes() {
        let mut config = Config::default();
        config.providers.insert(
            "openai".to_string(),
            ProviderConfig {
                api: "respones".to_string(),
                ..Default::default()
            },
        );
        config.providers.insert(
            "fast".to_string(),
            ProviderConfig {
                api: "responses".to_string(),
                ..Default::default()
            },
        );
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: providers.openai.api: unknown api mode `respones`"),
            "{joined}"
        );
        assert!(!joined.contains("providers.fast.api"), "{joined}");
    }

    #[test]
    fn validation_rejects_zero_subagent_limits() {
        let mut config = Config::default();
        config.subagents.max_turns = 0;
        config.subagents.max_parallel = 0;
        config.subagents.timeout_secs = 0;
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: subagents.max_turns: subagent max_turns must be at least 1"),
            "{joined}"
        );
        assert!(
            joined.contains(
                "error: subagents.max_parallel: subagent max_parallel must be at least 1"
            ),
            "{joined}"
        );
        assert!(
            joined.contains(
                "error: subagents.timeout_secs: subagent timeout_secs must be at least 1"
            ),
            "{joined}"
        );
        let defaults =
            validate_config(&Config::default(), THEMES, known_providers(), &providers_ok);
        assert!(
            !defaults
                .iter()
                .any(|issue| issue.key.starts_with("subagents.")),
            "{:?}",
            defaults
        );
    }

    #[test]
    fn validation_rejects_zero_ssh_ports() {
        let mut config = Config::default();
        config.remote.ssh.port = Some(0);
        config.remote.ssh_profiles.insert(
            "prod".to_string(),
            tipple_config::SshRemoteConfig {
                port: Some(0),
                ..Default::default()
            },
        );
        config.remote.ssh_profiles.insert(
            "staging".to_string(),
            tipple_config::SshRemoteConfig {
                port: Some(2222),
                ..Default::default()
            },
        );
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let joined = issues
            .iter()
            .map(ConfigIssue::line)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            joined.contains("error: remote.ssh.port: ssh port must be between 1 and 65535"),
            "{joined}"
        );
        assert!(
            joined.contains(
                "error: remote.ssh_profiles.prod.port: ssh port must be between 1 and 65535"
            ),
            "{joined}"
        );
        assert!(
            !joined.contains("remote.ssh_profiles.staging.port"),
            "{joined}"
        );
    }

    #[test]
    fn validation_report_formats_and_failure_exit_state() {
        let mut config = Config::default();
        config.general.theme = "missing".to_string();
        let issues = validate_config(&config, THEMES, known_providers(), &providers_ok);
        let report =
            format_validation_report(Path::new("/tmp/config.toml"), true, &config, &issues);
        assert!(report.contains("config: /tmp/config.toml"));
        assert!(report.contains("version: 1"));
        assert!(report.contains("error: general.theme: unknown theme `missing`"));
        assert!(report.contains("config validation failed: 1 error, 0 warnings"));
        let clean = format_validation_report(
            Path::new("/tmp/config.toml"),
            false,
            &Config::default(),
            &[],
        );
        assert!(clean.contains("config is valid"));
        assert!(!has_errors(&[]));
    }

    #[test]
    #[test]
    fn config_list_hides_mcp_env_headers_and_database_passwords() {
        let mut config = Config::default();
        let server = config.mcp.servers.entry("docs".to_string()).or_default();
        server.env.insert(
            "DATABASE_URL".to_string(),
            "postgres://u:envpass@host/db".to_string(),
        );
        server.headers.insert(
            "Authorization".to_string(),
            "Bearer header-secret".to_string(),
        );
        config.databases.insert(
            "prod".to_string(),
            tipple_config::DatabaseConfig {
                url: "postgres://user:dbpass@host/app".to_string(),
                ..tipple_config::DatabaseConfig::default()
            },
        );

        let listed = format_config_list(&config);
        assert!(
            listed.contains("mcp.docs.env.DATABASE_URL = <redacted>"),
            "{listed}"
        );
        assert!(
            listed.contains("mcp.docs.headers.Authorization = <redacted>"),
            "{listed}"
        );
        assert!(!listed.contains("envpass"), "{listed}");
        assert!(!listed.contains("header-secret"), "{listed}");
        assert!(!listed.contains("dbpass"), "{listed}");

        let listed = format_config_list_json(&config);
        assert!(!listed.contains("envpass"), "{listed}");
        assert!(!listed.contains("header-secret"), "{listed}");
        assert!(!listed.contains("dbpass"), "{listed}");
    }

    fn list_and_validation_json_are_machine_readable_and_masked() {
        let mut config = Config::default();
        config
            .providers
            .entry("openai".to_string())
            .or_default()
            .api_key = Some("sk-json-secret".to_string());
        let listed = format_config_list_json(&config);
        let parsed: serde_json::Value = serde_json::from_str(&listed).unwrap();
        assert_eq!(parsed["providers.openai.api_key"], "<redacted>");
        assert!(!listed.contains("sk-json-secret"));

        let issues = vec![ConfigIssue::error("general.theme", "unknown theme")];
        let validated =
            format_validation_json(Path::new("/tmp/config.toml"), true, &config, &issues);
        let parsed: serde_json::Value = serde_json::from_str(&validated).unwrap();
        assert_eq!(parsed["valid"], false);
        assert_eq!(parsed["errors"], 1);
        assert_eq!(parsed["issues"][0]["severity"], "error");
        assert_eq!(parsed["issues"][0]["key"], "general.theme");
    }

    #[test]
    fn list_masks_secret_named_keys_and_get_reveals_them() {
        let mut config = Config::default();
        config
            .providers
            .entry("openai".to_string())
            .or_default()
            .api_key = Some("sk-live-secret".to_string());
        config.issues.github_token = Some("ghp_secret".to_string());
        config
            .mcp
            .servers
            .entry("demo".to_string())
            .or_default()
            .bearer_token = Some("mcp-secret".to_string());
        config.general.theme = "forest".to_string();

        let listed = format_config_list(&config);
        assert!(
            listed.contains("providers.openai.api_key = <redacted>"),
            "{listed}"
        );
        assert!(
            listed.contains("issues.github_token = <redacted>"),
            "{listed}"
        );
        assert!(
            listed.contains("mcp.demo.bearer_token = <redacted>"),
            "{listed}"
        );
        assert!(listed.contains("general.theme = forest"), "{listed}");
        assert!(!listed.contains("sk-live-secret"), "{listed}");
        assert!(!listed.contains("ghp_secret"), "{listed}");
        assert!(!listed.contains("mcp-secret"), "{listed}");
        assert_eq!(
            config_value_for_key(&config, "providers.openai.api_key").unwrap(),
            "sk-live-secret"
        );
        assert_eq!(
            config_value_for_key(&config, "issues.github_token").unwrap(),
            "ghp_secret"
        );
    }

    #[test]
    fn list_keeps_secret_named_flags_and_lists_visible() {
        let mut config = Config::default();
        config.commit.allow_secrets = true;
        config.commit.scan_secrets = false;
        config.safeguard.egress.secret_patterns = vec!["AKIA[0-9A-Z]{16}".to_string()];

        let listed = format_config_list(&config);
        assert!(listed.contains("commit.allow_secrets = true"), "{listed}");
        assert!(listed.contains("commit.scan_secrets = false"), "{listed}");
        assert!(
            listed.contains("safeguard.egress.secret_patterns = [AKIA[0-9A-Z]{16}]"),
            "{listed}"
        );

        let parsed: serde_json::Value =
            serde_json::from_str(&format_config_list_json(&config)).unwrap();
        assert_eq!(parsed["commit.allow_secrets"], "true");
        assert_eq!(parsed["commit.scan_secrets"], "false");
        assert_eq!(
            parsed["safeguard.egress.secret_patterns"],
            "[AKIA[0-9A-Z]{16}]"
        );
    }

    #[test]
    fn show_redacts_provider_and_mcp_secrets() {
        let mut config = Config::default();
        config.providers.insert(
            "anthropic".to_string(),
            tipple_config::ProviderConfig {
                api_key: Some("sk-super-secret".to_string()),
                ..Default::default()
            },
        );
        config.tools.web_search.api_key = Some("search-secret".to_string());
        config.sync_server.token = Some("hub-token-secret".to_string());
        config.mcp.servers.insert(
            "docs".to_string(),
            McpServerConfig {
                bearer_token: Some("bearer-secret".to_string()),
                headers: [(
                    "Authorization".to_string(),
                    "Bearer header-secret".to_string(),
                )]
                .into_iter()
                .collect(),
                env: [("TOKEN".to_string(), "env-secret".to_string())]
                    .into_iter()
                    .collect(),
                ..Default::default()
            },
        );
        config.roles.coder.model = Some("claude-sonnet-4-5".to_string());
        let shown = format_config_show(&config);
        assert!(shown.contains("config_version = 1"));
        assert!(shown.contains("<redacted>"));
        assert!(shown.contains("theme = \"tippletree\""));
        assert!(shown.contains("[roles.coder]"));
        assert!(shown.contains("claude-sonnet-4-5"));
        for secret in [
            "sk-super-secret",
            "search-secret",
            "hub-token-secret",
            "bearer-secret",
            "header-secret",
            "env-secret",
        ] {
            assert!(!shown.contains(secret), "secret leaked: {secret}");
        }
        let parsed: Config = toml::from_str(&shown).unwrap();
        assert_eq!(
            parsed
                .providers
                .get("anthropic")
                .and_then(|p| p.api_key.as_deref()),
            Some("<redacted>")
        );
        assert_eq!(parsed.sync_server.token.as_deref(), Some("<redacted>"));
    }

    #[cfg(unix)]
    #[test]
    fn set_names_the_config_path_when_the_file_cannot_be_written() {
        use std::os::unix::fs::PermissionsExt;

        let dir =
            std::env::temp_dir().join(format!("tipple-config-readonly-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[general]\ntheme = \"dark\"\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        let outcome =
            update_user_config(&path, "general.theme", "forest", THEMES, known_providers());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "[general]\ntheme = \"dark\"\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
        let Err(err) = outcome else {
            return;
        };
        assert!(err.contains(&path.display().to_string()), "{err}");
        assert!(err.contains("cannot write"), "{err}");
    }

    #[test]
    fn set_parses_common_scalar_keys() {
        let mut config = Config::default();
        assert_eq!(
            apply_config_set(
                &mut config,
                "general.model",
                "claude-sonnet",
                THEMES,
                known_providers()
            )
            .unwrap(),
            "general.default_model = claude-sonnet"
        );
        assert_eq!(
            config.general.default_model.as_deref(),
            Some("claude-sonnet")
        );
        apply_config_set(
            &mut config,
            "general.default_provider",
            "Anthropic",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(
            config.general.default_provider.as_deref(),
            Some("anthropic")
        );
        apply_config_set(
            &mut config,
            "general.theme",
            "forest",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.general.theme, "forest");
        apply_config_set(&mut config, "tui.theme", "dark", THEMES, known_providers()).unwrap();
        assert_eq!(config.general.theme, "dark");
        apply_config_set(
            &mut config,
            "budget.daily_usd",
            "12.5",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.budget.daily_usd, Some(12.5));
        apply_config_set(
            &mut config,
            "budget.session_usd",
            "none",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.budget.session_usd, None);
        let out = apply_config_set(
            &mut config,
            "budget.warn_at",
            "0.95, 0.5, 0.5",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(out, "budget.warn_at = 0.5, 0.95");
        assert_eq!(config.budget.warn_at, vec![0.5, 0.95]);
        apply_config_set(
            &mut config,
            "budget.warn_at",
            "none",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.budget.warn_at, vec![0.8]);
        apply_config_set(
            &mut config,
            "general.check_for_updates",
            "false",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert!(!config.general.check_for_updates);
        apply_config_set(
            &mut config,
            "general.offline",
            "true",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert!(config.general.offline);
        apply_config_set(
            &mut config,
            "general.update_channel",
            "Beta",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.general.update_channel, "beta");
        apply_config_set(
            &mut config,
            "general.max_concurrent",
            "4",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.general.max_concurrent, 4);
        apply_config_set(
            &mut config,
            "compaction.threshold",
            "0.65",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert!((config.compaction.threshold - 0.65).abs() < f64::EPSILON);
        apply_config_set(
            &mut config,
            "tools.default",
            "allow",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.tools.default, Permission::Allow);
        apply_config_set(
            &mut config,
            "safe_mode.enabled",
            "true",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert!(config.safe_mode.enabled);
        apply_config_set(
            &mut config,
            "keys.quit",
            "ctrl+q",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.keys.get("quit").map(String::as_str), Some("ctrl+q"));
        apply_config_set(
            &mut config,
            "general.model",
            "unset",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.general.default_model, None);
    }

    #[test]
    fn set_parses_issue_triage_scalar_keys() {
        let mut config = Config::default();
        apply_config_set(
            &mut config,
            "issues.triage.assignees",
            "alice, bob",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(
            config.issues.triage.assignees,
            vec!["alice".to_string(), "bob".to_string()]
        );
        apply_config_set(
            &mut config,
            "issues.triage.assignees",
            "none",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert!(config.issues.triage.assignees.is_empty());
        apply_config_set(
            &mut config,
            "issues.triage.duplicate_threshold",
            "0.75",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert!((config.issues.triage.duplicate_threshold - 0.75).abs() < f64::EPSILON);
        assert!(apply_config_set(
            &mut config,
            "issues.triage.duplicate_threshold",
            "1.5",
            THEMES,
            known_providers(),
        )
        .is_err());
        apply_config_set(
            &mut config,
            "issues.triage.comment",
            "off",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert!(!config.issues.triage.comment);
        apply_config_set(
            &mut config,
            "issues.triage.limit",
            "25",
            THEMES,
            known_providers(),
        )
        .unwrap();
        assert_eq!(config.issues.triage.limit, 25);
        assert!(apply_config_set(
            &mut config,
            "issues.triage.limit",
            "-1",
            THEMES,
            known_providers(),
        )
        .is_err());
    }

    #[test]
    fn set_rejects_bad_keys_and_values() {
        let mut config = Config::default();
        let err = apply_config_set(
            &mut config,
            "general.theme",
            "nope",
            THEMES,
            known_providers(),
        )
        .unwrap_err();
        assert!(err.contains("unknown theme"));
        let err = apply_config_set(
            &mut config,
            "general.default_provider",
            "nope",
            THEMES,
            known_providers(),
        )
        .unwrap_err();
        assert!(err.contains("unknown provider"));
        let err = apply_config_set(
            &mut config,
            "budget.session_usd",
            "-1",
            THEMES,
            known_providers(),
        )
        .unwrap_err();
        assert!(err.contains("positive finite"));
        let err = apply_config_set(
            &mut config,
            "budget.warn_at",
            "0.5, 1.0",
            THEMES,
            known_providers(),
        )
        .unwrap_err();
        assert!(err.contains("budget.warn_at"));
        let err = apply_config_set(
            &mut config,
            "general.update_channel",
            "hourly",
            THEMES,
            known_providers(),
        )
        .unwrap_err();
        assert!(err.contains("general.update_channel"));
        let err = apply_config_set(
            &mut config,
            "general.max_concurrent",
            "0",
            THEMES,
            known_providers(),
        )
        .unwrap_err();
        assert!(err.contains("at least 1"));
        let err = apply_config_set(&mut config, "keys.quit", "ctrl+", THEMES, known_providers())
            .unwrap_err();
        assert!(err.contains("invalid key chord"));
        let err = apply_config_set(
            &mut config,
            "keys.bogus",
            "ctrl+q",
            THEMES,
            known_providers(),
        )
        .unwrap_err();
        assert!(err.contains("unknown action"));
        let err =
            apply_config_set(&mut config, "nope.nope", "1", THEMES, known_providers()).unwrap_err();
        assert!(err.contains("unknown config key"));
        assert_eq!(config, Config::default());
    }

    #[test]
    fn unset_removes_one_leaf_and_leaves_the_rest_alone() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-config-unset-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            "config_version = 1\n\n[general]\ntheme = \"dark\"\ndefault_model = \"gpt-5\"\n\n[budget]\nsession_usd = 2.0\n",
        )
        .unwrap();

        let output = unset_config_key(&path, "general.default_model", false);
        assert_eq!(output.code, 0);
        assert!(output.stderr.is_empty());
        assert_eq!(output.stdout.trim(), "general.default_model = (unset)");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("default_model"));
        let parsed: Config = toml::from_str(&text).unwrap();
        assert_eq!(parsed.general.theme, "dark");
        assert_eq!(parsed.budget.session_usd, Some(2.0));
        assert_eq!(parsed.config_version, 1);

        let before = std::fs::read_to_string(&path).unwrap();
        let missing = unset_config_key(&path, "general.default_model", false);
        assert_eq!(missing.code, 1);
        assert!(missing.stderr.contains("general.default_model"));
        assert!(missing.stderr.contains("is not set"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);

        let json_removed = unset_config_key(&path, "general.theme", true);
        assert_eq!(json_removed.code, 0);
        let payload: serde_json::Value = serde_json::from_str(&json_removed.stdout).unwrap();
        assert_eq!(payload["key"], "general.theme");
        assert_eq!(payload["removed"], true);
        assert!(payload.get("error").is_none());

        let json_missing = unset_config_key(&path, "general.theme", true);
        assert_eq!(json_missing.code, 1);
        let payload: serde_json::Value = serde_json::from_str(&json_missing.stdout).unwrap();
        assert_eq!(payload["removed"], false);
        assert!(payload["error"]
            .as_str()
            .unwrap()
            .contains("`general.theme` is not set"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn diff_rows_name_the_layer_that_won_each_value() {
        let default = Config::default();
        let mut user = default.clone();
        user.general.theme = "forest".to_string();
        let mut profiled = user.clone();
        profiled.budget.session_usd = Some(2.0);
        let mut effective = profiled.clone();
        effective.policy.preset = tipple_config::PolicyPreset::Strict;
        let policy = effective.policy.clone();
        policy.apply(&mut effective);
        let layers = vec![
            ("default".to_string(), default),
            ("user (config.toml)".to_string(), user),
            ("profile:work".to_string(), profiled),
            ("policy:strict".to_string(), effective.clone()),
        ];
        let rows = config_diff_rows(&layers, &effective);
        let row = |key: &str| {
            rows.iter()
                .find(|row| row.key == key)
                .unwrap_or_else(|| panic!("missing diff row for {key}"))
                .clone()
        };
        assert_eq!(row("general.theme").source, "user (config.toml)");
        assert_eq!(row("general.theme").value, "forest");
        assert_eq!(row("general.theme").default, "tippletree");
        assert!(row("general.theme").changed);
        assert_eq!(row("budget.session_usd").source, "profile:work");
        assert_eq!(row("budget.session_usd").value, "2");
        assert_eq!(row("safeguard.mode").source, "policy:strict");
        assert_eq!(row("safeguard.mode").value, "strict");
        let unchanged = row("config_version");
        assert!(!unchanged.changed);
        assert_eq!(unchanged.source, "default");
        let text = format_config_diff(&rows);
        assert!(text.contains("general.theme = forest (default: tippletree) [user (config.toml)]"));
        let json = format_config_diff_json(Path::new("/tmp/config.toml"), Some("work"), &rows);
        let payload: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(payload["profile"], "work");
        assert!(payload["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["key"] == "budget.session_usd"
                && entry["source"] == "profile:work"
                && entry["changed"] == true));
    }
}
