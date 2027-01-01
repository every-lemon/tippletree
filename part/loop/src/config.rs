use std::collections::BTreeMap;

use tipple_provider::enrich_model;

pub const DEFAULT_MAX_TURNS: usize = 25;

#[derive(Debug, Clone)]
pub struct LoopConfig {
    pub model: String,
    pub system: Option<String>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub thinking_budget_tokens: Option<u32>,
    pub max_turns: usize,
    pub input_cost_per_million: Option<f64>,
    pub output_cost_per_million: Option<f64>,
    pub compaction_enabled: bool,
    pub compaction_threshold: f64,
    pub compaction_keep_recent_turns: usize,
    pub context_window: Option<u32>,
    pub subagents_enabled: bool,
    pub subagent_max_turns: usize,
    pub subagent_max_parallel: usize,
    pub subagent_timeout_secs: u64,
    pub subagent_models: BTreeMap<String, String>,
    pub subagent_type_max_turns: BTreeMap<String, usize>,
    pub teams: BTreeMap<String, tipple_config::TeamConfig>,
    pub active_team: Option<String>,
    pub hooks: tipple_config::HooksConfig,
    pub fallback_models: Vec<String>,
    pub roles: Option<tipple_config::ModelRolesConfig>,
    pub routing: Option<tipple_config::RoutingConfig>,
    pub second_opinion: tipple_config::SecondOpinionConfig,
    pub role: Option<String>,
    pub role_tool: Option<String>,
    pub checkpoint_dir: Option<std::path::PathBuf>,
    pub snapshot_dir: Option<std::path::PathBuf>,
    pub tool_output_dir: Option<std::path::PathBuf>,
    pub tool_output_max_chars: Option<usize>,
    pub lint_auto_after_edit: Option<bool>,
    pub auto_continue_max: usize,
    pub failure_ladder_max_attempts: usize,
    pub ledger_path: Option<std::path::PathBuf>,
    pub budget: tipple_config::BudgetConfig,
    pub agent_mode: Option<String>,
    pub safeguard: tipple_config::SafeguardConfig,
    pub safeguard_confirmer: tipple_safeguard::ConfirmerRef,
    pub safeguard_audit_path: Option<std::path::PathBuf>,
    pub audit_log: Option<std::path::PathBuf>,
}

