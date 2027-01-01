use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};

use crate::quality::{run_command, QualityCommand};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditKind {
    CargoAudit,
    NpmAudit,
    PipAudit,
    Generic,
}

impl AuditKind {
    pub fn ecosystem(self) -> &'static str {
        match self {
            AuditKind::CargoAudit => "cargo",
            AuditKind::NpmAudit => "npm",
            AuditKind::PipAudit => "python",
            AuditKind::Generic => "custom",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditFinding {
    pub id: String,
    pub package: String,
    pub version: String,
    pub severity: String,
    pub title: String,
    pub fixed: Option<String>,
    pub url: Option<String>,
    pub direct: Option<bool>,
}

impl AuditFinding {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "package": self.package,
            "version": self.version,
            "severity": self.severity,
            "title": self.title,
            "fixed": self.fixed,
            "url": self.url,
            "direct": self.direct,
        })
    }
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

pub fn is_dependency_manifest(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    matches!(
        name,
        "Cargo.toml"
            | "Cargo.lock"
            | "package.json"
            | "package-lock.json"
            | "npm-shrinkwrap.json"
            | "pyproject.toml"
            | "requirements.txt"
            | "Pipfile"
            | "Pipfile.lock"
            | "setup.py"
            | "setup.cfg"
            | "go.mod"
            | "go.sum"
    )
}

pub fn detect_audit(
    cwd: &Path,
    override_command: Option<&str>,
) -> Option<(QualityCommand, AuditKind)> {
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
                    label: "custom audit".to_string(),
                },
                AuditKind::Generic,
            ));
        }
    }
    if cwd.join("Cargo.toml").exists() {
        return Some((
            QualityCommand {
                program: "cargo".to_string(),
                args: vec!["audit".to_string(), "--json".to_string()],
                label: "cargo audit".to_string(),
            },
            AuditKind::CargoAudit,
        ));
    }
    if cwd.join("package.json").exists() {
        return Some((
            QualityCommand {
                program: "npm".to_string(),
                args: vec!["audit".to_string(), "--json".to_string()],
                label: "npm audit".to_string(),
            },
            AuditKind::NpmAudit,
        ));
    }
    if has_python_project(cwd) {
        return Some((
            QualityCommand {
                program: "pip-audit".to_string(),
                args: vec!["--format".to_string(), "json".to_string()],
                label: "pip-audit".to_string(),
            },
            AuditKind::PipAudit,
        ));
    }
    None
}

pub fn severity_rank(severity: &str) -> u8 {
    match severity.to_ascii_lowercase().as_str() {
        "critical" => 0,
        "high" => 1,
        "moderate" | "medium" => 2,
        "low" => 3,
        _ => 4,
    }
}

pub fn parse_audit(kind: AuditKind, stdout: &str) -> Vec<AuditFinding> {
    match kind {
        AuditKind::CargoAudit => parse_cargo_audit(stdout),
        AuditKind::NpmAudit => parse_npm_audit(stdout),
        AuditKind::PipAudit => parse_pip_audit(stdout),
        AuditKind::Generic => Vec::new(),
    }
}

