use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;

const DEFAULT_TIMEOUT_MS: u64 = 300_000;
const MAX_OUTPUT_CHARS: usize = 40_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestKind {
    Cargo,
    Vitest,
    Jest,
    Pytest,
    Go,
    Generic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestCommand {
    pub program: String,
    pub args: Vec<String>,
    pub label: String,
}

impl TestCommand {
    pub fn display(&self) -> String {
        std::iter::once(self.program.clone())
            .chain(self.args.iter().cloned())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TestFailure {
    pub name: String,
    pub file: Option<String>,
    pub line: Option<u32>,
    pub message: String,
}

#[derive(Debug, Clone, Default)]
pub struct ParsedTests {
    pub passed: Option<usize>,
    pub failed: usize,
    pub ignored: Option<usize>,
    pub failures: Vec<TestFailure>,
}

fn package_json_has_dep(cwd: &Path, name: &str) -> bool {
    let content = match std::fs::read_to_string(cwd.join("package.json")) {
        Ok(content) => content,
        Err(_) => return false,
    };
    let value: Value = match serde_json::from_str(&content) {
        Ok(value) => value,
        Err(_) => return false,
    };
    for section in [
        "dependencies",
        "devDependencies",
        "peerDependencies",
        "optionalDependencies",
    ] {
        if let Some(map) = value.get(section).and_then(|entry| entry.as_object()) {
            if map.contains_key(name) {
                return true;
            }
        }
    }
    false
}

fn has_any(cwd: &Path, names: &[&str]) -> bool {
    names.iter().any(|name| cwd.join(name).exists())
}

fn is_python_project(cwd: &Path) -> bool {
    has_any(
        cwd,
        &[
            "pyproject.toml",
            "pytest.ini",
            "setup.py",
            "setup.cfg",
            "tox.ini",
            "requirements.txt",
        ],
    ) || cwd.join("tests").is_dir()
}

pub fn detect_test_command(
    cwd: &Path,
    filter: Option<&str>,
    override_command: Option<&str>,
) -> Option<(TestCommand, TestKind)> {
    if let Some(command) = override_command
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let argv = tipple_config::split_arguments(command);
        if let Some((program, args)) = argv.split_first() {
            return Some((
                TestCommand {
                    program: program.clone(),
                    args: args.to_vec(),
                    label: "custom test".to_string(),
                },
                TestKind::Generic,
            ));
        }
    }
    let filter = filter.map(str::trim).filter(|value| !value.is_empty());
    if cwd.join("Cargo.toml").exists() {
        let mut args = vec!["test".to_string(), "--no-fail-fast".to_string()];
        if let Some(filter) = filter {
            args.push(filter.to_string());
        }
        return Some((
            TestCommand {
                program: "cargo".to_string(),
                args,
                label: "cargo test".to_string(),
            },
            TestKind::Cargo,
        ));
    }
    if cwd.join("go.mod").exists() {
        let mut args = vec!["test".to_string(), "./...".to_string()];
        if let Some(filter) = filter {
            args.push("-run".to_string());
            args.push(filter.to_string());
        }
        return Some((
            TestCommand {
                program: "go".to_string(),
                args,
                label: "go test".to_string(),
            },
            TestKind::Go,
        ));
    }
    if cwd.join("package.json").exists() {
        let vitest_markers = [
            "vitest.config.ts",
            "vitest.config.js",
            "vitest.config.mjs",
            "vitest.config.mts",
        ];
        if package_json_has_dep(cwd, "vitest") || has_any(cwd, &vitest_markers) {
            let mut args = vec![
                "vitest".to_string(),
                "run".to_string(),
                "--reporter=json".to_string(),
            ];
            if let Some(filter) = filter {
                args.push("-t".to_string());
                args.push(filter.to_string());
            }
            return Some((
                TestCommand {
                    program: "npx".to_string(),
                    args,
                    label: "vitest".to_string(),
                },
                TestKind::Vitest,
            ));
        }
        if package_json_has_dep(cwd, "jest")
            || has_any(
                cwd,
                &[
                    "jest.config.js",
                    "jest.config.ts",
                    "jest.config.cjs",
                    "jest.config.json",
                ],
            )
        {
            let mut args = vec!["jest".to_string(), "--json".to_string()];
            if let Some(filter) = filter {
                args.push("-t".to_string());
                args.push(filter.to_string());
            }
            return Some((
                TestCommand {
                    program: "npx".to_string(),
                    args,
                    label: "jest".to_string(),
                },
                TestKind::Jest,
            ));
        }
        let mut args = vec!["test".to_string()];
        if let Some(filter) = filter {
            args.push("--".to_string());
            args.push(filter.to_string());
        }
        return Some((
            TestCommand {
                program: "npm".to_string(),
                args,
                label: "npm test".to_string(),
            },
            TestKind::Generic,
        ));
    }
    if is_python_project(cwd) {
        let mut args = vec!["-q".to_string()];
        if let Some(filter) = filter {
            args.push("-k".to_string());
            args.push(filter.to_string());
        }
        return Some((
            TestCommand {
                program: "pytest".to_string(),
                args,
                label: "pytest".to_string(),
            },
            TestKind::Pytest,
        ));
    }
    None
}

fn libtest_status(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("test ")?;
    let (name, status) = rest.split_once(" ... ")?;
    Some((name.trim(), status.trim()))
}

fn is_location_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'/' | b'-')
}

fn has_extension(candidate: &str) -> bool {
    let Some(dot) = candidate.rfind('.') else {
        return false;
    };
    if dot == 0 {
        return false;
    }
    let rest = &candidate[dot + 1..];
    !rest.is_empty()
        && rest
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn extract_location(text: &str, require_extension: bool) -> (Option<String>, Option<u32>) {
    let bytes = text.as_bytes();
    let mut cursor = 0usize;
    while let Some(offset) = text[cursor..].find(':') {
        let colon = cursor + offset;
        let digits_start = colon + 1;
        let mut digits_end = digits_start;
        while digits_end < bytes.len() && bytes[digits_end].is_ascii_digit() {
            digits_end += 1;
        }
        if digits_end > digits_start {
            let mut start = colon;
            while start > 0 && is_location_byte(bytes[start - 1]) {
                start -= 1;
            }
            if start < colon {
                let candidate = &text[start..colon];
                if !require_extension || has_extension(candidate) {
                    let line = text[digits_start..digits_end].parse::<u32>().ok();
                    return (Some(candidate.to_string()), line);
                }
            }
        }
        cursor = colon + 1;
    }
    (None, None)
}

fn clip(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let clipped: String = text.chars().take(max_chars).collect();
    format!("{clipped}...")
}

fn build_failure(name: String, lines: &[String]) -> TestFailure {
    let joined = lines.join("\n");
    let (file, line) = extract_location(&joined, true);
    let (file, line) = match file {
        Some(file) => (Some(file), line),
        None => extract_location(&joined, false),
    };
    TestFailure {
        name,
        file,
        line,
        message: clip(joined.trim(), 600),
    }
}

fn cargo_summary_regex() -> Option<&'static Regex> {
    use std::sync::OnceLock;
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"test result: [A-Za-z]+\. (\d+) passed; (\d+) failed; (\d+) ignored;").ok()
    })
    .as_ref()
}

