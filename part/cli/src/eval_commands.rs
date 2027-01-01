use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tipple_config::Config;
use tipple_loop::{AgentEvent, AgentLoop, Cancellation};
use tipple_provider::Provider;

use crate::run::{apply_agent_instructions, loop_config, tool_registry_in};
use crate::{EvalAction, EvalArgs, Output};

const BUILTIN_SUITES: [(&str, &str); 4] = [
    ("core", include_str!("../evals/core.toml")),
    ("demo", include_str!("../evals/demo.toml")),
    ("golden", include_str!("../evals/golden.toml")),
    ("prompts", include_str!("../evals/prompts.toml")),
];

#[derive(Debug, Clone, Deserialize)]
pub struct EvalSuite {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub cases: Vec<EvalCase>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EvalCase {
    pub name: String,
    pub prompt: String,
    #[serde(default)]
    pub files: BTreeMap<String, String>,
    #[serde(default)]
    pub checks: Vec<EvalCheck>,
    #[serde(default)]
    pub max_turns: Option<usize>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EvalCheck {
    FileExists {
        path: String,
    },
    FileContains {
        path: String,
        text: String,
    },
    FileNotContains {
        path: String,
        text: String,
    },
    FileEquals {
        path: String,
        text: String,
    },
    OutputContains {
        text: String,
    },
    OutputNotContains {
        text: String,
    },
    Command {
        command: String,
        #[serde(default)]
        expect_exit: Option<i32>,
        #[serde(default)]
        stdout_contains: Option<String>,
        #[serde(default)]
        timeout_secs: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckResult {
    pub passed: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CaseResult {
    pub name: String,
    pub passed: bool,
    pub duration_ms: u64,
    pub turns: usize,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cost_usd: Option<f64>,
    pub failures: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SuiteResult {
    pub suite: String,
    pub model: String,
    pub provider: String,
    pub cases: Vec<CaseResult>,
}

impl SuiteResult {
    pub fn passed(&self) -> usize {
        self.cases.iter().filter(|case| case.passed).count()
    }

    pub fn failed(&self) -> usize {
        self.cases.len() - self.passed()
    }
}

pub fn parse_suite(text: &str, label: &str) -> Result<EvalSuite, String> {
    let suite: EvalSuite =
        toml::from_str(text).map_err(|err| format!("{label}: cannot parse eval suite: {err}"))?;
    validate_suite(&suite, label)?;
    Ok(suite)
}

fn validate_relative(kind: &str, path: &str, case: &str) -> Result<(), String> {
    tipple_config::plugins::safe_relative_path(kind, path)
        .map(|_| ())
        .map_err(|err| format!("case `{case}`: {err}"))
}

pub fn validate_suite(suite: &EvalSuite, label: &str) -> Result<(), String> {
    if suite.cases.is_empty() {
        return Err(format!("{label}: eval suite has no [[cases]]"));
    }
    let mut seen = Vec::new();
    for case in &suite.cases {
        let name = case.name.trim();
        if name.is_empty() {
            return Err(format!("{label}: eval case needs a name"));
        }
        if seen.iter().any(|existing| existing == name) {
            return Err(format!("{label}: duplicate eval case `{name}`"));
        }
        seen.push(name.to_string());
        if case.prompt.trim().is_empty() {
            return Err(format!("{label}: case `{name}` needs a prompt"));
        }
        if case.checks.is_empty() {
            return Err(format!("{label}: case `{name}` needs at least one check"));
        }
        if case.max_turns == Some(0) {
            return Err(format!(
                "{label}: case `{name}` max_turns must be at least 1"
            ));
        }
        for path in case.files.keys() {
            validate_relative("seed file", path, name)?;
        }
        for check in &case.checks {
            match check {
                EvalCheck::FileExists { path }
                | EvalCheck::FileContains { path, .. }
                | EvalCheck::FileNotContains { path, .. }
                | EvalCheck::FileEquals { path, .. } => {
                    validate_relative("check path", path, name)?;
                }
                EvalCheck::Command { command, .. } => {
                    if command.trim().is_empty() {
                        return Err(format!("{label}: case `{name}` has an empty command check"));
                    }
                }
                EvalCheck::OutputContains { .. } | EvalCheck::OutputNotContains { .. } => {}
            }
        }
    }
    Ok(())
}

pub fn builtin_suites() -> Vec<(String, String)> {
    BUILTIN_SUITES
        .iter()
        .map(|(name, text)| ((*name).to_string(), (*text).to_string()))
        .collect()
}

pub fn project_suites(cwd: &Path) -> Vec<(String, PathBuf)> {
    let dir = cwd.join(".tippletree").join("evals");
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut suites: Vec<(String, PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("toml"))
        .filter_map(|path| {
            let name = path.file_stem()?.to_str()?.to_string();
            Some((name, path))
        })
        .collect();
    suites.sort();
    suites
}

pub fn resolve_suite(spec: &str) -> Result<(String, String), String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("eval suite name cannot be empty".to_string());
    }
    let path = Path::new(spec);
    if path.is_file() {
        let text = fs::read_to_string(path)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        let label = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(spec)
            .to_string();
        return Ok((label, text));
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some((name, path)) = project_suites(&cwd)
        .into_iter()
        .find(|(name, _)| name == spec)
    {
        let text = fs::read_to_string(&path)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        return Ok((name, text));
    }
    for (name, text) in builtin_suites() {
        if name == spec {
            return Ok((name, text));
        }
    }
    let available: Vec<String> = builtin_suites()
        .into_iter()
        .map(|(name, _)| name)
        .chain(project_suites(&cwd).into_iter().map(|(name, _)| name))
        .collect();
    Err(format!(
        "unknown eval suite `{spec}` (available: {})",
        if available.is_empty() {
            "none".to_string()
        } else {
            available.join(", ")
        }
    ))
}

pub fn evaluate_checks(checks: &[EvalCheck], workspace: &Path, output: &str) -> Vec<CheckResult> {
    checks
        .iter()
        .map(|check| evaluate_check(check, workspace, output))
        .collect()
}

fn evaluate_check(check: &EvalCheck, workspace: &Path, output: &str) -> CheckResult {
    match check {
        EvalCheck::FileExists { path } => {
            let full = workspace.join(path);
            if full.is_file() {
                CheckResult {
                    passed: true,
                    detail: format!("{path} exists"),
                }
            } else {
                CheckResult {
                    passed: false,
                    detail: format!("{path} does not exist"),
                }
            }
        }
        EvalCheck::FileContains { path, text } => match fs::read_to_string(workspace.join(path)) {
            Ok(body) if body.contains(text) => CheckResult {
                passed: true,
                detail: format!("{path} contains expected text"),
            },
            Ok(_) => CheckResult {
                passed: false,
                detail: format!("{path} does not contain `{text}`"),
            },
            Err(err) => CheckResult {
                passed: false,
                detail: format!("cannot read {path}: {err}"),
            },
        },
        EvalCheck::FileNotContains { path, text } => match fs::read_to_string(workspace.join(path))
        {
            Ok(body) if !body.contains(text) => CheckResult {
                passed: true,
                detail: format!("{path} does not contain `{text}`"),
            },
            Ok(_) => CheckResult {
                passed: false,
                detail: format!("{path} still contains `{text}`"),
            },
            Err(err) => CheckResult {
                passed: false,
                detail: format!("cannot read {path}: {err}"),
            },
        },
        EvalCheck::FileEquals { path, text } => match fs::read_to_string(workspace.join(path)) {
            Ok(body) if body == *text => CheckResult {
                passed: true,
                detail: format!("{path} matches expected content"),
            },
            Ok(_) => CheckResult {
                passed: false,
                detail: format!("{path} content does not match"),
            },
            Err(err) => CheckResult {
                passed: false,
                detail: format!("cannot read {path}: {err}"),
            },
        },
        EvalCheck::OutputContains { text } => {
            if output.contains(text) {
                CheckResult {
                    passed: true,
                    detail: format!("output contains `{text}`"),
                }
            } else {
                CheckResult {
                    passed: false,
                    detail: format!("output does not contain `{text}`"),
                }
            }
        }
        EvalCheck::OutputNotContains { text } => {
            if !output.contains(text) {
                CheckResult {
                    passed: true,
                    detail: format!("output does not contain `{text}`"),
                }
            } else {
                CheckResult {
                    passed: false,
                    detail: format!("output contains `{text}`"),
                }
            }
        }
        EvalCheck::Command {
            command,
            expect_exit,
            stdout_contains,
            timeout_secs,
        } => {
            let mut child = std::process::Command::new("bash");
            child
                .arg("-c")
                .arg(command)
                .env(
                    "TIPPLETREE_EVAL_BIN",
                    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("tipple")),
                )
                .current_dir(workspace)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            tipple_sandbox::isolate_process_group_std(&mut child);
            let limit = Duration::from_secs(timeout_secs.unwrap_or(60).max(1));
            let output_result = run_with_timeout(&mut child, limit);
            let expected = expect_exit.unwrap_or(0);
            match output_result {
                Err(err) => CheckResult {
                    passed: false,
                    detail: format!("command `{command}` failed to run: {err}"),
                },
                Ok(None) => CheckResult {
                    passed: false,
                    detail: format!("command `{command}` timed out after {}s", limit.as_secs()),
                },
                Ok(Some(finished)) => {
                    let code = finished.status.code().unwrap_or(-1);
                    let stdout = String::from_utf8_lossy(&finished.stdout).to_string();
                    if code != expected {
                        return CheckResult {
                            passed: false,
                            detail: format!(
                                "command `{command}` exited {code}, expected {expected}"
                            ),
                        };
                    }
                    if let Some(needle) = stdout_contains {
                        if !stdout.contains(needle) {
                            return CheckResult {
                                passed: false,
                                detail: format!("command `{command}` output missing `{needle}`"),
                            };
                        }
                    }
                    CheckResult {
                        passed: true,
                        detail: format!("command `{command}` passed"),
                    }
                }
            }
        }
    }
}

fn run_with_timeout(
    command: &mut std::process::Command,
    limit: Duration,
) -> Result<Option<std::process::Output>, String> {
    let mut child = command
        .spawn()
        .map_err(|err| format!("spawn failed: {err}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child
                    .wait_with_output()
                    .map(Some)
                    .map_err(|err| format!("wait failed: {err}"));
            }
            Ok(None) => {
                if start.elapsed() >= limit {
                    tipple_sandbox::kill_process_group(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => return Err(format!("wait failed: {err}")),
        }
    }
}

fn slug(text: &str) -> String {
    let slug: String = text
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    slug.trim_matches('-').to_string()
}

struct PreparedProvider {
    name: String,
    model: String,
    provider: Arc<dyn Provider>,
}

fn prepare_provider(
    config: &Config,
    suite: &EvalSuite,
    model: Option<&str>,
    provider: Option<&str>,
    demo: bool,
) -> Result<PreparedProvider, String> {
    if demo {
        return Ok(PreparedProvider {
            name: tipple_tui::demo::DEMO_PROVIDER.to_string(),
            model: tipple_tui::demo::DEMO_MODEL.to_string(),
            provider: Arc::new(tipple_tui::demo::DemoProvider),
        });
    }
    let registry = tipple_provider::ProviderRegistry::from_config(config);
    let available = registry.names();
    let requested_provider = provider
        .or(suite.provider.as_deref())
        .or(config.general.default_provider.as_deref());
    let provider_name = crate::run::select_provider(config, &available, requested_provider);
    let provider = registry
        .resolve(&provider_name)
        .map_err(|err| err.to_string())?;
    let model = crate::run::select_model(config, &provider_name, model.or(suite.model.as_deref()));
    Ok(PreparedProvider {
        name: provider_name,
        model,
        provider,
    })
}

struct CaseRun {
    output: String,
    errors: Vec<String>,
    turns: usize,
    input_tokens: u64,
    output_tokens: u64,
    cost_usd: Option<f64>,
    permission_blocked: bool,
}

async fn run_case_agent(
    provider: Arc<dyn Provider>,
    provider_name: &str,
    model: &str,
    config: &Config,
    workspace: &Path,
    prompt: &str,
    max_turns: usize,
    timeout: Duration,
) -> Result<CaseRun, String> {
    let tools = tool_registry_in(config, workspace);
    let selection = crate::run::resolve_agent(workspace, Some("general"))?;
    let tools = crate::run::apply_agent_tools(tools, &selection);
    let loop_cfg = apply_agent_instructions(
        loop_config(provider_name, model, max_turns),
        &tools,
        &selection,
    );
    let agent = AgentLoop::new(provider, tools, loop_cfg, workspace.to_path_buf());
    let cancel = Cancellation::new();
    let history = vec![tipple_provider::Message::user(prompt.to_string())];
    let (mut rx, handle) = agent.run_in_background(history, cancel.clone());
    let mut run = CaseRun {
        output: String::new(),
        errors: Vec::new(),
        turns: 0,
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: None,
        permission_blocked: false,
    };
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let next = tokio::time::timeout_at(deadline, rx.recv()).await;
        let event = match next {
            Ok(Some(event)) => event,
            Ok(None) => break,
            Err(_) => {
                cancel.cancel();
                let _ = handle.await;
                return Err(format!("timed out after {}s", timeout.as_secs()));
            }
        };
        match &event {
            AgentEvent::TextDelta { text } => run.output.push_str(text),
            AgentEvent::Error { message } => run.errors.push(message.clone()),
            AgentEvent::PermissionRequired { tool, .. } => {
                run.permission_blocked = true;
                run.errors.push(format!("tool {tool} requires permission"));
            }
            AgentEvent::Done {
                turns,
                usage,
                cost_usd,
                ..
            } => {
                run.turns = *turns;
                run.input_tokens = usage.input_tokens as u64;
                run.output_tokens = usage.output_tokens as u64;
                run.cost_usd = *cost_usd;
                break;
            }
            _ => {}
        }
    }
    match handle.await {
        Ok(_) => Ok(run),
        Err(err) => Err(format!("agent task failed: {err}")),
    }
}

fn case_workspace(suite: &str, case: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "tipple-eval-{}-{}-{}-{nanos}",
        slug(suite),
        slug(case),
        std::process::id()
    ))
}

pub async fn run_suite(
    suite_label: &str,
    suite: &EvalSuite,
    model: Option<&str>,
    provider: Option<&str>,
    filter: Option<&str>,
    demo: bool,
) -> Result<SuiteResult, String> {
    let config = tipple_config::load().map_err(|err| err.to_string())?;
    let prepared = prepare_provider(&config, suite, model, provider, demo)?;
    let mut results = Vec::new();
    for case in &suite.cases {
        if let Some(filter) = filter {
            if !case.name.contains(filter) {
                continue;
            }
        }
        let started = Instant::now();
        let workspace = case_workspace(suite_label, &case.name);
        let prepared_files = prepare_workspace(&workspace, case);
        let outcome = match prepared_files {
            Err(err) => Err(err),
            Ok(()) => {
                let max_turns = case.max_turns.unwrap_or(8);
                let timeout = Duration::from_secs(case.timeout_secs.unwrap_or(300).max(1));
                run_case_agent(
                    prepared.provider.clone(),
                    &prepared.name,
                    &prepared.model,
                    &config,
                    &workspace,
                    &case.prompt,
                    max_turns,
                    timeout,
                )
                .await
            }
        };
        let mut failures = Vec::new();
        let mut error = None;
        let mut turns = 0;
        let mut input_tokens = 0;
        let mut output_tokens = 0;
        let mut cost_usd = None;
        match outcome {
            Ok(run) => {
                turns = run.turns;
                input_tokens = run.input_tokens;
                output_tokens = run.output_tokens;
                cost_usd = run.cost_usd;
                if !run.errors.is_empty() {
                    error = Some(run.errors.join("; "));
                }
                for result in evaluate_checks(&case.checks, &workspace, &run.output) {
                    if !result.passed {
                        failures.push(result.detail);
                    }
                }
            }
            Err(err) => error = Some(err),
        }
        let passed = error.is_none() && failures.is_empty();
        let _ = fs::remove_dir_all(&workspace);
        results.push(CaseResult {
            name: case.name.clone(),
            passed,
            duration_ms: started.elapsed().as_millis() as u64,
            turns,
            input_tokens,
            output_tokens,
            cost_usd,
            failures,
            error,
        });
    }
    Ok(SuiteResult {
        suite: suite_label.to_string(),
        model: prepared.model,
        provider: prepared.name,
        cases: results,
    })
}

fn prepare_workspace(workspace: &Path, case: &EvalCase) -> Result<(), String> {
    fs::create_dir_all(workspace)
        .map_err(|err| format!("cannot create {}: {err}", workspace.display()))?;
    for (path, content) in &case.files {
        let full = workspace.join(path);
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
        fs::write(&full, content)
            .map_err(|err| format!("cannot write {}: {err}", full.display()))?;
    }
    Ok(())
}

pub fn format_suite_result(result: &SuiteResult) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "eval {} ({} / {})",
        result.suite, result.provider, result.model
    );
    for case in &result.cases {
        let status = if case.passed { "PASS" } else { "FAIL" };
        let cost = case
            .cost_usd
            .map(|value| format!(", ${value:.4}"))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "{status} {} ({:.1}s, {} turns, {} in / {} out{})",
            case.name,
            case.duration_ms as f64 / 1000.0,
            case.turns,
            case.input_tokens,
            case.output_tokens,
            cost
        );
        if let Some(error) = &case.error {
            let _ = writeln!(out, "  error: {error}");
        }
        for failure in &case.failures {
            let _ = writeln!(out, "  check: {failure}");
        }
    }
    let _ = writeln!(
        out,
        "{} passed, {} failed",
        result.passed(),
        result.failed()
    );
    out
}