pub fn parse_cargo_audit(stdout: &str) -> Vec<AuditFinding> {
    let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) else {
        return Vec::new();
    };
    let Some(list) = value
        .pointer("/vulnerabilities/list")
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    list.iter()
        .map(|item| {
            let advisory = item.get("advisory");
            let id = advisory
                .and_then(|value| value.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let package = item
                .pointer("/package/name")
                .and_then(Value::as_str)
                .or_else(|| {
                    advisory
                        .and_then(|value| value.get("package"))
                        .and_then(Value::as_str)
                })
                .unwrap_or("")
                .to_string();
            let version = item
                .pointer("/package/version")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let severity = advisory
                .and_then(|value| value.get("severity"))
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_ascii_lowercase();
            let title = advisory
                .and_then(|value| value.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let patched: Vec<String> = item
                .pointer("/versions/patched")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let fixed = if patched.is_empty() {
                None
            } else {
                Some(patched.join(", "))
            };
            let url = advisory
                .and_then(|value| value.get("url"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| {
                    if id.is_empty() {
                        None
                    } else {
                        Some(format!("https://rustsec.org/advisories/{id}"))
                    }
                });
            AuditFinding {
                id,
                package,
                version,
                severity,
                title,
                fixed,
                url,
                direct: None,
            }
        })
        .collect()
}

pub fn parse_npm_audit(stdout: &str) -> Vec<AuditFinding> {
    let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) else {
        return Vec::new();
    };
    let mut findings = Vec::new();
    if let Some(advisories) = value.get("advisories").and_then(Value::as_object) {
        for (key, item) in advisories {
            let id = match item.get("id") {
                Some(Value::Number(number)) => format!("npm-{number}"),
                Some(Value::String(text)) => text.clone(),
                _ => key.clone(),
            };
            let patched = item
                .get("patched_versions")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty() && *text != "<0.0.0")
                .map(str::to_string);
            findings.push(AuditFinding {
                id,
                package: item
                    .get("module_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                version: item
                    .pointer("/findings/0/version")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                severity: item
                    .get("severity")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_ascii_lowercase(),
                title: item
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                fixed: patched,
                url: item.get("url").and_then(Value::as_str).map(str::to_string),
                direct: None,
            });
        }
        return findings;
    }
    let Some(vulnerabilities) = value.get("vulnerabilities").and_then(Value::as_object) else {
        return findings;
    };
    for (package, item) in vulnerabilities {
        let severity = item
            .get("severity")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_ascii_lowercase();
        let range = item
            .get("range")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let direct = item.get("isDirect").and_then(Value::as_bool);
        let fixed = match item.get("fixAvailable") {
            Some(Value::Object(map)) => map
                .get("version")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        };
        let mut emitted = false;
        let mut transitive = Vec::new();
        if let Some(via) = item.get("via").and_then(Value::as_array) {
            for entry in via {
                if let Some(advisory) = entry.as_object() {
                    let id = match advisory.get("source") {
                        Some(Value::Number(number)) => format!("npm-{number}"),
                        Some(Value::String(text)) => text.clone(),
                        _ => String::new(),
                    };
                    let advisory_severity = advisory
                        .get("severity")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| severity.clone());
                    findings.push(AuditFinding {
                        id,
                        package: package.clone(),
                        version: range.clone(),
                        severity: advisory_severity,
                        title: advisory
                            .get("title")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        fixed: fixed.clone(),
                        url: advisory
                            .get("url")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        direct,
                    });
                    emitted = true;
                } else if let Some(name) = entry.as_str() {
                    transitive.push(name.to_string());
                }
            }
        }
        if !emitted {
            findings.push(AuditFinding {
                id: String::new(),
                package: package.clone(),
                version: range,
                severity,
                title: if transitive.is_empty() {
                    "known vulnerability".to_string()
                } else {
                    format!("depends on vulnerable packages: {}", transitive.join(", "))
                },
                fixed,
                url: None,
                direct,
            });
        }
    }
    findings
}

pub fn parse_pip_audit(stdout: &str) -> Vec<AuditFinding> {
    let Ok(value) = serde_json::from_str::<Value>(stdout.trim()) else {
        return Vec::new();
    };
    let items: Vec<Value> = match &value {
        Value::Array(items) => items.clone(),
        _ => value
            .get("dependencies")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
    };
    let mut findings = Vec::new();
    for item in items {
        let package = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let version = item
            .get("version")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let Some(vulns) = item.get("vulns").and_then(Value::as_array) else {
            continue;
        };
        for vuln in vulns {
            let Some(vuln) = vuln.as_object() else {
                continue;
            };
            let id = vuln
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let fixed = vuln
                .get("fix_versions")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect::<Vec<_>>()
                })
                .filter(|items| !items.is_empty())
                .map(|items| items.join(", "));
            let description = vuln
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            let title: String = description
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(160)
                .collect();
            let url = if id.is_empty() {
                None
            } else {
                Some(format!("https://osv.dev/vulnerability/{id}"))
            };
            findings.push(AuditFinding {
                id,
                package: package.clone(),
                version: version.clone(),
                severity: "unknown".to_string(),
                title,
                fixed,
                url,
                direct: None,
            });
        }
    }
    findings
}

