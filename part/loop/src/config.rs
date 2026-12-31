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
}