pub fn format_suite_list(cwd: &Path) -> String {
    let mut out = String::new();
    let builtins = builtin_suites();
    if !builtins.is_empty() {
        out.push_str("built-in suites:\n");
        for (name, text) in &builtins {
            let description = toml::from_str::<EvalSuite>(text)
                .map(|suite| suite.description)
                .unwrap_or_default();
            let _ = writeln!(out, "  {name}  {}", description.trim());
        }
    }
    let project = project_suites(cwd);
    if !project.is_empty() {
        out.push_str("project suites:\n");
        for (name, path) in &project {
            let description = fs::read_to_string(path)
                .ok()
                .and_then(|text| toml::from_str::<EvalSuite>(&text).ok())
                .map(|suite| suite.description)
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "  {name}  {}  ({})",
                description.trim(),
                path.display()
            );
        }
    }
    out
}

fn eval_list() -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    Output::ok(format_suite_list(&cwd))
}

async fn eval_run(
    suite_spec: &str,
    model: Option<&str>,
    provider: Option<&str>,
    filter: Option<&str>,
    json: bool,
    demo: bool,
) -> Output {
    let (label, text) = match resolve_suite(suite_spec) {
        Ok(resolved) => resolved,
        Err(err) => return Output::error(format!("tipple eval: {err}")),
    };
    let suite = match parse_suite(&text, &label) {
        Ok(suite) => suite,
        Err(err) => return Output::error(format!("tipple eval: {err}")),
    };
    let result = match run_suite(&label, &suite, model, provider, filter, demo).await {
        Ok(result) => result,
        Err(err) => return Output::error(format!("tipple eval: {err}")),
    };
    if json {
        let body = serde_json::to_string_pretty(&result).unwrap_or_else(|_| "{}".to_string());
        let passed = result.failed() == 0;
        return Output {
            stdout: format!("{body}\n"),
            stderr: String::new(),
            code: if passed { 0 } else { 1 },
        };
    }
    let text = format_suite_result(&result);
    if result.failed() == 0 {
        Output::ok(text)
    } else {
        Output {
            stdout: text,
            stderr: String::new(),
            code: 1,
        }
    }
}