fn truncate(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

pub async fn run_audit(
    cwd: &Path,
    override_command: Option<&str>,
    timeout_ms: u64,
) -> Result<Value, String> {
    let Some((command, kind)) = detect_audit(cwd, override_command) else {
        return Err(
            "no dependency audit tool detected (looked for Cargo.toml, package.json, pyproject.toml, requirements.txt)"
                .to_string(),
        );
    };
    let (exit_ok, stdout, stderr) = run_command(cwd, &command, timeout_ms).await?;
    let mut findings = parse_audit(kind, &stdout);
    if findings.is_empty() && !exit_ok && stdout.trim().is_empty() {
        let detail = stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("audit command failed");
        return Err(format!("{} failed: {detail}", command.label));
    }
    findings.sort_by(|left, right| {
        severity_rank(&left.severity)
            .cmp(&severity_rank(&right.severity))
            .then_with(|| left.package.cmp(&right.package))
            .then_with(|| left.id.cmp(&right.id))
    });
    let mut severity_counts: BTreeMap<String, usize> = BTreeMap::new();
    for finding in &findings {
        *severity_counts.entry(finding.severity.clone()).or_insert(0) += 1;
    }
    let count = findings.len();
    let ok = match kind {
        AuditKind::Generic => exit_ok,
        _ => count == 0,
    };
    let output = if kind == AuditKind::Generic {
        Some(truncate(stdout.trim(), 4000))
    } else {
        None
    };
    Ok(json!({
        "ok": ok,
        "tool": command.label,
        "ecosystem": kind.ecosystem(),
        "count": count,
        "truncated": count > 200,
        "severity_counts": severity_counts,
        "findings": findings.iter().take(200).map(AuditFinding::to_json).collect::<Vec<_>>(),
        "output": output,
        "stderr": truncate(stderr.trim(), 1000),
    }))
}

fn detect_audit_fix(kind: AuditKind) -> Option<QualityCommand> {
    match kind {
        AuditKind::NpmAudit => Some(QualityCommand {
            program: "npm".to_string(),
            args: vec!["audit".to_string(), "fix".to_string()],
            label: "npm audit fix".to_string(),
        }),
        AuditKind::CargoAudit => Some(QualityCommand {
            program: "cargo".to_string(),
            args: vec!["audit".to_string(), "fix".to_string()],
            label: "cargo audit fix".to_string(),
        }),
        _ => None,
    }
}

pub async fn run_audit_fix(cwd: &Path, timeout_ms: u64) -> Result<Value, String> {
    let Some((_, kind)) = detect_audit(cwd, None) else {
        return Err(
            "no dependency audit tool detected (looked for Cargo.toml, package.json, pyproject.toml, requirements.txt)"
                .to_string(),
        );
    };
    let Some(fix) = detect_audit_fix(kind) else {
        return Err(format!(
            "automatic fixes are not available for {} dependencies; update the affected packages manually",
            kind.ecosystem()
        ));
    };
    let (ok, stdout, stderr) = run_command(cwd, &fix, timeout_ms).await?;
    let lines: Vec<&str> = stdout
        .lines()
        .chain(stderr.lines())
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    Ok(json!({
        "ok": ok,
        "tool": fix.label,
        "output": truncate(&lines.join("\n"), 4000),
    }))
}

pub fn format_audit_report(result: &Value) -> String {
    let tool = result
        .get("tool")
        .and_then(Value::as_str)
        .unwrap_or("audit");
    let count = result.get("count").and_then(Value::as_u64).unwrap_or(0);
    let mut lines = Vec::new();
    if result.get("ok").and_then(Value::as_bool).unwrap_or(false) {
        lines.push(format!(
            "Dependency audit ({tool}): no known vulnerabilities"
        ));
    } else if count == 0 {
        lines.push(format!(
            "Dependency audit ({tool}): the audit command reported a failure"
        ));
    } else {
        lines.push(format!(
            "Dependency audit ({tool}): {count} vulnerabilit{}",
            if count == 1 { "y" } else { "ies" }
        ));
    }
    if let Some(counts) = result.get("severity_counts").and_then(Value::as_object) {
        if !counts.is_empty() {
            let parts: Vec<String> = counts
                .iter()
                .map(|(severity, value)| format!("{severity} {}", value.as_u64().unwrap_or(0)))
                .collect();
            lines.push(format!("  severities: {}", parts.join(", ")));
        }
    }
    if let Some(findings) = result.get("findings").and_then(Value::as_array) {
        for finding in findings {
            let id = finding.get("id").and_then(Value::as_str).unwrap_or("");
            let package = finding.get("package").and_then(Value::as_str).unwrap_or("");
            let version = finding.get("version").and_then(Value::as_str).unwrap_or("");
            let severity = finding
                .get("severity")
                .and_then(Value::as_str)
                .unwrap_or("unknown");
            let title = finding.get("title").and_then(Value::as_str).unwrap_or("");
            let mut line = format!("  {severity:<8} {package} {version} {title}");
            if let Some(fixed) = finding.get("fixed").and_then(Value::as_str) {
                line.push_str(&format!("  (fixed in {fixed})"));
            }
            if !id.is_empty() {
                line.push_str(&format!("  [{id}]"));
            }
            if let Some(url) = finding.get("url").and_then(Value::as_str) {
                line.push_str(&format!("  {url}"));
            }
            lines.push(line.trim_end().to_string());
        }
    }
    if result
        .get("truncated")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        lines.push("  (truncated to 200 findings)".to_string());
    }
    if let Some(output) = result.get("output").and_then(Value::as_str) {
        if !output.trim().is_empty() {
            lines.push(output.trim_end().to_string());
        }
    }
    lines.join("\n")
}

