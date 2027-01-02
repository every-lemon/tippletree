use std::collections::BTreeSet;

use tipple_config::{
    ModelRoleConfig, ModelRolesConfig, ModelRouteConfig, RoutingConfig, RoutingTierConfig,
};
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

    pub fn task_type(self) -> &'static str {
        match self {
            Self::Planner => "planning",
            Self::Coder => "coding",
            Self::Summariser => "summarising",
            Self::Subagent => "subagent",
            Self::Reviewer => "reviewing",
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

#[derive(Debug, Clone, PartialEq)]
pub struct RouteDecision {
    pub route: Route,
    pub reason: String,
}

struct Candidate {
    route: Route,
    reason: String,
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
    resolve_role_routes_with_policy(
        roles,
        &RoutingConfig::default(),
        general_fallbacks,
        session_provider,
        session_model,
        role,
        tool,
        providers,
    )
}

pub fn resolve_role_routes_with_policy(
    roles: &ModelRolesConfig,
    routing: &RoutingConfig,
    general_fallbacks: &[String],
    session_provider: &str,
    session_model: &str,
    role: ModelRole,
    tool: Option<&str>,
    providers: &BTreeSet<String>,
) -> Vec<Route> {
    explain_role_routes(
        roles,
        routing,
        general_fallbacks,
        session_provider,
        session_model,
        role,
        tool,
        providers,
    )
    .into_iter()
    .map(|decision| decision.route)
    .collect()
}

fn capability_issue(route: &Route, tier: &RoutingTierConfig) -> Option<String> {
    let provider = route.provider.trim().to_ascii_lowercase();
    let info = tipple_provider::model_with_fallback(&provider, &route.model);
    if let Some(max_input) = tier.max_input_cost_per_million {
        if let Some(input) = info.input_cost_per_million {
            if input > max_input {
                return Some(format!(
                    "input cost ${input:.2}/M exceeds tier limit ${max_input:.2}/M"
                ));
            }
        }
    }
    if let Some(max_output) = tier.max_output_cost_per_million {
        if let Some(output) = info.output_cost_per_million {
            if output > max_output {
                return Some(format!(
                    "output cost ${output:.2}/M exceeds tier limit ${max_output:.2}/M"
                ));
            }
        }
    }
    if let Some(min_context) = tier.min_context_window {
        if info.context_window < min_context {
            return Some(format!(
                "context window {} is below tier minimum {min_context}",
                info.context_window
            ));
        }
    }
    if tier.require_tools && !tipple_tools::capability::supports_tools(&provider) {
        return Some(format!(
            "provider `{provider}` does not support tool calling"
        ));
    }
    if tier.require_images && !tipple_provider::supports_images(&provider, &route.model) {
        return Some(format!(
            "model `{}` does not support image input",
            route.model
        ));
    }
    None
}

pub fn explain_role_routes(
    roles: &ModelRolesConfig,
    routing: &RoutingConfig,
    general_fallbacks: &[String],
    session_provider: &str,
    session_model: &str,
    role: ModelRole,
    tool: Option<&str>,
    providers: &BTreeSet<String>,
) -> Vec<RouteDecision> {
    let session = Route::new(session_provider, session_model, None);
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut push = |route: Route, reason: String, candidates: &mut Vec<Candidate>| {
        if route.model.trim().is_empty() {
            return;
        }
        if seen.insert((route.provider.clone(), route.model.clone())) {
            candidates.push(Candidate { route, reason });
        }
    };
    if !roles.enabled {
        push(
            session,
            "roles disabled: session model".to_string(),
            &mut candidates,
        );
        for model in general_fallbacks {
            push(
                Route::new(session_provider, model, None),
                "general fallback model".to_string(),
                &mut candidates,
            );
        }
        return finish_decisions(candidates, None);
    }
    let base = role_config(roles, role);
    let selected = tool
        .and_then(|name| roles.tools.get(name))
        .filter(|config| has_config(config))
        .unwrap_or(base);
    let tier = if routing.enabled {
        let name = tool
            .and_then(|name| routing.tool_tiers.get(name))
            .map(String::as_str)
            .or_else(|| routing.role_tiers.get(role.as_str()).map(String::as_str))
            .or_else(|| selected.tier.as_deref())
            .or(routing.default_tier.as_deref());
        name.and_then(|name| routing.tiers.get(name).map(|config| (name, config)))
    } else {
        None
    };
    let selected_provider = selected
        .provider
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let mut reasoning = selected.reasoning_effort.clone();
    let (primary, reason) = if let Some((tier_name, tier_config)) = tier {
        let tier_reasoning = tier_config
            .reasoning_effort
            .clone()
            .or_else(|| reasoning.clone());
        if let Some(model) = tier_config
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let provider = tier_config
                .provider
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .or(selected_provider)
                .unwrap_or(session_provider);
            (
                Route::new(provider, model, tier_reasoning),
                format!("tier `{tier_name}` primary"),
            )
        } else if let Some(model) = selected
            .model
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let provider = selected_provider
                .or_else(|| {
                    tier_config
                        .provider
                        .as_deref()
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                })
                .unwrap_or(session_provider);
            (
                Route::new(provider, model, reasoning.take().or(tier_reasoning)),
                format!("tier `{tier_name}` with role model"),
            )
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
                Some(route) => (
                    route,
                    format!("tier `{tier_name}`: cost-aware summariser default"),
                ),
                None => (
                    Route::new(
                        session_provider,
                        session_model,
                        reasoning.take().or(tier_reasoning),
                    ),
                    format!("tier `{tier_name}`: session model"),
                ),
            }
        } else {
            (
                Route::new(
                    session_provider,
                    session_model,
                    reasoning.take().or(tier_reasoning),
                ),
                format!("tier `{tier_name}`: session model"),
            )
        }
    } else if let Some(model) = selected
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let provider = selected_provider.unwrap_or(session_provider);
        (
            Route::new(provider, model, reasoning.take()),
            format!("role `{}` configured model", role.as_str()),
        )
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
            Some(route) => (route, "cost-aware summariser default".to_string()),
            None => (
                Route::new(session_provider, session_model, reasoning.take()),
                "session model default".to_string(),
            ),
        }
    } else {
        (
            Route::new(session_provider, session_model, reasoning.take()),
            "session model default".to_string(),
        )
    };
    let mut primary = primary;
    if primary.provider.trim().is_empty() {
        primary.provider = session_provider.to_string();
    }
    push(primary, reason, &mut candidates);

    let mut fallback_routes: Vec<(ModelRouteConfig, String)> = Vec::new();
    if let Some((tier_name, tier_config)) = tier {
        for (index, fallback) in tier_config.fallback.iter().enumerate() {
            fallback_routes.push((
                ModelRouteConfig {
                    model: fallback.model.clone(),
                    provider: fallback
                        .provider
                        .clone()
                        .or_else(|| tier_config.provider.clone()),
                    reasoning_effort: fallback
                        .reasoning_effort
                        .clone()
                        .or_else(|| tier_config.reasoning_effort.clone()),
                },
                format!("tier `{tier_name}` fallback {}", index + 1),
            ));
        }
    }
    for (index, fallback) in selected.fallback.iter().enumerate() {
        fallback_routes.push((
            fallback.clone(),
            format!("role `{}` fallback {}", role.as_str(), index + 1),
        ));
    }
    for (fallback, reason) in fallback_routes {
        let model = fallback.model.trim();
        if model.is_empty() {
            continue;
        }
        let provider = fallback
            .provider
            .as_deref()
            .or(selected_provider)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or(session_provider);
        let effort = fallback
            .reasoning_effort
            .clone()
            .or_else(|| selected.reasoning_effort.clone());
        push(Route::new(provider, model, effort), reason, &mut candidates);
    }
    for model in general_fallbacks {
        push(
            Route::new(session_provider, model.trim(), None),
            "general fallback model".to_string(),
            &mut candidates,
        );
    }
    finish_decisions(candidates, tier.map(|(name, config)| (name, config)))
}

