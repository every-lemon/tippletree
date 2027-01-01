use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};

use crate::audit;
use crate::quality::{self, QualityCommand};

pub const DEFAULT_UPGRADE_TIMEOUT_MS: u64 = 240_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeCandidate {
    pub name: String,
    pub ecosystem: String,
    pub current: String,
    pub target: String,
}

pub fn parse_cargo_dry_run(text: &str) -> Vec<UpgradeCandidate> {
    let mut candidates = Vec::new();
    for line in text.lines() {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 5 {
            continue;
        }
        if tokens[0] != "Updating" && tokens[0] != "Upgrading" {
            continue;
        }
        if tokens[3] != "->" {
            continue;
        }
        let current = tokens[2].trim_start_matches('v').to_string();
        let target = tokens[4].trim_start_matches('v').to_string();
        if current == target {
            continue;
        }
        candidates.push(UpgradeCandidate {
            name: tokens[1].to_string(),
            ecosystem: "cargo".to_string(),
            current,
            target,
        });
    }
    candidates
}

pub fn parse_npm_outdated(stdout: &str) -> Vec<UpgradeCandidate> {
    let Ok(Value::Object(entries)) = serde_json::from_str::<Value>(stdout.trim()) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for (name, entry) in entries {
        let current = entry
            .get("current")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let target = entry
            .get("latest")
            .and_then(Value::as_str)
            .or_else(|| entry.get("wanted").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        if current.is_empty() || target.is_empty() || current == target {
            continue;
        }
        candidates.push(UpgradeCandidate {
            name,
            ecosystem: "npm".to_string(),
            current,
            target,
        });
    }
    candidates
}

pub fn parse_pip_outdated(stdout: &str) -> Vec<UpgradeCandidate> {
    let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(stdout.trim()) else {
        return Vec::new();
    };
    let mut candidates = Vec::new();
    for entry in entries {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let current = entry
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let target = entry
            .get("latest_version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if name.is_empty() || current.is_empty() || target.is_empty() || current == target {
            continue;
        }
        candidates.push(UpgradeCandidate {
            name,
            ecosystem: "python".to_string(),
            current,
            target,
        });
    }
    candidates
}

pub fn parse_go_list(stdout: &str) -> Vec<UpgradeCandidate> {
    let mut candidates = Vec::new();
    let stream = serde_json::Deserializer::from_str(stdout.trim()).into_iter::<Value>();
    for value in stream.flatten() {
        let Some(name) = value.get("Path").and_then(Value::as_str) else {
            continue;
        };
        let Some(current) = value.get("Version").and_then(Value::as_str) else {
            continue;
        };
        let Some(target) = value
            .get("Update")
            .and_then(|update| update.get("Version"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        if current == target {
            continue;
        }
        candidates.push(UpgradeCandidate {
            name: name.to_string(),
            ecosystem: "go".to_string(),
            current: current.to_string(),
            target: target.to_string(),
        });
    }
    candidates
}

fn parse_version(version: &str) -> Option<(u64, u64, u64)> {
    let trimmed = version.trim().trim_start_matches('v');
    let base = trimmed.split(['-', '+', ' ']).next().unwrap_or(trimmed);
    if base.is_empty() {
        return None;
    }
    let mut parts = base.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts
        .next()
        .map(|value| value.parse::<u64>().unwrap_or(0))
        .unwrap_or(0);
    let patch = parts
        .next()
        .map(|value| value.parse::<u64>().unwrap_or(0))
        .unwrap_or(0);
    Some((major, minor, patch))
}

pub fn classify(current: &str, target: &str) -> (&'static str, &'static str) {
    let (Some(from), Some(to)) = (parse_version(current), parse_version(target)) else {
        return ("unknown", "risky");
    };
    if to.0 > from.0 {
        return ("major", "risky");
    }
    if from.0 == 0 && to.1 > from.1 {
        return ("minor", "risky");
    }
    if to.1 > from.1 {
        return ("minor", "safe");
    }
    if to.2 > from.2 {
        return ("patch", "safe");
    }
    ("patch", "safe")
}

pub fn changelog_url(ecosystem: &str, name: &str) -> String {
    match ecosystem {
        "cargo" => format!("https://crates.io/crates/{name}"),
        "npm" => format!("https://www.npmjs.com/package/{name}?activeTab=versions"),
        "python" => format!("https://pypi.org/project/{name}/#history"),
        "go" => format!("https://pkg.go.dev/{name}?tab=versions"),
        _ => format!("https://pkg.go.dev/search?q={name}"),
    }
}

pub fn changelog_summary(
    kind: &str,
    safety: &str,
    current: &str,
    target: &str,
    advisory_ids: &[String],
) -> String {
    let base = match (kind, safety) {
        ("major", _) => {
            format!("Major upgrade {current} -> {target}; review breaking changes before applying")
        }
        ("minor", "risky") => {
            format!("0.x minor upgrade {current} -> {target}; may contain breaking changes")
        }
        ("minor", _) => {
            format!("Minor upgrade {current} -> {target}; new features, backward compatible")
        }
        ("patch", _) => format!("Patch upgrade {current} -> {target}; fixes and small changes"),
        _ => format!("Upgrade {current} -> {target}"),
    };
    if advisory_ids.is_empty() {
        base
    } else {
        format!("{base}; fixes advisories {}", advisory_ids.join(", "))
    }
}

fn upgrade_command(candidate: &UpgradeCandidate) -> QualityCommand {
    match candidate.ecosystem.as_str() {
        "cargo" => QualityCommand {
            program: "cargo".to_string(),
            args: vec![
                "update".to_string(),
                "-p".to_string(),
                candidate.name.clone(),
                "--precise".to_string(),
                candidate.target.clone(),
            ],
            label: format!(
                "cargo update -p {} --precise {}",
                candidate.name, candidate.target
            ),
        },
        "npm" => QualityCommand {
            program: "npm".to_string(),
            args: vec![
                "install".to_string(),
                format!("{}@{}", candidate.name, candidate.target),
            ],
            label: format!("npm install {}@{}", candidate.name, candidate.target),
        },
        "python" => QualityCommand {
            program: "pip".to_string(),
            args: vec![
                "install".to_string(),
                format!("{}=={}", candidate.name, candidate.target),
            ],
            label: format!("pip install {}=={}", candidate.name, candidate.target),
        },
        _ => QualityCommand {
            program: "go".to_string(),
            args: vec![
                "get".to_string(),
                format!("{}@{}", candidate.name, candidate.target),
            ],
            label: format!("go get {}@{}", candidate.name, candidate.target),
        },
    }
}

fn test_command(ecosystem: &str) -> Option<QualityCommand> {
    match ecosystem {
        "cargo" => Some(QualityCommand {
            program: "cargo".to_string(),
            args: vec!["test".to_string(), "--workspace".to_string()],
            label: "cargo test --workspace".to_string(),
        }),
        "npm" => Some(QualityCommand {
            program: "npm".to_string(),
            args: vec!["test".to_string()],
            label: "npm test".to_string(),
        }),
        "python" => Some(QualityCommand {
            program: "pytest".to_string(),
            args: Vec::new(),
            label: "pytest".to_string(),
        }),
        "go" => Some(QualityCommand {
            program: "go".to_string(),
            args: vec!["test".to_string(), "./...".to_string()],
            label: "go test ./...".to_string(),
        }),
        _ => None,
    }
}

fn ecosystem_commands(cwd: &Path) -> Vec<(&'static str, QualityCommand)> {
    let mut commands = Vec::new();
    if cwd.join("Cargo.toml").exists() {
        commands.push((
            "cargo",
            QualityCommand {
                program: "cargo".to_string(),
                args: vec!["update".to_string(), "--dry-run".to_string()],
                label: "cargo update --dry-run".to_string(),
            },
        ));
    }
    if cwd.join("package.json").exists() {
        commands.push((
            "npm",
            QualityCommand {
                program: "npm".to_string(),
                args: vec!["outdated".to_string(), "--json".to_string()],
                label: "npm outdated".to_string(),
            },
        ));
    }
    if [
        "pyproject.toml",
        "requirements.txt",
        "setup.py",
        "setup.cfg",
    ]
    .iter()
    .any(|name| cwd.join(name).exists())
    {
        commands.push((
            "python",
            QualityCommand {
                program: "pip".to_string(),
                args: vec![
                    "list".to_string(),
                    "--outdated".to_string(),
                    "--format".to_string(),
                    "json".to_string(),
                ],
                label: "pip list --outdated".to_string(),
            },
        ));
    }
    if cwd.join("go.mod").exists() {
        commands.push((
            "go",
            QualityCommand {
                program: "go".to_string(),
                args: vec![
                    "list".to_string(),
                    "-u".to_string(),
                    "-m".to_string(),
                    "-json".to_string(),
                    "all".to_string(),
                ],
                label: "go list -u -m".to_string(),
            },
        ));
    }
    commands
}

fn propagate_audit(proposals: &mut [Value], audit_findings: &[Value]) {
    for proposal in proposals.iter_mut() {
        let Some(name) = proposal
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        let advisories: Vec<Value> = audit_findings
            .iter()
            .filter(|finding| {
                finding.get("package").and_then(Value::as_str).unwrap_or("") == name.as_str()
            })
            .map(|finding| {
                json!({
                    "id": finding.get("id").cloned().unwrap_or(Value::Null),
                    "title": finding.get("title").cloned().unwrap_or(Value::Null),
                    "severity": finding.get("severity").cloned().unwrap_or(Value::Null),
                    "fixed": finding.get("fixed").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        let ids: Vec<String> = advisories
            .iter()
            .filter_map(|finding| finding.get("id").and_then(Value::as_str))
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .collect();
        if let Some(object) = proposal.as_object_mut() {
            let ecosystem = object
                .get("ecosystem")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let current = object
                .get("current")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let target = object
                .get("target")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let kind = object
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("patch")
                .to_string();
            let safety = object
                .get("safety")
                .and_then(Value::as_str)
                .unwrap_or("safe")
                .to_string();
            object.insert(
                "changelog".to_string(),
                json!({
                    "url": changelog_url(&ecosystem, &name),
                    "summary": changelog_summary(&kind, &safety, &current, &target, &ids),
                }),
            );
            object.insert("advisories".to_string(), json!(advisories));
        }
    }
}

pub async fn propose(cwd: &Path, timeout_ms: u64) -> Result<Value, String> {
    let timeout = if timeout_ms == 0 {
        DEFAULT_UPGRADE_TIMEOUT_MS
    } else {
        timeout_ms
    };
    let commands = ecosystem_commands(cwd);
    if commands.is_empty() {
        return Err(
            "no supported package manifest detected (looked for Cargo.toml, package.json, pyproject.toml, requirements.txt, go.mod)"
                .to_string(),
        );
    }
    let mut tools = Vec::new();
    let mut warnings = Vec::new();
    let mut candidates: Vec<UpgradeCandidate> = Vec::new();
    for (ecosystem, command) in &commands {
        match quality::run_command(cwd, command, timeout).await {
            Ok((exit_ok, stdout, stderr)) => {
                if !exit_ok && stdout.trim().is_empty() {
                    let detail = stderr
                        .lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                        .unwrap_or("command failed");
                    warnings.push(format!("{}: {detail}", command.label));
                    continue;
                }
                tools.push(command.label.clone());
                let parsed = match *ecosystem {
                    "cargo" => parse_cargo_dry_run(&stdout),
                    "npm" => parse_npm_outdated(&stdout),
                    "python" => parse_pip_outdated(&stdout),
                    "go" => parse_go_list(&stdout),
                    _ => Vec::new(),
                };
                candidates.extend(parsed);
            }
            Err(err) => warnings.push(format!("{}: {err}", command.label)),
        }
    }
    let audit_findings: Vec<Value> = match audit::run_audit(cwd, None, timeout).await {
        Ok(value) => value
            .get("findings")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let mut seen = BTreeMap::new();
    let mut proposals = Vec::new();
    for candidate in candidates {
        let key = format!("{}:{}", candidate.ecosystem, candidate.name);
        if seen.insert(key, true).is_some() {
            continue;
        }
        let (kind, safety) = classify(&candidate.current, &candidate.target);
        proposals.push(json!({
            "name": candidate.name,
            "ecosystem": candidate.ecosystem,
            "current": candidate.current,
            "target": candidate.target,
            "kind": kind,
            "safety": safety,
        }));
    }
    propagate_audit(&mut proposals, &audit_findings);
    let mut safe: Vec<Value> = Vec::new();
    let mut risky: Vec<Value> = Vec::new();
    for proposal in proposals {
        let is_safe = proposal
            .get("safety")
            .and_then(Value::as_str)
            .map(|value| value == "safe")
            .unwrap_or(false);
        if is_safe {
            safe.push(proposal);
        } else {
            risky.push(proposal);
        }
    }
    let sort_key = |value: &Value| {
        (
            value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            value
                .get("ecosystem")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        )
    };
    safe.sort_by_key(sort_key);
    risky.sort_by_key(sort_key);
    let safe_count = safe.len();
    let risky_count = risky.len();
    Ok(json!({
        "tools": tools,
        "safe": safe,
        "risky": risky,
        "safe_count": safe_count,
        "risky_count": risky_count,
        "warnings": warnings,
    }))
}

fn candidate_from_value(value: &Value) -> Option<UpgradeCandidate> {
    Some(UpgradeCandidate {
        name: value.get("name")?.as_str()?.to_string(),
        ecosystem: value.get("ecosystem")?.as_str()?.to_string(),
        current: value.get("current")?.as_str()?.to_string(),
        target: value.get("target")?.as_str()?.to_string(),
    })
}

pub async fn apply(
    cwd: &Path,
    packages: &[String],
    include_safe: bool,
    include_risky: bool,
    timeout_ms: u64,
) -> Result<Value, String> {
    let timeout = if timeout_ms == 0 {
        DEFAULT_UPGRADE_TIMEOUT_MS
    } else {
        timeout_ms
    };
    let report = propose(cwd, timeout).await?;
    let mut selected: Vec<UpgradeCandidate> = Vec::new();
    if include_safe {
        for value in report
            .get("safe")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if let Some(candidate) = candidate_from_value(&value) {
                selected.push(candidate);
            }
        }
    }
    if include_risky {
        for value in report
            .get("risky")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            if let Some(candidate) = candidate_from_value(&value) {
                selected.push(candidate);
            }
        }
    }
    if !packages.is_empty() {
        selected.retain(|candidate| {
            packages.iter().any(|name| {
                name == &candidate.name
                    || name == &format!("{}:{}", candidate.ecosystem, candidate.name)
            })
        });
    }
    if selected.is_empty() {
        return Ok(json!({"applied": [], "tests": [], "ok": true}));
    }
    let mut applied = Vec::new();
    let mut all_ok = true;
    let mut ecosystems: Vec<String> = Vec::new();
    for candidate in &selected {
        if !ecosystems.contains(&candidate.ecosystem) {
            ecosystems.push(candidate.ecosystem.clone());
        }
        let command = upgrade_command(candidate);
        let result = match quality::run_command(cwd, &command, timeout).await {
            Ok((ok, stdout, stderr)) => {
                let detail: Vec<&str> = stdout
                    .lines()
                    .chain(stderr.lines())
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect();
                let output: String = detail.join("\n").chars().take(1000).collect();
                let ok = ok;
                if !ok {
                    all_ok = false;
                }
                json!({
                    "name": candidate.name,
                    "ecosystem": candidate.ecosystem,
                    "from": candidate.current,
                    "to": candidate.target,
                    "command": command.label,
                    "ok": ok,
                    "output": output,
                })
            }
            Err(err) => {
                all_ok = false;
                json!({
                    "name": candidate.name,
                    "ecosystem": candidate.ecosystem,
                    "from": candidate.current,
                    "to": candidate.target,
                    "command": command.label,
                    "ok": false,
                    "output": err,
                })
            }
        };
        applied.push(result);
    }
    let mut tests = Vec::new();
    for ecosystem in &ecosystems {
        let Some(command) = test_command(ecosystem) else {
            continue;
        };
        match quality::run_command(cwd, &command, timeout).await {
            Ok((ok, stdout, stderr)) => {
                if !ok {
                    all_ok = false;
                }
                let tail: String = stdout
                    .lines()
                    .chain(stderr.lines())
                    .rev()
                    .take(20)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect::<Vec<_>>()
                    .join("\n");
                tests.push(json!({
                    "ecosystem": ecosystem,
                    "command": command.label,
                    "ok": ok,
                    "output": tail.chars().take(2000).collect::<String>(),
                }));
            }
            Err(err) => {
                all_ok = false;
                tests.push(json!({
                    "ecosystem": ecosystem,
                    "command": command.label,
                    "ok": false,
                    "output": err,
                }));
            }
        }
    }
    Ok(json!({"applied": applied, "tests": tests, "ok": all_ok}))
}

pub fn format_upgrades(report: &Value) -> String {
    let safe = report
        .get("safe")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let risky = report
        .get("risky")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut lines = vec![format!(
        "Dependency upgrades: {} safe, {} risky",
        safe.len(),
        risky.len()
    )];
    if safe.is_empty() && risky.is_empty() {
        lines.push("No upgrades available.".to_string());
    }
    push_proposals(&mut lines, "Safe upgrades", &safe);
    push_proposals(&mut lines, "Risky upgrades", &risky);
    if let Some(warnings) = report.get("warnings").and_then(Value::as_array) {
        if !warnings.is_empty() {
            lines.push(String::new());
            lines.push("Warnings".to_string());
            for warning in warnings {
                if let Some(text) = warning.as_str() {
                    lines.push(format!("  {text}"));
                }
            }
        }
    }
    lines.join("\n")
}

fn push_proposals(lines: &mut Vec<String>, title: &str, proposals: &[Value]) {
    if proposals.is_empty() {
        return;
    }
    lines.push(String::new());
    lines.push(title.to_string());
    for proposal in proposals {
        let name = proposal.get("name").and_then(Value::as_str).unwrap_or("");
        let ecosystem = proposal
            .get("ecosystem")
            .and_then(Value::as_str)
            .unwrap_or("");
        let current = proposal
            .get("current")
            .and_then(Value::as_str)
            .unwrap_or("");
        let target = proposal.get("target").and_then(Value::as_str).unwrap_or("");
        let kind = proposal.get("kind").and_then(Value::as_str).unwrap_or("");
        lines.push(format!(
            "  {name} {current} -> {target}  [{ecosystem}]  {kind}"
        ));
        if let Some(changelog) = proposal.get("changelog") {
            let summary = changelog
                .get("summary")
                .and_then(Value::as_str)
                .unwrap_or("");
            let url = changelog.get("url").and_then(Value::as_str).unwrap_or("");
            if !summary.is_empty() {
                lines.push(format!("    {summary}"));
            }
            if !url.is_empty() {
                lines.push(format!("    changelog: {url}"));
            }
        }
        if let Some(advisories) = proposal.get("advisories").and_then(Value::as_array) {
            for advisory in advisories {
                let id = advisory.get("id").and_then(Value::as_str).unwrap_or("");
                let severity = advisory
                    .get("severity")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let advisory_title = advisory.get("title").and_then(Value::as_str).unwrap_or("");
                lines.push(format!("    advisory {id} ({severity}): {advisory_title}"));
            }
        }
    }
}

pub fn format_apply(result: &Value) -> String {
    let applied = result
        .get("applied")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let tests = result
        .get("tests")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut lines = Vec::new();
    if applied.is_empty() {
        lines.push("No matching upgrades to apply.".to_string());
    } else {
        lines.push(format!("Applied {} upgrade(s)", applied.len()));
        for item in &applied {
            let name = item.get("name").and_then(Value::as_str).unwrap_or("");
            let from = item.get("from").and_then(Value::as_str).unwrap_or("");
            let to = item.get("to").and_then(Value::as_str).unwrap_or("");
            let ok = item.get("ok").and_then(Value::as_bool).unwrap_or(false);
            lines.push(format!(
                "  {} {name} {from} -> {to}",
                if ok { "ok  " } else { "FAIL" }
            ));
            if !ok {
                if let Some(output) = item.get("output").and_then(Value::as_str) {
                    if !output.trim().is_empty() {
                        lines.push(format!("    {output}"));
                    }
                }
            }
        }
    }
    for test in &tests {
        let ok = test.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let command = test.get("command").and_then(Value::as_str).unwrap_or("");
        lines.push(format!(
            "Tests: {} {}",
            if ok { "passed" } else { "failed" },
            command
        ));
        if !ok {
            if let Some(output) = test.get("output").and_then(Value::as_str) {
                lines.push(output.to_string());
            }
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_dry_run_updates() {
        let output = "    Updating serde v1.0.190 -> v1.0.219\n    Upgrading tokio v1.35.0 -> v1.44.0\n    Adding foo v0.1.0\n";
        let candidates = parse_cargo_dry_run(output);
        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].name, "serde");
        assert_eq!(candidates[0].current, "1.0.190");
        assert_eq!(candidates[0].target, "1.0.219");
        assert_eq!(candidates[1].name, "tokio");
    }

    #[test]
    fn parses_npm_pip_and_go_outputs() {
        let npm = r#"{"lodash":{"current":"4.17.15","wanted":"4.17.21","latest":"4.17.21"},"left-pad":{"current":"1.3.0","wanted":"1.3.0","latest":"1.3.0"}}"#;
        let candidates = parse_npm_outdated(npm);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].name, "lodash");
        assert_eq!(candidates[0].target, "4.17.21");
        let pip = r#"[{"name":"requests","version":"2.19.0","latest_version":"2.32.3"}]"#;
        let candidates = parse_pip_outdated(pip);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].ecosystem, "python");
        let go = "{\"Path\":\"github.com/pkg/errors\",\"Version\":\"v0.9.1\",\"Update\":{\"Version\":\"v0.9.2\"}}\n{\"Path\":\"github.com/current/mod\",\"Version\":\"v1.0.0\"}\n";
        let candidates = parse_go_list(go);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].name, "github.com/pkg/errors");
        assert_eq!(candidates[0].target, "v0.9.2");
    }

    #[test]
    fn classifies_safe_and_risky_upgrades() {
        assert_eq!(classify("1.2.3", "1.2.4"), ("patch", "safe"));
        assert_eq!(classify("1.2.3", "1.3.0"), ("minor", "safe"));
        assert_eq!(classify("1.2.3", "2.0.0"), ("major", "risky"));
        assert_eq!(classify("0.2.1", "0.3.0"), ("minor", "risky"));
        assert_eq!(classify("0.2.1", "0.2.2"), ("patch", "safe"));
        assert_eq!(classify("not-a-version", "1.0.0"), ("unknown", "risky"));
    }

    #[test]
    fn formats_changelog_summaries_and_urls() {
        assert!(changelog_url("cargo", "serde").contains("crates.io/crates/serde"));
        assert!(changelog_url("npm", "lodash").contains("npmjs.com/package/lodash"));
        assert!(changelog_url("python", "requests").contains("pypi.org/project/requests"));
        assert!(changelog_url("go", "example.com/mod").contains("pkg.go.dev/example.com/mod"));
        let summary = changelog_summary(
            "major",
            "risky",
            "1.0.0",
            "2.0.0",
            &["RUSTSEC-1".to_string()],
        );
        assert!(summary.contains("Major upgrade"));
        assert!(summary.contains("RUSTSEC-1"));
    }

    #[test]
    fn formats_upgrade_and_apply_reports() {
        let report = json!({
            "tools": ["cargo update --dry-run"],
            "safe": [{
                "name": "serde",
                "ecosystem": "cargo",
                "current": "1.0.0",
                "target": "1.0.1",
                "kind": "patch",
                "safety": "safe",
                "changelog": {"url": "https://crates.io/crates/serde", "summary": "Patch upgrade"},
                "advisories": [{"id": "RUSTSEC-1", "severity": "high", "title": "problem"}],
            }],
            "risky": [{
                "name": "tokio",
                "ecosystem": "cargo",
                "current": "1.0.0",
                "target": "2.0.0",
                "kind": "major",
                "safety": "risky",
                "changelog": {"url": "https://crates.io/crates/tokio", "summary": "Major upgrade"},
                "advisories": [],
            }],
            "safe_count": 1,
            "risky_count": 1,
            "warnings": [],
        });
        let text = format_upgrades(&report);
        assert!(text.contains("Dependency upgrades: 1 safe, 1 risky"));
        assert!(text.contains("serde 1.0.0 -> 1.0.1"));
        assert!(text.contains("advisory RUSTSEC-1 (high): problem"));
        assert!(text.contains("tokio 1.0.0 -> 2.0.0"));
        let apply = json!({
            "applied": [{"name": "serde", "from": "1.0.0", "to": "1.0.1", "ok": true}],
            "tests": [{"command": "cargo test --workspace", "ok": true}],
            "ok": true,
        });
        let text = format_apply(&apply);
        assert!(text.contains("ok   serde 1.0.0 -> 1.0.1"));
        assert!(text.contains("Tests: passed cargo test --workspace"));
    }
}
