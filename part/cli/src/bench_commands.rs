use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tipple_config::Config;

use crate::eval_commands::{parse_suite, resolve_suite, run_suite, SuiteResult};
use crate::{load_config, BenchAction, BenchArgs, Output};

pub const BENCH_ROLES: &[&str] = &["planner", "coder", "summariser", "subagent", "reviewer"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchRoute {
    pub provider: String,
    pub model: String,
    pub cases: usize,
    pub passed: usize,
    pub failed: usize,
    pub avg_duration_ms: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
    pub error: Option<String>,
}

impl BenchRoute {
    pub fn id(&self) -> String {
        format!("{}/{}", self.provider, self.model)
    }

    pub fn pass_rate(&self) -> f64 {
        if self.cases == 0 {
            return 0.0;
        }
        self.passed as f64 / self.cases as f64
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BenchRun {
    pub id: String,
    pub suite: String,
    pub role: Option<String>,
    pub created_at_ms: u64,
    pub routes: Vec<BenchRoute>,
}

impl BenchRun {
    pub fn ranked(&self) -> Vec<&BenchRoute> {
        let mut routes: Vec<&BenchRoute> = self.routes.iter().collect();
        routes.sort_by(|left, right| {
            right
                .pass_rate()
                .partial_cmp(&left.pass_rate())
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| {
                    left.cost_usd
                        .unwrap_or(0.0)
                        .partial_cmp(&right.cost_usd.unwrap_or(0.0))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| left.avg_duration_ms.cmp(&right.avg_duration_ms))
        });
        routes
    }

    pub fn best(&self) -> Option<&BenchRoute> {
        self.ranked().into_iter().next()
    }
}

pub fn parse_route_spec(spec: &str, default_provider: &str) -> Result<(String, String), String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("empty model route".to_string());
    }
    let known = tipple_provider::known_providers();
    if let Some((provider, model)) = spec.split_once('/') {
        let provider_lower = provider.to_ascii_lowercase();
        if known
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&provider_lower))
        {
            if model.trim().is_empty() {
                return Err(format!("route `{spec}` is missing a model id"));
            }
            return Ok((provider_lower, model.trim().to_string()));
        }
    }
    Ok((default_provider.to_string(), spec.to_string()))
}

pub fn parse_route_specs(
    specs: &str,
    default_provider: &str,
) -> Result<Vec<(String, String)>, String> {
    let mut routes = Vec::new();
    for spec in specs.split(',') {
        if spec.trim().is_empty() {
            continue;
        }
        let route = parse_route_spec(spec, default_provider)?;
        if !routes.contains(&route) {
            routes.push(route);
        }
    }
    if routes.is_empty() {
        return Err("provide at least one route with --models".to_string());
    }
    Ok(routes)
}

pub fn summarize_route(result: &SuiteResult, error: Option<String>) -> BenchRoute {
    let cases = result.cases.len();
    let passed = result.passed();
    let duration: u64 = result.cases.iter().map(|case| case.duration_ms).sum();
    BenchRoute {
        provider: result.provider.clone(),
        model: result.model.clone(),
        cases,
        passed,
        failed: result.failed(),
        avg_duration_ms: if cases == 0 {
            0
        } else {
            duration / cases as u64
        },
        input_tokens: result.cases.iter().map(|case| case.input_tokens).sum(),
        output_tokens: result.cases.iter().map(|case| case.output_tokens).sum(),
        cost_usd: {
            let costs: Vec<f64> = result
                .cases
                .iter()
                .filter_map(|case| case.cost_usd)
                .collect();
            if costs.is_empty() {
                None
            } else {
                Some(costs.iter().sum())
            }
        },
        error,
    }
}

pub fn bench_dir() -> PathBuf {
    tipple_config::paths().state_dir.join("bench")
}

pub fn save_run(run: &BenchRun) -> Result<PathBuf, String> {
    let dir = bench_dir();
    fs::create_dir_all(&dir).map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    let path = dir.join(format!("{}.json", run.id));
    let body = serde_json::to_string_pretty(run).map_err(|err| err.to_string())?;
    fs::write(&path, format!("{body}\n"))
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    Ok(path)
}

pub fn list_runs() -> Vec<(String, PathBuf)> {
    let dir = bench_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut runs: Vec<(String, PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| entry.path().extension().and_then(|ext| ext.to_str()) == Some("json"))
        .filter_map(|entry| {
            let id = entry.path().file_stem()?.to_str()?.to_string();
            Some((id, entry.path()))
        })
        .collect();
    runs.sort_by(|left, right| right.0.cmp(&left.0));
    runs
}