pub fn explain_task_type_routes(
    roles: &ModelRolesConfig,
    routing: &RoutingConfig,
    general_fallbacks: &[String],
    session_provider: &str,
    session_model: &str,
    task_type: &str,
    fallback_role: ModelRole,
    tool: Option<&str>,
    providers: &BTreeSet<String>,
) -> Vec<RouteDecision> {
    let Some(task_config) = routing
        .task_types
        .get(task_type)
        .filter(|config| has_config(config))
    else {
        return explain_role_routes(
            roles,
            routing,
            general_fallbacks,
            session_provider,
            session_model,
            fallback_role,
            tool,
            providers,
        );
    };
    let mut effective_roles = roles.clone();
    effective_roles.enabled = true;
    match fallback_role {
        ModelRole::Planner => effective_roles.planner = task_config.clone(),
        ModelRole::Coder => effective_roles.coder = task_config.clone(),
        ModelRole::Summariser => effective_roles.summariser = task_config.clone(),
        ModelRole::Subagent => effective_roles.subagent = task_config.clone(),
        ModelRole::Reviewer => effective_roles.reviewer = task_config.clone(),
    }
    let mut effective_routing = routing.clone();
    if let Some(tier) = task_config
        .tier
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        effective_routing
            .role_tiers
            .insert(fallback_role.as_str().to_string(), tier.to_string());
    }
    explain_role_routes(
        &effective_roles,
        &effective_routing,
        general_fallbacks,
        session_provider,
        session_model,
        fallback_role,
        None,
        providers,
    )
}

