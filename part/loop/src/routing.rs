use std::collections::BTreeSet;

use tipple_config::{ModelRoleConfig, ModelRolesConfig};
use tipple_provider::{curated_models_for, enrich_model};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelRole {
    Planner,
    Coder,
    Summariser,
    Subagent,
    Reviewer,
}

impl ModelRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Planner => "planner",
            Self::Coder => "coder",
            Self::Summariser => "summariser",
            Self::Subagent => "subagent",
            Self::Reviewer => "reviewer",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub provider: String,
    pub model: String,
    pub reasoning_effort: Option<String>,
    pub thinking_budget_tokens: Option<u32>,
}

impl Route {
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        reasoning_effort: Option<String>,
    ) -> Self {
        let thinking_budget_tokens = reasoning_budget(reasoning_effort.as_deref());
        Self {
            provider: provider.into(),
            model: model.into(),
            reasoning_effort,
            thinking_budget_tokens,
        }
    }

    pub fn label(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }
}

pub fn reasoning_budget(effort: Option<&str>) -> Option<u32> {
    let value = effort?.trim().to_ascii_lowercase();
    match value.as_str() {
        "none" | "off" => Some(0),
        "minimal" => Some(1024),
        "low" => Some(2048),
        "medium" => Some(4096),
        "high" => Some(8192),
        "xhigh" | "max" => Some(16384),
        _ => None,
    }
}

fn role_config(roles: &ModelRolesConfig, role: ModelRole) -> &ModelRoleConfig {
    match role {
        ModelRole::Planner => &roles.planner,
        ModelRole::Coder => &roles.coder,
        ModelRole::Summariser => &roles.summariser,
        ModelRole::Subagent => &roles.subagent,
        ModelRole::Reviewer => &roles.reviewer,
    }
}

fn has_config(config: &ModelRoleConfig) -> bool {
    config
        .model
        .as_deref()
        .map(|value| !value.trim().is_empty())
        .unwrap_or(false)
        || config
            .provider
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
        || config
            .reasoning_effort
            .as_deref()
            .map(|value| !value.trim().is_empty())
            .unwrap_or(false)
        || !config.fallback.is_empty()
}

fn cheapest_model(
    session_provider: &str,
    session_model: &str,
    threshold: f64,
    providers: &BTreeSet<String>,
) -> Option<Route> {
    let session = enrich_model(session_provider, session_model)?;
    let session_input = session.input_cost_per_million?;
    let session_output = session.output_cost_per_million?;
    let expensive = session_input >= threshold || session_output >= threshold * 5.0;
    if !expensive {
        return None;
    }
    let mut candidates = Vec::new();
    for provider in providers {
        for model in curated_models_for(provider) {
            let input = model.input_cost_per_million?;
            let output = model.output_cost_per_million?;
            if provider.eq_ignore_ascii_case(session_provider) && model.id == session_model {
                continue;
            }
            if input > session_input || output > session_output {
                continue;
            }
            if input == session_input && output == session_output {
                continue;
            }
            candidates.push((input, output, provider.clone(), model.id));
        }
    }
    candidates.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.total_cmp(&right.1))
            .then_with(|| left.2.cmp(&right.2))
            .then_with(|| left.3.cmp(&right.3))
    });
    candidates
        .into_iter()
        .next()
        .map(|(_, _, provider, model)| Route::new(provider, model, None))
}

fn push_unique(routes: &mut Vec<Route>, route: Route) {
    if route.model.trim().is_empty() {
        return;
    }
    if !routes
        .iter()
        .any(|existing| existing.provider == route.provider && existing.model == route.model)
    {
        routes.push(route);
    }
}