fn pytest_failure_regex() -> Option<&'static Regex> {
    use std::sync::OnceLock;
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(FAILED|ERROR)\s+(\S+)(?:\s+-\s+(.*))?$").ok())
        .as_ref()
}

fn pytest_count_regex() -> Option<&'static Regex> {
    use std::sync::OnceLock;
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\d+)\s+(passed|failed|skipped|errors?|xfailed|xpassed)").ok())
        .as_ref()
}

fn go_location_regex() -> Option<&'static Regex> {
    use std::sync::OnceLock;
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*([A-Za-z0-9_./\-]+\.go):(\d+):\s*(.*)$").ok())
        .as_ref()
}

pub fn parse_cargo_tests(output: &str) -> ParsedTests {
    let Some(summary) = cargo_summary_regex() else {
        return ParsedTests::default();
    };
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut ignored = 0usize;
    let mut saw_summary = false;
    let mut failures: Vec<TestFailure> = Vec::new();
    let mut failed_names: Vec<String> = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;
    let finish = |current: &mut Option<(String, Vec<String>)>, failures: &mut Vec<TestFailure>| {
        if let Some((name, lines)) = current.take() {
            failures.push(build_failure(name, &lines));
        }
    };
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(captures) = summary.captures(trimmed) {
            saw_summary = true;
            passed += captures
                .get(1)
                .and_then(|value| value.as_str().parse::<usize>().ok())
                .unwrap_or(0);
            failed += captures
                .get(2)
                .and_then(|value| value.as_str().parse::<usize>().ok())
                .unwrap_or(0);
            ignored += captures
                .get(3)
                .and_then(|value| value.as_str().parse::<usize>().ok())
                .unwrap_or(0);
            continue;
        }
        if let Some(name) = trimmed
            .strip_prefix("---- ")
            .and_then(|value| value.strip_suffix(" stdout ----"))
        {
            finish(&mut current, &mut failures);
            current = Some((name.trim().to_string(), Vec::new()));
            continue;
        }
        if trimmed == "failures:" {
            finish(&mut current, &mut failures);
            continue;
        }
        if current.is_none() {
            if let Some((name, status)) = libtest_status(trimmed) {
                if status.starts_with("FAILED") {
                    failed_names.push(name.to_string());
                }
            }
        }
        if let Some((_, lines)) = current.as_mut() {
            if !trimmed.is_empty() {
                lines.push(trimmed.to_string());
            }
        }
    }
    finish(&mut current, &mut failures);
    if !saw_summary {
        return ParsedTests::default();
    }
    for name in failed_names {
        if failures.iter().all(|item| item.name != name) {
            failures.push(TestFailure {
                name,
                file: None,
                line: None,
                message: "test failed".to_string(),
            });
        }
    }
    for failure in failures.iter_mut() {
        if failure.message.is_empty() {
            failure.message = "test failed".to_string();
        }
    }
    ParsedTests {
        passed: Some(passed),
        failed,
        ignored: Some(ignored),
        failures,
    }
}

pub fn parse_js_json(output: &str) -> ParsedTests {
    let start = match output.find('{') {
        Some(index) => index,
        None => return ParsedTests::default(),
    };
    let end = match output.rfind('}') {
        Some(index) if index > start => index,
        _ => return ParsedTests::default(),
    };
    let value: Value = match serde_json::from_str(&output[start..=end]) {
        Ok(value) => value,
        Err(_) => return ParsedTests::default(),
    };
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut ignored = 0usize;
    let mut failures = Vec::new();
    if let Some(suites) = value.get("testResults").and_then(Value::as_array) {
        for suite in suites {
            let file = suite
                .get("name")
                .and_then(Value::as_str)
                .map(|value| value.to_string());
            let empty: Vec<Value> = Vec::new();
            let tests = suite
                .get("assertionResults")
                .and_then(Value::as_array)
                .unwrap_or(&empty);
            let mut suite_failed = false;
            for test in tests {
                let name = test
                    .get("fullName")
                    .and_then(Value::as_str)
                    .or_else(|| test.get("title").and_then(Value::as_str))
                    .unwrap_or("unnamed test")
                    .to_string();
                match test.get("status").and_then(Value::as_str).unwrap_or("") {
                    "passed" => passed += 1,
                    "failed" => {
                        failed += 1;
                        suite_failed = true;
                        let messages = test
                            .get("failureMessages")
                            .and_then(Value::as_array)
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            })
                            .unwrap_or_default();
                        let (line_file, line) = extract_location(&messages, true);
                        failures.push(TestFailure {
                            name,
                            file: line_file.or_else(|| file.clone()),
                            line,
                            message: clip(messages.trim(), 600),
                        });
                    }
                    "pending" | "skipped" | "todo" | "disabled" => ignored += 1,
                    _ => {}
                }
            }
            if !suite_failed && suite.get("status").and_then(Value::as_str) == Some("failed") {
                failed += 1;
                let messages = suite
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let (line_file, line) = extract_location(messages, true);
                failures.push(TestFailure {
                    name: file
                        .clone()
                        .unwrap_or_else(|| "unnamed test suite".to_string()),
                    file: line_file.or_else(|| file.clone()),
                    line,
                    message: if messages.trim().is_empty() {
                        "test suite failed to run".to_string()
                    } else {
                        clip(messages.trim(), 600)
                    },
                });
            }
        }
    }
    if failed == 0 && passed == 0 {
        if let Some(count) = value.get("numPassedTests").and_then(Value::as_u64) {
            passed = count as usize;
        }
        if let Some(count) = value.get("numFailedTests").and_then(Value::as_u64) {
            failed = count as usize;
        }
        if let Some(count) = value.get("numPendingTests").and_then(Value::as_u64) {
            ignored = count as usize;
        }
    }
    if failed == 0 && passed == 0 && failures.is_empty() && value.get("testResults").is_none() {
        return ParsedTests::default();
    }
    ParsedTests {
        passed: Some(passed),
        failed,
        ignored: Some(ignored),
        failures,
    }
}

