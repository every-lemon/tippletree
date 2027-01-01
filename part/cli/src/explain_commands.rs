use std::path::PathBuf;
use std::sync::Arc;

use tipple_provider::Provider;
use tipple_tools::repo_overview;

use crate::run::{
    apply_agent_instructions, apply_agent_tools, loop_config, resolve_agent, select_model,
    select_provider, stream_agent_with_history_images, tool_registry_in,
};
use crate::{load_config, ExplainArgs, Output};

pub const EXPLAIN_AGENT: &str = "explore";
pub const EXPLAIN_MAX_TURNS: usize = 8;

pub async fn explain_command(args: ExplainArgs, demo: bool) -> Output {
    let cwd = match &args.path {
        Some(path) => {
            let path = PathBuf::from(path);
            if !path.is_dir() {
                return Output::error(format!(
                    "tipple: explain: not a directory: {}",
                    path.display()
                ));
            }
            path
        }
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let overview = repo_overview::scan_repo(&cwd);
    let overview_text = repo_overview::format_overview(&overview);
    let question = args
        .ask
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let Some(question) = question else {
        if args.json {
            let value = repo_overview::overview_json(&overview);
            return Output::ok(format!(
                "{}\n",
                serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
            ));
        }
        return Output::ok(overview_text);
    };
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    let selection = match resolve_agent(&cwd, Some(EXPLAIN_AGENT)) {
        Ok(selection) => selection,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let (provider_name, provider, model): (String, Arc<dyn Provider>, String) = if demo {
        (
            tipple_tui::demo::DEMO_PROVIDER.to_string(),
            Arc::new(tipple_tui::demo::DemoProvider),
            tipple_tui::demo::DEMO_MODEL.to_string(),
        )
    } else {
        let registry = tipple_provider::ProviderRegistry::from_config(&config);
        let available = registry.names();
        let provider_name = select_provider(
            &config,
            &available,
            args.provider.as_deref().or(selection.provider.as_deref()),
        );
        let provider = match registry.resolve(&provider_name) {
            Ok(provider) => provider,
            Err(err) => {
                return crate::friendly_error_output(&err.to_string(), Some(&provider_name), false)
            }
        };
        let model = select_model(
            &config,
            &provider_name,
            args.model.as_deref().or(selection.model.as_deref()),
        );
        (provider_name, provider, model)
    };
    let tools = apply_agent_tools(tool_registry_in(&config, &cwd), &selection);
    let loop_cfg = apply_agent_instructions(
        loop_config(&provider_name, &model, EXPLAIN_MAX_TURNS)
            .with_model_roles(&config.roles)
            .with_fallback_models(config.general.fallback_models.clone()),
        &tools,
        &selection,
    );
    let prompt = repo_overview::onboarding_prompt(question, &overview_text);
    let mut out = Vec::new();
    let mut err = Vec::new();
    let code = stream_agent_with_history_images(
        provider,
        tools,
        loop_cfg,
        cwd,
        Vec::new(),
        prompt,
        Vec::new(),
        false,
        false,
        None,
        None,
        &mut out,
        &mut err,
    )
    .await;
    Output {
        stdout: String::from_utf8_lossy(&out).into_owned(),
        stderr: String::from_utf8_lossy(&err).into_owned(),
        code,
    }
}