pub fn load_run(id: Option<&str>) -> Result<BenchRun, String> {
    let path = match id {
        Some(id) => {
            let direct = bench_dir().join(format!("{id}.json"));
            if direct.is_file() {
                direct
            } else {
                return Err(format!("no benchmark run with id `{id}`"));
            }
        }
        None => list_runs()
            .into_iter()
            .next()
            .map(|(_, path)| path)
            .ok_or_else(|| "no benchmark runs saved yet; run `tipple bench run`".to_string())?,
    };
    let text = fs::read_to_string(&path)
        .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
    serde_json::from_str(&text).map_err(|err| format!("cannot parse {}: {err}", path.display()))
}

pub fn format_run(run: &BenchRun) -> String {
    let mut out = String::new();
    let role = run
        .role
        .as_deref()
        .map(|role| format!(" · role {role}"))
        .unwrap_or_default();
    out.push_str(&format!(
        "bench {} (suite {}{role}, {} {})\n",
        run.id,
        run.suite,
        run.routes.len(),
        if run.routes.len() == 1 {
            "route"
        } else {
            "routes"
        }
    ));
    out.push_str(&format!(
        "{:<34} {:>8} {:>8} {:>12} {:>9}\n",
        "route", "passed", "avg", "tokens", "cost"
    ));
    for route in run.ranked() {
        let cost = route
            .cost_usd
            .map(|cost| format!("${cost:.4}"))
            .unwrap_or_else(|| "-".to_string());
        out.push_str(&format!(
            "{:<34} {:>8} {:>8} {:>12} {:>9}\n",
            route.id(),
            format!("{}/{}", route.passed, route.cases),
            format!("{:.1}s", route.avg_duration_ms as f64 / 1000.0),
            format!("{}/{}", route.input_tokens, route.output_tokens),
            cost
        ));
        if let Some(error) = &route.error {
            out.push_str(&format!("  error: {error}\n"));
        }
    }
    if let Some(best) = run.best() {
        out.push_str(&format!(
            "best: {} ({:.0}% pass)\n",
            best.id(),
            best.pass_rate() * 100.0
        ));
    }
    out
}

pub fn role_entry<'a>(
    config: &'a mut Config,
    role: &str,
) -> Option<&'a mut tipple_config::ModelRoleConfig> {
    match role.trim().to_ascii_lowercase().as_str() {
        "planner" | "plan" => Some(&mut config.roles.planner),
        "coder" | "code" => Some(&mut config.roles.coder),
        "summariser" | "summarizer" => Some(&mut config.roles.summariser),
        "subagent" => Some(&mut config.roles.subagent),
        "reviewer" | "review" => Some(&mut config.roles.reviewer),
        _ => None,
    }
}

pub fn apply_route(config: &mut Config, role: &str, route: &BenchRoute) -> Result<String, String> {
    let Some(entry) = role_entry(config, role) else {
        return Err(format!(
            "unknown role `{role}` (known: {})",
            BENCH_ROLES.join(", ")
        ));
    };
    entry.provider = Some(route.provider.clone());
    entry.model = Some(route.model.clone());
    Ok(format!(
        "roles.{role}: set to {} / {}",
        route.provider, route.model
    ))
}

pub fn format_unix_ms(ms: u64) -> String {
    let seconds = ms / 1000;
    let days = seconds / 86_400;
    let rem = seconds % 86_400;
    let (year, month, day) = civil_from_days(days as i64);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60
    )
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

struct RunOptions<'a> {
    suite: &'a str,
    models: &'a str,
    role: Option<&'a str>,
    filter: Option<&'a str>,
    json: bool,
    no_save: bool,
    apply: bool,
}