pub async fn eval_command(args: EvalArgs, demo: bool) -> Output {
    match args.action.unwrap_or(EvalAction::Suites) {
        EvalAction::Suites => eval_list(),
        EvalAction::Run {
            suite,
            model,
            provider,
            filter,
            json,
        } => {
            eval_run(
                &suite,
                model.as_deref(),
                provider.as_deref(),
                filter.as_deref(),
                json,
                demo,
            )
            .await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn process_alive(pid: u32) -> bool {
        let status = format!("/proc/{pid}/status");
        match std::fs::read_to_string(&status) {
            Ok(text) => !text.contains("State:\tZ"),
            Err(_) => false,
        }
    }

    #[cfg(unix)]
    #[test]
    fn timed_out_eval_command_kills_background_children() {
        let dir = std::env::temp_dir().join(format!("tipple-eval-pg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("child.pid");
        let mut command = std::process::Command::new("bash");
        command
            .arg("-c")
            .arg(format!(
                "sleep 120 & echo $! > {}; sleep 120",
                pid_file.display()
            ))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        tipple_sandbox::isolate_process_group_std(&mut command);
        let result = run_with_timeout(&mut command, Duration::from_millis(500));
        assert!(matches!(result, Ok(None)));
        let pid: u32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut alive = process_alive(pid);
        for _ in 0..40 {
            if !alive {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            alive = process_alive(pid);
        }
        assert!(!alive, "background child {pid} survived the eval timeout");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn suite(text: &str) -> Result<EvalSuite, String> {
        parse_suite(text, "test")
    }

    #[test]
    fn parses_suite_and_validates_cases() {
        let parsed = suite(
            "name = \"demo\"\ndescription = \"demo suite\"\n\n[[cases]]\nname = \"one\"\nprompt = \"do it\"\nmax_turns = 2\n\n[cases.files]\n\"src/a.txt\" = \"hi\"\n\n[[cases.checks]]\ntype = \"file_contains\"\npath = \"src/a.txt\"\ntext = \"hi\"\n\n[[cases.checks]]\ntype = \"command\"\ncommand = \"true\"\n",
        )
        .unwrap();
        assert_eq!(parsed.name.as_deref(), Some("demo"));
        assert_eq!(parsed.cases.len(), 1);
        assert_eq!(parsed.cases[0].files.get("src/a.txt").unwrap(), "hi");
        assert_eq!(parsed.cases[0].checks.len(), 2);
        assert!(suite("[[cases]]\nname = \"x\"\nprompt = \"p\"\n").is_err());
        assert!(suite("[[cases]]\nname = \"x\"\nprompt = \"\"\n[[cases.checks]]\ntype = \"file_exists\"\npath = \"a\"\n").is_err());
        assert!(suite("[[cases]]\nname = \"x\"\nprompt = \"p\"\n[cases.files]\n\"../x\" = \"y\"\n[[cases.checks]]\ntype = \"file_exists\"\npath = \"a\"\n").is_err());
        assert!(suite("[[cases]]\nname = \"x\"\nprompt = \"p\"\n[[cases.checks]]\ntype = \"file_exists\"\npath = \"/etc/passwd\"\n").is_err());
        assert!(suite(
            "[[cases]]\nname = \"x\"\nprompt = \"p\"\n[[cases.checks]]\ntype = \"unknown_check\"\n"
        )
        .is_err());
    }

    #[test]
    fn grades_file_output_and_command_checks() {
        let root = std::env::temp_dir().join(format!(
            "tipple-eval-check-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("out.txt"), "hello world\n").unwrap();
        let checks = vec![
            EvalCheck::FileExists {
                path: "out.txt".to_string(),
            },
            EvalCheck::FileExists {
                path: "missing.txt".to_string(),
            },
            EvalCheck::FileContains {
                path: "out.txt".to_string(),
                text: "world".to_string(),
            },
            EvalCheck::FileNotContains {
                path: "out.txt".to_string(),
                text: "world".to_string(),
            },
            EvalCheck::FileEquals {
                path: "out.txt".to_string(),
                text: "hello world\n".to_string(),
            },
            EvalCheck::OutputContains {
                text: "done".to_string(),
            },
            EvalCheck::OutputNotContains {
                text: "error".to_string(),
            },
            EvalCheck::Command {
                command: "cat out.txt".to_string(),
                expect_exit: None,
                stdout_contains: Some("hello".to_string()),
                timeout_secs: Some(10),
            },
            EvalCheck::Command {
                command: "exit 3".to_string(),
                expect_exit: Some(0),
                stdout_contains: None,
                timeout_secs: Some(10),
            },
        ];
        let results = evaluate_checks(&checks, &root, "all done");
        let passed: Vec<bool> = results.iter().map(|result| result.passed).collect();
        assert_eq!(
            passed,
            vec![true, false, true, false, true, true, true, true, false]
        );
        assert!(results[1].detail.contains("does not exist"));
        assert!(results[3].detail.contains("still contains"));
        assert!(results[8].detail.contains("exited 3"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolves_builtin_and_project_suites() {
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(
            format_suite_list(&cwd).matches("built-in suites").count(),
            1
        );
        let (name, text) = resolve_suite("core").unwrap();
        assert_eq!(name, "core");
        assert!(text.contains("write-file"));
        let (name, text) = resolve_suite("prompts").unwrap();
        assert_eq!(name, "prompts");
        assert!(text.contains("single-word-answer"));
        assert!(resolve_suite("does-not-exist").is_err());
        let builtins: Vec<String> = builtin_suites().into_iter().map(|(name, _)| name).collect();
        assert!(builtins.contains(&"core".to_string()));
        assert!(builtins.contains(&"demo".to_string()));
        assert!(builtins.contains(&"golden".to_string()));
        assert!(builtins.contains(&"prompts".to_string()));
        for (_, text) in builtin_suites() {
            parse_suite(&text, "builtin").unwrap();
        }
    }
}