impl LoopConfig {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            system: None,
            max_tokens: None,
            temperature: None,
            thinking_budget_tokens: None,
            max_turns: DEFAULT_MAX_TURNS,
            input_cost_per_million: None,
            output_cost_per_million: None,
            compaction_enabled: true,
            compaction_threshold: 0.8,
            compaction_keep_recent_turns: 2,
            context_window: None,
            subagents_enabled: true,
            subagent_max_turns: 8,
            subagent_max_parallel: 4,
            subagent_timeout_secs: 300,
            subagent_models: BTreeMap::new(),
            subagent_type_max_turns: BTreeMap::new(),
            teams: BTreeMap::new(),
            active_team: None,
            hooks: tipple_config::HooksConfig::default(),
            fallback_models: Vec::new(),
            roles: None,
            routing: None,
            second_opinion: tipple_config::SecondOpinionConfig::default(),
            role: None,
            role_tool: None,
            checkpoint_dir: None,
            snapshot_dir: None,
            tool_output_dir: None,
            tool_output_max_chars: None,
            lint_auto_after_edit: None,
            auto_continue_max: 2,
            failure_ladder_max_attempts: crate::ladder::DEFAULT_MAX_ATTEMPTS,
            ledger_path: None,
            budget: tipple_config::BudgetConfig::default(),
            agent_mode: None,
            safeguard: tipple_config::SafeguardConfig::default(),
            safeguard_confirmer: tipple_safeguard::ConfirmerRef::default(),
            safeguard_audit_path: None,
            audit_log: None,
        }
    }

    pub fn for_provider(provider: &str, model: impl Into<String>) -> Self {
        let model = model.into();
        let mut config = Self::new(model.clone());
        if let Some(info) = enrich_model(provider, &model) {
            config.input_cost_per_million = info.input_cost_per_million;
            config.output_cost_per_million = info.output_cost_per_million;
        }
        config
    }

    pub fn with_safeguard(
        mut self,
        config: &tipple_config::SafeguardConfig,
        confirmer: tipple_safeguard::ConfirmerRef,
    ) -> Self {
        self.safeguard = config.clone();
        self.safeguard_confirmer = confirmer;
        self
    }

    pub fn with_system(mut self, system: impl Into<String>) -> Self {
        self.system = Some(system.into());
        self
    }

    pub fn with_max_turns(mut self, max_turns: usize) -> Self {
        self.max_turns = max_turns;
        self
    }

    pub fn with_max_tokens(mut self, max_tokens: u32) -> Self {
        self.max_tokens = Some(max_tokens);
        self
    }

    pub fn with_temperature(mut self, temperature: f32) -> Self {
        self.temperature = Some(temperature);
        self
    }

    pub fn with_thinking_budget(mut self, tokens: u32) -> Self {
        self.thinking_budget_tokens = Some(tokens);
        self
    }

    pub fn with_pricing(
        mut self,
        input_cost_per_million: f64,
        output_cost_per_million: f64,
    ) -> Self {
        self.input_cost_per_million = Some(input_cost_per_million);
        self.output_cost_per_million = Some(output_cost_per_million);
        self
    }

    pub fn with_compaction_enabled(mut self, enabled: bool) -> Self {
        self.compaction_enabled = enabled;
        self
    }

    pub fn with_compaction_threshold(mut self, threshold: f64) -> Self {
        self.compaction_threshold = threshold;
        self
    }

    pub fn with_keep_recent_turns(mut self, turns: usize) -> Self {
        self.compaction_keep_recent_turns = turns;
        self
    }

    pub fn with_context_window(mut self, context_window: u32) -> Self {
        self.context_window = Some(context_window);
        self
    }

    pub fn with_compaction_config(mut self, compaction: &tipple_config::CompactionConfig) -> Self {
        self.compaction_enabled = compaction.enabled;
        self.compaction_threshold = compaction.threshold;
        self.compaction_keep_recent_turns = compaction.keep_recent_turns;
        self
    }

    pub fn with_subagents_enabled(mut self, enabled: bool) -> Self {
        self.subagents_enabled = enabled;
        self
    }

    pub fn with_ledger_path(mut self, path: impl Into<std::path::PathBuf>) -> Self {
        self.ledger_path = Some(path.into());
        self
    }

    pub fn with_budget(mut self, budget: &tipple_config::BudgetConfig) -> Self {
        self.budget = budget.clone();
        self
    }

    pub fn with_auto_continue(mut self, max: usize) -> Self {
        self.auto_continue_max = max;
        self
    }

    pub fn with_failure_ladder(mut self, max_attempts: usize) -> Self {
        self.failure_ladder_max_attempts = max_attempts;
        self
    }

    pub fn with_checkpoint_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.checkpoint_dir = Some(dir.into());
        self
    }

    pub fn with_snapshot_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.snapshot_dir = Some(dir.into());
        self
    }

    pub fn with_lint_auto_after_edit(mut self, enabled: bool) -> Self {
        self.lint_auto_after_edit = Some(enabled);
        self
    }

    pub fn with_tool_output_dir(mut self, dir: impl Into<std::path::PathBuf>) -> Self {
        self.tool_output_dir = Some(dir.into());
        self
    }

    pub fn with_tool_output_max_chars(mut self, max_chars: usize) -> Self {
        self.tool_output_max_chars = Some(max_chars);
        self
    }

    pub fn with_model_roles(mut self, roles: &tipple_config::ModelRolesConfig) -> Self {
        self.roles = Some(roles.clone());
        self
    }

    pub fn with_routing(mut self, routing: &tipple_config::RoutingConfig) -> Self {
        self.routing = Some(routing.clone());
        self
    }

    pub fn with_second_opinion_config(
        mut self,
        config: &tipple_config::SecondOpinionConfig,
    ) -> Self {
        self.second_opinion = config.clone();
        self
    }

    pub fn with_role(mut self, role: impl Into<String>) -> Self {
        self.role = Some(role.into());
        self
    }

    pub fn with_role_tool(mut self, tool: impl Into<String>) -> Self {
        self.role_tool = Some(tool.into());
        self
    }

    pub fn with_fallback_models(mut self, models: Vec<String>) -> Self {
        self.fallback_models = models;
        self
    }

    pub fn with_hooks(mut self, hooks: &tipple_config::HooksConfig) -> Self {
        self.hooks = hooks.clone();
        self
    }

    pub fn with_agent_mode(mut self, mode: impl Into<String>) -> Self {
        let mode = mode.into();
        if !mode.trim().is_empty() {
            self.agent_mode = Some(mode);
        }
        self
    }

    pub fn with_audit(mut self, audit: &tipple_config::AuditLogConfig) -> Self {
        self.audit_log = if audit.enabled {
            Some(
                audit
                    .path
                    .as_deref()
                    .map(str::trim)
                    .filter(|path| !path.is_empty())
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|| {
                        tipple_config::paths()
                            .state_dir
                            .join("audit")
                            .join("tool-calls.jsonl")
                    }),
            )
        } else {
            None
        };
        self
    }

    pub fn with_teams(mut self, teams: &BTreeMap<String, tipple_config::TeamConfig>) -> Self {
        self.teams = teams.clone();
        self
    }

    pub fn with_active_team(mut self, team: impl Into<String>) -> Self {
        let team = team.into();
        if !team.trim().is_empty() {
            self.active_team = Some(team.trim().to_string());
        }
        self
    }

    pub fn with_subagent_config(mut self, subagents: &tipple_config::SubagentsConfig) -> Self {
        self.subagents_enabled = subagents.enabled;
        self.subagent_max_turns = subagents.max_turns.max(1);
        self.subagent_max_parallel = subagents.max_parallel.max(1);
        self.subagent_timeout_secs = subagents.timeout_secs.max(1);
        self.subagent_models.clear();
        self.subagent_type_max_turns.clear();
        for (name, config) in &subagents.types {
            if let Some(model) = &config.model {
                self.subagent_models.insert(name.clone(), model.clone());
            }
            if let Some(max_turns) = config.max_turns {
                self.subagent_type_max_turns
                    .insert(name.clone(), max_turns.max(1));
            }
        }
        self
    }
}

pub fn default_system_prompt(tool_names: &[String]) -> String {
    let tools = if tool_names.is_empty() {
        "none".to_string()
    } else {
        tool_names.join(", ")
    };
    format!(
        "You are TippleTree, a terminal coding agent. Use the available tools carefully: read, glob, and grep inspect the workspace; write, edit, and apply_patch modify it; todo tracks multi-step tasks; web_fetch reads public web pages; task and parallel_tasks delegate self-contained work to subagents. Tool calls may require user permission; if a tool is denied, report the reason instead of retrying the same call. Available tools: {tools}."
    )
}
