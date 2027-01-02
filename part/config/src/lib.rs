use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub mod agents;
pub mod atomic_file;
pub mod commands;
pub mod context;
pub mod custom_tools;
pub mod env_recipe;
pub mod environment;
pub mod frontmatter;
pub mod hooks;
pub mod import;
pub mod install;
pub mod multi_repo;
pub mod plugins;
pub mod policy_layers;
pub mod profiles;
pub mod reload;
pub mod review_checklist;
pub mod secret_manager;
pub mod secrets;
pub mod skills;
pub mod snippets;
pub mod telemetry;
pub mod workspace;

pub use agents::{AgentDefinition, AgentLoadReport, AgentLoader, AgentMode};
pub use commands::{
    expand_template, split_arguments, CommandError, CommandInvocation, CommandLoadReport,
    CommandLoader, CommandResolver, CommandTemplate,
};
pub use context::{ConfigLoader, ContextBundle, ContextDocument, ContextLoader, ContextScope};
pub use env_recipe::{
    parse_env_recipes, EnvRecipe, EnvRecipes, ENV_RECIPE_DIR, ENV_RECIPE_FILE, MAX_RECIPES,
};
pub use environment::{
    discover_environment, find_environment_file, load_environment_file, parse_environment,
    EnvironmentFile, EnvironmentSpec, DEFAULT_TIMEOUT_MS, DEFAULT_WORKDIR, ENVIRONMENT_DIR,
    ENVIRONMENT_FILE, MIN_TIMEOUT_MS,
};
pub use hooks::{HookEntry, HookEvent, HooksConfig, HOOK_EVENTS};
pub use install::{
    find_manifest, install_plugin_repo, install_plugin_tree, install_skill_repo, list_plugins,
    remove_plugin, remove_skill, set_plugin_enabled, update_skill, InstalledPluginOutcome,
    InstalledSkillOutcome, PluginSummary,
};
pub use multi_repo::{
    current_git_branch, find_repo_manifest, load_manifest, manifest_path, parse_manifest,
    resolve_repo_dir, validate_manifest, RepoEntry, RepoManifest, RepoSettings, MAX_MANIFEST_REPOS,
    REPO_MANIFEST_FILE,
};
pub use plugins::{
    effective_hooks, plugin_hooks, plugin_tool_specs, safe_relative_path, validate_extension_name,
    InstallRegistry, InstalledPlugin, InstalledSkill, PluginHook, PluginManifest, PluginTool,
    PluginToolSpec, MANIFEST_FILE, PLUGINS_DIR, REGISTRY_FILE, SKILLS_DIR,
};
pub use policy_layers::{
    effective_config_policy, effective_policy, find_project_policy, load_layers, org_policy_path,
    parse_policy_document, parse_policy_overlay, project_policy_path, read_layer, rule_key,
    EffectivePolicy, LayeredRule, PolicyDocument, PolicyLayer, PolicyOverlay, PolicySource,
};
pub use profiles::{
    apply_profile, clear_project_profile, find_project_profile, list_profiles, load_detailed_from,
    profile_path, profiles_dir, safe_mode_requested, save_profile, valid_profile_name,
    write_project_profile, LoadedConfig, PROFILES_DIR, PROJECT_DIR, SAFE_MODE_ENV,
    SAFE_MODE_MARKER,
};
pub use reload::{ConfigWatcher, ReloadOutcome};
pub use secret_manager::{
    describe_reference, lookup_secret_manager, lookup_secret_manager_with, manager_allowed,
    parse_reference, run_program, secret_manager_installed, SecretManager, SecretQuery,
    SecretsConfig,
};
pub use secrets::{
    default_store, default_store_for, delete_api_key, lookup_api_key, lookup_api_key_in,
    secret_account, store_api_key, FileStore, KeychainStore, SecretBackendKind, SecretError,
    SecretStore, SECRETS_FILE,
};
pub use skills::{
    parse_skill, SkillDefinition, SkillError, SkillInvocation, SkillLoadReport, SkillLoader,
    SkillResolver,
};
pub use snippets::{builtin_snippets, expand_snippet, Snippet, SnippetLoadReport, SnippetLoader};
pub use telemetry::{
    Telemetry, TelemetryEvent, TelemetrySummary, MAX_TELEMETRY_EVENTS, TELEMETRY_DIR,
    TELEMETRY_FILE,
};

pub const APP_NAME: &str = "tippletree";
pub const PORTABLE_DIR: &str = "tippletree-data";
pub const CONFIG_VERSION: u32 = 1;

fn unversioned_config() -> u32 {
    0
}

pub mod knowledge;
pub mod marketplace;
pub mod memory;

pub use custom_tools::{
    load_tool_files, parse_tool_file, render_tool_file, tool_dirs, validate_tool_name,
    CustomToolFile,
};
pub use knowledge::{
    format_hits, IngestReport, KnowledgeEntry, KnowledgeError, KnowledgeHit, KnowledgePaths,
    KnowledgeScope, KnowledgeStore,
};
pub use marketplace::{
    canonical_entry_bytes, canonical_index_bytes, compare_versions, find_entry, is_newer_version,
    is_plain_http_source, is_remote_source, load_index_file, local_index_path, parse_index,
    parse_index_lenient, record_verified_index, search_index, validate_entry, validate_index,
    validate_public_key, verify_ed25519_signature, verify_index_signature, LenientIndex,
    MarketplaceConfig, MarketplaceEntry, MarketplaceIndex, MARKETPLACE_INDEX_VERSION,
    MARKETPLACE_KINDS,
};
pub use memory::{MemoryEntry, MemoryError, MemoryPaths, MemoryResolver, MemoryScope, MemoryStore};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum Permission {
    Allow,
    #[default]
    Ask,
    Deny,
}

impl Permission {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Ask => "ask",
            Self::Deny => "deny",
        }
    }
}

fn default_theme() -> String {
    "tippletree".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub theme: String,
    pub default_provider: Option<String>,
    pub default_model: Option<String>,
    pub fallback_models: Vec<String>,
    pub check_for_updates: bool,
    pub log_level: Option<String>,
    pub log_file: Option<String>,
    pub editor: Option<String>,
    pub max_concurrent: usize,
    pub profile: Option<String>,
    pub offline: bool,
    pub update_channel: String,
}

pub fn offline_mode(config: &Config) -> bool {
    if let Ok(value) = std::env::var("TIPPLETREE_OFFLINE") {
        match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => return true,
            "0" | "false" | "no" | "off" => return false,
            _ => {}
        }
    }
    config.general.offline
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            default_provider: None,
            default_model: None,
            fallback_models: Vec::new(),
            check_for_updates: true,
            log_level: None,
            log_file: None,
            editor: None,
            max_concurrent: 2,
            profile: None,
            offline: false,
            update_channel: "stable".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProviderConfig {
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub prompt_cache: bool,
    pub api: String,
    pub deployment: Option<String>,
    pub api_version: Option<String>,
    pub project: Option<String>,
    pub location: Option<String>,
    pub credentials: Option<String>,
    pub region: Option<String>,
    pub max_concurrent: Option<usize>,
}

