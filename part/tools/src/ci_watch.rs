use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::git_ops;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CiWatchOptions {
    pub repo: Option<String>,
    pub poll_interval_secs: u64,
    pub max_attempts: usize,
    pub react_to: Vec<String>,
    pub auto_push_fixes: bool,
    pub once: bool,
    pub fix: bool,
    pub fix_command: Option<String>,
}

impl Default for CiWatchOptions {
    fn default() -> Self {
        Self {
            repo: None,
            poll_interval_secs: 30,
            max_attempts: 3,
            react_to: vec![
                "failure".to_string(),
                "timed_out".to_string(),
                "action_required".to_string(),
            ],
            auto_push_fixes: true,
            once: false,
            fix: true,
            fix_command: None,
        }
    }
}

impl CiWatchOptions {
    pub fn from_config(config: &tipple_config::CiWatchConfig) -> Self {
        Self {
            repo: None,
            poll_interval_secs: config.poll_interval_secs,
            max_attempts: config.max_attempts,
            react_to: config.react_to.clone(),
            auto_push_fixes: config.auto_push_fixes,
            once: false,
            fix: true,
            fix_command: config.fix_command.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiCheck {
    pub id: String,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub details_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureMapping {
    pub files: Vec<String>,
    pub tests: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CiWatchReport {
    pub number: u64,
    pub repo: String,
    pub head_ref: String,
    pub head_repo: String,
    pub state: String,
    pub checks: Vec<CiCheck>,
    pub failing: Vec<String>,
    pub pending: bool,
    pub mapped: FailureMapping,
    pub log_excerpt: Option<String>,
    pub attempted_fixes: Vec<String>,
    pub fix_commits: Vec<String>,
    pub pushed: bool,
    pub needs_attention: bool,
    pub stops_reason: Option<String>,
    pub messages: Vec<String>,
}

pub fn format_ci_report(report: &CiWatchReport) -> String {
    let mut out = String::new();
    out.push_str(&format!("PR #{} CI: {}\n", report.number, report.state));
    if !report.checks.is_empty() {
        let passed = report
            .checks
            .iter()
            .filter(|check| check.conclusion.as_deref() == Some("success"))
            .count();
        out.push_str(&format!(
            "checks: {} total, {} passed, {} failing\n",
            report.checks.len(),
            passed,
            report.failing.len()
        ));
        for check in &report.checks {
            let outcome = check
                .conclusion
                .clone()
                .unwrap_or_else(|| check.status.clone());
            out.push_str(&format!("  {} — {}\n", check.name, outcome));
        }
    }
    if !report.failing.is_empty() {
        out.push_str(&format!("failing: {}\n", report.failing.join(", ")));
    }
    if !report.mapped.files.is_empty() {
        out.push_str(&format!("files: {}\n", report.mapped.files.join(", ")));
    }
    if !report.mapped.tests.is_empty() {
        out.push_str(&format!("tests: {}\n", report.mapped.tests.join(", ")));
    }
    if let Some(log) = &report.log_excerpt {
        out.push_str(&format!("log excerpt:\n{}\n", log.trim()));
    }
    if !report.attempted_fixes.is_empty() {
        out.push_str(&format!(
            "fix attempts ({}):\n",
            report.attempted_fixes.len()
        ));
        for attempt in &report.attempted_fixes {
            out.push_str(&format!("  {attempt}\n"));
        }
    }
    if !report.fix_commits.is_empty() {
        out.push_str(&format!("fix commits: {}\n", report.fix_commits.join(", ")));
    }
    if report.pushed {
        out.push_str(&format!("pushed fixes to {}\n", report.head_ref));
    }
    if let Some(reason) = &report.stops_reason {
        out.push_str(&format!("stopped: {reason}\n"));
    }
    for message in &report.messages {
        out.push_str(&format!("{message}\n"));
    }
    out
}

fn gh_program() -> String {
    std::env::var("TIPPLETREE_GH_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "gh".to_string())
}

fn gh(cwd: &Path, args: &[&str]) -> Result<(bool, String, String), String> {
    let program = gh_program();
    let output = Command::new(&program)
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("{program} failed to start: {err}"))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
}

fn gh_json(cwd: &Path, args: &[&str]) -> Result<Value, String> {
    let (ok, stdout, stderr) = gh(cwd, args)?;
    if !ok {
        return Err(if stderr.is_empty() { stdout } else { stderr });
    }
    serde_json::from_str(&stdout).map_err(|err| format!("invalid gh json: {err}"))
}

fn repo_from_remote(cwd: &Path) -> Option<String> {
    let remote = git_ops::run_git(cwd, &["remote", "get-url", "origin"]).ok()?;
    let url = remote.trim();
    let rest = if let Some(rest) = url.strip_prefix("git@github.com:") {
        rest
    } else if let Some(rest) = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
    {
        rest
    } else {
        return None;
    };
    let repo = rest.trim_end_matches(".git").trim_end_matches('/');
    (repo.matches('/').count() == 1 && !repo.starts_with('/')).then(|| repo.to_string())
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

pub fn fetch_checks(cwd: &Path, repo: &str, head_sha: &str) -> Result<Vec<CiCheck>, String> {
    let value = gh_json(
        cwd,
        &[
            "api",
            &format!("repos/{repo}/commits/{head_sha}/check-runs"),
        ],
    )?;
    let runs = value
        .get("check_runs")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| value.as_array().cloned())
        .unwrap_or_default();
    Ok(runs
        .into_iter()
        .map(|run| CiCheck {
            id: run
                .get("id")
                .and_then(Value::as_u64)
                .map(|id| id.to_string())
                .unwrap_or_default(),
            name: string_field(&run, "name").unwrap_or_else(|| "check".to_string()),
            status: string_field(&run, "status").unwrap_or_else(|| "completed".to_string()),
            conclusion: string_field(&run, "conclusion"),
            details_url: string_field(&run, "details_url"),
        })
        .collect())
}

fn job_id_from_url(url: &str) -> Option<String> {
    let (_prefix, rest) = url.split_once("/job/")?;
    let id: String = rest.chars().take_while(|ch| ch.is_ascii_digit()).collect();
    if id.is_empty() {
        None
    } else {
        Some(id)
    }
}

fn fetch_failure_log(cwd: &Path, repo: &str, check: &CiCheck) -> String {
    if let Some(url) = &check.details_url {
        if let Some(job_id) = job_id_from_url(url) {
            if let Ok((true, stdout, stderr)) = gh(
                cwd,
                &[
                    "run",
                    "view",
                    "--repo",
                    repo,
                    "--job",
                    &job_id,
                    "--log-failed",
                ],
            ) {
                let text = if stdout.is_empty() { stderr } else { stdout };
                if !text.trim().is_empty() {
                    return text;
                }
            }
        }
    }
    if !check.id.is_empty() {
        if let Ok(value) = gh_json(
            cwd,
            &[
                "api",
                &format!("repos/{repo}/check-runs/{}/annotations", check.id),
            ],
        ) {
            let annotations: Vec<String> = value
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|annotation| string_field(&annotation, "message"))
                .collect();
            if !annotations.is_empty() {
                return annotations.join("\n");
            }
        }
    }
    String::new()
}

pub fn map_failure(log: &str) -> FailureMapping {
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut tests: BTreeSet<String> = BTreeSet::new();
    for line in log.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("test ") {
            if let Some(name) = rest.strip_suffix("... FAILED") {
                let name = name.trim();
                if !name.is_empty() {
                    tests.insert(name.to_string());
                }
            }
        }
        if let Some(rest) = trimmed.strip_prefix("---- ") {
            if let Some(name) = rest.strip_suffix(" stdout ----") {
                let name = name.trim();
                if !name.is_empty() {
                    tests.insert(name.to_string());
                }
            }
        }
        for token in trimmed.split(|ch: char| {
            ch.is_whitespace() || matches!(ch, '(' | ')' | ',' | '"' | '\'' | '`' | '[' | ']')
        }) {
            let token = token.trim_start_matches(|ch: char| ch == '-' || ch == '>');
            let token = token.trim_end_matches([':', '.', ')', ',']);
            let candidate = token.split_once(':').map(|(path, _)| path).unwrap_or(token);
            if candidate.contains('/') || candidate.contains('.') {
                let extension = candidate.rsplit_once('.').map(|(_, ext)| ext).unwrap_or("");
                if matches!(
                    extension,
                    "rs" | "ts"
                        | "tsx"
                        | "js"
                        | "jsx"
                        | "py"
                        | "go"
                        | "toml"
                        | "json"
                        | "md"
                        | "yml"
                        | "yaml"
                ) && !candidate.starts_with("http")
                {
                    files.insert(candidate.to_string());
                }
            }
        }
    }
    FailureMapping {
        files: files.into_iter().collect(),
        tests: tests.into_iter().collect(),
    }
}

fn default_fix_command(log: &str) -> Option<String> {
    let lower = log.to_ascii_lowercase();
    if lower.contains("rustfmt") || lower.contains("diff in ") {
        Some("cargo fmt".to_string())
    } else if lower.contains("clippy") {
        Some("cargo clippy --fix --allow-dirty --allow-staged".to_string())
    } else {
        None
    }
}

struct FixAttempt {
    command: String,
    changed: bool,
    commit: Option<String>,
    pushed: bool,
    message: String,
}

fn run_fix(
    repo_root: &Path,
    repo: &str,
    head_ref: &str,
    head_repo: &str,
    options: &CiWatchOptions,
    command: &str,
) -> FixAttempt {
    let output = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(repo_root)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output();
    match output {
        Err(err) => FixAttempt {
            command: command.to_string(),
            changed: false,
            commit: None,
            pushed: false,
            message: format!("fix command failed to start: {err}"),
        },
        Ok(output) if !output.status.success() => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            FixAttempt {
                command: command.to_string(),
                changed: false,
                commit: None,
                pushed: false,
                message: format!(
                    "fix command `{command}` failed: {}",
                    if stderr.is_empty() {
                        "non-zero exit".to_string()
                    } else {
                        stderr
                    }
                ),
            }
        }
        Ok(_) => {
            let status = git_ops::status(repo_root)
                .map(|report| report.entries.len())
                .unwrap_or(0);
            if status == 0 {
                return FixAttempt {
                    command: command.to_string(),
                    changed: false,
                    commit: None,
                    pushed: false,
                    message: format!("fix command `{command}` made no changes"),
                };
            }
            let commit = match git_ops::commit(repo_root, "Changed for CI fix", false, false) {
                Ok(line) => line,
                Err(err) => {
                    return FixAttempt {
                        command: command.to_string(),
                        changed: false,
                        commit: None,
                        pushed: false,
                        message: format!("could not commit fix: {err}"),
                    };
                }
            };
            let mut pushed = false;
            let mut message = format!("committed fix ({commit})");
            if options.auto_push_fixes {
                let current = git_ops::current_branch(repo_root).unwrap_or_default();
                if current != head_ref {
                    message.push_str(&format!(
                        "; not pushed because branch `{current}` does not match PR head `{head_ref}`"
                    ));
                } else if !head_repo.is_empty() && head_repo != repo {
                    message.push_str("; not pushed because the PR head is a fork");
                } else {
                    match run_git_network(repo_root, &["push", "origin", head_ref]) {
                        Ok(_) => {
                            pushed = true;
                            message.push_str(&format!("; pushed {head_ref}"));
                        }
                        Err(err) => message.push_str(&format!("; push failed: {err}")),
                    }
                }
            } else {
                message.push_str("; not pushed (auto_push_fixes is off)");
            }
            FixAttempt {
                command: command.to_string(),
                changed: true,
                commit: Some(commit),
                pushed,
                message,
            }
        }
    }
}

fn run_git_network(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("git failed to start: {err}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if output.status.success() {
        Ok(if stdout.is_empty() {
            "pushed".to_string()
        } else {
            stdout
        })
    } else {
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

fn pr_info(cwd: &Path, repo: &str, number: u64) -> Result<(String, String, String), String> {
    let pr = gh_json(cwd, &["api", &format!("repos/{repo}/pulls/{number}")])?;
    let head_sha = pr
        .pointer("/head/sha")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let head_ref = pr
        .pointer("/head/ref")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let head_repo = pr
        .pointer("/head/repo/full_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if head_sha.is_empty() {
        return Err(format!("cannot resolve the head commit of PR #{number}"));
    }
    Ok((head_sha, head_ref, head_repo))
}

pub fn watch_once(
    cwd: &Path,
    number: u64,
    options: &CiWatchOptions,
) -> Result<CiWatchReport, String> {
    let Some(repo_root) = git_ops::discover_repo(cwd) else {
        return Err(format!("no git repository in {}", cwd.display()));
    };
    let repo = options
        .repo
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| repo_from_remote(&repo_root))
        .ok_or_else(|| "cannot determine the GitHub repository from origin".to_string())?;
    let (head_sha, head_ref, head_repo) = pr_info(&repo_root, &repo, number)?;
    let checks = fetch_checks(&repo_root, &repo, &head_sha)?;
    let mut report = CiWatchReport {
        number,
        repo: repo.clone(),
        head_ref,
        head_repo,
        state: "pending".to_string(),
        checks,
        failing: Vec::new(),
        pending: false,
        mapped: FailureMapping::default(),
        log_excerpt: None,
        attempted_fixes: Vec::new(),
        fix_commits: Vec::new(),
        pushed: false,
        needs_attention: false,
        stops_reason: None,
        messages: Vec::new(),
    };
    if report.checks.is_empty() {
        report.state = "no_checks".to_string();
        report.messages.push(
            "no CI checks are configured for this repository (no workflows reported runs); nothing to watch".to_string(),
        );
        return Ok(report);
    }
    let react: Vec<String> = options
        .react_to
        .iter()
        .map(|value| value.trim().to_ascii_lowercase())
        .collect();
    let failing_checks: Vec<CiCheck> = report
        .checks
        .iter()
        .filter(|check| {
            check.status.eq_ignore_ascii_case("completed")
                && check
                    .conclusion
                    .as_deref()
                    .map(|conclusion| {
                        react
                            .iter()
                            .any(|item| item == &conclusion.to_ascii_lowercase())
                    })
                    .unwrap_or(false)
        })
        .cloned()
        .collect();
    report.pending = report
        .checks
        .iter()
        .any(|check| !check.status.eq_ignore_ascii_case("completed"));
    if failing_checks.is_empty() {
        if report.pending {
            report.state = "pending".to_string();
            report.messages.push("checks are still running".to_string());
        } else {
            report.state = "success".to_string();
            report.messages.push("all checks passed".to_string());
        }
        return Ok(report);
    }
    report.state = "failure".to_string();
    report.failing = failing_checks
        .iter()
        .map(|check| check.name.clone())
        .collect();
    report
        .messages
        .push(format!("failing checks: {}", report.failing.join(", ")));
    let log = fetch_failure_log(&repo_root, &repo, &failing_checks[0]);
    if !log.trim().is_empty() {
        report.mapped = map_failure(&log);
        let excerpt: Vec<&str> = log.lines().rev().take(40).collect();
        let excerpt: Vec<&str> = excerpt.into_iter().rev().collect();
        report.log_excerpt = Some(excerpt.join("\n"));
    }
    Ok(report)
}

pub fn watch_loop(
    cwd: &Path,
    number: u64,
    options: &CiWatchOptions,
    on_event: &mut dyn FnMut(&str, &Value),
) -> Result<CiWatchReport, String> {
    let Some(repo_root) = git_ops::discover_repo(cwd) else {
        return Err(format!("no git repository in {}", cwd.display()));
    };
    let mut attempts = 0usize;
    let mut fix_commits: Vec<String> = Vec::new();
    let mut attempted_fixes: Vec<String> = Vec::new();
    let mut pushed = false;
    let mut last_mapped: Option<FailureMapping> = None;
    let mut last_failing: Vec<String> = Vec::new();
    loop {
        let mut report = watch_once(&repo_root, number, options)?;
        report.attempted_fixes = attempted_fixes.clone();
        report.fix_commits = fix_commits.clone();
        report.pushed = pushed;
        if report.state == "failure" {
            last_mapped = Some(report.mapped.clone());
            last_failing = report.failing.clone();
        } else {
            if report.mapped.files.is_empty() && report.mapped.tests.is_empty() {
                if let Some(mapped) = &last_mapped {
                    report.mapped = mapped.clone();
                }
            }
            if report.failing.is_empty() {
                report.failing = last_failing.clone();
            }
        }
        on_event(
            "ci/status",
            &serde_json::json!({
                "number": report.number,
                "repo": report.repo,
                "state": report.state,
                "checks": report.checks,
                "failing": report.failing,
                "pending": report.pending
            }),
        );
        if report.state == "success" || report.state == "no_checks" {
            on_event("ci/result", &serde_json::json!({"report": &report}));
            return Ok(report);
        }
        if report.state == "pending" {
            if options.once {
                on_event("ci/result", &serde_json::json!({"report": &report}));
                return Ok(report);
            }
            sleep(Duration::from_secs(options.poll_interval_secs));
            continue;
        }
        on_event(
            "ci/failure",
            &serde_json::json!({
                "number": report.number,
                "failing": report.failing,
                "mapped": report.mapped,
                "logExcerpt": report.log_excerpt
            }),
        );
        if !options.fix {
            report.needs_attention = true;
            report
                .stops_reason
                .get_or_insert_with(|| "checks failed and --no-fix was set".to_string());
            on_event("ci/result", &serde_json::json!({"report": &report}));
            return Ok(report);
        }
        if attempts >= options.max_attempts {
            report.state = "gave_up".to_string();
            report.stops_reason = Some(format!(
                "reached the maximum of {} fix attempt(s) without green checks",
                options.max_attempts
            ));
            report
                .messages
                .push("no more fix attempts will be made".to_string());
            on_event("ci/result", &serde_json::json!({"report": &report}));
            return Ok(report);
        }
        let log = report.log_excerpt.clone().unwrap_or_default();
        let command = options
            .fix_command
            .clone()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| default_fix_command(&log));
        let Some(command) = command else {
            report.state = "gave_up".to_string();
            report.needs_attention = true;
            report.stops_reason =
                Some("no automatic fix available for this failure; fix it manually".to_string());
            on_event("ci/result", &serde_json::json!({"report": &report}));
            return Ok(report);
        };
        attempts += 1;
        let attempt = run_fix(
            &repo_root,
            &report.repo,
            &report.head_ref,
            &report.head_repo,
            options,
            &command,
        );
        attempted_fixes.push(format!(
            "attempt {attempts}: `{}` — {}",
            attempt.command, attempt.message
        ));
        if let Some(commit) = &attempt.commit {
            fix_commits.push(commit.clone());
        }
        if attempt.pushed {
            pushed = true;
        }
        on_event(
            "ci/fix",
            &serde_json::json!({
                "number": report.number,
                "attempt": attempts,
                "command": attempt.command,
                "changed": attempt.changed,
                "commit": attempt.commit,
                "pushed": attempt.pushed,
                "message": attempt.message
            }),
        );
        if !attempt.changed {
            report.attempted_fixes = attempted_fixes.clone();
            report.fix_commits = fix_commits.clone();
            report.pushed = pushed;
            report.state = "gave_up".to_string();
            report.needs_attention = true;
            report.stops_reason = Some(format!(
                "fix attempt {} made no changes: {}",
                attempts, attempt.message
            ));
            on_event("ci/result", &serde_json::json!({"report": &report}));
            return Ok(report);
        }
        if options.once {
            report.attempted_fixes = attempted_fixes.clone();
            report.fix_commits = fix_commits.clone();
            report.pushed = pushed;
            report.state = "fixed".to_string();
            on_event("ci/result", &serde_json::json!({"report": &report}));
            return Ok(report);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    struct Fixture {
        root: PathBuf,
        repo: PathBuf,
        remote: PathBuf,
        fixtures: PathBuf,
        log: PathBuf,
    }

    impl Fixture {
        fn new(checks: &str) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let root =
                std::env::temp_dir().join(format!("tipple-ci-watch-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let repo = root.join("repo");
            let remote = root.join("remote.git");
            let fixtures = root.join("fixtures");
            fs::create_dir_all(&repo).unwrap();
            fs::create_dir_all(&fixtures).unwrap();
            git(&repo, &["init", "-q", "-b", "main"]);
            git(&repo, &["config", "user.email", "test@example.com"]);
            git(&repo, &["config", "user.name", "Test"]);
            fs::write(repo.join("lib.rs"), "one\ntwo\n").unwrap();
            git(&repo, &["add", "-A"]);
            git(&repo, &["commit", "-q", "-m", "Initial"]);
            git(&root, &["init", "-q", "--bare", "remote.git"]);
            git(
                &repo,
                &["remote", "add", "origin", remote.to_str().unwrap()],
            );
            git(&repo, &["push", "-q", "-u", "origin", "main"]);
            git(&repo, &["checkout", "-q", "-b", "feature"]);
            git(&repo, &["push", "-q", "-u", "origin", "feature"]);
            let log = root.join("gh.log");
            let script = root.join("gh");
            fs::write(
                &script,
                "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$TIPPLETREE_GH_LOG\"\nargs=\"$*\"\ncase \"$args\" in\n  *\"check-runs\"*) cat \"$TIPPLETREE_CI_FIXTURES/check_runs.json\" ;;\n  *\"pulls/5\"*) cat \"$TIPPLETREE_CI_FIXTURES/pr.json\" ;;\n  *\"run view\"*) cat \"$TIPPLETREE_CI_FIXTURES/log.txt\" ;;\n  *\"annotations\"*) echo '[]' ;;\n  *) echo \"unsupported gh call: $args\" >&2; exit 1 ;;\nesac\n",
            )
            .unwrap();
            let status = Command::new("chmod")
                .arg("+x")
                .arg(&script)
                .status()
                .unwrap();
            assert!(status.success());
            let fixture = Self {
                root,
                repo,
                remote,
                fixtures,
                log,
            };
            fs::write(
                fixture.fixtures.join("pr.json"),
                r#"{"number":5,"head":{"sha":"abc123","ref":"feature","repo":{"full_name":"acme/demo"}}}"#,
            )
            .unwrap();
            fs::write(fixture.fixtures.join("check_runs.json"), checks).unwrap();
            fs::write(
                fixture.fixtures.join("log.txt"),
                "test render_cache ... FAILED\n---- render_cache stdout ----\npanicked at src/lib.rs:2:5\n",
            )
            .unwrap();
            fixture.set_env();
            fixture
        }

        fn set_env(&self) {
            std::env::set_var("TIPPLETREE_GH_BIN", self.root.join("gh"));
            std::env::set_var("TIPPLETREE_GH_LOG", &self.log);
            std::env::set_var("TIPPLETREE_CI_FIXTURES", &self.fixtures);
        }

        fn write_check_runs(&self, checks: &str) {
            fs::write(self.fixtures.join("check_runs.json"), checks).unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    const OK_CHECKS: &str = r#"{"total_count":1,"check_runs":[{"id":11,"name":"build","status":"completed","conclusion":"success","details_url":"https://github.com/acme/demo/actions/runs/1/job/99"}]}"#;
    const FAIL_CHECKS: &str = r#"{"total_count":2,"check_runs":[{"id":11,"name":"build","status":"completed","conclusion":"success","details_url":"https://github.com/acme/demo/actions/runs/1/job/99"},{"id":12,"name":"test","status":"completed","conclusion":"failure","details_url":"https://github.com/acme/demo/actions/runs/1/job/100"}]}"#;
    const NO_CHECKS: &str = r#"{"total_count":0,"check_runs":[]}"#;

    fn options(fix_command: Option<String>, max_attempts: usize) -> CiWatchOptions {
        CiWatchOptions {
            repo: Some("acme/demo".to_string()),
            poll_interval_secs: 0,
            max_attempts,
            fix_command,
            ..CiWatchOptions::default()
        }
    }

    #[test]
    fn reports_success_when_all_checks_pass() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let fixture = Fixture::new(OK_CHECKS);
        let mut events: Vec<String> = Vec::new();
        let report = watch_loop(&fixture.repo, 5, &options(None, 3), &mut |name, _| {
            events.push(name.to_string())
        })
        .unwrap();
        assert_eq!(report.state, "success");
        assert_eq!(report.checks.len(), 1);
        assert!(report.attempted_fixes.is_empty());
        assert!(!report.pushed);
        assert!(events.contains(&"ci/status".to_string()));
        assert!(events.contains(&"ci/result".to_string()));
        assert!(format_ci_report(&report).contains("all checks passed"));
    }

    #[test]
    fn failure_then_fix_commits_pushes_and_turns_green() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let fixture = Fixture::new(FAIL_CHECKS);
        fs::write(
            fixture.repo.join("fix.sh"),
            format!(
                "#!/bin/sh\nprintf 'fixed\\n' >> lib.rs\ncp \"{}/ok.json\" \"{}/check_runs.json\"\n",
                fixture.fixtures.display(),
                fixture.fixtures.display()
            ),
        )
        .unwrap();
        fs::write(fixture.fixtures.join("ok.json"), OK_CHECKS).unwrap();
        git(&fixture.repo, &["add", "-A"]);
        git(
            &fixture.repo,
            &["commit", "-q", "-m", "Added for fix script"],
        );
        git(&fixture.repo, &["push", "-q", "origin", "feature"]);
        let mut events: Vec<(String, Value)> = Vec::new();
        let report = watch_loop(
            &fixture.repo,
            5,
            &options(Some("sh fix.sh".to_string()), 2),
            &mut |name, value| events.push((name.to_string(), value.clone())),
        )
        .unwrap();
        assert_eq!(report.state, "success");
        assert_eq!(report.attempted_fixes.len(), 1);
        assert_eq!(report.fix_commits.len(), 1);
        assert!(report.pushed);
        assert!(report.mapped.tests.contains(&"render_cache".to_string()));
        assert!(report.mapped.files.contains(&"src/lib.rs".to_string()));
        assert!(events.iter().any(|(name, _)| name == "ci/failure"));
        assert!(events.iter().any(|(name, _)| name == "ci/fix"));
        let content = fs::read_to_string(fixture.repo.join("lib.rs")).unwrap();
        assert!(content.contains("fixed"));
        let remote = Command::new("git")
            .arg("-C")
            .arg(&fixture.remote)
            .args(["log", "--oneline", "feature"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&remote.stdout).contains("Changed for CI fix"));
    }

    #[test]
    fn stops_after_max_attempts_when_checks_keep_failing() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let fixture = Fixture::new(FAIL_CHECKS);
        fs::write(
            fixture.repo.join("fix.sh"),
            "#!/bin/sh\ndate +%s%N >> lib.rs\n",
        )
        .unwrap();
        git(&fixture.repo, &["add", "-A"]);
        git(
            &fixture.repo,
            &["commit", "-q", "-m", "Added for fix script"],
        );
        git(&fixture.repo, &["push", "-q", "origin", "feature"]);
        let report = watch_loop(
            &fixture.repo,
            5,
            &options(Some("sh fix.sh".to_string()), 2),
            &mut |_, _| {},
        )
        .unwrap();
        assert_eq!(report.state, "gave_up");
        assert_eq!(report.attempted_fixes.len(), 2);
        assert!(report
            .stops_reason
            .as_deref()
            .unwrap_or_default()
            .contains("maximum of 2"));
    }

    #[test]
    fn reports_plainly_when_the_repo_has_no_checks() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let fixture = Fixture::new(NO_CHECKS);
        let mut statuses = 0;
        let report = watch_loop(&fixture.repo, 5, &options(None, 3), &mut |name, _| {
            if name == "ci/status" {
                statuses += 1;
            }
        })
        .unwrap();
        assert_eq!(report.state, "no_checks");
        assert_eq!(statuses, 1);
        assert!(report
            .messages
            .iter()
            .any(|message| message.contains("no CI checks")));
        assert!(report.stops_reason.is_none());
    }

    #[test]
    fn no_fix_mode_reports_failure_without_attempting() {
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let fixture = Fixture::new(FAIL_CHECKS);
        let mut opts = options(Some("sh fix.sh".to_string()), 3);
        opts.fix = false;
        let report = watch_loop(&fixture.repo, 5, &opts, &mut |_, _| {}).unwrap();
        assert_eq!(report.state, "failure");
        assert!(report.needs_attention);
        assert!(report.attempted_fixes.is_empty());
        assert!(report
            .stops_reason
            .as_deref()
            .unwrap_or_default()
            .contains("--no-fix"));
    }
}