pub fn resolve_task_type_routes(
    roles: &ModelRolesConfig,
    routing: &RoutingConfig,
    general_fallbacks: &[String],
    session_provider: &str,
    session_model: &str,
    task_type: &str,
    fallback_role: ModelRole,
    tool: Option<&str>,
    providers: &BTreeSet<String>,
) -> Vec<Route> {
    explain_task_type_routes(
        roles,
        routing,
        general_fallbacks,
        session_provider,
        session_model,
        task_type,
        fallback_role,
        tool,
        providers,
    )
    .into_iter()
    .map(|decision| decision.route)
    .collect()
}

fn finish_decisions(
    candidates: Vec<Candidate>,
    tier: Option<(&str, &RoutingTierConfig)>,
) -> Vec<RouteDecision> {
    let Some((tier_name, tier_config)) = tier else {
        return candidates
            .into_iter()
            .map(|candidate| RouteDecision {
                route: candidate.route,
                reason: candidate.reason,
            })
            .collect();
    };
    let mut kept = Vec::new();
    let mut rejected = Vec::new();
    for candidate in candidates {
        match capability_issue(&candidate.route, tier_config) {
            None => kept.push(RouteDecision {
                route: candidate.route,
                reason: candidate.reason,
            }),
            Some(issue) => rejected.push((candidate, issue)),
        }
    }
    if kept.is_empty() {
        return rejected
            .into_iter()
            .map(|(candidate, issue)| RouteDecision {
                route: candidate.route,
                reason: format!(
                    "{}; no route met tier `{tier_name}` requirements ({issue})",
                    candidate.reason
                ),
            })
            .collect();
    }
    let _ = (tier_name, rejected);
    kept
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
    fn task_type_route_overrides_role_route_and_can_fall_back() {
        let mut routing = RoutingConfig::default();
        routing.task_types.insert(
            "coding".to_string(),
            ModelRoleConfig {
                model: Some("strong-coder".to_string()),
                reasoning_effort: Some("high".to_string()),
                ..ModelRoleConfig::default()
            },
        );
        routing.task_types.insert(
            "summarising".to_string(),
            ModelRoleConfig {
                model: Some("cheap-summariser".to_string()),
                reasoning_effort: Some("low".to_string()),
                ..ModelRoleConfig::default()
            },
        );
        let roles = ModelRolesConfig::default();
        let names = providers(&["anthropic"]);
        let coding = resolve_task_type_routes(
            &roles,
            &routing,
            &[],
            "anthropic",
            "claude-sonnet-4-5",
            ModelRole::Coder.task_type(),
            ModelRole::Coder,
            None,
            &names,
        );
        assert_eq!(coding[0].model, "strong-coder");
        assert_eq!(coding[0].thinking_budget_tokens, Some(8192));
        let summarising = resolve_task_type_routes(
            &roles,
            &routing,
            &[],
            "anthropic",
            "claude-sonnet-4-5",
            ModelRole::Summariser.task_type(),
            ModelRole::Summariser,
            None,
            &names,
        );
        assert_eq!(summarising[0].model, "cheap-summariser");
        assert_eq!(summarising[0].thinking_budget_tokens, Some(2048));
        let planning = resolve_task_type_routes(
            &roles,
            &routing,
            &[],
            "anthropic",
            "claude-sonnet-4-5",
            ModelRole::Planner.task_type(),
            ModelRole::Planner,
            None,
            &names,
        );
        assert_eq!(planning[0].provider, "anthropic");
        assert_eq!(planning[0].model, "claude-sonnet-4-5");
    }

    #[test]
    fn cost_aware_summariser_can_be_disabled_or_overridden() {
        let mut roles = ModelRolesConfig {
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

    #[test]
    fn routing_tier_reports_primary_and_fallback_reasons() {
        let roles = ModelRolesConfig::default();
        let mut routing = RoutingConfig::default();
        routing.default_tier = Some("budget".to_string());
        routing.tiers.insert(
            "budget".to_string(),
            RoutingTierConfig {
                provider: Some("anthropic".to_string()),
                model: Some("claude-haiku-4-5".to_string()),
                fallback: vec![ModelRouteConfig {
                    model: "gpt-5-mini".to_string(),
                    provider: Some("openai".to_string()),
                    reasoning_effort: None,
                }],
                ..RoutingTierConfig::default()
            },
        );
        let decisions = explain_role_routes(
            &roles,
            &routing,
            &["gpt-4.1-mini".to_string()],
            "anthropic",
            "claude-sonnet-4-5",
            ModelRole::Coder,
            None,
            &providers(&["anthropic", "openai"]),
        );
        assert_eq!(decisions[0].route.label(), "anthropic/claude-haiku-4-5");
        assert!(decisions[0].reason.contains("tier `budget` primary"));
        assert_eq!(decisions[1].route.label(), "openai/gpt-5-mini");
        assert!(decisions[1].reason.contains("tier `budget` fallback 1"));
        assert_eq!(decisions[2].route.model, "gpt-4.1-mini");
        assert!(decisions[2].reason.contains("general fallback"));
    }

    #[test]
    fn routing_tier_skips_models_missing_required_capabilities() {
        let roles = ModelRolesConfig::default();
        let mut routing = RoutingConfig::default();
        routing.default_tier = Some("vision".to_string());
        routing.tiers.insert(
            "vision".to_string(),
            RoutingTierConfig {
                provider: Some("anthropic".to_string()),
                model: Some("text-only".to_string()),
                require_images: true,
                fallback: vec![ModelRouteConfig {
                    model: "claude-sonnet-4-5".to_string(),
                    provider: Some("anthropic".to_string()),
                    reasoning_effort: None,
                }],
                ..RoutingTierConfig::default()
            },
        );
        let decisions = explain_role_routes(
            &roles,
            &routing,
            &[],
            "anthropic",
            "claude-sonnet-4-5",
            ModelRole::Coder,
            None,
            &providers(&["anthropic"]),
        );
        assert!(!decisions.is_empty());
        assert_eq!(decisions[0].route.model, "claude-sonnet-4-5");
        assert!(decisions
            .iter()
            .all(|decision| decision.route.model != "text-only"));
        assert!(decisions[0].reason.contains("fallback"));
    }

    #[test]
    fn routing_tier_cost_ceiling_and_role_tier_override_apply() {
        let roles = ModelRolesConfig::default();
        let mut routing = RoutingConfig::default();
        routing
            .role_tiers
            .insert("coder".to_string(), "budget".to_string());
        routing.tiers.insert(
            "budget".to_string(),
            RoutingTierConfig {
                provider: Some("anthropic".to_string()),
                model: Some("claude-opus-4-1".to_string()),
                max_input_cost_per_million: Some(1.0),
                fallback: vec![ModelRouteConfig {
                    model: "claude-haiku-4-5".to_string(),
                    provider: Some("anthropic".to_string()),
                    reasoning_effort: None,
                }],
                ..RoutingTierConfig::default()
            },
        );
        let decisions = explain_role_routes(
            &roles,
            &routing,
            &[],
            "anthropic",
            "claude-sonnet-4-5",
            ModelRole::Coder,
            None,
            &providers(&["anthropic"]),
        );
        assert_eq!(decisions[0].route.model, "claude-haiku-4-5");
        assert!(decisions[0].reason.contains("fallback 1"));
    }
}