pub fn format_audit_fix(result: &Value) -> String {
    let tool = result
        .get("tool")
        .and_then(Value::as_str)
        .unwrap_or("audit fix");
    let ok = result.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let mut lines = vec![format!(
        "{}: {}",
        tool,
        if ok { "completed" } else { "failed" }
    )];
    if let Some(output) = result.get("output").and_then(Value::as_str) {
        if !output.trim().is_empty() {
            lines.push(output.trim_end().to_string());
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cargo_audit_json() {
        let output = r#"{"vulnerabilities":{"found":true,"count":1,"list":[{"advisory":{"id":"RUSTSEC-2024-0001","package":"foo","title":"Buffer overflow","severity":"high","url":"https://rustsec.org/advisories/RUSTSEC-2024-0001"},"versions":{"patched":["1.2.4"]},"package":{"name":"foo","version":"1.2.3"}}]}}"#;
        let findings = parse_cargo_audit(output);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "RUSTSEC-2024-0001");
        assert_eq!(findings[0].package, "foo");
        assert_eq!(findings[0].version, "1.2.3");
        assert_eq!(findings[0].severity, "high");
        assert_eq!(findings[0].fixed.as_deref(), Some("1.2.4"));
    }

    #[test]
    fn parses_npm_audit_v2_json() {
        let output = r#"{"vulnerabilities":{"lodash":{"name":"lodash","severity":"high","isDirect":true,"range":"<4.17.21","via":[{"source":1096469,"name":"lodash","title":"Prototype Pollution","url":"https://github.com/advisories/GHSA-x","severity":"high"}],"fixAvailable":{"name":"lodash","version":"4.17.21","isSemVerMajor":false}}},"metadata":{"vulnerabilities":{"high":1}}}"#;
        let findings = parse_npm_audit(output);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "npm-1096469");
        assert_eq!(findings[0].package, "lodash");
        assert_eq!(findings[0].fixed.as_deref(), Some("4.17.21"));
        assert_eq!(findings[0].direct, Some(true));
    }

    #[test]
    fn parses_npm_audit_transitive_chains() {
        let output = r#"{"vulnerabilities":{"minimist":{"severity":"moderate","via":["mkdirp","some-dep"],"range":"<1.2.6","fixAvailable":true}}}"#;
        let findings = parse_npm_audit(output);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].title.contains("mkdirp, some-dep"));
        assert_eq!(findings[0].severity, "moderate");
    }

    #[test]
    fn parses_pip_audit_json() {
        let output = r#"[{"name":"requests","version":"2.19.0","vulns":[{"id":"PYSEC-2018-28","fix_versions":["2.19.1"],"description":"HTTP credential leak"}]}]"#;
        let findings = parse_pip_audit(output);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].id, "PYSEC-2018-28");
        assert_eq!(findings[0].fixed.as_deref(), Some("2.19.1"));
    }

    #[test]
    fn detects_project_audit_commands() {
        let dir = std::env::temp_dir().join(format!("tipple-audit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        let (command, kind) = detect_audit(&dir, None).unwrap();
        assert_eq!(kind, AuditKind::NpmAudit);
        assert_eq!(command.label, "npm audit");
        let (command, kind) = detect_audit(&dir, Some("my-audit --json")).unwrap();
        assert_eq!(kind, AuditKind::Generic);
        assert_eq!(command.program, "my-audit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recognizes_dependency_manifests() {
        assert!(is_dependency_manifest(Path::new("Cargo.toml")));
        assert!(is_dependency_manifest(Path::new("web/package.json")));
        assert!(!is_dependency_manifest(Path::new("src/main.rs")));
    }

    #[test]
    fn formats_audit_report() {
        let result = json!({
            "ok": false,
            "tool": "cargo audit",
            "count": 1,
            "severity_counts": {"high": 1},
            "findings": [{
                "id": "RUSTSEC-2024-0001",
                "package": "foo",
                "version": "1.2.3",
                "severity": "high",
                "title": "Buffer overflow",
                "fixed": "1.2.4",
                "url": "https://rustsec.org/advisories/RUSTSEC-2024-0001",
            }],
        });
        let report = format_audit_report(&result);
        assert!(report.contains("1 vulnerability"));
        assert!(report.contains("RUSTSEC-2024-0001"));
        assert!(report.contains("fixed in 1.2.4"));
    }
}