async fn run_command(options: RunOptions<'_>, demo: bool) -> Output {
    let RunOptions {
        suite: suite_spec,
        models,
        role,
        filter,
        json,
        no_save,
        apply,
    } = options;
    let config = match load_config() {
        Ok(config) => config,
        Err(output) => return output,
    };
    if let Some(role) = role {
        if !BENCH_ROLES.contains(&role.to_ascii_lowercase().as_str()) {
            return Output::error(format!(
                "tipple bench: unknown role `{role}` (known: {})",
                BENCH_ROLES.join(", ")
            ));
        }
    }
    let default_provider = config
        .general
        .default_provider
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "anthropic".to_string());
    let routes = match parse_route_specs(models, &default_provider) {
        Ok(routes) => routes,
        Err(error) => return Output::error(format!("tipple bench: {error}")),
    };
    let (label, text) = match resolve_suite(suite_spec) {
        Ok(resolved) => resolved,
        Err(error) => return Output::error(format!("tipple bench: {error}")),
    };
    let suite = match parse_suite(&text, &label) {
        Ok(suite) => suite,
        Err(error) => return Output::error(format!("tipple bench: {error}")),
    };
    let mut scores = Vec::new();
    for (provider, model) in &routes {
        let result = run_suite(&label, &suite, Some(model), Some(provider), filter, demo).await;
        match result {
            Ok(result) => {
                let mut route = summarize_route(&result, None);
                if route.provider == tipple_tui::demo::DEMO_PROVIDER {
                    route.provider = provider.clone();
                    route.model = model.clone();
                }
                scores.push(route);
            }
            Err(error) => scores.push(BenchRoute {
                provider: provider.clone(),
                model: model.clone(),
                cases: 0,
                passed: 0,
                failed: 0,
                avg_duration_ms: 0,
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: None,
                error: Some(error),
            }),
        }
    }
    let run = BenchRun {
        id: format!("bench-{}", now_ms()),
        suite: label,
        role: role.map(|role| role.to_ascii_lowercase()),
        created_at_ms: now_ms(),
        routes: scores,
    };
    let mut notes = Vec::new();
    if !no_save {
        match save_run(&run) {
            Ok(path) => notes.push(format!("saved: {}", path.display())),
            Err(error) => notes.push(format!("save failed: {error}")),
        }
    }
    if apply {
        let Some(best) = run.best() else {
            return Output::error("tipple bench: no routes were scored".to_string());
        };
        let Some(role) = run.role.as_deref() else {
            return Output::error(
                "tipple bench: --apply needs --role so the winning route has a home".to_string(),
            );
        };
        let mut config = config;
        match apply_route(&mut config, role, best) {
            Ok(message) => match tipple_config::save(&config) {
                Ok(()) => notes.push(message),
                Err(error) => return Output::error(format!("tipple bench: {error}")),
            },
            Err(error) => return Output::error(format!("tipple bench: {error}")),
        }
    }
    if json {
        let body = serde_json::to_string_pretty(&run).unwrap_or_else(|_| "{}".to_string());
        return Output {
            stdout: format!("{body}\n"),
            stderr: notes
                .iter()
                .map(|note| format!("{note}\n"))
                .collect::<String>(),
            code: 0,
        };
    }
    let mut text = format_run(&run);
    for note in &notes {
        text.push_str(&format!("{note}\n"));
    }
    Output::ok(text)
}

fn report_command(id: Option<&str>, json: bool) -> Output {
    let run = match load_run(id) {
        Ok(run) => run,
        Err(error) => return Output::error(format!("tipple bench: {error}")),
    };
    if json {
        let body = serde_json::to_string_pretty(&run).unwrap_or_else(|_| "{}".to_string());
        return Output::ok(format!("{body}\n"));
    }
    Output::ok(format_run(&run))
}

fn pick_command(role: Option<&str>, run_id: Option<&str>, apply: bool, json: bool) -> Output {
    let run = match load_run(run_id) {
        Ok(run) => run,
        Err(error) => return Output::error(format!("tipple bench: {error}")),
    };
    let role = role
        .map(|role| role.to_ascii_lowercase())
        .or_else(|| run.role.clone());
    let Some(role) = role else {
        return Output::error(
            "tipple bench: pass --role <role> (the run has no role recorded)".to_string(),
        );
    };
    if !BENCH_ROLES.contains(&role.as_str()) {
        return Output::error(format!(
            "tipple bench: unknown role `{role}` (known: {})",
            BENCH_ROLES.join(", ")
        ));
    }
    let Some(best) = run.best() else {
        return Output::error("tipple bench: the run has no scored routes".to_string());
    };
    let mut notes = Vec::new();
    if apply {
        let mut config = match load_config() {
            Ok(config) => config,
            Err(output) => return output,
        };
        match apply_route(&mut config, &role, best) {
            Ok(message) => match tipple_config::save(&config) {
                Ok(()) => notes.push(message),
                Err(error) => return Output::error(format!("tipple bench: {error}")),
            },
            Err(error) => return Output::error(format!("tipple bench: {error}")),
        }
    }
    if json {
        let payload = serde_json::json!({
            "run": run.id,
            "suite": run.suite,
            "role": role,
            "provider": best.provider,
            "model": best.model,
            "pass_rate": best.pass_rate(),
            "cost_usd": best.cost_usd,
        });
        return Output {
            stdout: format!("{payload}\n"),
            stderr: notes
                .iter()
                .map(|note| format!("{note}\n"))
                .collect::<String>(),
            code: 0,
        };
    }
    let mut out = format!(
        "role {role}: {} ({:.0}% pass on {})\n",
        best.id(),
        best.pass_rate() * 100.0,
        run.suite
    );
    for note in &notes {
        out.push_str(&format!("{note}\n"));
    }
    Output::ok(out)
}

