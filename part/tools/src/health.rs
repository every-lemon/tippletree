use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::quality::{self, CoverageKind, QualityCommand};

const MAX_FILES: usize = 25_000;
const MAX_TEST_READ_BYTES: u64 = 1_500_000;
const SKIP_DIRS: &[&str] = &[
    "target",
    ".git",
    "node_modules",
    "vendor",
    "dist",
    "build",
    ".venv",
    "venv",
    "coverage",
    ".next",
    "out",
];

#[derive(Debug, Clone)]
pub struct HealthOptions {
    pub days: u64,
    pub limit: usize,
    pub skip_issues: bool,
    pub timeout_ms: u64,
}

impl Default for HealthOptions {
    fn default() -> Self {
        Self {
            days: 90,
            limit: 10,
            skip_issues: false,
            timeout_ms: 60_000,
        }
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn relative(cwd: &Path, path: &Path) -> String {
    path.strip_prefix(cwd)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn collect_files(dir: &Path, depth: usize, files: &mut Vec<std::path::PathBuf>) {
    if depth > 12 || files.len() >= MAX_FILES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if files.len() >= MAX_FILES {
            return;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            if SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            collect_files(&path, depth + 1, files);
        } else if file_type.is_file() {
            files.push(path);
        }
    }
}

fn count_matches(text: &str, needles: &[&str]) -> u64 {
    let mut count = 0;
    for line in text.lines() {
        if needles.iter().any(|needle| line.contains(needle)) {
            count += 1;
        }
    }
    count
}

fn test_report(cwd: &Path) -> Value {
    let mut files = Vec::new();
    collect_files(cwd, 0, &mut files);
    let mut by_language: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    let mut total_files = 0u64;
    let mut total_cases = 0u64;
    for path in &files {
        let relative_path = relative(cwd, path);
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        let extension = path
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        let is_test_name = relative_path.contains("/tests/")
            || relative_path.starts_with("tests/")
            || relative_path.contains("__tests__")
            || name.contains(".test.")
            || name.contains(".spec.")
            || name.starts_with("test_")
            || name.ends_with("_test.py")
            || name.ends_with("_test.go")
            || name.ends_with("_tests.rs");
        let language = match extension {
            "rs" => Some(("rust", 0)),
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" => Some(("javascript", 1)),
            "py" => Some(("python", 2)),
            "go" => Some(("go", 3)),
            _ => None,
        };
        let Some((language, kind)) = language else {
            continue;
        };
        let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        if size > MAX_TEST_READ_BYTES {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(path) else {
            continue;
        };
        let (is_test, cases) = match kind {
            0 => {
                let cases = count_matches(
                    &text,
                    &[
                        "#[test]",
                        "#[tokio::test",
                        "#[async_std::test",
                        "#[actix_rt::test",
                    ],
                );
                (
                    is_test_name
                        || path.file_name().and_then(|v| v.to_str()) == Some("tests.rs")
                        || cases > 0,
                    cases,
                )
            }
            1 => {
                let cases = count_matches(&text, &["it(", "test("]);
                (
                    is_test_name || cases > 0 && relative_path.contains(".test."),
                    cases,
                )
            }
            2 => {
                let cases = count_matches(&text, &["def test_"]);
                (is_test_name || cases > 0, cases)
            }
            _ => {
                let cases = count_matches(&text, &["func Test", "func Benchmark"]);
                (is_test_name, cases)
            }
        };
        if !is_test {
            continue;
        }
        total_files += 1;
        total_cases += cases;
        let entry = by_language.entry(language).or_insert((0, 0));
        entry.0 += 1;
        entry.1 += cases;
    }
    let languages: serde_json::Map<String, Value> = by_language
        .into_iter()
        .map(|(language, (files, cases))| {
            (
                language.to_string(),
                json!({"files": files, "cases": cases}),
            )
        })
        .collect();
    json!({
        "files": total_files,
        "cases": total_cases,
        "languages": languages,
    })
}

fn coverage_report(cwd: &Path) -> Value {
    let detected = quality::detect_coverage(cwd, None);
    let tool = detected.as_ref().map(|(command, _)| command.label.clone());
    let candidates: [(&str, Option<CoverageKind>); 4] = [
        (
            "coverage/coverage-summary.json",
            Some(CoverageKind::JestSummary),
        ),
        ("coverage.json", Some(CoverageKind::PytestCov)),
        ("coverage.out", Some(CoverageKind::GoCover)),
        ("lcov.info", None),
    ];
    for (artifact, kind) in candidates {
        let path = cwd.join(artifact);
        if !path.is_file() {
            continue;
        }
        let Ok(contents) = std::fs::read_to_string(&path) else {
            continue;
        };
        let parsed = match kind {
            Some(kind) => quality::parse_coverage(kind, "", Some(&contents)),
            None => parse_lcov(&contents),
        };
        if let Ok(value) = parsed {
            let percent = value.get("percent").and_then(Value::as_f64).unwrap_or(0.0);
            let files = value
                .get("files")
                .and_then(Value::as_array)
                .map(|items| items.len())
                .unwrap_or(0);
            return json!({
                "tool": tool,
                "available": true,
                "artifact": artifact,
                "percent": percent,
                "files": files,
            });
        }
    }
    json!({
        "tool": tool,
        "available": detected.is_some(),
        "artifact": Value::Null,
        "percent": Value::Null,
        "files": 0,
    })
}

fn parse_lcov(contents: &str) -> Result<Value, String> {
    let mut lines_found = 0u64;
    let mut lines_hit = 0u64;
    let mut files: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    let mut current = String::new();
    let mut current_found = 0u64;
    let mut current_hit = 0u64;
    for line in contents.lines() {
        let line = line.trim();
        if let Some(name) = line.strip_prefix("SF:") {
            current = name.to_string();
            current_found = 0;
            current_hit = 0;
        } else if let Some(value) = line.strip_prefix("LF:") {
            if let Ok(count) = value.trim().parse::<u64>() {
                lines_found += count;
                current_found = count;
            }
        } else if let Some(value) = line.strip_prefix("LH:") {
            if let Ok(count) = value.trim().parse::<u64>() {
                lines_hit += count;
                current_hit = count;
            }
        } else if line == "end_of_record" && !current.is_empty() {
            files.insert(current.clone(), (current_found, current_hit));
            current.clear();
        }
    }
    if lines_found == 0 {
        return Err("lcov has no line coverage".to_string());
    }
    let percent = lines_hit as f64 / lines_found as f64 * 100.0;
    let file_values: Vec<Value> = files
        .iter()
        .map(|(file, (found, hit))| {
            json!({
                "file": file,
                "covered": hit,
                "total": found,
                "percent": if *found == 0 { 0.0 } else { *hit as f64 / *found as f64 * 100.0 },
            })
        })
        .collect();
    Ok(json!({"percent": percent, "files": file_values}))
}

fn cargo_dependency_count(text: &str) -> u64 {
    let mut count = 0u64;
    let mut in_deps = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_deps = trimmed.contains("dependencies");
            continue;
        }
        if in_deps && !trimmed.is_empty() && !trimmed.starts_with('#') && trimmed.contains('=') {
            count += 1;
        }
    }
    count
}

fn requirements_count(text: &str) -> u64 {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .count() as u64
}

fn pyproject_dependency_count(text: &str) -> u64 {
    let mut count = 0u64;
    let mut in_deps = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_deps = false;
            continue;
        }
        if trimmed.starts_with("dependencies") && trimmed.contains('[') {
            in_deps = true;
            if trimmed.matches('"').count() >= 2 {
                count += (trimmed.matches('"').count() / 2) as u64;
            }
            if trimmed.contains(']') {
                in_deps = false;
            }
            continue;
        }
        if in_deps {
            if trimmed.contains(']') {
                in_deps = false;
            }
            if trimmed.starts_with('"') || trimmed.starts_with('\'') {
                count += 1;
            }
        }
    }
    count
}

