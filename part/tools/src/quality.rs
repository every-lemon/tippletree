use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

use crate::rust_support;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LintKind {
    Cargo,
    Eslint,
    Ruff,
    GoVet,
    Generic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoverageKind {
    LlvmCov,
    PytestCov,
    GoCover,
    JestSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityCommand {
    pub program: String,
    pub args: Vec<String>,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LintIssue {
    pub file: Option<String>,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub level: String,
    pub code: Option<String>,
    pub message: String,
}

impl LintIssue {
    fn to_json(&self) -> Value {
        json!({
            "file": self.file,
            "line": self.line,
            "column": self.column,
            "level": self.level,
            "code": self.code,
            "message": self.message,
        })
    }
}

impl QualityCommand {
    fn new(program: &str, args: &[&str], label: &str) -> Self {
        Self {
            program: program.to_string(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            label: label.to_string(),
        }
    }
}

pub fn detect_lint(
    cwd: &Path,
    override_command: Option<&str>,
) -> Option<(QualityCommand, LintKind)> {
    if let Some(command) = override_command
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let argv = tipple_config::split_arguments(command);
        if let Some((program, args)) = argv.split_first() {
            return Some((
                QualityCommand {
                    program: program.clone(),
                    args: args.to_vec(),
                    label: "custom lint".to_string(),
                },
                LintKind::Generic,
            ));
        }
    }
    if cwd.join("Cargo.toml").exists() {
        return Some((
            QualityCommand::new(
                "cargo",
                &["clippy", "--message-format=json", "--quiet"],
                "cargo clippy",
            ),
            LintKind::Cargo,
        ));
    }
    if has_eslint_config(cwd) {
        return Some((
            QualityCommand::new("npx", &["eslint", ".", "--format", "json"], "eslint"),
            LintKind::Eslint,
        ));
    }
    if has_python_project(cwd) || cwd.join("ruff.toml").exists() || cwd.join(".ruff.toml").exists()
    {
        return Some((
            QualityCommand::new(
                "ruff",
                &["check", "--output-format", "json", "."],
                "ruff check",
            ),
            LintKind::Ruff,
        ));
    }
    if cwd.join("go.mod").exists() {
        return Some((
            QualityCommand::new("go", &["vet", "./..."], "go vet"),
            LintKind::GoVet,
        ));
    }
    None
}

pub fn detect_coverage(
    cwd: &Path,
    override_command: Option<&str>,
) -> Option<(QualityCommand, CoverageKind)> {
    if let Some(command) = override_command
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let argv = tipple_config::split_arguments(command);
        if let Some((program, args)) = argv.split_first() {
            return Some((
                QualityCommand {
                    program: program.clone(),
                    args: args.to_vec(),
                    label: "custom coverage".to_string(),
                },
                CoverageKind::JestSummary,
            ));
        }
    }
    if cwd.join("Cargo.toml").exists() {
        return Some((
            QualityCommand::new(
                "cargo",
                &["llvm-cov", "--workspace", "--json", "--summary-only"],
                "cargo llvm-cov",
            ),
            CoverageKind::LlvmCov,
        ));
    }
    if cwd.join("go.mod").exists() {
        return Some((
            QualityCommand::new(
                "go",
                &["test", "./...", "-coverprofile=coverage.out"],
                "go test cover",
            ),
            CoverageKind::GoCover,
        ));
    }
    if has_eslint_config(cwd) || cwd.join("package.json").exists() {
        return Some((
            QualityCommand::new(
                "npm",
                &[
                    "test",
                    "--",
                    "--coverage",
                    "--coverageReporters=json-summary",
                ],
                "npm test coverage",
            ),
            CoverageKind::JestSummary,
        ));
    }
    if has_python_project(cwd) {
        return Some((
            QualityCommand::new("pytest", &["--cov", "--cov-report=json"], "pytest coverage"),
            CoverageKind::PytestCov,
        ));
    }
    None
}

fn has_eslint_config(cwd: &Path) -> bool {
    [
        "eslint.config.js",
        "eslint.config.mjs",
        "eslint.config.cjs",
        ".eslintrc",
        ".eslintrc.json",
        ".eslintrc.js",
        ".eslintrc.cjs",
        ".eslintrc.yml",
        ".eslintrc.yaml",
    ]
    .iter()
    .any(|name| cwd.join(name).exists())
}

fn has_python_project(cwd: &Path) -> bool {
    [
        "pyproject.toml",
        "setup.py",
        "setup.cfg",
        "requirements.txt",
    ]
    .iter()
    .any(|name| cwd.join(name).exists())
}

pub async fn run_command(
    cwd: &Path,
    command: &QualityCommand,
    timeout_ms: u64,
) -> Result<(bool, String, String), String> {
    let mut process = tokio::process::Command::new(&command.program);
    process
        .args(&command.args)
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let child = process
        .spawn()
        .map_err(|err| format!("{} is not available: {err}", command.program))?;
    let timeout = if timeout_ms == 0 { 120_000 } else { timeout_ms };
    let output = match tokio::time::timeout(
        Duration::from_millis(timeout),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(format!("{} failed: {err}", command.program)),
        Err(_) => return Err(format!("{} timed out after {timeout} ms", command.label)),
    };
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

pub fn parse_lint(kind: LintKind, stdout: &str) -> Vec<LintIssue> {
    match kind {
        LintKind::Cargo => rust_support::parse_cargo_messages(stdout)
            .into_iter()
            .map(|item| LintIssue {
                file: item.file,
                line: item.line,
                column: item.column,
                level: item.level,
                code: item.code,
                message: item.message,
            })
            .collect(),
        LintKind::Ruff => parse_ruff(stdout),
        LintKind::Eslint => parse_eslint(stdout),
        LintKind::GoVet | LintKind::Generic => parse_file_line_issues(stdout),
    }
}

pub fn parse_ruff(stdout: &str) -> Vec<LintIssue> {
    let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) else {
        return parse_file_line_issues(stdout);
    };
    let Some(items) = value.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .map(|item| {
            let location = item.get("location");
            LintIssue {
                file: item
                    .get("filename")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                line: location
                    .and_then(|value| value.get("row"))
                    .and_then(Value::as_u64)
                    .map(|value| value as u32),
                column: location
                    .and_then(|value| value.get("column"))
                    .and_then(Value::as_u64)
                    .map(|value| value as u32),
                level: "error".to_string(),
                code: item.get("code").and_then(Value::as_str).map(str::to_string),
                message: item
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            }
        })
        .collect()
}

pub fn parse_eslint(stdout: &str) -> Vec<LintIssue> {
    let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) else {
        return parse_file_line_issues(stdout);
    };
    let Some(files) = value.as_array() else {
        return Vec::new();
    };
    let mut issues = Vec::new();
    for file in files {
        let path = file
            .get("filePath")
            .and_then(Value::as_str)
            .map(str::to_string);
        let Some(messages) = file.get("messages").and_then(Value::as_array) else {
            continue;
        };
        for message in messages {
            let severity = message.get("severity").and_then(Value::as_u64).unwrap_or(1);
            let level = if severity >= 2 { "error" } else { "warning" };
            issues.push(LintIssue {
                file: path.clone(),
                line: message
                    .get("line")
                    .and_then(Value::as_u64)
                    .map(|value| value as u32),
                column: message
                    .get("column")
                    .and_then(Value::as_u64)
                    .map(|value| value as u32),
                level: level.to_string(),
                code: message
                    .get("ruleId")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                message: message
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            });
        }
    }
    issues
}

pub fn parse_file_line_issues(text: &str) -> Vec<LintIssue> {
    let pattern = regex::Regex::new(r"^(.+?):(\d+)(?::(\d+))?:\s*(.+)$").ok();
    let mut issues = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || !line.contains(':') {
            continue;
        }
        let Some(captures) = pattern.as_ref().and_then(|regex| regex.captures(line)) else {
            continue;
        };
        let message = captures
            .get(4)
            .map(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        let lower = message.to_ascii_lowercase();
        let level = if lower.starts_with("error") || lower.contains(" error") {
            "error"
        } else if lower.starts_with("warning") || lower.contains(" warning") {
            "warning"
        } else {
            "warning"
        };
        issues.push(LintIssue {
            file: captures.get(1).map(|value| value.as_str().to_string()),
            line: captures
                .get(2)
                .and_then(|value| value.as_str().parse::<u32>().ok()),
            column: captures
                .get(3)
                .and_then(|value| value.as_str().parse::<u32>().ok()),
            level: level.to_string(),
            code: None,
            message,
        });
    }
    issues
}

pub async fn run_lint(
    cwd: &Path,
    override_command: Option<&str>,
    timeout_ms: u64,
) -> Result<Value, String> {
    let Some((command, kind)) = detect_lint(cwd, override_command) else {
        return Err(
            "no lint tool detected (looked for Cargo.toml, eslint, ruff, go.mod)".to_string(),
        );
    };
    let (ok, stdout, stderr) = run_command(cwd, &command, timeout_ms).await?;
    let issues = parse_lint(kind, &stdout);
    let errors = issues.iter().filter(|issue| issue.level == "error").count();
    let warnings = issues
        .iter()
        .filter(|issue| issue.level == "warning")
        .count();
    Ok(json!({
        "ok": ok && errors == 0,
        "tool": command.label,
        "count": issues.len(),
        "errors": errors,
        "warnings": warnings,
        "issues": issues.iter().take(200).map(LintIssue::to_json).collect::<Vec<_>>(),
        "stderr": stderr.chars().take(1000).collect::<String>(),
    }))
}

pub fn parse_coverage(
    kind: CoverageKind,
    stdout: &str,
    artifact: Option<&str>,
) -> Result<Value, String> {
    match kind {
        CoverageKind::LlvmCov => parse_llvm_cov(stdout),
        CoverageKind::PytestCov => parse_pytest_cov(artifact.unwrap_or(stdout)),
        CoverageKind::GoCover => parse_go_cover(artifact.unwrap_or(stdout)),
        CoverageKind::JestSummary => parse_jest_summary(artifact.unwrap_or(stdout)),
    }
}

fn parse_llvm_cov(stdout: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(stdout.trim())
        .map_err(|err| format!("cannot parse cargo llvm-cov json: {err}"))?;
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .and_then(|items| items.first())
        .ok_or_else(|| "cargo llvm-cov json has no data".to_string())?;
    let percent = data
        .pointer("/totals/lines/percent")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let files: Vec<Value> = data
        .get("files")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|file| {
                    json!({
                        "file": file.get("filename").and_then(Value::as_str).unwrap_or(""),
                        "percent": file.pointer("/summary/lines/percent").and_then(Value::as_f64).unwrap_or(0.0),
                        "covered": file.pointer("/summary/lines/covered").and_then(Value::as_u64).unwrap_or(0),
                        "total": file.pointer("/summary/lines/count").and_then(Value::as_u64).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({"ok": true, "tool": "cargo llvm-cov", "percent": percent, "files": files}))
}

fn parse_pytest_cov(contents: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(contents.trim())
        .map_err(|err| format!("cannot parse coverage json: {err}"))?;
    let percent = value
        .pointer("/totals/percent_covered")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let files: Vec<Value> = value
        .get("files")
        .and_then(Value::as_object)
        .map(|entries| {
            entries
                .iter()
                .map(|(file, data)| {
                    json!({
                        "file": file,
                        "percent": data.pointer("/summary/percent_covered").and_then(Value::as_f64).unwrap_or(0.0),
                        "missing_lines": data.pointer("/summary/missing_lines").and_then(Value::as_u64).unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({"ok": true, "tool": "pytest coverage", "percent": percent, "files": files}))
}

fn parse_go_cover(profile: &str) -> Result<Value, String> {
    let mut totals: std::collections::BTreeMap<String, (u64, u64)> =
        std::collections::BTreeMap::new();
    let mut statements_total = 0u64;
    let mut statements_covered = 0u64;
    for line in profile.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with("mode:") {
            continue;
        }
        let mut fields = line.split_whitespace();
        let Some(location) = fields.next() else {
            continue;
        };
        let Some(statements) = fields.next().and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        let count = fields
            .next()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        let file = location.split(':').next().unwrap_or(location).to_string();
        let entry = totals.entry(file).or_insert((0, 0));
        entry.0 += statements;
        statements_total += statements;
        if count > 0 {
            entry.1 += statements;
            statements_covered += statements;
        }
    }
    let percent = if statements_total == 0 {
        0.0
    } else {
        (statements_covered as f64 / statements_total as f64) * 100.0
    };
    let files: Vec<Value> = totals
        .iter()
        .map(|(file, (total, covered))| {
            json!({
                "file": file,
                "percent": if *total == 0 { 0.0 } else { (*covered as f64 / *total as f64) * 100.0 },
                "covered": covered,
                "total": total,
            })
        })
        .collect();
    Ok(json!({"ok": true, "tool": "go test -coverprofile", "percent": percent, "files": files}))
}

fn parse_jest_summary(contents: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(contents.trim())
        .map_err(|err| format!("cannot parse coverage summary json: {err}"))?;
    let percent = value
        .pointer("/total/lines/pct")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let mut files = Vec::new();
    if let Some(entries) = value.as_object() {
        for (file, data) in entries {
            if file == "total" {
                continue;
            }
            files.push(json!({
                "file": file,
                "percent": data.pointer("/lines/pct").and_then(Value::as_f64).unwrap_or(0.0),
                "covered": data.pointer("/lines/covered").and_then(Value::as_u64).unwrap_or(0),
                "total": data.pointer("/lines/total").and_then(Value::as_u64).unwrap_or(0),
            }));
        }
    }
    Ok(json!({"ok": true, "tool": "coverage summary", "percent": percent, "files": files}))
}

pub async fn run_coverage(
    cwd: &Path,
    override_command: Option<&str>,
    timeout_ms: u64,
) -> Result<Value, String> {
    let Some((command, kind)) = detect_coverage(cwd, override_command) else {
        return Err("no coverage tool detected (looked for Cargo.toml, go.mod, package.json, pyproject.toml)".to_string());
    };
    let (ok, stdout, stderr) = run_command(cwd, &command, timeout_ms).await?;
    let artifact_path = match kind {
        CoverageKind::PytestCov => Some(cwd.join("coverage.json")),
        CoverageKind::GoCover => Some(cwd.join("coverage.out")),
        CoverageKind::JestSummary => Some(cwd.join("coverage").join("coverage-summary.json")),
        CoverageKind::LlvmCov => None,
    };
    let artifact = match artifact_path {
        Some(path) => Some(std::fs::read_to_string(&path).map_err(|err| {
            format!(
                "coverage artifact {} missing after {}: {err}{}",
                path.display(),
                command.label,
                if stderr.trim().is_empty() {
                    String::new()
                } else {
                    format!(" ({})", stderr.lines().next().unwrap_or(""))
                }
            )
        })?),
        None => None,
    };
    let mut summary = parse_coverage(kind, &stdout, artifact.as_deref())?;
    if let Some(object) = summary.as_object_mut() {
        object.insert("ok".to_string(), json!(ok));
        if let Some(files) = object.get_mut("files").and_then(Value::as_array_mut) {
            files.sort_by(|left, right| {
                let left_percent = left.get("percent").and_then(Value::as_f64).unwrap_or(0.0);
                let right_percent = right.get("percent").and_then(Value::as_f64).unwrap_or(0.0);
                left_percent
                    .partial_cmp(&right_percent)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            if files.len() > 100 {
                files.truncate(100);
            }
        }
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ruff_json_issues() {
        let output = r#"[{"code":"F401","message":"`os` imported but unused","filename":"app.py","location":{"row":3,"column":8}}]"#;
        let issues = parse_lint(LintKind::Ruff, output);
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].file.as_deref(), Some("app.py"));
        assert_eq!(issues[0].line, Some(3));
        assert_eq!(issues[0].column, Some(8));
        assert_eq!(issues[0].code.as_deref(), Some("F401"));
        assert_eq!(issues[0].level, "error");
    }

    #[test]
    fn parses_eslint_json_issues() {
        let output = r#"[{"filePath":"/repo/src/app.ts","messages":[{"ruleId":"no-unused-vars","severity":2,"message":"'x' is assigned a value but never used.","line":4,"column":7},{"ruleId":"semi","severity":1,"message":"Missing semicolon.","line":8,"column":2}]}]"#;
        let issues = parse_lint(LintKind::Eslint, output);
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].level, "error");
        assert_eq!(issues[0].code.as_deref(), Some("no-unused-vars"));
        assert_eq!(issues[1].level, "warning");
        assert_eq!(issues[1].line, Some(8));
    }

    #[test]
    fn parses_go_vet_text_issues() {
        let output = "./main.go:12:5: unreachable code\n./util.go:3:1: error: bad call\n";
        let issues = parse_lint(LintKind::GoVet, output);
        assert_eq!(issues.len(), 2);
        assert_eq!(issues[0].file.as_deref(), Some("./main.go"));
        assert_eq!(issues[0].line, Some(12));
        assert_eq!(issues[0].column, Some(5));
        assert_eq!(issues[0].message, "unreachable code");
        assert_eq!(issues[1].level, "error");
    }

    #[test]
    fn parses_llvm_cov_summary() {
        let output = r#"{"data":[{"files":[{"filename":"src/lib.rs","summary":{"lines":{"count":10,"covered":8,"percent":80.0}}}],"totals":{"lines":{"count":10,"covered":8,"percent":80.0}}}]}"#;
        let summary = parse_coverage(CoverageKind::LlvmCov, output, None).unwrap();
        assert_eq!(summary["percent"], 80.0);
        assert_eq!(summary["files"][0]["file"], "src/lib.rs");
    }

    #[test]
    fn parses_pytest_coverage_json() {
        let artifact = r#"{"totals":{"percent_covered":75.0},"files":{"pkg/a.py":{"summary":{"percent_covered":50.0,"missing_lines":2}}}}"#;
        let summary = parse_coverage(CoverageKind::PytestCov, "", Some(artifact)).unwrap();
        assert_eq!(summary["percent"], 75.0);
        assert_eq!(summary["files"][0]["file"], "pkg/a.py");
    }

    #[test]
    fn parses_go_cover_profile() {
        let profile = "mode: set\nexample.com/app/main.go:5.10,7.2 2 1\nexample.com/app/main.go:9.1,10.2 1 0\nexample.com/app/util.go:1.1,2.2 1 0\n";
        let summary = parse_coverage(CoverageKind::GoCover, "", Some(profile)).unwrap();
        assert!((summary["percent"].as_f64().unwrap() - 50.0).abs() < 0.01);
        assert_eq!(summary["files"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn parses_jest_summary() {
        let artifact = r#"{"total":{"lines":{"total":10,"covered":9,"pct":90}},"/repo/a.ts":{"lines":{"total":5,"covered":2,"pct":40}}}"#;
        let summary = parse_coverage(CoverageKind::JestSummary, "", Some(artifact)).unwrap();
        assert_eq!(summary["percent"], 90.0);
        assert_eq!(summary["files"][0]["percent"], 40.0);
    }

    #[test]
    fn detects_project_lint_and_coverage() {
        let dir =
            std::env::temp_dir().join(format!("tipple-quality-detect-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("go.mod"), "module example.com/app\n").unwrap();
        let (lint, kind) = detect_lint(&dir, None).unwrap();
        assert_eq!(lint.label, "go vet");
        assert_eq!(kind, LintKind::GoVet);
        let (coverage, kind) = detect_coverage(&dir, None).unwrap();
        assert_eq!(coverage.label, "go test cover");
        assert_eq!(kind, CoverageKind::GoCover);
        let (custom, _) = detect_lint(&dir, Some("custom-lint --strict")).unwrap();
        assert_eq!(custom.program, "custom-lint");
        assert_eq!(custom.args, vec!["--strict"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