pub async fn bench_command(args: BenchArgs, demo: bool) -> Output {
    match args.action.unwrap_or(BenchAction::Report {
        id: None,
        json: false,
    }) {
        BenchAction::Run {
            suite,
            models,
            role,
            filter,
            json,
            no_save,
            apply,
        } => {
            let options = RunOptions {
                suite: &suite,
                models: &models,
                role: role.as_deref(),
                filter: filter.as_deref(),
                json,
                no_save,
                apply,
            };
            run_command(options, demo).await
        }
        BenchAction::Report { id, json } => report_command(id.as_deref(), json),
        BenchAction::Pick {
            role,
            run,
            apply,
            json,
        } => pick_command(role.as_deref(), run.as_deref(), apply, json),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eval_commands::{CaseResult, SuiteResult};
    use tipple_config::Config;

    fn suite_result(provider: &str, model: &str, passed: usize, failed: usize) -> SuiteResult {
        let mut cases = Vec::new();
        for index in 0..passed {
            cases.push(CaseResult {
                name: format!("ok-{index}"),
                passed: true,
                duration_ms: 1000,
                turns: 1,
                input_tokens: 100,
                output_tokens: 10,
                cost_usd: Some(0.001),
                failures: Vec::new(),
                error: None,
            });
        }
        for index in 0..failed {
            cases.push(CaseResult {
                name: format!("bad-{index}"),
                passed: false,
                duration_ms: 3000,
                turns: 1,
                input_tokens: 100,
                output_tokens: 10,
                cost_usd: Some(0.001),
                failures: vec!["check failed".to_string()],
                error: None,
            });
        }
        SuiteResult {
            suite: "core".to_string(),
            model: model.to_string(),
            provider: provider.to_string(),
            cases,
        }
    }

    #[test]
    fn route_specs_split_known_providers_only() {
        assert_eq!(
            parse_route_spec("anthropic/claude-sonnet-4-5", "openai").unwrap(),
            ("anthropic".to_string(), "claude-sonnet-4-5".to_string())
        );
        assert_eq!(
            parse_route_spec("ollama/qwen2.5-coder:7b", "openai").unwrap(),
            ("ollama".to_string(), "qwen2.5-coder:7b".to_string())
        );
        assert_eq!(
            parse_route_spec("gpt-5", "openai").unwrap(),
            ("openai".to_string(), "gpt-5".to_string())
        );
        assert_eq!(
            parse_route_spec("meta-llama/llama-3.3-70b", "openrouter").unwrap(),
            (
                "openrouter".to_string(),
                "meta-llama/llama-3.3-70b".to_string()
            )
        );
        assert!(parse_route_spec("", "openai").is_err());
        let routes = parse_route_specs("ollama/a, ollama/a, openai/b", "anthropic").unwrap();
        assert_eq!(routes.len(), 2);
        assert!(parse_route_specs(",", "openai").is_err());
    }

    #[test]
    fn summary_totals_and_ranks_routes() {
        let cheap = summarize_route(&suite_result("ollama", "qwen", 2, 0), None);
        assert_eq!(cheap.passed, 2);
        assert_eq!(cheap.cases, 2);
        assert_eq!(cheap.avg_duration_ms, 1000);
        assert_eq!(cheap.input_tokens, 200);
        assert_eq!(cheap.cost_usd, Some(0.002));
        let flaky = summarize_route(&suite_result("openai", "gpt-5", 1, 1), None);
        let run = BenchRun {
            id: "bench-1".to_string(),
            suite: "core".to_string(),
            role: Some("coder".to_string()),
            created_at_ms: 0,
            routes: vec![flaky.clone(), cheap.clone()],
        };
        let ranked = run.ranked();
        assert_eq!(ranked[0].model, "qwen");
        assert_eq!(
            run.best().map(|route| route.model.clone()),
            Some("qwen".to_string())
        );
        assert!(format_run(&run).contains("best: ollama/qwen"));
        assert!(format_run(&run).contains("role coder"));
    }

    #[test]
    fn apply_route_writes_role_fields() {
        let mut config = Config::default();
        let route = BenchRoute {
            provider: "ollama".to_string(),
            model: "qwen2.5-coder:7b".to_string(),
            cases: 2,
            passed: 2,
            failed: 0,
            avg_duration_ms: 1000,
            input_tokens: 10,
            output_tokens: 5,
            cost_usd: None,
            error: None,
        };
        apply_route(&mut config, "coder", &route).unwrap();
        assert_eq!(config.roles.coder.provider.as_deref(), Some("ollama"));
        assert_eq!(
            config.roles.coder.model.as_deref(),
            Some("qwen2.5-coder:7b")
        );
        apply_route(&mut config, "summarizer", &route).unwrap();
        assert_eq!(
            config.roles.summariser.model.as_deref(),
            Some("qwen2.5-coder:7b")
        );
        assert!(apply_route(&mut config, "nope", &route).is_err());
    }

    #[test]
    fn formats_unix_timestamps() {
        assert_eq!(format_unix_ms(0), "1970-01-01 00:00Z");
        assert_eq!(format_unix_ms(1_700_000_000_000), "2023-11-14 22:13Z");
    }
}
