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

    pub fn with_pricing(mut self, input_cost_per_million: f64, output_cost_per_million: f64) -> Self {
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
}