pub fn parse_pytest(output: &str) -> ParsedTests {
    if let Some(parsed) = parse_unittest(output) {
        return parsed;
    }
    let (Some(failure_re), Some(count_re)) = (pytest_failure_regex(), pytest_count_regex()) else {
        return ParsedTests::default();
    };
    let mut failures: Vec<TestFailure> = Vec::new();
    let mut passed: Option<usize> = None;
    let mut failed = 0usize;
    let mut ignored = 0usize;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("ERROR collecting ") {
            let path = rest.trim();
            if !path.is_empty() && failures.iter().all(|item| item.name != path) {
                failures.push(TestFailure {
                    name: path.to_string(),
                    file: Some(path.to_string()),
                    line: None,
                    message: "collection error".to_string(),
                });
            }
            continue;
        }
        if let Some(captures) = failure_re.captures(trimmed) {
            let node = captures.get(2).map(|value| value.as_str()).unwrap_or("");
            if node == "collecting" {
                continue;
            }
            let (file, rest) = match node.split_once("::") {
                Some((file, rest)) => (Some(file.to_string()), rest.to_string()),
                None if node.contains('/') || node.ends_with(".py") => {
                    (Some(node.to_string()), node.to_string())
                }
                None => (None, node.to_string()),
            };
            let name = if rest.is_empty() {
                node.to_string()
            } else {
                rest
            };
            if failures.iter().all(|item| item.name != name) {
                failures.push(TestFailure {
                    name,
                    file,
                    line: None,
                    message: captures
                        .get(3)
                        .map(|value| clip(value.as_str().trim(), 600))
                        .unwrap_or_else(|| "test failed".to_string()),
                });
            }
            continue;
        }
        if looks_like_summary_line(trimmed) && contains_summary(trimmed) {
            let mut counts_here = false;
            for captures in count_re.captures_iter(trimmed) {
                let count = captures
                    .get(1)
                    .and_then(|value| value.as_str().parse::<usize>().ok())
                    .unwrap_or(0);
                match captures.get(2).map(|value| value.as_str()).unwrap_or("") {
                    "passed" | "xpassed" => {
                        passed = Some(passed.unwrap_or(0) + count);
                        counts_here = true;
                    }
                    "failed" | "error" | "errors" => {
                        failed += count;
                        counts_here = true;
                    }
                    "skipped" | "xfailed" => {
                        ignored = ignored + count;
                        counts_here = true;
                    }
                    _ => {}
                }
            }
            if counts_here && passed.is_none() {
                passed = Some(0);
            }
        }
    }
    if passed.is_none() && failures.is_empty() && failed == 0 {
        return match pytest_collection_failure(output) {
            Some(failure) => ParsedTests {
                passed: Some(0),
                failed: 1,
                ignored: Some(0),
                failures: vec![failure],
            },
            None => ParsedTests::default(),
        };
    }
    ParsedTests {
        passed: Some(passed.unwrap_or(0)),
        failed: failed.max(failures.len()),
        ignored: Some(ignored),
        failures,
    }
}

fn parse_node_tap(output: &str) -> Option<ParsedTests> {
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut skipped = 0usize;
    let mut failures: Vec<TestFailure> = Vec::new();
    let mut active: Option<usize> = None;
    let mut error_block: Option<usize> = None;
    let mut saw_tap = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("TAP version") {
            saw_tap = true;
            continue;
        }
        if trimmed.starts_with("ok ") || trimmed.starts_with("not ok ") {
            let failed_case = trimmed.starts_with("not ok ");
            let rest = if failed_case {
                &trimmed[7..]
            } else {
                &trimmed[3..]
            };
            let rest = rest.trim();
            let without_number = match rest.find(' ') {
                Some(index) => rest[index..].trim_start(),
                None => rest,
            };
            let name = without_number
                .strip_prefix("- ")
                .unwrap_or(without_number)
                .trim()
                .to_string();
            let directive = name.to_ascii_lowercase();
            if directive.contains("# skip") || directive.contains("# todo") {
                skipped += 1;
                active = None;
                continue;
            }
            if failed_case {
                failed += 1;
                failures.push(TestFailure {
                    name,
                    file: None,
                    line: None,
                    message: String::new(),
                });
                active = Some(failures.len() - 1);
            } else {
                passed += 1;
                active = None;
            }
            continue;
        }
        if trimmed.starts_with("# ") {
            if let Some(rest) = trimmed.strip_prefix("# pass ") {
                if let Ok(count) = rest.trim().parse::<usize>() {
                    passed = passed.max(count);
                }
            } else if let Some(rest) = trimmed.strip_prefix("# skip ") {
                if let Ok(count) = rest.trim().parse::<usize>() {
                    skipped = skipped.max(count);
                }
            }
            continue;
        }
        if let Some(index) = active {
            if let Some(rest) = trimmed.strip_prefix("location:") {
                let value = rest.trim().trim_matches('\'');
                let mut path = value;
                let mut line_number = None;
                for _ in 0..2 {
                    let Some((head, tail)) = path.rsplit_once(':') else {
                        break;
                    };
                    if tail.is_empty() || !tail.chars().all(|ch| ch.is_ascii_digit()) {
                        break;
                    }
                    line_number = tail.parse::<u32>().ok();
                    path = head;
                }
                if let Some(failure) = failures.get_mut(index) {
                    failure.file = Some(path.to_string());
                    failure.line = line_number;
                }
            } else if let Some(rest) = trimmed.strip_prefix("error:") {
                let detail = rest.trim();
                if detail == "|-" || detail.is_empty() {
                    error_block = Some(index);
                } else if let Some(failure) = failures.get_mut(index) {
                    failure.message = clip(detail, 600);
                }
            } else if let Some(index) = error_block {
                if !trimmed.is_empty() && trimmed != "..." {
                    if let Some(failure) = failures.get_mut(index) {
                        failure.message = clip(trimmed, 600);
                    }
                    error_block = None;
                }
            } else if trimmed == "..." {
                active = None;
            }
        }
    }
    if !saw_tap || (passed == 0 && failed == 0 && skipped == 0) {
        return None;
    }
    for failure in failures.iter_mut() {
        if failure.message.is_empty() {
            failure.message = "node test failed".to_string();
        }
    }
    Some(ParsedTests {
        passed: Some(passed),
        failed,
        ignored: Some(skipped),
        failures,
    })
}