pub fn resolve_role_routes(
    roles: &ModelRolesConfig,
    general_fallbacks: &[String],
    session_provider: &str,
    session_model: &str,
    role: ModelRole,
    tool: Option<&str>,
    providers: &BTreeSet<String>,
) -> Vec<Route> {
    let session = Route::new(session_provider, session_model, None);
    let mut routes = Vec::new();
    if !roles.enabled {
        push_unique(&mut routes, session);
        for model in general_fallbacks {
            push_unique(&mut routes, Route::new(session_provider, model, None));
        }
        return routes;
    }
    let base = role_config(roles, role);
    let selected = tool
        .and_then(|name| roles.tools.get(name))
        .filter(|config| has_config(config))
        .unwrap_or(base);
    let mut reasoning = selected.reasoning_effort.clone();
    let mut primary = if let Some(model) = selected
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let provider = selected
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(session_provider);
        Route::new(provider, model, reasoning.take())
    } else if role == ModelRole::Summariser
        && roles.cost_aware_summariser
        && selected.model.is_none()
    {
        match cheapest_model(
            session_provider,
            session_model,
            roles.expensive_usd_per_million,
            providers,
        ) {
            Some(route) => route,
            None => Route::new(session_provider, session_model, reasoning.take()),
        }
    } else {
        Route::new(session_provider, session_model, reasoning.take())
    };
    if primary.provider.trim().is_empty() {
        primary.provider = session_provider.to_string();
    }
    push_unique(&mut routes, primary);

    for fallback in &selected.fallback {
        let model = fallback.model.trim();
        if model.is_empty() {
            continue;
        }
        let provider = fallback
            .provider
            .as_deref()
            .or(selected.provider.as_deref())
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(session_provider);
        let effort = fallback
            .reasoning_effort
            .clone()
            .or_else(|| selected.reasoning_effort.clone());
        push_unique(&mut routes, Route::new(provider, model, effort));
    }
    for model in general_fallbacks {
        push_unique(
            &mut routes,
            Route::new(session_provider, model.trim(), None),
        );
    }
    routes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn providers(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn unset_role_falls_back_to_session_model() {
        let roles = ModelRolesConfig::default();
        let routes = resolve_role_routes(
            &roles,
            &[],
            "anthropic",
            "claude-haiku-4-5",
            ModelRole::Coder,
            None,
            &providers(&["anthropic"]),
        );
        assert_eq!(routes[0].provider, "anthropic");
        assert_eq!(routes[0].model, "claude-haiku-4-5");
    }

    #[test]
    fn configured_role_uses_its_own_provider_and_fallbacks() {
        let mut roles = ModelRolesConfig::default();
        roles.coder.model = Some("gpt-5-mini".to_string());
        roles.coder.provider = Some("openai".to_string());
        roles.coder.reasoning_effort = Some("low".to_string());
        roles.coder.fallback.push(tipple_config::ModelRouteConfig {
            model: "claude-haiku-4-5".to_string(),
            provider: Some("anthropic".to_string()),
            reasoning_effort: Some("high".to_string()),
        });
        let routes = resolve_role_routes(
            &roles,
            &["gpt-4.1-mini".to_string()],
            "anthropic",
            "claude-sonnet-4-5",
            ModelRole::Coder,
            None,
            &providers(&["anthropic", "openai"]),
        );
        assert_eq!(routes[0].provider, "openai");
        assert_eq!(routes[0].model, "gpt-5-mini");
        assert_eq!(routes[0].thinking_budget_tokens, Some(2048));
        assert_eq!(routes[1].provider, "anthropic");
        assert_eq!(routes[1].model, "claude-haiku-4-5");
        assert_eq!(routes[1].thinking_budget_tokens, Some(8192));
        assert_eq!(routes[2].model, "gpt-4.1-mini");
    }

    #[test]
    fn tool_override_wins_for_subagent_role() {
        let mut roles = ModelRolesConfig::default();
        roles.subagent.model = Some("claude-haiku-4-5".to_string());
        roles.tools.insert(
            "task".to_string(),
            ModelRoleConfig {
                model: Some("gpt-5-mini".to_string()),
                provider: Some("openai".to_string()),
                ..ModelRoleConfig::default()
            },
        );
        let routes = resolve_role_routes(
            &roles,
            &[],
            "anthropic",
            "claude-sonnet-4-5",
            ModelRole::Subagent,
            Some("task"),
            &providers(&["anthropic", "openai"]),
        );
        assert_eq!(routes[0].provider, "openai");
        assert_eq!(routes[0].model, "gpt-5-mini");
    }

    #[test]
    fn cost_aware_summariser_picks_cheapest_configured_model() {
        let roles = ModelRolesConfig::default();
        let routes = resolve_role_routes(
            &roles,
            &[],
            "anthropic",
            "claude-opus-4-1",
            ModelRole::Summariser,
            None,
            &providers(&["anthropic"]),
        );
        assert_eq!(routes[0].model, "claude-3-5-haiku-latest");
    }

    #[test]
    fn cost_aware_summariser_can_be_disabled_or_overridden() {
        let roles = ModelRolesConfig {
            cost_aware_summariser: false,
            ..Default::default()
        };
        let routes = resolve_role_routes(
            &roles,
            &[],
            "anthropic",
            "claude-opus-4-1",
            ModelRole::Summariser,
            None,
            &providers(&["anthropic"]),
        );
        assert_eq!(routes[0].model, "claude-opus-4-1");

        roles.cost_aware_summariser = true;
        roles.summariser.model = Some("gpt-5-mini".to_string());
        roles.summariser.provider = Some("openai".to_string());
        let routes = resolve_role_routes(
            &roles,
            &[],
            "anthropic",
            "claude-opus-4-1",
            ModelRole::Summariser,
            None,
            &providers(&["anthropic", "openai"]),
        );
        assert_eq!(routes[0].provider, "openai");
        assert_eq!(routes[0].model, "gpt-5-mini");
    }
}