impl Default for ProviderConfig {
    fn default() -> Self {
        Self {
            api_key: None,
            base_url: None,
            prompt_cache: true,
            api: "chat".to_string(),
            deployment: None,
            api_version: None,
            project: None,
            location: None,
            credentials: None,
            region: None,
            max_concurrent: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CustomCommand {
    Argv(Vec<String>),
    Shell(String),
}

impl Default for CustomCommand {
    fn default() -> Self {
        Self::Shell(String::new())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomToolConfig {
    pub description: String,
    pub command: CustomCommand,
    pub parameters: serde_json::Value,
    pub timeout: u64,
    pub permission: Permission,
    pub env_allowlist: Vec<String>,
}

impl Default for CustomToolConfig {
    fn default() -> Self {
        Self {
            description: String::new(),
            command: CustomCommand::default(),
            parameters: serde_json::json!({"type": "object"}),
            timeout: 30_000,
            permission: Permission::Ask,
            env_allowlist: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WebSearchConfig {
    pub provider: String,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub max_results: usize,
    pub timeout_ms: u64,
    pub cache_ttl_secs: u64,
}

impl Default for WebSearchConfig {
    fn default() -> Self {
        Self {
            provider: "duckduckgo".to_string(),
            api_key: None,
            base_url: None,
            max_results: 5,
            timeout_ms: 10_000,
            cache_ttl_secs: 300,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticsEntryConfig {
    pub glob: String,
    pub command: String,
    pub timeout: u64,
    pub cwd: Option<String>,
}

impl Default for DiagnosticsEntryConfig {
    fn default() -> Self {
        Self {
            glob: String::new(),
            command: String::new(),
            timeout: 60_000,
            cwd: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagnosticsConfig {
    pub entries: Vec<DiagnosticsEntryConfig>,
    pub auto_after_edit: bool,
    pub max_output_bytes: usize,
}

impl Default for DiagnosticsConfig {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            auto_after_edit: false,
            max_output_bytes: 8192,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SnapshotConfig {
    pub auto_before_risky: bool,
    pub max_files: usize,
    pub max_bytes: u64,
}

impl Default for SnapshotConfig {
    fn default() -> Self {
        Self {
            auto_before_risky: true,
            max_files: 2000,
            max_bytes: 50 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LintConfig {
    pub auto_after_edit: bool,
    pub command: String,
    pub timeout: u64,
}

impl Default for LintConfig {
    fn default() -> Self {
        Self {
            auto_after_edit: false,
            command: String::new(),
            timeout: 120_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CoverageConfig {
    pub command: String,
    pub timeout: u64,
}

impl Default for CoverageConfig {
    fn default() -> Self {
        Self {
            command: String::new(),
            timeout: 120_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuditConfig {
    pub auto_after_edit: bool,
    pub command: String,
    pub timeout: u64,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            auto_after_edit: false,
            command: String::new(),
            timeout: 180_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellConfig {
    pub persistent: bool,
}

impl Default for ShellConfig {
    fn default() -> Self {
        Self { persistent: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DebugConfig {
    pub adapter: String,
    pub timeout: u64,
}

impl Default for DebugConfig {
    fn default() -> Self {
        Self {
            adapter: String::new(),
            timeout: 10_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PreviewConfig {
    pub ready_timeout_secs: u64,
    pub host: String,
}

impl Default for PreviewConfig {
    fn default() -> Self {
        Self {
            ready_timeout_secs: 20,
            host: "127.0.0.1".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolOutputConfig {
    pub compress: bool,
    pub max_chars: usize,
    pub head_lines: usize,
    pub tail_lines: usize,
}

impl Default for ToolOutputConfig {
    fn default() -> Self {
        Self {
            compress: true,
            max_chars: 20_000,
            head_lines: 80,
            tail_lines: 40,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolsConfig {
    pub default: Permission,
    pub permissions: BTreeMap<String, Permission>,
    pub rules: BTreeMap<String, BTreeMap<String, Permission>>,
    pub custom: BTreeMap<String, CustomToolConfig>,
    pub web_search: WebSearchConfig,
    pub diagnostics: DiagnosticsConfig,
    pub snapshot: SnapshotConfig,
    pub lint: LintConfig,
    pub coverage: CoverageConfig,
    pub audit: AuditConfig,
    pub shell: ShellConfig,
    pub debug: DebugConfig,
    pub preview: PreviewConfig,
    pub tool_output: ToolOutputConfig,
}

impl Default for ToolsConfig {
    fn default() -> Self {
        Self {
            default: Permission::Ask,
            permissions: BTreeMap::new(),
            rules: BTreeMap::new(),
            custom: BTreeMap::new(),
            web_search: WebSearchConfig::default(),
            diagnostics: DiagnosticsConfig::default(),
            snapshot: SnapshotConfig::default(),
            lint: LintConfig::default(),
            coverage: CoverageConfig::default(),
            audit: AuditConfig::default(),
            shell: ShellConfig::default(),
            debug: DebugConfig::default(),
            preview: PreviewConfig::default(),
            tool_output: ToolOutputConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct McpServerConfig {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub enabled: bool,
    pub transport: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub bearer_token: Option<String>,
    pub timeout_ms: Option<u64>,
}

impl Default for McpServerConfig {
    fn default() -> Self {
        Self {
            command: String::new(),
            args: Vec::new(),
            env: BTreeMap::new(),
            enabled: true,
            transport: "stdio".to_string(),
            url: String::new(),
            headers: BTreeMap::new(),
            bearer_token: None,
            timeout_ms: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpConfig {
    pub servers: BTreeMap<String, McpServerConfig>,
}

impl Serialize for McpConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        self.servers.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for McpConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        struct McpConfigVisitor;

        impl<'de> Visitor<'de> for McpConfigVisitor {
            type Value = McpConfig;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an MCP server table keyed by server name")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: MapAccess<'de>,
            {
                let mut servers = BTreeMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    if key == "servers" {
                        let nested = map.next_value::<BTreeMap<String, McpServerConfig>>()?;
                        servers.extend(nested);
                    } else {
                        let server = map.next_value::<McpServerConfig>()?;
                        servers.insert(key, server);
                    }
                }
                Ok(McpConfig { servers })
            }
        }

        deserializer.deserialize_map(McpConfigVisitor)
    }
}

impl McpServerConfig {
    pub fn is_http(&self) -> bool {
        let transport = self.transport.trim().to_ascii_lowercase();
        if matches!(
            transport.as_str(),
            "http" | "streamable-http" | "streamable_http" | "streamable"
        ) {
            return true;
        }
        !self.url.trim().is_empty() && self.command.trim().is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CompactionConfig {
    pub enabled: bool,
    pub threshold: f64,
    pub keep_recent_turns: usize,
}

impl Default for CompactionConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            threshold: 0.8,
            keep_recent_turns: 2,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubagentTypeConfig {
    pub model: Option<String>,
    pub max_turns: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubagentsConfig {
    pub enabled: bool,
    pub max_turns: usize,
    pub max_parallel: usize,
    pub timeout_secs: u64,
    pub types: BTreeMap<String, SubagentTypeConfig>,
}

impl Default for SubagentsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_turns: 8,
            max_parallel: 4,
            timeout_secs: 300,
            types: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TeamMemberConfig {
    pub name: String,
    pub agent: String,
    pub description: String,
    pub model: Option<String>,
    pub max_turns: Option<usize>,
}

impl Default for TeamMemberConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            agent: "general".to_string(),
            description: String::new(),
            model: None,
            max_turns: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TeamConfig {
    pub description: String,
    pub members: Vec<TeamMemberConfig>,
}

impl TeamConfig {
    pub fn member(&self, name: &str) -> Option<&TeamMemberConfig> {
        self.members
            .iter()
            .find(|member| member.name.eq_ignore_ascii_case(name))
    }

    pub fn member_names(&self) -> Vec<&str> {
        self.members
            .iter()
            .map(|member| member.name.as_str())
            .collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PolicyPreset {
    Strict,
    #[default]
    Balanced,
    Yolo,
}

impl PolicyPreset {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "strict" => Some(Self::Strict),
            "balanced" => Some(Self::Balanced),
            "yolo" => Some(Self::Yolo),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Balanced => "balanced",
            Self::Yolo => "yolo",
        }
    }

    pub fn describe(&self) -> &'static str {
        match self {
            Self::Strict => "every mutating or network tool asks first, safeguard runs in strict mode, autonomous subagents and auto-PR are off",
            Self::Balanced => "read-only tools run freely, mutating and network tools ask, safeguard standard",
            Self::Yolo => "tools run without asking; safeguard still blocks offensive security work",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfig {
    pub preset: PolicyPreset,
    pub rules: Vec<PolicyRuleConfig>,
    pub shell_allowlist_mode: bool,
    pub shell_allowlist: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyRuleConfig {
    pub name: Option<String>,
    pub action: String,
    pub pattern: String,
    pub decision: String,
    pub reason: Option<String>,
}

impl PolicyConfig {
    pub fn apply(&self, config: &mut Config) {
        match self.preset {
            PolicyPreset::Balanced => {}
            PolicyPreset::Strict => {
                for tool in [
                    "shell",
                    "write",
                    "edit",
                    "apply_patch",
                    "background_jobs",
                    "git_commit",
                    "pr_create",
                    "issue_create",
                ] {
                    config
                        .tools
                        .permissions
                        .entry(tool.to_string())
                        .or_insert(Permission::Ask);
                }
                config.safeguard.mode = "strict".to_string();
                config.subagents.enabled = false;
                config.auto_pr.enabled = false;
            }
            PolicyPreset::Yolo => {
                if config.tools.default == Permission::Ask {
                    config.tools.default = Permission::Allow;
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuditLogConfig {
    pub enabled: bool,
    pub path: Option<String>,
}

impl Default for AuditLogConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            path: None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionsConfig {
    pub auto_prune_days: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MultiRepoConfig {
    pub repos: Vec<String>,
    pub base: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceConfig {
    pub path: Option<String>,
    pub user: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncServerConfig {
    pub url: Option<String>,
    pub token: Option<String>,
    pub workspace: String,
}

impl Default for SyncServerConfig {
    fn default() -> Self {
        Self {
            url: None,
            token: None,
            workspace: "default".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncConfig {
    pub remote: Option<String>,
    pub branch: String,
    pub settings: bool,
    pub sessions: bool,
}

impl Default for SyncConfig {
    fn default() -> Self {
        Self {
            remote: None,
            branch: "main".to_string(),
            settings: true,
            sessions: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoPrConfig {
    pub enabled: bool,
    pub branch_prefix: String,
    pub draft: bool,
    pub base: Option<String>,
    pub labels: Vec<String>,
    pub run_on_finish: bool,
}

impl Default for AutoPrConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            branch_prefix: "tipple/".to_string(),
            draft: false,
            base: None,
            labels: Vec::new(),
            run_on_finish: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BudgetConfig {
    pub session_usd: Option<f64>,
    pub daily_usd: Option<f64>,
    pub warn_at: Vec<f64>,
    pub ask_at: Option<f64>,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        Self {
            session_usd: None,
            daily_usd: None,
            warn_at: vec![0.8],
            ask_at: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LongSessionConfig {
    pub enabled: bool,
    pub start_at: String,
    pub min_duration_secs: u64,
    pub max_duration_secs: u64,
    pub tick_secs: u64,
    pub check_in_every_secs: u64,
    pub max_idle_ticks: usize,
    pub max_error_ticks: usize,
    pub max_turns_per_tick: usize,
    pub turn_budget_usd: Option<f64>,
    pub total_budget_usd: Option<f64>,
}

impl Default for LongSessionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            start_at: "now".to_string(),
            min_duration_secs: 0,
            max_duration_secs: 3600,
            tick_secs: 5,
            check_in_every_secs: 300,
            max_idle_ticks: 3,
            max_error_ticks: 3,
            max_turns_per_tick: 12,
            turn_budget_usd: None,
            total_budget_usd: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SafeguardConfig {
    pub mode: String,
    pub authorized_security_testing: bool,
    pub exempt_hosts: Vec<String>,
    pub egress: EgressConfig,
}

impl Default for SafeguardConfig {
    fn default() -> Self {
        Self {
            mode: "standard".to_string(),
            authorized_security_testing: false,
            exempt_hosts: vec![
                "localhost".to_string(),
                "127.0.0.1".to_string(),
                "::1".to_string(),
                "scanme.nmap.org".to_string(),
            ],
            egress: EgressConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct SafeModeConfig {
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EgressConfig {
    pub mode: String,
    pub allow_hosts: Vec<String>,
    pub deny_hosts: Vec<String>,
    pub secret_patterns: Vec<String>,
    pub max_auto_approve_bytes: u64,
}

impl Default for EgressConfig {
    fn default() -> Self {
        Self {
            mode: "standard".to_string(),
            allow_hosts: default_egress_allow_hosts(),
            deny_hosts: Vec::new(),
            secret_patterns: Vec::new(),
            max_auto_approve_bytes: 65_536,
        }
    }
}

pub fn default_egress_allow_hosts() -> Vec<String> {
    [
        "localhost",
        "127.0.0.1",
        "::1",
        "github.com",
        "api.github.com",
        "codeload.github.com",
        "raw.githubusercontent.com",
        "crates.io",
        "index.crates.io",
        "static.crates.io",
        "registry.npmjs.org",
        "pypi.org",
        "upload.pypi.org",
        "files.pythonhosted.org",
        "proxy.golang.org",
        "rubygems.org",
        "registry-1.docker.io",
        "hub.docker.com",
    ]
    .iter()
    .map(|host| (*host).to_string())
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TelemetryConfig {
    pub enabled: bool,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewConfig {
    pub enabled: bool,
    pub auto_approve: bool,
    pub context_lines: usize,
}

impl Default for ReviewConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            auto_approve: false,
            context_lines: 2,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SecondOpinionConfig {
    pub enabled: bool,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub trigger: String,
    pub min_diff_lines: usize,
    pub blocking_severities: Vec<String>,
    pub timeout_secs: u64,
    pub fallback: Vec<ModelRouteConfig>,
    pub consensus: bool,
    pub consensus_tools: Vec<String>,
    pub block_on_unavailable: bool,
}

impl Default for SecondOpinionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: None,
            model: None,
            trigger: "always".to_string(),
            min_diff_lines: 40,
            blocking_severities: vec!["critical".to_string(), "high".to_string()],
            timeout_secs: 45,
            fallback: Vec::new(),
            consensus: false,
            consensus_tools: vec![
                "write".to_string(),
                "edit".to_string(),
                "apply_patch".to_string(),
            ],
            block_on_unavailable: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewBotConfig {
    pub name: String,
    pub focus: String,
    pub prompt: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub timeout_secs: Option<u64>,
}

impl Default for ReviewBotConfig {
    fn default() -> Self {
        Self {
            name: String::new(),
            focus: String::new(),
            prompt: None,
            provider: None,
            model: None,
            timeout_secs: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewBotsConfig {
    pub timeout_secs: u64,
    pub blocking_severities: Vec<String>,
    pub bots: Vec<ReviewBotConfig>,
}

impl Default for ReviewBotsConfig {
    fn default() -> Self {
        Self {
            timeout_secs: 60,
            blocking_severities: vec!["critical".to_string(), "high".to_string()],
            bots: Vec::new(),
        }
    }
}

impl ReviewBotsConfig {
    pub fn default_bots() -> Vec<ReviewBotConfig> {
        vec![
            ReviewBotConfig {
                name: "correctness".to_string(),
                focus: "correctness".to_string(),
                prompt: Some(
                    "Look for logic errors, broken edge cases, incorrect error handling, and places the change misses its stated goal."
                        .to_string(),
                ),
                ..ReviewBotConfig::default()
            },
            ReviewBotConfig {
                name: "security".to_string(),
                focus: "security".to_string(),
                prompt: Some(
                    "Look for injection, unsafe input handling, secret exposure, path traversal, and permission mistakes."
                        .to_string(),
                ),
                ..ReviewBotConfig::default()
            },
            ReviewBotConfig {
                name: "tests".to_string(),
                focus: "tests".to_string(),
                prompt: Some(
                    "Look for missing or weak tests, untested branches, and assertions that would not catch the bug."
                        .to_string(),
                ),
                ..ReviewBotConfig::default()
            },
            ReviewBotConfig {
                name: "performance".to_string(),
                focus: "performance".to_string(),
                prompt: Some(
                    "Look for wasteful work on hot paths, unbounded memory or time growth, and needless I/O."
                        .to_string(),
                ),
                ..ReviewBotConfig::default()
            },
            ReviewBotConfig {
                name: "docs".to_string(),
                focus: "docs".to_string(),
                prompt: Some(
                    "Look for stale or missing documentation, comments that contradict the code, and user-facing text that no longer matches behavior."
                        .to_string(),
                ),
                ..ReviewBotConfig::default()
            },
        ]
    }

    pub fn available(&self) -> Vec<ReviewBotConfig> {
        if self.bots.is_empty() {
            Self::default_bots()
        } else {
            self.bots.clone()
        }
    }

    pub fn selected(&self, names: &[String]) -> Vec<ReviewBotConfig> {
        let available = self.available();
        if names.is_empty() {
            return available;
        }
        available
            .into_iter()
            .filter(|bot| {
                names
                    .iter()
                    .any(|name| name.trim().eq_ignore_ascii_case(bot.name.trim()))
            })
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrReviewConfig {
    pub enabled: bool,
    pub max_comments: usize,
    pub auto_apply: bool,
    pub ignore_users: Vec<String>,
    pub ignore_resolved: bool,
    pub request_review: bool,
}

impl Default for PrReviewConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_comments: 10,
            auto_apply: false,
            ignore_users: vec!["*[bot]".to_string()],
            ignore_resolved: true,
            request_review: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CiWatchConfig {
    pub enabled: bool,
    pub poll_interval_secs: u64,
    pub max_attempts: usize,
    pub react_to: Vec<String>,
    pub auto_push_fixes: bool,
    pub fix_command: Option<String>,
}

impl Default for CiWatchConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_interval_secs: 30,
            max_attempts: 3,
            react_to: vec![
                "failure".to_string(),
                "timed_out".to_string(),
                "action_required".to_string(),
            ],
            auto_push_fixes: true,
            fix_command: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CommitConfig {
    pub scan_secrets: bool,
    pub allow_secrets: bool,
    pub stage_all: bool,
    pub sign: bool,
}

impl Default for CommitConfig {
    fn default() -> Self {
        Self {
            scan_secrets: true,
            allow_secrets: false,
            stage_all: false,
            sign: false,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TriageRuleConfig {
    pub label: String,
    pub keywords: Vec<String>,
    pub paths: Vec<String>,
    pub assignee: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TriageConfig {
    pub rules: Vec<TriageRuleConfig>,
    pub assignees: Vec<String>,
    pub duplicate_threshold: f64,
    pub comment: bool,
    pub limit: usize,
}

impl Default for TriageConfig {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            assignees: Vec::new(),
            duplicate_threshold: 0.5,
            comment: true,
            limit: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ApprovalPushConfig {
    pub enabled: bool,
    pub provider: String,
    pub url: String,
    pub public_url: String,
    pub timeout_secs: u64,
}

impl Default for ApprovalPushConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            provider: "ntfy".to_string(),
            url: String::new(),
            public_url: String::new(),
            timeout_secs: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChangelogConfig {
    pub file: String,
    pub repo_url: Option<String>,
}

impl Default for ChangelogConfig {
    fn default() -> Self {
        Self {
            file: "CHANGELOG.md".to_string(),
            repo_url: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IssuePrConfig {
    pub plan: bool,
    pub test_command: Option<String>,
    pub draft: bool,
    pub labels: Vec<String>,
    pub branch_prefix: String,
}

impl Default for IssuePrConfig {
    fn default() -> Self {
        Self {
            plan: true,
            test_command: None,
            draft: false,
            labels: Vec::new(),
            branch_prefix: "tipple/".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReleaseConfig {
    pub tag_prefix: String,
    pub version_file: String,
    pub changelog_file: String,
    pub commit: bool,
    pub tag: bool,
    pub commit_message: String,
}

impl Default for ReleaseConfig {
    fn default() -> Self {
        Self {
            tag_prefix: "v".to_string(),
            version_file: "Cargo.toml".to_string(),
            changelog_file: "CHANGELOG.md".to_string(),
            commit: true,
            tag: true,
            commit_message: "Release {tag}".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct IssuesConfig {
    pub provider: String,
    pub repo: Option<String>,
    pub github_token: Option<String>,
    pub github_api: Option<String>,
    pub linear_api_key: Option<String>,
    pub linear_team_id: Option<String>,
    pub linear_endpoint: Option<String>,
    pub labels: Vec<String>,
    pub triage: TriageConfig,
}

impl Default for IssuesConfig {
    fn default() -> Self {
        Self {
            provider: "github".to_string(),
            repo: None,
            github_token: None,
            github_api: None,
            linear_api_key: None,
            linear_team_id: None,
            linear_endpoint: None,
            labels: Vec::new(),
            triage: TriageConfig::default(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelRouteConfig {
    pub model: String,
    pub provider: Option<String>,
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelRoleConfig {
    pub model: Option<String>,
    pub provider: Option<String>,
    pub reasoning_effort: Option<String>,
    pub tier: Option<String>,
    pub fallback: Vec<ModelRouteConfig>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoutingTierConfig {
    pub model: Option<String>,
    pub provider: Option<String>,
    pub reasoning_effort: Option<String>,
    pub fallback: Vec<ModelRouteConfig>,
    pub max_input_cost_per_million: Option<f64>,
    pub max_output_cost_per_million: Option<f64>,
    pub require_tools: bool,
    pub require_images: bool,
    pub min_context_window: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoutingConfig {
    pub enabled: bool,
    pub default_tier: Option<String>,
    pub tiers: BTreeMap<String, RoutingTierConfig>,
    pub role_tiers: BTreeMap<String, String>,
    pub tool_tiers: BTreeMap<String, String>,
    pub task_types: BTreeMap<String, ModelRoleConfig>,
}

impl Default for RoutingConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_tier: None,
            tiers: BTreeMap::new(),
            role_tiers: BTreeMap::new(),
            tool_tiers: BTreeMap::new(),
            task_types: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelRolesConfig {
    pub enabled: bool,
    pub cost_aware_summariser: bool,
    pub expensive_usd_per_million: f64,
    pub planner: ModelRoleConfig,
    pub coder: ModelRoleConfig,
    #[serde(alias = "summarizer")]
    pub summariser: ModelRoleConfig,
    pub subagent: ModelRoleConfig,
    pub reviewer: ModelRoleConfig,
    pub tools: BTreeMap<String, ModelRoleConfig>,
}

impl Default for ModelRolesConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            cost_aware_summariser: true,
            expensive_usd_per_million: 3.0,
            planner: ModelRoleConfig::default(),
            coder: ModelRoleConfig::default(),
            summariser: ModelRoleConfig::default(),
            subagent: ModelRoleConfig::default(),
            reviewer: ModelRoleConfig::default(),
            tools: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockerRemoteConfig {
    pub image: Option<String>,
    pub container: Option<String>,
    pub workdir: String,
    pub network: Option<String>,
    pub env: BTreeMap<String, String>,
    pub extra_args: Vec<String>,
    pub timeout_ms: u64,
}

impl Default for DockerRemoteConfig {
    fn default() -> Self {
        Self {
            image: None,
            container: None,
            workdir: "/workspace".to_string(),
            network: None,
            env: BTreeMap::new(),
            extra_args: Vec::new(),
            timeout_ms: 120_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SshRemoteConfig {
    pub host: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity: Option<String>,
    pub remote_root: String,
    pub options: Vec<String>,
    pub sync: bool,
    pub timeout_ms: u64,
}

impl Default for SshRemoteConfig {
    fn default() -> Self {
        Self {
            host: None,
            user: None,
            port: None,
            identity: None,
            remote_root: ".".to_string(),
            options: Vec::new(),
            sync: false,
            timeout_ms: 120_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RemoteConfig {
    pub target: String,
    pub workspace: Option<String>,
    pub docker: DockerRemoteConfig,
    pub ssh: SshRemoteConfig,
    pub ssh_profile: Option<String>,
    pub ssh_profiles: BTreeMap<String, SshRemoteConfig>,
}

impl Default for RemoteConfig {
    fn default() -> Self {
        Self {
            target: "local".to_string(),
            workspace: None,
            docker: DockerRemoteConfig::default(),
            ssh: SshRemoteConfig::default(),
            ssh_profile: None,
            ssh_profiles: BTreeMap::new(),
        }
    }
}

impl RemoteConfig {
    pub fn active_ssh(&self) -> Result<SshRemoteConfig, String> {
        let name = self
            .ssh_profile
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty());
        match name {
            Some(name) => self.ssh_profiles.get(name).cloned().ok_or_else(|| {
                let available = self
                    .ssh_profiles
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                if available.is_empty() {
                    format!(
                        "remote.ssh_profile `{name}` is not defined (no profiles under remote.ssh_profiles)"
                    )
                } else {
                    format!("remote.ssh_profile `{name}` is not defined (available: {available})")
                }
            }),
            None => Ok(self.ssh.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SemanticSearchConfig {
    pub enabled: bool,
    pub backend: String,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub max_file_bytes: usize,
    pub chunk_lines: usize,
    pub max_results: usize,
    pub timeout_ms: u64,
}

impl Default for SemanticSearchConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            backend: "auto".to_string(),
            base_url: None,
            model: None,
            max_file_bytes: 262_144,
            chunk_lines: 40,
            max_results: 10,
            timeout_ms: 15_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    pub url: String,
    pub read_only: bool,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: String::new(),
            read_only: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalConfig {
    pub runtime: String,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub model_path: Option<String>,
    pub binary: Option<String>,
    pub gpu_layers: Option<i32>,
    pub ctx_size: Option<usize>,
    pub threads: Option<usize>,
    pub flash_attn: bool,
    pub extra_args: Vec<String>,
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            runtime: "auto".to_string(),
            base_url: None,
            model: None,
            model_path: None,
            binary: None,
            gpu_layers: None,
            ctx_size: None,
            threads: None,
            flash_attn: false,
            extra_args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LspServerConfig {
    pub command: String,
    pub args: Vec<String>,
    pub extensions: Vec<String>,
    pub env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct LspConfig {
    #[serde(alias = "server")]
    pub servers: Vec<LspServerConfig>,
    pub timeout_secs: Option<u64>,
    pub diagnostics_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(default = "unversioned_config")]
    pub config_version: u32,
    pub general: GeneralConfig,
    pub providers: BTreeMap<String, ProviderConfig>,
    pub databases: BTreeMap<String, DatabaseConfig>,
    pub local: LocalConfig,
    pub tools: ToolsConfig,
    pub mcp: McpConfig,
    pub compaction: CompactionConfig,
    pub subagents: SubagentsConfig,
    #[serde(default)]
    pub teams: BTreeMap<String, TeamConfig>,
    pub hooks: HooksConfig,
    pub review: ReviewConfig,
    pub safeguard: SafeguardConfig,
    pub telemetry: TelemetryConfig,
    pub safe_mode: SafeModeConfig,
    pub second_opinion: SecondOpinionConfig,
    pub review_bots: ReviewBotsConfig,
    pub long_session: LongSessionConfig,
    pub sessions: SessionsConfig,
    pub sync: SyncConfig,
    pub sync_server: SyncServerConfig,
    pub workspace: WorkspaceConfig,
    pub multi_repo: MultiRepoConfig,
    pub auto_pr: AutoPrConfig,
    pub pr_review: PrReviewConfig,
    pub ci_watch: CiWatchConfig,
    pub commit: CommitConfig,
    pub approval_push: ApprovalPushConfig,
    pub changelog: ChangelogConfig,
    pub issue_pr: IssuePrConfig,
    pub release: ReleaseConfig,
    pub issues: IssuesConfig,
    pub budget: BudgetConfig,
    pub roles: ModelRolesConfig,
    pub routing: RoutingConfig,
    pub policy: PolicyConfig,
    pub audit: AuditLogConfig,
    pub remote: RemoteConfig,
    pub semantic_search: SemanticSearchConfig,
    pub marketplace: MarketplaceConfig,
    pub secrets: SecretsConfig,
    pub lsp: LspConfig,
    #[serde(default)]
    pub keys: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            general: GeneralConfig::default(),
            providers: BTreeMap::new(),
            databases: BTreeMap::new(),
            local: LocalConfig::default(),
            secrets: SecretsConfig::default(),
            lsp: LspConfig::default(),
            tools: ToolsConfig::default(),
            mcp: McpConfig::default(),
            compaction: CompactionConfig::default(),
            subagents: SubagentsConfig::default(),
            teams: BTreeMap::new(),
            hooks: HooksConfig::default(),
            review: ReviewConfig::default(),
            safeguard: SafeguardConfig::default(),
            telemetry: TelemetryConfig::default(),
            safe_mode: SafeModeConfig::default(),
            second_opinion: SecondOpinionConfig::default(),
            review_bots: ReviewBotsConfig::default(),
            long_session: LongSessionConfig::default(),
            sessions: SessionsConfig::default(),
            sync: SyncConfig::default(),
            sync_server: SyncServerConfig::default(),
            workspace: WorkspaceConfig::default(),
            multi_repo: MultiRepoConfig::default(),
            auto_pr: AutoPrConfig::default(),
            pr_review: PrReviewConfig::default(),
            ci_watch: CiWatchConfig::default(),
            commit: CommitConfig::default(),
            approval_push: ApprovalPushConfig::default(),
            changelog: ChangelogConfig::default(),
            issue_pr: IssuePrConfig::default(),
            release: ReleaseConfig::default(),
            issues: IssuesConfig::default(),
            budget: BudgetConfig::default(),
            roles: ModelRolesConfig::default(),
            routing: RoutingConfig::default(),
            policy: PolicyConfig::default(),
            audit: AuditLogConfig::default(),
            remote: RemoteConfig::default(),
            semantic_search: SemanticSearchConfig::default(),
            marketplace: MarketplaceConfig::default(),
            keys: BTreeMap::new(),
        }
    }
}

impl Config {
    pub fn provider_config(&self, provider: &str) -> Option<&ProviderConfig> {
        self.providers
            .get(provider)
            .or_else(|| self.providers.get(&provider.to_lowercase()))
            .or_else(|| {
                self.providers
                    .iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(provider))
                    .map(|(_, entry)| entry)
            })
    }

    pub fn max_concurrent_for(&self, provider: &str) -> usize {
        self.provider_config(provider)
            .and_then(|entry| entry.max_concurrent)
            .unwrap_or(self.general.max_concurrent)
            .max(1)
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Parse {
        path: PathBuf,
        message: String,
    },
    Serialize(String),
    UnsupportedVersion {
        path: PathBuf,
        version: u32,
    },
    Profile {
        name: String,
        path: PathBuf,
        message: String,
    },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => write!(f, "config io error at {}: {source}", path.display()),
            Self::Parse { path, message } => write!(f, "config parse error at {}: {message}", path.display()),
            Self::Serialize(message) => write!(f, "config serialize error: {message}"),
            Self::UnsupportedVersion { path, version } => write!(
                f,
                "config at {} uses version {version}, newer than supported version {CONFIG_VERSION}",
                path.display()
            ),
            Self::Profile { name, path, message } => write!(
                f,
                "config profile `{name}` at {}: {message}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    pub portable: bool,
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub state_dir: PathBuf,
    pub sessions_dir: PathBuf,
    pub update_staging_dir: PathBuf,
}

impl Paths {
    pub fn resolve(exe_path: &Path, lookup: &dyn Fn(&str) -> Option<String>) -> Self {
        let exe_dir = exe_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        let portable_root = exe_dir.join(PORTABLE_DIR);
        if portable_root.is_dir() {
            let state_dir = portable_root.join("state");
            return Self {
                portable: true,
                config_file: portable_root.join("config.toml"),
                sessions_dir: state_dir.join("sessions"),
                update_staging_dir: state_dir.join("update"),
                config_dir: portable_root,
                state_dir,
            };
        }

        let home = lookup("HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let config_base = lookup("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".config"));
        let state_base = lookup("XDG_STATE_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local").join("state"));

        let config_dir = config_base.join(APP_NAME);
        let state_dir = state_base.join(APP_NAME);
        Self {
            portable: false,
            config_file: config_dir.join("config.toml"),
            sessions_dir: state_dir.join("sessions"),
            update_staging_dir: state_dir.join("update"),
            config_dir,
            state_dir,
        }
    }
}

pub fn paths() -> Paths {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from(APP_NAME));
    Paths::resolve(&exe, &|key| std::env::var(key).ok())
}

pub fn load_detailed() -> Result<LoadedConfig, ConfigError> {
    let paths = paths();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    load_detailed_from(&paths, &cwd, &|key| std::env::var(key).ok())
}

pub fn load() -> Result<Config, ConfigError> {
    load_detailed().map(|loaded| loaded.config)
}

pub fn load_from(path: &Path) -> Result<Config, ConfigError> {
    match fs::read_to_string(path) {
        Ok(contents) => parse(&contents, path),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(err) => Err(ConfigError::Io {
            path: path.to_path_buf(),
            source: err,
        }),
    }
}

fn parse(contents: &str, path: &Path) -> Result<Config, ConfigError> {
    let mut config: Config = toml::from_str(contents).map_err(|err| ConfigError::Parse {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    if config.config_version == 0 {
        config.config_version = CONFIG_VERSION;
    }
    Ok(config)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOutcome {
    pub from: u32,
    pub to: u32,
    pub backup: Option<PathBuf>,
    pub created: bool,
}

pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|name| name.to_os_string())
        .unwrap_or_else(|| std::ffi::OsString::from("config.toml"));
    name.push(".bak");
    path.with_file_name(name)
}

pub fn migrate_from(path: &Path) -> Result<MigrationOutcome, ConfigError> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            save_to(&Config::default(), path)?;
            return Ok(MigrationOutcome {
                from: 0,
                to: CONFIG_VERSION,
                backup: None,
                created: true,
            });
        }
        Err(err) => {
            return Err(ConfigError::Io {
                path: path.to_path_buf(),
                source: err,
            });
        }
    };
    let mut config: Config = toml::from_str(&contents).map_err(|err| ConfigError::Parse {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    let from = config.config_version;
    if from > CONFIG_VERSION {
        return Err(ConfigError::UnsupportedVersion {
            path: path.to_path_buf(),
            version: from,
        });
    }
    if from == CONFIG_VERSION {
        return Ok(MigrationOutcome {
            from,
            to: CONFIG_VERSION,
            backup: None,
            created: false,
        });
    }
    let backup = backup_path(path);
    fs::copy(path, &backup).map_err(|source| ConfigError::Io {
        path: backup.clone(),
        source,
    })?;
    config.config_version = CONFIG_VERSION;
    save_to(&config, path)?;
    Ok(MigrationOutcome {
        from,
        to: CONFIG_VERSION,
        backup: Some(backup),
        created: false,
    })
}

pub fn save(config: &Config) -> Result<(), ConfigError> {
    save_to(config, &paths().config_file)
}

pub fn save_to(config: &Config, path: &Path) -> Result<(), ConfigError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ConfigError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
    }
    let contents =
        toml::to_string_pretty(config).map_err(|err| ConfigError::Serialize(err.to_string()))?;
    fs::write(path, contents).map_err(|source| ConfigError::Io {
        path: path.to_path_buf(),
        source,
    })
}

pub fn env_var_for_provider(provider: &str) -> String {
    let normalized: String = provider
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_uppercase()
            } else {
                '_'
            }
        })
        .collect();
    format!("{normalized}_API_KEY")
}

pub fn resolve_api_key(provider: &str) -> Option<String> {
    let config = load().unwrap_or_default();
    let store = default_store();
    resolve_api_key_with_store(
        &config,
        provider,
        &|key| std::env::var(key).ok(),
        store.as_ref(),
    )
}

pub fn resolve_api_key_in(
    config: &Config,
    provider: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    resolve_api_key_with(config, provider, lookup, &|_| None)
}

pub fn resolve_api_key_with_store(
    config: &Config,
    provider: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
    store: &dyn SecretStore,
) -> Option<String> {
    resolve_api_key_with(config, provider, lookup, &|provider| {
        lookup_api_key_in(store, provider)
            .ok()
            .flatten()
            .or_else(|| {
                lookup_secret_manager(&config.secrets, provider)
                    .ok()
                    .flatten()
            })
    })
}

pub fn resolve_api_key_with(
    config: &Config,
    provider: &str,
    lookup: &dyn Fn(&str) -> Option<String>,
    secret_lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    let env_key = env_var_for_provider(provider);
    if let Some(value) = lookup(&env_key) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    if let Some(value) = secret_lookup(provider) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    config
        .provider_config(provider)
        .and_then(|entry| entry.api_key.as_deref())
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_string)
}

pub const CONFIG_TOP_LEVEL_KEYS: [&str; 43] = [
    "approval_push",
    "audit",
    "auto_pr",
    "budget",
    "changelog",
    "ci_watch",
    "commit",
    "compaction",
    "config_version",
    "databases",
    "general",
    "hooks",
    "issue_pr",
    "issues",
    "keys",
    "local",
    "long_session",
    "lsp",
    "marketplace",
    "mcp",
    "multi_repo",
    "policy",
    "pr_review",
    "providers",
    "release",
    "remote",
    "review",
    "review_bots",
    "roles",
    "routing",
    "safe_mode",
    "safeguard",
    "second_opinion",
    "secrets",
    "semantic_search",
    "sessions",
    "subagents",
    "sync",
    "sync_server",
    "teams",
    "telemetry",
    "tools",
    "workspace",
];

pub fn unknown_config_keys(contents: &str) -> Vec<String> {
    let Ok(value) = toml::from_str::<toml::Value>(contents) else {
        return Vec::new();
    };
    let Some(table) = value.as_table() else {
        return Vec::new();
    };
    let mut unknown: Vec<String> = table
        .keys()
        .filter(|key| !CONFIG_TOP_LEVEL_KEYS.contains(&key.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    unknown
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir()
                .join(format!("tipple-config-{label}-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn config_version_defaults_and_unversioned_files_upgrade_in_memory() {
        assert_eq!(Config::default().config_version, CONFIG_VERSION);
        let dir = TempDir::new("version");
        let path = dir.path.join("config.toml");
        fs::write(&path, "[general]\ntheme = \"dark\"\n").unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.config_version, CONFIG_VERSION);
        assert_eq!(loaded.general.theme, "dark");
    }

    #[test]
    fn migrate_backs_up_and_writes_current_version() {
        let dir = TempDir::new("migrate");
        let path = dir.path.join("config.toml");
        let original =
            "[general]\ntheme = \"dark\"\n[providers.anthropic]\napi_key = \"sk-secret\"\n";
        fs::write(&path, original).unwrap();
        let outcome = migrate_from(&path).unwrap();
        assert_eq!(outcome.from, 0);
        assert_eq!(outcome.to, CONFIG_VERSION);
        assert!(!outcome.created);
        let backup = dir.path.join("config.toml.bak");
        assert_eq!(outcome.backup.as_deref(), Some(backup.as_path()));
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
        let migrated = fs::read_to_string(&path).unwrap();
        assert!(migrated.contains(&format!("config_version = {CONFIG_VERSION}")));
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.general.theme, "dark");
        assert_eq!(
            loaded
                .providers
                .get("anthropic")
                .and_then(|p| p.api_key.as_deref()),
            Some("sk-secret")
        );
        let again = migrate_from(&path).unwrap();
        assert!(!again.created);
        assert!(again.backup.is_none());
        assert_eq!(again.from, CONFIG_VERSION);
        assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    }

    #[test]
    fn migrate_creates_missing_file_and_rejects_newer_versions() {
        let dir = TempDir::new("migrate-missing");
        let path = dir.path.join("config.toml");
        let created = migrate_from(&path).unwrap();
        assert!(created.created);
        assert!(created.backup.is_none());
        assert_eq!(load_from(&path).unwrap().config_version, CONFIG_VERSION);
        fs::write(&path, format!("config_version = {}\n", CONFIG_VERSION + 1)).unwrap();
        assert!(matches!(
            migrate_from(&path),
            Err(ConfigError::UnsupportedVersion { .. })
        ));
    }

    #[test]
    fn defaults_are_sensible() {
        let config = Config::default();
        assert_eq!(config.general.theme, "tippletree");
        assert_eq!(config.general.default_provider, None);
        assert_eq!(config.general.default_model, None);
        assert!(config.providers.is_empty());
        assert_eq!(config.tools.default, Permission::Ask);
        assert!(config.tools.permissions.is_empty());
    }

    #[test]
    fn missing_file_loads_defaults() {
        let dir = TempDir::new("missing");
        let loaded = load_from(&dir.path.join("config.toml")).unwrap();
        assert_eq!(loaded, Config::default());
    }

    #[test]
    fn partial_file_uses_defaults() {
        let dir = TempDir::new("partial");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[general]\ntheme = \"dark\"\n[providers.anthropic]\napi_key = \"sk-file\"\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.general.theme, "dark");
        assert_eq!(loaded.general.default_provider, None);
        assert_eq!(
            loaded
                .providers
                .get("anthropic")
                .and_then(|p| p.api_key.as_deref()),
            Some("sk-file")
        );
        assert_eq!(loaded.tools.default, Permission::Ask);
    }

    #[test]
    fn prompt_cache_defaults_on_and_can_be_disabled() {
        assert!(ProviderConfig::default().prompt_cache);
        let dir = TempDir::new("prompt-cache");
        let default_path = dir.path.join("default.toml");
        fs::write(
            &default_path,
            "[providers.anthropic]\napi_key = \"sk-file\"\n",
        )
        .unwrap();
        let loaded = load_from(&default_path).unwrap();
        let anthropic = loaded.providers.get("anthropic").unwrap();
        assert!(anthropic.prompt_cache);
        let disabled_path = dir.path.join("disabled.toml");
        fs::write(
            &disabled_path,
            "[providers.anthropic]\napi_key = \"sk-file\"\nprompt_cache = false\n",
        )
        .unwrap();
        let disabled = load_from(&disabled_path).unwrap();
        assert!(!disabled.providers.get("anthropic").unwrap().prompt_cache);
    }

    #[test]
    fn diagnostics_config_parses() {
        let dir = TempDir::new("diagnostics-config");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[tools.diagnostics]\nauto_after_edit = true\nmax_output_bytes = 1024\n[[tools.diagnostics.entries]]\nglob = \"**/*.rs\"\ncommand = \"cargo check\"\ntimeout = 5000\ncwd = \"crates/app\"\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        let diagnostics = &loaded.tools.diagnostics;
        assert!(diagnostics.auto_after_edit);
        assert_eq!(diagnostics.max_output_bytes, 1024);
        assert_eq!(diagnostics.entries.len(), 1);
        assert_eq!(diagnostics.entries[0].glob, "**/*.rs");
        assert_eq!(diagnostics.entries[0].command, "cargo check");
        assert_eq!(diagnostics.entries[0].timeout, 5000);
        assert_eq!(diagnostics.entries[0].cwd.as_deref(), Some("crates/app"));
    }

    #[test]
    fn openai_api_and_azure_provider_config_parse() {
        assert_eq!(ProviderConfig::default().api, "chat");
        let dir = TempDir::new("azure-config");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[providers.openai]\napi_key = \"sk\"\napi = \"responses\"\n[providers.azure]\napi_key = \"az\"\nbase_url = \"https://example.openai.azure.com\"\ndeployment = \"prod\"\napi_version = \"2024-10-21\"\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        let openai = loaded.providers.get("openai").unwrap();
        assert_eq!(openai.api, "responses");
        let azure = loaded.providers.get("azure").unwrap();
        assert_eq!(azure.deployment.as_deref(), Some("prod"));
        assert_eq!(azure.api_version.as_deref(), Some("2024-10-21"));
        assert_eq!(
            azure.base_url.as_deref(),
            Some("https://example.openai.azure.com")
        );
    }

    #[test]
    fn provider_concurrency_limits_parse() {
        let defaults = Config::default();
        assert_eq!(defaults.general.max_concurrent, 2);
        assert_eq!(defaults.max_concurrent_for("anthropic"), 2);
        let dir = TempDir::new("concurrency-config");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[general]\nmax_concurrent = 3\n[providers.anthropic]\nmax_concurrent = 5\n[providers.openai]\napi_key = \"sk\"\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.max_concurrent_for("anthropic"), 5);
        assert_eq!(loaded.max_concurrent_for("openai"), 3);
        assert_eq!(loaded.max_concurrent_for("missing"), 3);
    }

    #[test]
    fn vertex_provider_config_parses() {
        let dir = TempDir::new("vertex-config");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[providers.vertex]\nproject = \"my-project\"\nlocation = \"europe-west4\"\ncredentials = \"/tmp/adc.json\"\nmax_concurrent = 4\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        let vertex = loaded.providers.get("vertex").unwrap();
        assert_eq!(vertex.project.as_deref(), Some("my-project"));
        assert_eq!(vertex.location.as_deref(), Some("europe-west4"));
        assert_eq!(vertex.credentials.as_deref(), Some("/tmp/adc.json"));
        assert_eq!(vertex.max_concurrent, Some(4));
    }

    #[test]
    fn bedrock_provider_config_parses_region_and_credentials() {
        let dir = TempDir::new("bedrock-config");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[providers.bedrock]\napi_key = \"AKIA:SECRET:TOKEN\"\nregion = \"eu-central-1\"\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        let bedrock = loaded.providers.get("bedrock").unwrap();
        assert_eq!(bedrock.api_key.as_deref(), Some("AKIA:SECRET:TOKEN"));
        assert_eq!(bedrock.region.as_deref(), Some("eu-central-1"));
    }

    #[test]
    fn mcp_servers_parse() {
        let dir = TempDir::new("mcp");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[mcp.servers.docs]\ncommand = \"docs-mcp\"\nargs = [\"--stdio\"]\nenv = { TOKEN = \"x\" }\nenabled = true\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        let server = loaded.mcp.servers.get("docs").unwrap();
        assert_eq!(server.command, "docs-mcp");
        assert_eq!(server.args, vec!["--stdio".to_string()]);
        assert_eq!(server.env.get("TOKEN").map(String::as_str), Some("x"));
        assert!(server.enabled);
        let defaults = McpServerConfig::default();
        assert!(defaults.enabled);
    }

    #[test]
    fn mcp_servers_support_direct_and_legacy_layouts() {
        let dir = TempDir::new("mcp-layouts");
        let direct = dir.path.join("direct.toml");
        fs::write(
            &direct,
            "[mcp.docs]\ncommand = \"docs-mcp\"\nargs = [\"--stdio\"]\n[mcp.remote]\nurl = \"https://mcp.example.test/mcp\"\nheaders = { Authorization = \"Bearer x\" }\n",
        )
        .unwrap();
        let loaded = load_from(&direct).unwrap();
        assert_eq!(loaded.mcp.servers.get("docs").unwrap().command, "docs-mcp");
        let remote = loaded.mcp.servers.get("remote").unwrap();
        assert!(remote.is_http());
        assert_eq!(
            remote.headers.get("Authorization").map(String::as_str),
            Some("Bearer x")
        );
        let legacy = dir.path.join("legacy.toml");
        fs::write(&legacy, "[mcp.servers.old]\ncommand = \"old-mcp\"\n").unwrap();
        let loaded = load_from(&legacy).unwrap();
        assert_eq!(loaded.mcp.servers.get("old").unwrap().command, "old-mcp");
        let saved = dir.path.join("saved.toml");
        save_to(&loaded, &saved).unwrap();
        let rendered = fs::read_to_string(&saved).unwrap();
        assert!(rendered.contains("[mcp.old]"), "rendered: {rendered}");
    }

    #[test]
    fn subagent_config_parses() {
        let defaults = Config::default();
        assert!(defaults.subagents.enabled);
        assert_eq!(defaults.subagents.max_turns, 8);
        let dir = TempDir::new("subagents");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[subagents]\nmax_turns = 5\nmax_parallel = 6\ntimeout_secs = 90\n[subagents.types.explore]\nmodel = \"cheap-model\"\nmax_turns = 3\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.subagents.max_turns, 5);
        assert_eq!(loaded.subagents.max_parallel, 6);
        assert_eq!(loaded.subagents.timeout_secs, 90);
        assert_eq!(defaults.subagents.timeout_secs, 300);
        assert_eq!(defaults.subagents.max_parallel, 4);
        let explore = loaded.subagents.types.get("explore").unwrap();
        assert_eq!(explore.model.as_deref(), Some("cheap-model"));
        assert_eq!(explore.max_turns, Some(3));
    }

    #[test]
    fn team_config_parses() {
        let defaults = Config::default();
        assert!(defaults.teams.is_empty());
        let dir = TempDir::new("teams");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[teams.review]\ndescription = \"review crew\"\n\n[[teams.review.members]]\nname = \"scout\"\nagent = \"explore\"\ndescription = \"maps the codebase\"\n\n[[teams.review.members]]\nname = \"critic\"\ndescription = \"finds bugs\"\nmodel = \"claude-haiku-4-5\"\nmax_turns = 3\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        let team = loaded.teams.get("review").unwrap();
        assert_eq!(team.description, "review crew");
        assert_eq!(team.member_names(), vec!["scout", "critic"]);
        let scout = team.member("scout").unwrap();
        assert_eq!(scout.agent, "explore");
        assert_eq!(scout.description, "maps the codebase");
        assert_eq!(scout.max_turns, None);
        let critic = team.member("CRITIC").unwrap();
        assert_eq!(critic.agent, "general");
        assert_eq!(critic.model.as_deref(), Some("claude-haiku-4-5"));
        assert_eq!(critic.max_turns, Some(3));
    }

    #[test]
    fn policy_presets_apply_baseline() {
        let mut config = Config::default();
        assert_eq!(config.policy.preset, PolicyPreset::Balanced);
        assert_eq!(config.safeguard.mode, "standard");
        config
            .tools
            .permissions
            .insert("write".to_string(), Permission::Allow);
        config.policy.preset = PolicyPreset::Strict;
        let policy = config.policy.clone();
        policy.apply(&mut config);
        assert_eq!(config.safeguard.mode, "strict");
        assert!(!config.subagents.enabled);
        assert!(!config.auto_pr.enabled);
        assert_eq!(
            config.tools.permissions.get("write"),
            Some(&Permission::Allow)
        );
        assert_eq!(
            config.tools.permissions.get("shell"),
            Some(&Permission::Ask)
        );

        let mut yolo = Config::default();
        yolo.policy.preset = PolicyPreset::Yolo;
        let policy = yolo.policy.clone();
        policy.apply(&mut yolo);
        assert_eq!(yolo.tools.default, Permission::Allow);
        assert_eq!(yolo.safeguard.mode, "standard");
        assert!(yolo.subagents.enabled);

        let parsed = parse(
            "[policy]\npreset = \"strict\"\n\n[audit]\npath = \"/tmp/audit.jsonl\"\n",
            std::path::Path::new("test.toml"),
        )
        .unwrap();
        assert_eq!(parsed.policy.preset, PolicyPreset::Strict);
        assert!(parsed.audit.enabled);
        assert_eq!(parsed.audit.path.as_deref(), Some("/tmp/audit.jsonl"));
        assert_eq!(PolicyPreset::parse("YOLO"), Some(PolicyPreset::Yolo));
        assert_eq!(PolicyPreset::parse("bogus"), None);
    }

    #[test]
    fn policy_presets_keep_explicit_tools_default() {
        let mut strict = Config::default();
        strict.tools.default = Permission::Allow;
        strict.policy.preset = PolicyPreset::Strict;
        let policy = strict.policy.clone();
        policy.apply(&mut strict);
        assert_eq!(strict.tools.default, Permission::Allow);

        let mut yolo = Config::default();
        yolo.tools.default = Permission::Deny;
        yolo.policy.preset = PolicyPreset::Yolo;
        let policy = yolo.policy.clone();
        policy.apply(&mut yolo);
        assert_eq!(yolo.tools.default, Permission::Deny);
    }

    #[test]
    fn shell_allowlist_config_parses() {
        let defaults = Config::default();
        assert!(!defaults.policy.shell_allowlist_mode);
        assert!(defaults.policy.shell_allowlist.is_empty());
        let parsed = parse(
            "[policy]\nshell_allowlist_mode = true\nshell_allowlist = [\"cargo test\", \"git status\"]\n",
            std::path::Path::new("test.toml"),
        )
        .unwrap();
        assert!(parsed.policy.shell_allowlist_mode);
        assert_eq!(
            parsed.policy.shell_allowlist,
            vec!["cargo test".to_string(), "git status".to_string()]
        );
    }

    #[test]
    fn compaction_defaults_and_overrides_parse() {
        let defaults = Config::default();
        assert!(defaults.compaction.enabled);
        assert!((defaults.compaction.threshold - 0.8).abs() < f64::EPSILON);
        assert_eq!(defaults.compaction.keep_recent_turns, 2);
        let dir = TempDir::new("compaction");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[compaction]\nthreshold = 0.6\nkeep_recent_turns = 4\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        assert!(loaded.compaction.enabled);
        assert!((loaded.compaction.threshold - 0.6).abs() < f64::EPSILON);
        assert_eq!(loaded.compaction.keep_recent_turns, 4);
    }

    #[test]
    fn tool_pattern_rules_parse() {
        let dir = TempDir::new("rules");
        let path = dir.path.join("config.toml");
        fs::write(
            &path,
            "[tools]\ndefault = \"deny\"\n[tools.rules.shell]\n\"git *\" = \"allow\"\n\"rm *\" = \"deny\"\n[tools.rules.write]\n\"src/**\" = \"ask\"\n",
        )
        .unwrap();
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.tools.default, Permission::Deny);
        let shell_rules = loaded.tools.rules.get("shell").unwrap();
        assert_eq!(shell_rules.get("git *"), Some(&Permission::Allow));
        assert_eq!(shell_rules.get("rm *"), Some(&Permission::Deny));
        assert_eq!(
            loaded.tools.rules.get("write").unwrap().get("src/**"),
            Some(&Permission::Ask)
        );
    }

    #[test]
    fn invalid_file_reports_error() {
        let dir = TempDir::new("invalid");
        let path = dir.path.join("config.toml");
        fs::write(&path, "[general\ntheme = ").unwrap();
        assert!(matches!(load_from(&path), Err(ConfigError::Parse { .. })));
    }

    #[test]
    fn round_trip_save_load() {
        let dir = TempDir::new("roundtrip");
        let path = dir.path.join("nested").join("config.toml");
        let mut config = Config::default();
        config.general.theme = "solarized".to_string();
        config.general.default_provider = Some("anthropic".to_string());
        config.general.default_model = Some("claude-sonnet".to_string());
        config.providers.insert(
            "anthropic".to_string(),
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("sk-test".to_string()),
                base_url: Some("https://api.example.test".to_string()),
            },
        );
        config
            .tools
            .permissions
            .insert("shell".to_string(), Permission::Allow);

        save_to(&config, &path).unwrap();
        assert!(path.is_file());
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded, config);
    }

    #[test]
    fn default_home_paths_are_used() {
        let exe = PathBuf::from("/opt/tipple/bin/tipple");
        let paths = Paths::resolve(&exe, &|key| match key {
            "HOME" => Some("/home/tester".to_string()),
            _ => None,
        });
        assert!(!paths.portable);
        assert_eq!(
            paths.config_file,
            PathBuf::from("/home/tester/.config/tippletree/config.toml")
        );
        assert_eq!(
            paths.state_dir,
            PathBuf::from("/home/tester/.local/state/tippletree")
        );
        assert_eq!(
            paths.sessions_dir,
            PathBuf::from("/home/tester/.local/state/tippletree/sessions")
        );
        assert_eq!(
            paths.update_staging_dir,
            PathBuf::from("/home/tester/.local/state/tippletree/update")
        );
    }

    #[test]
    fn xdg_overrides_are_respected() {
        let exe = PathBuf::from("/opt/tipple/bin/tipple");
        let paths = Paths::resolve(&exe, &|key| match key {
            "HOME" => Some("/home/tester".to_string()),
            "XDG_CONFIG_HOME" => Some("/xdg/config".to_string()),
            "XDG_STATE_HOME" => Some("/xdg/state".to_string()),
            _ => None,
        });
        assert_eq!(
            paths.config_file,
            PathBuf::from("/xdg/config/tippletree/config.toml")
        );
        assert_eq!(paths.state_dir, PathBuf::from("/xdg/state/tippletree"));
    }

    #[test]
    fn portable_mode_uses_data_dir_next_to_exe() {
        let dir = TempDir::new("portable");
        let bin = dir.path.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let exe = bin.join("tipple");
        fs::write(&exe, "").unwrap();
        let data_root = bin.join(PORTABLE_DIR);
        fs::create_dir_all(&data_root).unwrap();

        let paths = Paths::resolve(&exe, &|key| match key {
            "HOME" => Some("/home/tester".to_string()),
            _ => None,
        });
        assert!(paths.portable);
        assert_eq!(paths.config_file, data_root.join("config.toml"));
        assert_eq!(paths.state_dir, data_root.join("state"));
        assert_eq!(paths.sessions_dir, data_root.join("state").join("sessions"));
        assert_eq!(
            paths.update_staging_dir,
            data_root.join("state").join("update")
        );

        let config = Config::default();
        save_to(&config, &paths.config_file).unwrap();
        assert_eq!(load_from(&paths.config_file).unwrap(), config);
        assert!(!PathBuf::from("/home/tester/.config/tippletree/config.toml").exists());
    }

    #[test]
    fn env_key_wins_over_config() {
        let mut config = Config::default();
        config.providers.insert(
            "anthropic".to_string(),
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("file-key".to_string()),
                base_url: None,
            },
        );
        let env = |key: &str| {
            if key == "ANTHROPIC_API_KEY" {
                Some("env-key".to_string())
            } else {
                None
            }
        };
        assert_eq!(
            resolve_api_key_in(&config, "anthropic", &env),
            Some("env-key".to_string())
        );
    }

    #[test]
    fn config_key_used_when_env_missing_or_empty() {
        let mut config = Config::default();
        config.providers.insert(
            "openai".to_string(),
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: Some("file-key".to_string()),
                base_url: None,
            },
        );
        assert_eq!(
            resolve_api_key_in(&config, "openai", &no_env),
            Some("file-key".to_string())
        );
        let empty_env = |_: &str| Some(String::new());
        assert_eq!(
            resolve_api_key_in(&config, "openai", &empty_env),
            Some("file-key".to_string())
        );
    }

    #[test]
    fn missing_key_resolves_to_none() {
        let mut config = Config::default();
        config.providers.insert(
            "gemini".to_string(),
            ProviderConfig {
                region: None,
                project: None,
                location: None,
                credentials: None,
                max_concurrent: None,
                api: "chat".to_string(),
                deployment: None,
                api_version: None,
                prompt_cache: true,
                api_key: None,
                base_url: None,
            },
        );
        assert_eq!(resolve_api_key_in(&config, "gemini", &no_env), None);
        assert_eq!(resolve_api_key_in(&config, "unknown", &no_env), None);
    }

    #[test]
    fn parses_model_roles_and_fallbacks() {
        let config = parse(
            r#"
[roles]
enabled = true
cost_aware_summariser = false

[roles.planner]
model = "planner-model"
provider = "openai"
reasoning_effort = "high"

[roles.summariser]
model = "summary-model"
[[roles.summariser.fallback]]
model = "backup-model"
provider = "anthropic"

[roles.tools.task]
model = "task-model"
"#,
            Path::new("config.toml"),
        )
        .unwrap();
        assert!(config.roles.enabled);
        assert!(!config.roles.cost_aware_summariser);
        assert_eq!(config.roles.planner.model.as_deref(), Some("planner-model"));
        assert_eq!(
            config.roles.planner.reasoning_effort.as_deref(),
            Some("high")
        );
        assert_eq!(config.roles.summariser.fallback.len(), 1);
        assert_eq!(config.roles.summariser.fallback[0].model, "backup-model");
        assert_eq!(
            config.roles.tools["task"].model.as_deref(),
            Some("task-model")
        );
    }

    #[test]
    fn parses_routing_tiers_and_capability_requirements() {
        let config = parse(
            r#"
[routing]
default_tier = "quality"

[routing.tiers.quality]
provider = "anthropic"
model = "claude-sonnet-4-5"
require_tools = true
require_images = true
min_context_window = 100000
max_input_cost_per_million = 5.0
max_output_cost_per_million = 25.0
[[routing.tiers.quality.fallback]]
provider = "openai"
model = "gpt-5"

[routing.role_tiers]
summariser = "budget"

[routing.task_types.coding]
model = "gpt-5"

[routing.tool_tiers]
task = "quality"

[roles.coder]
tier = "quality"
"#,
            Path::new("config.toml"),
        )
        .unwrap();
        assert!(config.routing.enabled);
        assert_eq!(config.routing.default_tier.as_deref(), Some("quality"));
        let tier = &config.routing.tiers["quality"];
        assert_eq!(tier.model.as_deref(), Some("claude-sonnet-4-5"));
        assert!(tier.require_tools);
        assert!(tier.require_images);
        assert_eq!(tier.min_context_window, Some(100000));
        assert_eq!(tier.max_input_cost_per_million, Some(5.0));
        assert_eq!(tier.fallback.len(), 1);
        assert_eq!(config.routing.role_tiers["summariser"], "budget");
        assert_eq!(
            config.routing.task_types["coding"].model.as_deref(),
            Some("gpt-5")
        );
        assert_eq!(config.routing.tool_tiers["task"], "quality");
        assert_eq!(config.roles.coder.tier.as_deref(), Some("quality"));
        let defaults = Config::default().routing;
        assert!(defaults.enabled);
        assert!(defaults.tiers.is_empty());
    }

    #[test]
    fn remote_config_parses() {
        let defaults = Config::default().remote;
        assert_eq!(defaults.target, "local");
        assert_eq!(defaults.docker.workdir, "/workspace");
        assert_eq!(defaults.ssh.remote_root, ".");
        assert!(!defaults.ssh.sync);
        let config = crate::parse(
            "[remote]\ntarget = \"ssh\"\nworkspace = \"/tmp/work\"\n[remote.docker]\nimage = \"ubuntu:24.04\"\nnetwork = \"none\"\n[remote.docker.env]\nRUST_LOG = \"debug\"\n[remote.ssh]\nhost = \"dev.example\"\nuser = \"ci\"\nport = 2222\nidentity = \"/tmp/key\"\nremote_root = \"/srv/app\"\nsync = true\noptions = [\"-o\", \"BatchMode=yes\"]\n",
            Path::new("config.toml"),
        )
        .unwrap();
        let remote = config.remote;
        assert_eq!(remote.target, "ssh");
        assert_eq!(remote.workspace.as_deref(), Some("/tmp/work"));
        assert_eq!(remote.docker.image.as_deref(), Some("ubuntu:24.04"));
        assert_eq!(remote.docker.network.as_deref(), Some("none"));
        assert_eq!(
            remote.docker.env.get("RUST_LOG").map(String::as_str),
            Some("debug")
        );
        assert_eq!(remote.ssh.host.as_deref(), Some("dev.example"));
        assert_eq!(remote.ssh.user.as_deref(), Some("ci"));
        assert_eq!(remote.ssh.port, Some(2222));
        assert_eq!(remote.ssh.identity.as_deref(), Some("/tmp/key"));
        assert_eq!(remote.ssh.remote_root, "/srv/app");
        assert!(remote.ssh.sync);
        assert_eq!(
            remote.ssh.options,
            vec!["-o".to_string(), "BatchMode=yes".to_string()]
        );
    }

    #[test]
    fn ssh_profiles_resolve_and_report_missing_names() {
        let config = crate::parse(
            "[remote]\ntarget = \"ssh\"\nssh_profile = \"proxmox\"\n[remote.ssh_profiles.proxmox]\nhost = \"10.0.0.5\"\nuser = \"root\"\nremote_root = \"/opt/app\"\n[remote.ssh_profiles.laptop]\nhost = \"laptop.local\"\n",
            Path::new("config.toml"),
        )
        .unwrap();
        let active = config.remote.active_ssh().unwrap();
        assert_eq!(active.host.as_deref(), Some("10.0.0.5"));
        assert_eq!(active.user.as_deref(), Some("root"));
        assert_eq!(active.remote_root, "/opt/app");
        let mut broken = config.remote.clone();
        broken.ssh_profile = Some("missing".to_string());
        let message = broken.active_ssh().unwrap_err();
        assert!(
            message.contains("remote.ssh_profile `missing`"),
            "{message}"
        );
        assert!(message.contains("available: laptop, proxmox"), "{message}");
    }

    #[test]
    fn semantic_search_config_parses() {
        let defaults = Config::default().semantic_search;
        assert!(defaults.enabled);
        assert_eq!(defaults.backend, "auto");
        assert_eq!(defaults.chunk_lines, 40);
        assert_eq!(defaults.max_results, 10);
        let config = crate::parse(
            "[semantic_search]\nenabled = true\nbackend = \"ollama\"\nbase_url = \"http://127.0.0.1:11434\"\nmodel = \"nomic-embed-text\"\nchunk_lines = 24\nmax_results = 6\nmax_file_bytes = 4096\ntimeout_ms = 2500\n",
            Path::new("config.toml"),
        )
        .unwrap();
        let semantic = config.semantic_search;
        assert_eq!(semantic.backend, "ollama");
        assert_eq!(semantic.base_url.as_deref(), Some("http://127.0.0.1:11434"));
        assert_eq!(semantic.model.as_deref(), Some("nomic-embed-text"));
        assert_eq!(semantic.chunk_lines, 24);
        assert_eq!(semantic.max_results, 6);
        assert_eq!(semantic.max_file_bytes, 4096);
        assert_eq!(semantic.timeout_ms, 2500);
    }

    #[test]
    fn example_config_covers_every_section() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join("config.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let rendered = toml::to_string(&Config::default()).unwrap();
        let value: toml::Value = toml::from_str(&rendered).unwrap();
        for key in value.as_table().unwrap().keys() {
            let present = text.contains(&format!("[{key}]"))
                || text.contains(&format!("[{key}."))
                || text.contains(&format!("[[{key}]]"))
                || text.contains(&format!("[[{key}."))
                || text.contains(&format!("{key} ="))
                || text.contains(&format!("# {key} ="));
            assert!(
                present,
                "examples/config.toml is missing a section for `{key}`"
            );
        }
    }

    #[test]
    fn lsp_server_alias_parses() {
        let config = crate::parse(
            "[[lsp.server]]\ncommand = \"ruby-lsp\"\nextensions = [\"rb\"]\n",
            Path::new("config.toml"),
        )
        .unwrap();
        assert_eq!(config.lsp.servers.len(), 1);
        assert_eq!(config.lsp.servers[0].command, "ruby-lsp");
        assert_eq!(config.lsp.servers[0].extensions, vec!["rb".to_string()]);
    }

    #[test]
    fn example_config_parses_to_defaults() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join("config.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        let config: Config = crate::parse(&text, &path).unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn example_files_parse() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join("tippletree");
        for name in ["reviewer", "docs-writer"] {
            let path = root.join("agents").join(format!("{name}.md"));
            let agent = crate::agents::load_agent_file(&path).unwrap();
            assert_eq!(agent.name, name);
            assert!(!agent.prompt.trim().is_empty());
        }
        for name in ["review", "test-gaps", "explain-module"] {
            let path = root.join("commands").join(format!("{name}.md"));
            let command = crate::commands::load_command_file(&path).unwrap();
            assert_eq!(command.name, name);
            assert!(!command.template.trim().is_empty());
        }
        let skill = crate::skills::load_skill_file(
            &root.join("skills").join("release-notes").join("SKILL.md"),
        )
        .unwrap();
        assert_eq!(skill.name, "release-notes");
        assert!(!skill.instructions.trim().is_empty());
    }

    #[test]
    fn env_var_names_are_provider_based() {
        assert_eq!(env_var_for_provider("anthropic"), "ANTHROPIC_API_KEY");
        assert_eq!(env_var_for_provider("openai"), "OPENAI_API_KEY");
        assert_eq!(env_var_for_provider("gemini"), "GEMINI_API_KEY");
        assert_eq!(env_var_for_provider("openrouter"), "OPENROUTER_API_KEY");
        assert_eq!(env_var_for_provider("azure-openai"), "AZURE_OPENAI_API_KEY");
    }

    struct ConfigRng(u64);

    impl ConfigRng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, limit: usize) -> usize {
            (self.next() % limit as u64) as usize
        }
    }

    #[test]
    fn property_config_parse_survives_arbitrary_toml_text() {
        let alphabet: Vec<char> = "ab09=[]{}.,\"'#\\\n\t-é:".chars().collect();
        let mut rng = ConfigRng(0xc0ff_ee00_1234_5678);
        let path = std::path::Path::new("probe.toml");
        for _ in 0..400 {
            let length = rng.below(60);
            let text: String = (0..length)
                .map(|_| alphabet[rng.below(alphabet.len())])
                .collect();
            if let Ok(config) = parse(&text, path) {
                assert_ne!(config.config_version, 0);
            }
        }
    }

    #[test]
    fn property_default_config_round_trips_through_toml() {
        let default = Config::default();
        let rendered = toml::to_string(&default).expect("default config serializes");
        let parsed =
            parse(&rendered, std::path::Path::new("default.toml")).expect("rendered config parses");
        assert_eq!(parsed, default);
        let reparsed = parse(&rendered, std::path::Path::new("default.toml"))
            .expect("rendered config parses again");
        assert_eq!(reparsed, parsed);
    }

    #[test]
    fn top_level_key_list_matches_the_config_struct() {
        let rendered = toml::to_string(&Config::default()).expect("default config serializes");
        let value: toml::Value = toml::from_str(&rendered).unwrap();
        let mut serialized: Vec<String> = value
            .as_table()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        serialized.sort();
        let mut listed: Vec<String> = CONFIG_TOP_LEVEL_KEYS
            .iter()
            .map(|key| (*key).to_string())
            .collect();
        listed.sort();
        assert_eq!(listed, serialized);
    }

    #[test]
    fn unknown_config_keys_flags_only_unknown_sections() {
        assert!(unknown_config_keys(
            "config_version = 1\n[general]\ntheme = \"dark\"\n\n[policy]\npreset = \"strict\"\n"
        )
        .is_empty());
        let unknown = unknown_config_keys(
            "config_version = 1\n[tool]\ndefault = \"allow\"\n\n[general]\ntheme = \"dark\"\n",
        );
        assert_eq!(unknown, vec!["tool".to_string()]);
        let unknown = unknown_config_keys(
            "[provider.anthropic]\napi_key = \"x\"\n\n[[hooks.entries]]\nevent = \"agent_stop\"\ncommand = \"true\"\n",
        );
        assert_eq!(unknown, vec!["provider".to_string()]);
        assert!(unknown_config_keys("not toml = = =").is_empty());
    }
}