fn parse_unittest(output: &str) -> Option<ParsedTests> {
    let mut ran: Option<usize> = None;
    let mut failures = 0usize;
    let mut errors = 0usize;
    let mut skipped = 0usize;
    let mut expected_failures = 0usize;
    let mut saw_result = false;
    let mut cases: Vec<TestFailure> = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Ran ") {
            if ran.is_none() {
                ran = rest
                    .split_whitespace()
                    .next()
                    .and_then(|value| value.parse::<usize>().ok());
            }
            continue;
        }
        if trimmed == "OK" || trimmed.starts_with("OK (") {
            saw_result = true;
            if let Some(inner) = trimmed
                .strip_prefix("OK (")
                .and_then(|v| v.strip_suffix(')'))
            {
                for part in inner.split(',') {
                    if let Some((label, value)) = part.trim().split_once('=') {
                        let count = value.trim().parse::<usize>().unwrap_or(0);
                        if label.trim() == "skipped" {
                            skipped += count;
                        } else if label.trim() == "expected failures" {
                            expected_failures += count;
                        }
                    }
                }
            }
            continue;
        }
        if trimmed == "FAILED" || trimmed.starts_with("FAILED (") {
            saw_result = true;
            if let Some(inner) = trimmed
                .strip_prefix("FAILED (")
                .and_then(|v| v.strip_suffix(')'))
            {
                for part in inner.split(',') {
                    if let Some((label, value)) = part.trim().split_once('=') {
                        let count = value.trim().parse::<usize>().unwrap_or(0);
                        match label.trim() {
                            "failures" => failures += count,
                            "errors" => errors += count,
                            "skipped" => skipped += count,
                            "expected failures" => expected_failures += count,
                            "unexpected successes" => failures += count,
                            _ => {}
                        }
                    }
                }
            }
            continue;
        }
        if let Some(rest) = trimmed
            .strip_prefix("FAIL: ")
            .or_else(|| trimmed.strip_prefix("ERROR: "))
        {
            cases.push(TestFailure {
                name: rest.trim().to_string(),
                file: None,
                line: None,
                message: String::new(),
            });
        }
        if let Some(current) = cases.last_mut() {
            if current.file.is_none() {
                if let Some(trace) = trimmed.strip_prefix("File \"") {
                    if let Some((path, remainder)) = trace.split_once('"') {
                        current.file = Some(path.to_string());
                        current.line = remainder.split_once("line ").and_then(|(_, digits)| {
                            digits
                                .split(|ch: char| !ch.is_ascii_digit())
                                .next()
                                .and_then(|value| value.parse::<u32>().ok())
                        });
                    }
                }
            }
        }
    }
    if !saw_result || ran.is_none() {
        return None;
    }
    let failed = failures + errors;
    let total = ran.unwrap_or(failed + skipped + expected_failures);
    let passed = total.saturating_sub(failed + skipped + expected_failures);
    for case in cases.iter_mut() {
        if case.message.is_empty() {
            case.message = "unittest failure".to_string();
        }
    }
    Some(ParsedTests {
        passed: Some(passed),
        failed,
        ignored: Some(skipped),
        failures: cases,
    })
}

fn pytest_collection_failure(output: &str) -> Option<TestFailure> {
    let mut lines = output.lines().map(str::trim).peekable();
    while let Some(line) = lines.next() {
        let header = line.starts_with("ImportError while loading conftest")
            || line.starts_with("ImportError while importing test module")
            || line.starts_with("ERROR collecting ")
            || line.starts_with("ERROR: ");
        if !header {
            continue;
        }
        let mut message = line.to_string();
        for following in lines.by_ref() {
            if following.starts_with("E ") || following.starts_with("E   ") {
                let detail = following.trim_start_matches('E').trim();
                if !detail.is_empty() {
                    message.push_str(": ");
                    message.push_str(detail);
                }
                break;
            }
            if following.starts_with("ImportError") {
                break;
            }
        }
        return Some(TestFailure {
            name: "collection error".to_string(),
            file: None,
            line: None,
            message: clip(&message, 600),
        });
    }
    None
}

fn looks_like_summary_line(line: &str) -> bool {
    line.starts_with('=') || line.starts_with(|ch: char| ch.is_ascii_digit())
}

fn contains_summary(line: &str) -> bool {
    (line.contains("passed")
        || line.contains("failed")
        || line.contains("skipped")
        || line.contains("error"))
        && (line.starts_with('=') || line.contains(" in "))
}

pub fn parse_go_tests(output: &str) -> ParsedTests {
    let Some(location_re) = go_location_regex() else {
        return ParsedTests::default();
    };
    let mut passed = 0usize;
    let mut failures: Vec<TestFailure> = Vec::new();
    let mut current: Option<usize> = None;
    let mut saw_any = false;
    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("--- FAIL: ") {
            saw_any = true;
            let name = rest.split_whitespace().next().unwrap_or("test").to_string();
            failures.push(TestFailure {
                name,
                file: None,
                line: None,
                message: String::new(),
            });
            current = Some(failures.len() - 1);
            continue;
        }
        if trimmed.starts_with("--- PASS: ") || trimmed.starts_with("--- SKIP: ") {
            saw_any = true;
            if trimmed.starts_with("--- PASS: ") {
                passed += 1;
            }
            current = None;
            continue;
        }
        if trimmed.starts_with("FAIL") || trimmed.starts_with("ok ") || trimmed.starts_with("?") {
            saw_any = true;
            current = None;
            continue;
        }
        if let Some(index) = current {
            if let Some(captures) = location_re.captures(line) {
                if let Some(failure) = failures.get_mut(index) {
                    if failure.file.is_none() {
                        failure.file = captures.get(1).map(|value| value.as_str().to_string());
                        failure.line = captures
                            .get(2)
                            .and_then(|value| value.as_str().parse::<u32>().ok());
                    }
                    let message = captures.get(3).map(|value| value.as_str()).unwrap_or("");
                    if !message.trim().is_empty() {
                        if !failure.message.is_empty() {
                            failure.message.push('\n');
                        }
                        failure.message.push_str(message.trim());
                    }
                }
            }
        }
    }
    if !saw_any {
        return ParsedTests::default();
    }
    if failures.is_empty() {
        if let Some(failure) = go_package_failure(output) {
            failures.push(failure);
        }
    }
    for failure in failures.iter_mut() {
        if failure.message.is_empty() {
            failure.message = "test failed".to_string();
        }
    }
    ParsedTests {
        passed: if passed > 0 { Some(passed) } else { None },
        failed: failures.len(),
        ignored: None,
        failures,
    }
}