fn go_mod_dependency_count(text: &str) -> u64 {
    let mut count = 0u64;
    let mut in_require = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("require (") {
            in_require = true;
            continue;
        }
        if in_require {
            if trimmed == ")" {
                in_require = false;
                continue;
            }
            if !trimmed.is_empty() && !trimmed.starts_with("//") {
                count += 1;
            }
        } else if trimmed.starts_with("require ") {
            count += 1;
        }
    }
    count
}

fn dependency_report(cwd: &Path, now_ms: u64) -> Value {
    let mut manifests = Vec::new();
    let mut total: u64 = 0;
    if let Ok(text) = std::fs::read_to_string(cwd.join("Cargo.toml")) {
        manifests.push("Cargo.toml".to_string());
        total += cargo_dependency_count(&text);
    }
    if let Ok(text) = std::fs::read_to_string(cwd.join("package.json")) {
        manifests.push("package.json".to_string());
        if let Ok(value) = serde_json::from_str::<Value>(&text) {
            for key in ["dependencies", "devDependencies", "peerDependencies"] {
                total += value
                    .get(key)
                    .and_then(Value::as_object)
                    .map(|entries| entries.len() as u64)
                    .unwrap_or(0);
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string(cwd.join("pyproject.toml")) {
        manifests.push("pyproject.toml".to_string());
        total += pyproject_dependency_count(&text);
    }
    if let Ok(text) = std::fs::read_to_string(cwd.join("requirements.txt")) {
        manifests.push("requirements.txt".to_string());
        total += requirements_count(&text);
    }
    if let Ok(text) = std::fs::read_to_string(cwd.join("go.mod")) {
        manifests.push("go.mod".to_string());
        total += go_mod_dependency_count(&text);
    }
    let lockfiles = [
        "Cargo.lock",
        "package-lock.json",
        "yarn.lock",
        "pnpm-lock.yaml",
        "bun.lockb",
        "requirements.txt",
        "Pipfile.lock",
        "poetry.lock",
        "uv.lock",
        "go.sum",
    ];
    let mut lockfile: Option<(String, u64)> = None;
    for name in lockfiles {
        let path = cwd.join(name);
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        let modified = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let age_days = now_ms.saturating_div(1000).saturating_sub(modified) / 86_400;
        let replace = match &lockfile {
            Some((_, current_age)) => age_days < *current_age,
            None => true,
        };
        if replace {
            lockfile = Some((name.to_string(), age_days));
        }
    }
    let stale = match &lockfile {
        Some((_, age_days)) => *age_days > 90,
        None => false,
    };
    json!({
        "manifests": manifests,
        "count": total,
        "lockfile": lockfile.as_ref().map(|(path, age_days)| json!({
            "path": path,
            "age_days": age_days,
        })),
        "stale": stale,
    })
}

async fn issues_report(cwd: &Path, timeout_ms: u64) -> Value {
    let command = QualityCommand {
        program: "gh".to_string(),
        args: vec![
            "issue".to_string(),
            "list".to_string(),
            "--state".to_string(),
            "open".to_string(),
            "--limit".to_string(),
            "100".to_string(),
            "--json".to_string(),
            "number,title,labels,updatedAt".to_string(),
        ],
        label: "gh issue list".to_string(),
    };
    match quality::run_command(cwd, &command, timeout_ms).await {
        Ok((true, stdout, _)) => match serde_json::from_str::<Value>(&stdout) {
            Ok(Value::Array(items)) => {
                let count = items.len();
                let open: Vec<Value> = items
                    .iter()
                    .take(5)
                    .map(|item| {
                        let labels: Vec<String> = item
                            .get("labels")
                            .and_then(Value::as_array)
                            .map(|labels| {
                                labels
                                    .iter()
                                    .filter_map(|label| {
                                        label
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .map(str::to_string)
                                    })
                                    .collect()
                            })
                            .unwrap_or_default();
                        json!({
                            "number": item.get("number"),
                            "title": item.get("title"),
                            "labels": labels,
                            "updated_at": item.get("updatedAt"),
                        })
                    })
                    .collect();
                json!({"available": true, "count": count, "open": open})
            }
            _ => json!({"available": false, "error": "gh issue list returned unexpected output"}),
        },
        Ok((false, _, stderr)) => {
            let detail = stderr
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("gh issue list failed");
            json!({"available": false, "error": detail})
        }
        Err(err) => json!({"available": false, "error": err}),
    }
}

async fn hotspot_report(cwd: &Path, days: u64, limit: usize, timeout_ms: u64) -> Value {
    let command = QualityCommand {
        program: "git".to_string(),
        args: vec![
            "log".to_string(),
            format!("--since={days} days ago"),
            "--name-only".to_string(),
            "--pretty=format:".to_string(),
        ],
        label: "git log".to_string(),
    };
    match quality::run_command(cwd, &command, timeout_ms).await {
        Ok((true, stdout, _)) => {
            let mut counts: BTreeMap<String, u64> = BTreeMap::new();
            for line in stdout.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                *counts.entry(line.to_string()).or_insert(0) += 1;
            }
            let mut rows: Vec<(String, u64, u64)> = counts
                .into_iter()
                .map(|(file, commits)| {
                    let lines = std::fs::read_to_string(cwd.join(&file))
                        .map(|text| text.lines().count() as u64)
                        .unwrap_or(0);
                    (file, commits, lines)
                })
                .collect();
            rows.sort_by(|left, right| {
                let left_score = left.1 * left.2.max(1);
                let right_score = right.1 * right.2.max(1);
                right_score
                    .cmp(&left_score)
                    .then_with(|| right.1.cmp(&left.1))
                    .then_with(|| left.0.cmp(&right.0))
            });
            let hotspots: Vec<Value> = rows
                .into_iter()
                .take(limit)
                .map(|(file, commits, lines)| {
                    json!({
                        "file": file,
                        "commits": commits,
                        "lines": lines,
                        "score": commits * lines.max(1),
                    })
                })
                .collect();
            json!({"available": true, "days": days, "files": hotspots})
        }
        Ok((false, _, stderr)) => {
            let detail = stderr
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("git log failed");
            json!({"available": false, "error": detail})
        }
        Err(err) => json!({"available": false, "error": err}),
    }
}

pub async fn collect(cwd: &Path, options: &HealthOptions) -> Value {
    let now_ms = now_millis();
    let tests = test_report(cwd);
    let coverage = coverage_report(cwd);
    let dependencies = dependency_report(cwd, now_ms);
    let issues = if options.skip_issues {
        json!({"available": false, "skipped": true})
    } else {
        issues_report(cwd, options.timeout_ms).await
    };
    let hotspots = hotspot_report(cwd, options.days, options.limit, options.timeout_ms).await;
    let name = cwd
        .file_name()
        .and_then(|value| value.to_str())
        .map(str::to_string)
        .unwrap_or_else(|| cwd.display().to_string());
    json!({
        "repo": name,
        "path": cwd.display().to_string(),
        "generated_at": now_ms / 1000,
        "window_days": options.days,
        "tests": tests,
        "coverage": coverage,
        "dependencies": dependencies,
        "issues": issues,
        "hotspots": hotspots,
    })
}

fn format_count(value: u64) -> String {
    let text = value.to_string();
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index > 0 && (text.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn format_health(report: &Value) -> String {
    let repo = report
        .get("repo")
        .and_then(Value::as_str)
        .unwrap_or("repository");
    let path = report.get("path").and_then(Value::as_str).unwrap_or("");
    let days = report
        .get("window_days")
        .and_then(Value::as_u64)
        .unwrap_or(90);
    let mut lines = vec![
        format!("Repo health: {repo} ({path})"),
        format!("Window: last {days} days"),
        String::new(),
    ];
    let tests = report.get("tests");
    let test_files = tests
        .and_then(|value| value.get("files"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let test_cases = tests
        .and_then(|value| value.get("cases"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let languages: Vec<String> = tests
        .and_then(|value| value.get("languages"))
        .and_then(Value::as_object)
        .map(|entries| {
            entries
                .iter()
                .map(|(language, data)| {
                    format!(
                        "{language} {} files / {} cases",
                        data.get("files").and_then(Value::as_u64).unwrap_or(0),
                        data.get("cases").and_then(Value::as_u64).unwrap_or(0)
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    lines.push(if languages.is_empty() {
        format!("Tests      {test_files} test files, {test_cases} cases")
    } else {
        format!(
            "Tests      {test_files} test files, {test_cases} cases ({})",
            languages.join(", ")
        )
    });
    let coverage = report.get("coverage");
    let tool = coverage
        .and_then(|value| value.get("tool"))
        .and_then(Value::as_str);
    let percent = coverage
        .and_then(|value| value.get("percent"))
        .and_then(Value::as_f64);
    let artifact = coverage
        .and_then(|value| value.get("artifact"))
        .and_then(Value::as_str);
    lines.push(match (tool, percent, artifact) {
        (Some(tool), Some(percent), Some(artifact)) => {
            format!("Coverage   {percent:.1}% from {artifact} ({tool})")
        }
        (Some(tool), _, _) => format!("Coverage   no report yet; run `{tool}` to produce one"),
        (None, Some(percent), Some(artifact)) => {
            format!("Coverage   {percent:.1}% from {artifact}")
        }
        _ => "Coverage   no coverage tool detected".to_string(),
    });
    let dependencies = report.get("dependencies");
    let dep_count = dependencies
        .and_then(|value| value.get("count"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let manifests: Vec<String> = dependencies
        .and_then(|value| value.get("manifests"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let lockfile = dependencies.and_then(|value| value.get("lockfile"));
    let lock_text = match lockfile {
        Some(value) => format!(
            "lockfile {} {} days old",
            value.get("path").and_then(Value::as_str).unwrap_or(""),
            value.get("age_days").and_then(Value::as_u64).unwrap_or(0)
        ),
        None => "no lockfile".to_string(),
    };
    lines.push(format!(
        "Dependencies  {dep_count} declared in {}; {lock_text}",
        if manifests.is_empty() {
            "(no manifest)".to_string()
        } else {
            manifests.join(", ")
        }
    ));
    let issues = report.get("issues");
    let issue_line = match issues {
        Some(value)
            if value
                .get("available")
                .and_then(Value::as_bool)
                .unwrap_or(false) =>
        {
            let count = value.get("count").and_then(Value::as_u64).unwrap_or(0);
            let sample: Vec<String> = value
                .get("open")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .map(|item| {
                            format!(
                                "{} {}",
                                item.get("number")
                                    .and_then(Value::as_u64)
                                    .map(|number| format!("#{number}"))
                                    .unwrap_or_default(),
                                item.get("title").and_then(Value::as_str).unwrap_or("")
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            if sample.is_empty() {
                format!("Issues     {count} open")
            } else {
                format!("Issues     {count} open ({})", sample.join("; "))
            }
        }
        Some(value)
            if value
                .get("skipped")
                .and_then(Value::as_bool)
                .unwrap_or(false) =>
        {
            "Issues     skipped".to_string()
        }
        Some(value) => format!(
            "Issues     unavailable ({})",
            value
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("error")
        ),
        None => "Issues     unavailable".to_string(),
    };
    lines.push(issue_line);
    lines.push(String::new());
    lines.push("Hotspots".to_string());
    let hotspots = report
        .get("hotspots")
        .and_then(|value| value.get("files"))
        .and_then(Value::as_array);
    match hotspots {
        Some(files) if !files.is_empty() => {
            for file in files {
                lines.push(format!(
                    "  {:<40} {:>3} commits  {:>6} lines  score {}",
                    file.get("file").and_then(Value::as_str).unwrap_or(""),
                    file.get("commits").and_then(Value::as_u64).unwrap_or(0),
                    format_count(file.get("lines").and_then(Value::as_u64).unwrap_or(0)),
                    format_count(file.get("score").and_then(Value::as_u64).unwrap_or(0))
                ));
            }
        }
        _ => lines.push("  (no git history available)".to_string()),
    }
    lines.join("\n")
}

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_cards(reports: &[Value]) -> String {
    let mut cards = String::new();
    for report in reports {
        let repo = escape_html(report.get("repo").and_then(Value::as_str).unwrap_or("repo"));
        let path = escape_html(report.get("path").and_then(Value::as_str).unwrap_or(""));
        let test_files = report
            .pointer("/tests/files")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let test_cases = report
            .pointer("/tests/cases")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let coverage = match report.pointer("/coverage/percent").and_then(Value::as_f64) {
            Some(percent) => format!("{percent:.1}%"),
            None => report
                .pointer("/coverage/tool")
                .and_then(Value::as_str)
                .map(|tool| format!("no report ({})", escape_html(tool)))
                .unwrap_or_else(|| "none".to_string()),
        };
        let dep_count = report
            .pointer("/dependencies/count")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let lock_text = match report.pointer("/dependencies/lockfile") {
            Some(value) => format!(
                "{} ({}d)",
                escape_html(value.get("path").and_then(Value::as_str).unwrap_or("")),
                value.get("age_days").and_then(Value::as_u64).unwrap_or(0)
            ),
            None => "none".to_string(),
        };
        let issues = report
            .pointer("/issues/count")
            .and_then(Value::as_u64)
            .map(|count| count.to_string())
            .unwrap_or_else(|| "n/a".to_string());
        let hotspot_rows: String = report
            .pointer("/hotspots/files")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .take(8)
                    .map(|file| {
                        format!(
                            "<li><span>{}</span><b>{} commits</b></li>",
                            escape_html(file.get("file").and_then(Value::as_str).unwrap_or("")),
                            file.get("commits").and_then(Value::as_u64).unwrap_or(0)
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();
        cards.push_str(&format!(
            "<section class=\"card\"><h2>{repo}</h2><p class=\"path\">{path}</p>\
<div class=\"stats\"><div><span>Tests</span><strong>{test_files} files</strong><em>{test_cases} cases</em></div>\
<div><span>Coverage</span><strong>{coverage}</strong></div>\
<div><span>Dependencies</span><strong>{dep_count}</strong><em>{lock_text}</em></div>\
<div><span>Open issues</span><strong>{issues}</strong></div></div>\
<h3>Hotspots</h3><ul class=\"hot\">{hotspot_rows}</ul></section>"
        ));
    }
    cards
}

fn render_page(cards: &str, tail: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
<title>Repository health</title><style>\
:root{{color-scheme:dark light}}\
body{{margin:0;padding:32px;font-family:ui-sans-serif,system-ui,-apple-system,Segoe UI,sans-serif;background:#0f1115;color:#e6e8ec}}\
h1{{margin:0 0 24px;font-size:24px}}\
.grid{{display:grid;gap:20px;grid-template-columns:repeat(auto-fit,minmax(320px,1fr))}}\
.card{{background:#171a21;border:1px solid #262b36;border-radius:12px;padding:20px}}\
.card h2{{margin:0;font-size:19px}}\
.path{{margin:4px 0 16px;color:#8b93a3;font-size:13px;word-break:break-all}}\
.stats{{display:grid;grid-template-columns:1fr 1fr;gap:12px}}\
.stats div{{background:#10131a;border-radius:8px;padding:10px 12px}}\
.stats span{{display:block;color:#8b93a3;font-size:12px;text-transform:uppercase;letter-spacing:.04em}}\
.stats strong{{display:block;font-size:20px;margin-top:2px}}\
.stats em{{font-style:normal;color:#8b93a3;font-size:12px}}\
.hot{{list-style:none;margin:0;padding:0}}\
.hot li{{display:flex;justify-content:space-between;gap:12px;padding:6px 0;border-bottom:1px solid #232833;font-size:13px}}\
.hot li:last-child{{border-bottom:0}}\
.hot span{{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}}\
.hot b{{color:#8b93a3;font-weight:500;white-space:nowrap}}\
</style></head><body><h1>Repository health</h1><div class=\"grid\">{cards}</div>{tail}</body></html>"
    )
}

pub fn render_html(reports: &[Value]) -> String {
    render_page(&render_cards(reports), "")
}

pub fn render_html_with_tail(reports: &[Value], tail: &str) -> String {
    render_page(&render_cards(reports), tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_repo(label: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tipple-health-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn counts_tests_dependencies_and_coverage_artifacts() {
        let dir = temp_repo("static");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("tests")).unwrap();
        std::fs::create_dir_all(dir.join("coverage")).unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            "[package]\nname = \"demo\"\n\n[dependencies]\nserde = \"1\"\ntokio = \"1\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("Cargo.lock"), "").unwrap();
        std::fs::write(
            dir.join("src/lib.rs"),
            "pub fn add(a: i32, b: i32) -> i32 { a + b }\n#[cfg(test)]\nmod tests { #[test] fn adds() {} }\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("tests/integration.rs"),
            "#[test]\nfn works() {}\n#[tokio::test]\nasync fn works_async() {}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("coverage/coverage-summary.json"),
            r#"{"total":{"lines":{"pct":87.5}},"src/lib.rs":{"lines":{"pct":50,"covered":1,"total":2}}}"#,
        )
        .unwrap();
        let tests = test_report(&dir);
        assert_eq!(tests["files"], 2);
        assert_eq!(tests["cases"], 3);
        assert_eq!(tests["languages"]["rust"]["files"], 2);
        let coverage = coverage_report(&dir);
        assert_eq!(coverage["percent"], 87.5);
        assert_eq!(coverage["artifact"], "coverage/coverage-summary.json");
        let deps = dependency_report(&dir, now_millis());
        assert_eq!(deps["count"], 2);
        assert_eq!(deps["lockfile"]["path"], "Cargo.lock");
        assert_eq!(deps["stale"], false);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_lcov_and_formats_health_report() {
        let lcov = "SF:a.rs\nLF:10\nLH:8\nend_of_record\nSF:b.rs\nLF:5\nLH:2\nend_of_record\n";
        let parsed = parse_lcov(lcov).unwrap();
        assert!((parsed["percent"].as_f64().unwrap() - 66.666).abs() < 0.01);
        assert_eq!(parsed["files"].as_array().map(|items| items.len()), Some(2));
        let report = json!({
            "repo": "demo",
            "path": "/tmp/demo",
            "window_days": 90,
            "tests": {"files": 2, "cases": 4, "languages": {"rust": {"files": 2, "cases": 4}}},
            "coverage": {"tool": "cargo llvm-cov", "available": true, "artifact": "coverage/coverage-summary.json", "percent": 87.5, "files": 1},
            "dependencies": {"manifests": ["Cargo.toml"], "count": 2, "lockfile": {"path": "Cargo.lock", "age_days": 5}, "stale": false},
            "issues": {"available": true, "count": 1, "open": [{"number": 7, "title": "Fix crash"}]},
            "hotspots": {"available": true, "days": 90, "files": [{"file": "src/lib.rs", "commits": 3, "lines": 10, "score": 30}]},
        });
        let text = format_health(&report);
        assert!(text.contains("Repo health: demo"));
        assert!(text.contains("Coverage   87.5% from coverage/coverage-summary.json"));
        assert!(text.contains("#7 Fix crash"));
        assert!(text.contains("src/lib.rs"));
        let html = render_html(&[report]);
        assert!(html.contains("<!doctype html>"));
        assert!(html.contains("demo"));
        assert!(html.contains("87.5%"));
    }

    #[test]
    fn escapes_html_in_dependency_paths_and_coverage_tool() {
        let report = json!({
            "repo": "demo",
            "path": "/tmp/demo",
            "coverage": {"tool": "<img src=x onerror=alert(1)>"},
            "dependencies": {"count": 1, "lockfile": {"path": "<script>alert(2)</script>", "age_days": 3}},
        });
        let html = render_html(&[report]);
        assert!(!html.contains("<img src=x"), "{html}");
        assert!(!html.contains("<script>alert(2)"), "{html}");
        assert!(
            html.contains("no report (&lt;img src=x onerror=alert(1)&gt;)"),
            "{html}"
        );
        assert!(
            html.contains("&lt;script&gt;alert(2)&lt;/script&gt; (3d)"),
            "{html}"
        );
    }

    #[test]
    fn formats_dependency_counts_for_each_manifest() {
        assert_eq!(
            cargo_dependency_count("[dependencies]\nserde = \"1\"\n# comment\n\n[dev-dependencies]\ntempfile = \"3\"\n"),
            2
        );
        assert_eq!(requirements_count("# comment\nflask==3\nrequests\n\n"), 2);
        assert_eq!(
            go_mod_dependency_count("require (\n\ta v1.0.0\n\tb v1.2.0\n)\nrequire c v2.0.0\n"),
            3
        );
    }
}