fn go_package_failure(output: &str) -> Option<TestFailure> {
    let mut panic_line: Option<String> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("FAIL") && trimmed.contains('[') && trimmed.contains(']') {
            let package = trimmed
                .split_whitespace()
                .nth(1)
                .unwrap_or("go package")
                .to_string();
            return Some(TestFailure {
                name: package,
                file: None,
                line: None,
                message: clip(trimmed, 600),
            });
        }
        if panic_line.is_none() && trimmed.starts_with("panic:") {
            panic_line = Some(trimmed.to_string());
        }
    }
    panic_line.map(|message| TestFailure {
        name: "panic".to_string(),
        file: None,
        line: None,
        message: clip(&message, 600),
    })
}

fn escape_regex(text: &str) -> String {
    let mut escaped = String::new();
    for ch in text.chars() {
        if matches!(
            ch,
            '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
        ) {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped
}

fn quoted_argument(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\"))
}

pub fn failing_test_command(
    cwd: &Path,
    filter: Option<&str>,
    failures: &[String],
) -> Option<String> {
    let names: Vec<String> = failures
        .iter()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    if names.is_empty() {
        return None;
    }
    let (_, kind) = detect_test_command(cwd, filter, None)?;
    let escaped: Vec<String> = names
        .iter()
        .map(|name| escape_regex(name))
        .collect::<Vec<_>>();
    let pattern = escaped.join("|");
    match kind {
        TestKind::Cargo => {
            let mut parts = vec![
                "cargo".to_string(),
                "test".to_string(),
                "--no-fail-fast".to_string(),
                "--".to_string(),
            ];
            parts.extend(names.iter().map(|name| quoted_argument(name)));
            Some(parts.join(" "))
        }
        TestKind::Go => Some(format!(
            "go test ./... -run {}",
            quoted_argument(&format!("^({pattern})$"))
        )),
        TestKind::Pytest => Some(format!(
            "pytest -q -k {}",
            quoted_argument(&escaped.join(" or "))
        )),
        TestKind::Vitest => Some(format!(
            "npx vitest run --reporter=json -t {}",
            quoted_argument(&pattern)
        )),
        TestKind::Jest => Some(format!("npx jest --json -t {}", quoted_argument(&pattern))),
        TestKind::Generic => None,
    }
}

fn parse_any(output: &str) -> ParsedTests {
    let cargo = parse_cargo_tests(output);
    if cargo.failed > 0 || cargo.passed.unwrap_or(0) > 0 {
        return cargo;
    }
    let js = parse_js_json(output);
    if js.failed > 0 || js.passed.unwrap_or(0) > 0 {
        return js;
    }
    let go = parse_go_tests(output);
    if go.failed > 0 || go.passed.unwrap_or(0) > 0 {
        return go;
    }
    if let Some(tap) = parse_node_tap(output) {
        return tap;
    }
    parse_pytest(output)
}

pub async fn run_command(
    command: &TestCommand,
    cwd: &Path,
    timeout_ms: u64,
) -> Result<(bool, String), String> {
    let mut process = tokio::process::Command::new(&command.program);
    crate::runtimes::apply_toolchain_env(&mut process, cwd);
    process
        .args(&command.args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tipple_sandbox::isolate_process_group(&mut process);
    let child = process
        .spawn()
        .map_err(|err| format!("{} is not available: {err}", command.program))?;
    let pid = child.id();
    let timeout = if timeout_ms == 0 {
        DEFAULT_TIMEOUT_MS
    } else {
        timeout_ms
    };
    let output = match tokio::time::timeout(
        Duration::from_millis(timeout),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(format!("{} failed: {err}", command.program)),
        Err(_) => {
            if let Some(pid) = pid {
                tipple_sandbox::kill_process_group(pid);
            }
            return Err(format!("{} timed out after {timeout} ms", command.label));
        }
    };
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    Ok((output.status.success(), text))
}

pub async fn run_tests(
    cwd: &Path,
    filter: Option<&str>,
    override_command: Option<&str>,
    timeout_ms: u64,
) -> Result<Value, String> {
    let (command, kind) = detect_test_command(cwd, filter, override_command).ok_or_else(|| {
        "no test runner detected (looked for Cargo.toml, go.mod, package.json, and Python test files)".to_string()
    })?;
    let (ok, output) = run_command(&command, cwd, timeout_ms).await?;
    let parsed = match kind {
        TestKind::Cargo => {
            let parsed = parse_cargo_tests(&output);
            if parsed.failed == 0 && parsed.passed.unwrap_or(0) == 0 {
                parse_any(&output)
            } else {
                parsed
            }
        }
        TestKind::Vitest | TestKind::Jest => {
            let parsed = parse_js_json(&output);
            if parsed.failed == 0 && parsed.passed.unwrap_or(0) == 0 {
                parse_any(&output)
            } else {
                parsed
            }
        }
        TestKind::Pytest => parse_pytest(&output),
        TestKind::Go => parse_go_tests(&output),
        TestKind::Generic => parse_any(&output),
    };
    let tail: String = output
        .chars()
        .rev()
        .take(MAX_OUTPUT_CHARS)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    Ok(serde_json::json!({
        "runner": command.label,
        "command": command.display(),
        "ok": ok && parsed.failed == 0,
        "passed": parsed.passed,
        "failed": parsed.failed,
        "ignored": parsed.ignored,
        "failures": parsed.failures.iter().take(50).collect::<Vec<_>>(),
        "output_tail": tail,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-test-runner-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detects_cargo_go_node_and_python_runners() {
        let root = temp_dir("detect");
        std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let (command, kind) = detect_test_command(&root, Some("package"), None).unwrap();
        assert_eq!(kind, TestKind::Cargo);
        assert_eq!(command.display(), "cargo test --no-fail-fast package");

        let go = temp_dir("detect-go");
        std::fs::write(go.join("go.mod"), "module example.com/demo\n").unwrap();
        let (command, kind) = detect_test_command(&go, Some("TestFoo"), None).unwrap();
        assert_eq!(kind, TestKind::Go);
        assert_eq!(command.display(), "go test ./... -run TestFoo");

        let node = temp_dir("detect-node");
        std::fs::write(
            node.join("package.json"),
            "{\"devDependencies\":{\"vitest\":\"^2\"}}",
        )
        .unwrap();
        let (command, kind) = detect_test_command(&node, None, None).unwrap();
        assert_eq!(kind, TestKind::Vitest);
        assert_eq!(command.display(), "npx vitest run --reporter=json");

        let py = temp_dir("detect-py");
        std::fs::write(py.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        let (command, kind) = detect_test_command(&py, Some("fast"), None).unwrap();
        assert_eq!(kind, TestKind::Pytest);
        assert_eq!(command.display(), "pytest -q -k fast");

        let override_dir = temp_dir("detect-override");
        let (command, kind) = detect_test_command(&override_dir, None, Some("make check")).unwrap();
        assert_eq!(kind, TestKind::Generic);
        assert_eq!(command.display(), "make check");

        let empty = temp_dir("detect-empty");
        assert!(detect_test_command(&empty, None, None).is_none());
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&go);
        let _ = std::fs::remove_dir_all(&node);
        let _ = std::fs::remove_dir_all(&py);
        let _ = std::fs::remove_dir_all(&override_dir);
        let _ = std::fs::remove_dir_all(&empty);
    }

    #[test]
    fn extracts_failure_locations_without_regex() {
        assert_eq!(
            extract_location("thread panicked at src/lib.rs:42:9", true),
            (Some("src/lib.rs".to_string()), Some(42))
        );
        assert_eq!(
            extract_location("at crates/a-b/src/x.rs:7", false),
            (Some("crates/a-b/src/x.rs".to_string()), Some(7))
        );
        assert_eq!(extract_location("at scripts/run:12", true), (None, None));
        assert_eq!(
            extract_location("at scripts/run:12", false),
            (Some("scripts/run".to_string()), Some(12))
        );
        assert_eq!(
            extract_location("thread 'x' panicked : no digits", true),
            (None, None)
        );
        assert_eq!(
            extract_location("src/lib.rs:99999999999999999999", true),
            (Some("src/lib.rs".to_string()), None)
        );
        assert_eq!(
            extract_location("ratio 1:2 then src/a.rs:5", true),
            (Some("src/a.rs".to_string()), Some(5))
        );
    }

    #[test]
    fn parses_go_package_level_failures_without_failing_tests() {
        let panicked = "=== RUN   TestBoom\npanic: runtime error: index out of range [3] with length 3 [recovered]\n\nFAIL\texample.com/demo\t0.01s\n";
        let parsed = parse_go_tests(panicked);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].name, "panic");
        assert!(parsed.failures[0]
            .message
            .contains("runtime error: index out of range"));

        let build = "FAIL\texample.com/demo [build failed]\nFAIL\n";
        let parsed = parse_go_tests(build);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.failures[0].name, "example.com/demo");
        assert!(parsed.failures[0].message.contains("[build failed]"));

        let green =
            "=== RUN   TestOk\n--- PASS: TestOk (0.00s)\nPASS\nok  \texample.com/demo\t0.01s\n";
        let parsed = parse_go_tests(green);
        assert_eq!(parsed.failed, 0);
        assert!(parsed.failures.is_empty());
        assert_eq!(parsed.passed, Some(1));
    }

    #[test]
    fn parses_cargo_test_output_with_failures() {
        let output = "\nrunning 3 tests\ntest a::ok_one ... ok\ntest a::bad_one ... FAILED\ntest a::skipped ... ignored\n\nfailures:\n\n---- a::bad_one stdout ----\nthread 'a::bad_one' panicked at part/tools/src/packages.rs:42:9:\nassertion `left == right` failed\n  left: 1\n right: 2\n\nfailures:\n    a::bad_one\n\ntest result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";
        let parsed = parse_cargo_tests(output);
        assert_eq!(parsed.passed, Some(1));
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.ignored, Some(1));
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].name, "a::bad_one");
        assert_eq!(
            parsed.failures[0].file.as_deref(),
            Some("part/tools/src/packages.rs")
        );
        assert_eq!(parsed.failures[0].line, Some(42));
        assert!(parsed.failures[0].message.contains("assertion"));
    }

    #[test]
    fn parses_vitest_json_output() {
        let output = "some noise\n{\"numTotalTests\":2,\"numPassedTests\":1,\"numFailedTests\":1,\"testResults\":[{\"name\":\"/work/web/src/app.test.ts\",\"assertionResults\":[{\"fullName\":\"app adds\",\"status\":\"passed\"},{\"fullName\":\"app fails\",\"status\":\"failed\",\"failureMessages\":[\"AssertionError: expected 1 to be 2\\n    at /work/web/src/app.test.ts:12:5\"]}]}]}\n";
        let parsed = parse_js_json(output);
        assert_eq!(parsed.passed, Some(1));
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.failures[0].name, "app fails");
        assert_eq!(parsed.failures[0].line, Some(12));
        assert!(parsed.failures[0]
            .file
            .as_deref()
            .unwrap_or("")
            .ends_with("app.test.ts"));
    }

    #[test]
    fn parses_jest_suite_level_failures() {
        let output = "{\"numTotalTests\":3,\"numPassedTests\":1,\"numFailedTests\":2,\"testResults\":[{\"name\":\"/work/web/src/ok.test.ts\",\"status\":\"passed\",\"assertionResults\":[{\"fullName\":\"ok passes\",\"status\":\"passed\"}]},{\"name\":\"/work/web/src/broken.test.ts\",\"status\":\"failed\",\"message\":\"Test suite failed to run\\n\\n  SyntaxError: Unexpected token (3:9) at /work/web/src/broken.test.ts:14:5\",\"assertionResults\":[]},{\"name\":\"/work/web/src/setup.test.ts\",\"status\":\"failed\",\"message\":\"\"}],\"numPendingTests\":0}";
        let parsed = parse_js_json(output);
        assert_eq!(parsed.passed, Some(1));
        assert_eq!(parsed.failed, 2);
        assert_eq!(parsed.failures.len(), 2);
        assert_eq!(parsed.failures[0].name, "/work/web/src/broken.test.ts");
        assert_eq!(
            parsed.failures[0].file.as_deref(),
            Some("/work/web/src/broken.test.ts")
        );
        assert_eq!(parsed.failures[0].line, Some(14));
        assert!(parsed.failures[0].message.contains("SyntaxError"));
        assert_eq!(parsed.failures[1].message, "test suite failed to run");
    }

    #[test]
    fn parses_pytest_output() {
        let output = "....F\n=================================== FAILURES ===================================\nFAILED tests/test_math.py::test_add - AssertionError: assert 1 == 2\n========================= 1 failed, 4 passed, 1 skipped in 0.12s =========================\n";
        let parsed = parse_pytest(output);
        assert_eq!(parsed.passed, Some(4));
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.ignored, Some(1));
        assert_eq!(parsed.failures[0].name, "test_add");
        assert_eq!(
            parsed.failures[0].file.as_deref(),
            Some("tests/test_math.py")
        );
        assert!(parsed.failures[0].message.contains("assert 1 == 2"));
    }

    #[test]
    fn builds_runner_specific_failure_filters() {
        let cargo = temp_dir("failing-cargo");
        std::fs::write(cargo.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        let command = failing_test_command(&cargo, None, &["test_add".to_string()]).unwrap();
        assert_eq!(command, "cargo test --no-fail-fast -- \"test_add\"");

        let go = temp_dir("failing-go");
        std::fs::write(go.join("go.mod"), "module example.com/demo\n").unwrap();
        let command = failing_test_command(&go, None, &["TestAdd".to_string()]).unwrap();
        assert_eq!(command, "go test ./... -run \"^(TestAdd)$\"");

        let py = temp_dir("failing-py");
        std::fs::write(py.join("pyproject.toml"), "[project]\nname = \"demo\"\n").unwrap();
        let names = vec!["test_add".to_string(), "TestMath::test_sub".to_string()];
        let command = failing_test_command(&py, None, &names).unwrap();
        assert_eq!(command, "pytest -q -k \"test_add or TestMath::test_sub\"");

        let js = temp_dir("failing-js");
        std::fs::write(
            js.join("package.json"),
            "{\"devDependencies\":{\"jest\":\"29.0.0\"}}",
        )
        .unwrap();
        let command = failing_test_command(&js, None, &["adds numbers".to_string()]).unwrap();
        assert_eq!(command, "npx jest --json -t \"adds numbers\"");

        assert!(failing_test_command(&cargo, None, &[]).is_none());

        let empty = temp_dir("failing-none");
        assert!(failing_test_command(&empty, None, &["test_x".to_string()]).is_none());
        for dir in [cargo, go, py, js, empty] {
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn sums_pytest_failed_and_error_summary_counts() {
        let output =
            "========================= 1 failed, 1 error in 0.30s =========================\n";
        let parsed = parse_pytest(output);
        assert_eq!(parsed.failed, 2);
        assert_eq!(parsed.passed, Some(0));
    }

    #[test]
    fn parses_quiet_pytest_summary_without_equals_rules() {
        let output = "....F                                         [100%]\n=================================== FAILURES ===================================\nFAILED tests/test_math.py::test_add - AssertionError: assert 1 == 2\n1 failed, 4 passed, 1 skipped in 0.12s\n";
        let parsed = parse_pytest(output);
        assert_eq!(parsed.passed, Some(4));
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.ignored, Some(1));
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].name, "test_add");

        let green = parse_pytest(
            ".....                                        [100%]\n5 passed in 0.31s\n",
        );
        assert_eq!(green.passed, Some(5));
        assert_eq!(green.failed, 0);
        assert!(green.failures.is_empty());
    }

    #[test]
    fn parses_pytest_collection_errors_without_a_summary() {
        let conftest = "ImportError while loading conftest '/work/tests/conftest.py'.\ntests/conftest.py:2: in <module>\n    import nope\nE   ModuleNotFoundError: No module named 'nope'\n";
        let parsed = parse_pytest(conftest);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.passed, Some(0));
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].name, "collection error");
        assert!(parsed.failures[0].message.contains("conftest.py"));
        assert!(parsed.failures[0]
            .message
            .contains("ModuleNotFoundError: No module named 'nope'"));

        let import_error = "ImportError while importing test module '/work/tests/test_app.py'.\nERROR: found no collectors\nE   ImportError: cannot import name 'app'\n";
        let parsed = parse_pytest(import_error);
        assert_eq!(parsed.failed, 1);
        assert!(parsed.failures[0].message.contains("cannot import name"));

        let green = "5 passed in 0.31s\n";
        let parsed = parse_pytest(green);
        assert_eq!(parsed.failed, 0);
        assert_eq!(parsed.passed, Some(5));
        assert!(parsed.failures.is_empty());
    }

    #[test]
    fn counts_skipped_and_xfail_pytest_summaries() {
        let skipped = parse_pytest(
            "sss                                          [100%]\n3 skipped in 0.05s\n",
        );
        assert_eq!(skipped.passed, Some(0));
        assert_eq!(skipped.failed, 0);
        assert_eq!(skipped.ignored, Some(3));
        assert!(skipped.failures.is_empty());

        let mixed = parse_pytest("1 failed, 2 xfailed, 3 passed, 1 xpassed, 4 skipped in 0.44s\n");
        assert_eq!(mixed.failed, 1);
        assert_eq!(mixed.passed, Some(4));
        assert_eq!(mixed.ignored, Some(6));

        let xfailed_only = parse_pytest(
            "xx                                           [100%]\n2 xfailed in 0.12s\n",
        );
        assert_eq!(xfailed_only.failed, 0);
        assert_eq!(xfailed_only.passed, Some(0));
        assert_eq!(xfailed_only.ignored, Some(2));
    }

    #[test]
    fn parses_unittest_failures_and_summaries() {
        let failing = "F..\n======================================================================\nFAIL: test_add (tests.test_math.TestMath)\n----------------------------------------------------------------------\nTraceback (most recent call last):\n  File \"/work/tests/test_math.py\", line 12, in test_add\n    self.assertEqual(1, 2)\nAssertionError: 1 != 2\n\n----------------------------------------------------------------------\nRan 3 tests in 0.001s\n\nFAILED (failures=1)\n";
        let parsed = parse_pytest(failing);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.passed, Some(2));
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(
            parsed.failures[0].name,
            "test_add (tests.test_math.TestMath)"
        );
        assert_eq!(
            parsed.failures[0].file.as_deref(),
            Some("/work/tests/test_math.py")
        );
        assert_eq!(parsed.failures[0].line, Some(12));

        let errors = "E\n======================================================================\nERROR: setUpClass (tests.test_db.TestDb)\n----------------------------------------------------------------------\nRan 4 tests in 0.010s\n\nFAILED (errors=1)\n";
        let parsed = parse_pytest(errors);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].name, "setUpClass (tests.test_db.TestDb)");

        let green = "....\n----------------------------------------------------------------------\nRan 4 tests in 0.002s\n\nOK\n";
        let parsed = parse_pytest(green);
        assert_eq!(parsed.failed, 0);
        assert_eq!(parsed.passed, Some(4));
        assert!(parsed.failures.is_empty());

        let skipped = "ss..\n----------------------------------------------------------------------\nRan 4 tests in 0.002s\n\nOK (skipped=2)\n";
        let parsed = parse_pytest(skipped);
        assert_eq!(parsed.passed, Some(2));
        assert_eq!(parsed.ignored, Some(2));
        assert_eq!(parsed.failed, 0);
    }

    #[test]
    fn parses_node_tap_output() {
        let green = "TAP version 13\n# Subtest: adds numbers\nok 1 - adds numbers\n1..1\n# tests 1\n# suites 0\n# pass 1\n# fail 0\n# skipped 0\n";
        let parsed = parse_any(green);
        assert_eq!(parsed.failed, 0);
        assert_eq!(parsed.passed, Some(1));
        assert!(parsed.failures.is_empty());

        let red = "TAP version 13\n# Subtest: adds numbers\nok 1 - adds numbers\n# Subtest: fails\nnot ok 2 - fails\n  ---\n  duration_ms: 0.31\n  location: '/tmp/demo.test.js:5:1'\n  failureType: 'testCodeFailure'\n  error: |-\n    expected 1 to equal 2\n  code: 'ERR_ASSERTION'\n  ...\n1..2\n# tests 2\n# pass 1\n# fail 1\n# skipped 0\n";
        let parsed = parse_any(red);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.passed, Some(1));
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].name, "fails");
        assert_eq!(
            parsed.failures[0].file.as_deref(),
            Some("/tmp/demo.test.js")
        );
        assert_eq!(parsed.failures[0].line, Some(5));
        assert_eq!(parsed.failures[0].message, "expected 1 to equal 2");

        let skipped = parse_any("TAP version 13\nok 1 - adds # SKIP\nnot ok 2 - fails\n# tests 2\n# pass 0\n# fail 1\n# skipped 1\n");
        assert_eq!(skipped.ignored, Some(1));
        assert_eq!(skipped.failed, 1);
        assert!(parse_node_tap("random output\nnot ok 1 - nope\n").is_none());
    }

    #[test]
    fn reports_named_pytest_collection_errors() {
        let output = "==================================== ERRORS ====================================\n________________ ERROR collecting tests/test_x.py ________________\nImportError while importing test module '/work/tests/test_x.py'.\n=========================== short test summary info ============================\nERROR tests/test_x.py - ImportError: cannot import name 'app'\nERROR collecting tests/test_x.py\n!!!!!!!!!!!!!!!!!!!! Interrupted: 1 error during collection !!!!!!!!!!!!!!!!!!!!\n=============================== 1 error in 0.12s ===============================\n";
        let parsed = parse_pytest(output);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].name, "tests/test_x.py");
        assert_eq!(parsed.failures[0].file.as_deref(), Some("tests/test_x.py"));
        assert!(parsed.failures[0].message.contains("cannot import name"));

        let without_summary = "ERROR collecting tests/test_y.py\n!!!!!!!!!!!!!!!!!!!! Interrupted: 1 error during collection !!!!!!!!!!!!!!!!!!!!\n";
        let parsed = parse_pytest(without_summary);
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.failures.len(), 1);
        assert_eq!(parsed.failures[0].name, "tests/test_y.py");
        assert_eq!(parsed.failures[0].message, "collection error");

        let green = "....                                        [100%]\n4 passed in 0.21s\n";
        let parsed = parse_pytest(green);
        assert_eq!(parsed.failed, 0);
        assert_eq!(parsed.passed, Some(4));
        assert!(parsed.failures.is_empty());
    }

    #[test]
    fn parses_go_test_output() {
        let output = "--- FAIL: TestAdd (0.00s)\n    math_test.go:12: got 1 want 2\n--- PASS: TestSub (0.00s)\nFAIL\nexit status 1\nFAIL\texample.com/demo\t0.01s\n";
        let parsed = parse_go_tests(output);
        assert_eq!(parsed.passed, Some(1));
        assert_eq!(parsed.failed, 1);
        assert_eq!(parsed.failures[0].name, "TestAdd");
        assert_eq!(parsed.failures[0].file.as_deref(), Some("math_test.go"));
        assert_eq!(parsed.failures[0].line, Some(12));
        assert!(parsed.failures[0].message.contains("got 1 want 2"));
    }

    #[tokio::test]
    async fn runs_a_custom_command_and_reports_failures() {
        let root = temp_dir("run");
        let script = root.join("run-tests.sh");
        std::fs::write(
            &script,
            "#!/bin/sh\necho 'test alpha ... ok'\necho 'test beta ... FAILED'\necho 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s'\nexit 101\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let report = run_tests(&root, None, Some("sh run-tests.sh"), 10_000)
            .await
            .unwrap();
        assert_eq!(report["ok"], Value::Bool(false));
        assert_eq!(report["failed"], Value::from(1));
        assert_eq!(report["passed"], Value::from(1));
        assert_eq!(
            report["failures"][0]["name"],
            Value::String("beta".to_string())
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timeout_kills_background_children() {
        let root = temp_dir("timeout");
        let command = TestCommand {
            program: "sh".to_string(),
            args: vec![
                "-c".to_string(),
                "sleep 30 & echo $! > child.pid; wait".to_string(),
            ],
            label: "sh".to_string(),
        };
        let error = run_command(&command, &root, 1_000).await.unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        let pid_path = root.join("child.pid");
        let mut pid = String::new();
        for _ in 0..50 {
            if let Ok(text) = std::fs::read_to_string(&pid_path) {
                if !text.trim().is_empty() {
                    pid = text.trim().to_string();
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!pid.is_empty(), "background child never wrote its pid");
        let mut alive = true;
        for _ in 0..40 {
            let status = std::process::Command::new("kill")
                .args(["-0", &pid])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            alive = matches!(status, Ok(status) if status.success());
            if !alive {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!alive, "background child {pid} survived the timeout");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn reports_missing_runner_clearly() {
        let root = temp_dir("none");
        let error = run_tests(&root, None, None, 10_000).await.unwrap_err();
        assert!(error.contains("no test runner detected"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
