use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git_ops;
use crate::util::walk_files;

const MAX_INPUT_CHARS: usize = 2_000_000;
const MAX_LINE_BYTES: usize = 4_000;
const MAX_FAILURES: usize = 20;
const MAX_FRAMES_PER_FAILURE: usize = 60;
const MAX_GENERIC_FRAMES: usize = 40;
const MAX_SOURCE_BYTES: u64 = 2_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailureLogOptions {
    pub context: usize,
    pub top: usize,
}

impl Default for FailureLogOptions {
    fn default() -> Self {
        Self { context: 3, top: 3 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogFrame {
    pub file: String,
    pub line: usize,
    pub column: Option<usize>,
    pub function: Option<String>,
    pub origin: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogFailure {
    pub kind: String,
    pub message: String,
    pub test: Option<String>,
    pub frames: Vec<LogFrame>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextLine {
    pub line: usize,
    pub text: String,
    pub marked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastCommit {
    pub short: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedFrame {
    pub file: String,
    pub line: usize,
    pub column: Option<usize>,
    pub function: Option<String>,
    pub origin: String,
    pub failure: usize,
    pub position: usize,
    pub exists: bool,
    pub external: bool,
    pub context: Vec<ContextLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Culprit {
    pub rank: usize,
    pub file: String,
    pub line: usize,
    pub score: i64,
    pub reason: String,
    pub context: Vec<ContextLine>,
    pub last_commit: Option<LastCommit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureLogReport {
    pub failures: Vec<LogFailure>,
    pub frames: Vec<ResolvedFrame>,
    pub culprits: Vec<Culprit>,
    pub warnings: Vec<String>,
}

fn numeric(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| ch.is_ascii_digit())
}

fn looks_like_path(text: &str) -> bool {
    if text.is_empty() || text.chars().any(char::is_whitespace) {
        return false;
    }
    text.contains('/') || text.contains('\\') || text.contains('.')
}

pub fn parse_location(raw: &str) -> Option<(String, usize, Option<usize>)> {
    let mut text = raw.trim();
    for prefix in ["at ", "in ", "@ "] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim();
        }
    }
    if let Some(space) = text.find(" +0x") {
        text = &text[..space];
    }
    if let Some(open) = text.rfind('(') {
        if text.ends_with(')') {
            text = &text[open + 1..text.len() - 1];
        }
    }
    let text = text
        .trim()
        .trim_matches(|ch: char| matches!(ch, ')' | ']' | '}' | '"' | '\''));
    let text = text.trim_end_matches(|ch: char| matches!(ch, ',' | ';' | ':'));
    let parts: Vec<&str> = text.split(':').collect();
    if parts.len() < 2 {
        return None;
    }
    let (file_parts, line, column) =
        if parts.len() >= 3 && numeric(parts[parts.len() - 1]) && numeric(parts[parts.len() - 2]) {
            (
                &parts[..parts.len() - 2],
                parts[parts.len() - 2].parse::<usize>().ok()?,
                Some(parts[parts.len() - 1].parse::<usize>().ok()?),
            )
        } else if numeric(parts[parts.len() - 1]) {
            (
                &parts[..parts.len() - 1],
                parts[parts.len() - 1].parse::<usize>().ok()?,
                None,
            )
        } else {
            return None;
        };
    let file = file_parts.join(":");
    let file = file.trim().trim_start_matches("./").to_string();
    if line == 0 || !looks_like_path(&file) {
        return None;
    }
    Some((file, line, column))
}

fn frame(
    file: &str,
    line: usize,
    column: Option<usize>,
    function: Option<String>,
    origin: &str,
) -> LogFrame {
    LogFrame {
        file: file.to_string(),
        line,
        column,
        function: function.filter(|value| !value.trim().is_empty()),
        origin: origin.to_string(),
    }
}

fn push_frame(failure: &mut LogFailure, frame: LogFrame) {
    if failure.frames.len() >= MAX_FRAMES_PER_FAILURE {
        return;
    }
    if failure
        .frames
        .iter()
        .any(|existing| existing.file == frame.file && existing.line == frame.line)
    {
        return;
    }
    failure.frames.push(frame);
}

struct ParsedLog {
    failures: Vec<LogFailure>,
    generic: Vec<LogFrame>,
}

fn thread_name_of(raw: &str) -> Option<String> {
    let start = raw.find("thread '")?;
    let rest = &raw[start + "thread '".len()..];
    let end = rest.find('\'')?;
    Some(rest[..end].to_string())
}

fn parse_panic_line(raw: &str) -> Option<(String, LogFrame)> {
    let position = raw.find("panicked at ")?;
    let after = raw[position + "panicked at ".len()..].trim();
    let (message, location) = if let Some(rest) = after.strip_prefix('\'') {
        match rest.rfind("', ") {
            Some(end) => (rest[..end].to_string(), rest[end + 3..].trim()),
            None => (String::new(), after),
        }
    } else {
        (String::new(), after)
    };
    let (file, line, column) = parse_location(location)?;
    Some((message, frame(&file, line, column, None, "rust-panic")))
}

fn parse_python_frame(trimmed: &str) -> Option<LogFrame> {
    let rest = trimmed.strip_prefix("File \"")?;
    let close = rest.find('"')?;
    let file = &rest[..close];
    let tail = &rest[close + 1..];
    let line_pos = tail.find("line ")?;
    let after_line = &tail[line_pos + "line ".len()..];
    let line: usize = after_line
        .split(|ch: char| !ch.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    let function = tail
        .find(", in ")
        .map(|index| tail[index + ", in ".len()..].trim().to_string());
    if line == 0 {
        return None;
    }
    Some(frame(file, line, None, function, "python-exception"))
}

fn parse_rust_test_line(trimmed: &str) -> Option<String> {
    let rest = trimmed.strip_prefix("test ")?;
    let name = rest.strip_suffix(" ... FAILED")?.trim();
    if name.is_empty() {
        return None;
    }
    Some(name.to_string())
}

fn last_failure_index(parsed: &ParsedLog, kind: &str) -> Option<usize> {
    parsed
        .failures
        .iter()
        .rposition(|failure| failure.kind == kind)
}

fn js_error_header(trimmed: &str) -> Option<&str> {
    let (name, rest) = trimmed.split_once(": ")?;
    if name.ends_with("Error") || name.ends_with("Exception") {
        Some(rest)
    } else {
        None
    }
}

fn is_js_frame(rest: &str, file: &str) -> bool {
    rest.contains('(')
        || file.ends_with(".js")
        || file.ends_with(".ts")
        || file.ends_with(".mjs")
        || file.ends_with(".jsx")
        || file.ends_with(".tsx")
}

fn js_function_name(rest: &str) -> Option<String> {
    let open = rest.find('(')?;
    let name = rest[..open].trim();
    if name.is_empty() || name.chars().any(char::is_whitespace) {
        return None;
    }
    Some(name.trim_start_matches("async ").to_string())
}

fn parse_numbered_frame_header(raw: &str) -> Option<String> {
    if !raw.starts_with(char::is_whitespace) {
        return None;
    }
    let trimmed = raw.trim();
    let digits: String = trimmed
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect();
    if digits.is_empty() || digits.len() > 4 {
        return None;
    }
    let rest = trimmed[digits.len()..].strip_prefix(':')?;
    let name = rest.trim();
    if name.is_empty() {
        return None;
    }
    Some(name.chars().take(200).collect())
}

fn parse_log(log: &str) -> ParsedLog {
    let mut parsed = ParsedLog {
        failures: Vec::new(),
        generic: Vec::new(),
    };
    let owned: String;
    let text: &str = if log.chars().count() > MAX_INPUT_CHARS {
        owned = log.chars().take(MAX_INPUT_CHARS).collect();
        &owned
    } else {
        log
    };
    let lines: Vec<&str> = text.lines().collect();
    let mut index = 0usize;
    let mut pending_function: Option<String> = None;
    let mut pending_compiler_message: Option<String> = None;
    while index < lines.len() {
        let raw = lines[index].trim_end_matches('\r');
        index += 1;
        if raw.len() > MAX_LINE_BYTES {
            pending_function = None;
            continue;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            pending_function = None;
            pending_compiler_message = None;
            continue;
        }
        if let Some((message, location)) = parse_panic_line(raw) {
            let mut location = location;
            location.function = location.function.or(pending_function.take());
            let message = if message.is_empty() {
                lines
                    .get(index)
                    .map(|line| line.trim().to_string())
                    .filter(|line| !line.is_empty())
                    .unwrap_or_else(|| "panic".to_string())
            } else {
                message
            };
            let matching_test = thread_name_of(raw).and_then(|name| {
                parsed
                    .failures
                    .iter()
                    .rposition(|failure| failure.test.as_deref() == Some(name.as_str()))
            });
            if let Some(position) = matching_test {
                parsed.failures[position].message = message;
                push_frame(&mut parsed.failures[position], location);
            } else if parsed.failures.len() < MAX_FAILURES {
                let mut failure = LogFailure {
                    kind: "rust-panic".to_string(),
                    message,
                    test: None,
                    frames: Vec::new(),
                };
                push_frame(&mut failure, location);
                parsed.failures.push(failure);
            }
            continue;
        }
        if let Some(name) = parse_rust_test_line(trimmed) {
            if parsed.failures.len() < MAX_FAILURES {
                parsed.failures.push(LogFailure {
                    kind: "rust-test-failure".to_string(),
                    message: "test failed".to_string(),
                    test: Some(name),
                    frames: Vec::new(),
                });
            }
            continue;
        }
        if let Some(test) = trimmed
            .strip_prefix("---- ")
            .and_then(|rest| rest.strip_suffix(" stdout ----"))
        {
            let test = test.trim().to_string();
            if !test.is_empty()
                && !parsed
                    .failures
                    .iter()
                    .any(|failure| failure.test.as_deref() == Some(test.as_str()))
                && parsed.failures.len() < MAX_FAILURES
            {
                parsed.failures.push(LogFailure {
                    kind: "rust-test-failure".to_string(),
                    message: "test failed".to_string(),
                    test: Some(test),
                    frames: Vec::new(),
                });
            }
            continue;
        }
        if trimmed == "Traceback (most recent call last):" {
            if parsed.failures.len() < MAX_FAILURES {
                parsed.failures.push(LogFailure {
                    kind: "python-exception".to_string(),
                    message: String::new(),
                    test: None,
                    frames: Vec::new(),
                });
            }
            continue;
        }
        if let Some(frame) = parse_python_frame(trimmed) {
            if last_failure_index(&parsed, "python-exception").is_none()
                && parsed.failures.len() < MAX_FAILURES
            {
                parsed.failures.push(LogFailure {
                    kind: "python-exception".to_string(),
                    message: String::new(),
                    test: None,
                    frames: Vec::new(),
                });
            }
            if let Some(position) = last_failure_index(&parsed, "python-exception") {
                push_frame(&mut parsed.failures[position], frame);
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("panic: ") {
            if parsed.failures.len() < MAX_FAILURES {
                parsed.failures.push(LogFailure {
                    kind: "go-panic".to_string(),
                    message: rest.trim().to_string(),
                    test: None,
                    frames: Vec::new(),
                });
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("--> ") {
            if let Some((file, line, column)) = parse_location(rest) {
                let message = pending_compiler_message
                    .take()
                    .unwrap_or_else(|| "compiler error".to_string());
                if parsed.failures.len() < MAX_FAILURES {
                    let mut failure = LogFailure {
                        kind: "compiler".to_string(),
                        message,
                        test: None,
                        frames: Vec::new(),
                    };
                    push_frame(&mut failure, frame(&file, line, column, None, "compiler"));
                    parsed.failures.push(failure);
                }
            }
            continue;
        }
        if trimmed.starts_with("error[")
            || trimmed.starts_with("error:")
            || trimmed.starts_with("error ")
        {
            pending_compiler_message = Some(trimmed.chars().take(240).collect());
            continue;
        }
        if let Some((left, right)) = trimmed.split_once(": error") {
            if let Some((file, line, column)) = parse_location(left) {
                if parsed.failures.len() < MAX_FAILURES {
                    let mut failure = LogFailure {
                        kind: "compiler".to_string(),
                        message: format!("error{right}").chars().take(240).collect(),
                        test: None,
                        frames: Vec::new(),
                    };
                    push_frame(&mut failure, frame(&file, line, column, None, "compiler"));
                    parsed.failures.push(failure);
                }
                continue;
            }
        }
        if let Some(function) = parse_numbered_frame_header(raw) {
            pending_function = Some(function);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("at ") {
            if let Some((file, line, column)) = parse_location(rest) {
                let js = is_js_frame(rest, &file);
                let function =
                    pending_function.take().or_else(
                        || {
                            if js {
                                js_function_name(rest)
                            } else {
                                None
                            }
                        },
                    );
                let target = if js {
                    if last_failure_index(&parsed, "javascript-error").is_none()
                        && parsed.failures.len() < MAX_FAILURES
                    {
                        parsed.failures.push(LogFailure {
                            kind: "javascript-error".to_string(),
                            message: String::new(),
                            test: None,
                            frames: Vec::new(),
                        });
                    }
                    last_failure_index(&parsed, "javascript-error")
                } else {
                    last_failure_index(&parsed, "rust-panic")
                        .or_else(|| last_failure_index(&parsed, "rust-test-failure"))
                        .or_else(|| last_failure_index(&parsed, "compiler"))
                };
                if let Some(position) = target {
                    let origin = if js { "javascript-error" } else { "backtrace" };
                    push_frame(
                        &mut parsed.failures[position],
                        frame(&file, line, column, function, origin),
                    );
                }
                continue;
            }
        }
        if let Some((file, line, column)) = parse_location(trimmed) {
            if file.ends_with(".go") {
                if last_failure_index(&parsed, "go-panic").is_none()
                    && parsed.failures.len() < MAX_FAILURES
                {
                    parsed.failures.push(LogFailure {
                        kind: "go-panic".to_string(),
                        message: String::new(),
                        test: None,
                        frames: Vec::new(),
                    });
                }
                if let Some(position) = last_failure_index(&parsed, "go-panic") {
                    push_frame(
                        &mut parsed.failures[position],
                        frame(&file, line, column, pending_function.take(), "go-panic"),
                    );
                }
                continue;
            }
            if parsed.generic.len() < MAX_GENERIC_FRAMES {
                parsed.generic.push(frame(
                    &file,
                    line,
                    column,
                    pending_function.take(),
                    "generic",
                ));
            }
            continue;
        }
        if let Some(rest) = js_error_header(trimmed) {
            let _ = rest;
            let last_is_python = parsed
                .failures
                .last()
                .map(|failure| failure.kind == "python-exception" && failure.message.is_empty())
                .unwrap_or(false);
            if last_is_python && !raw.starts_with(' ') {
                if let Some(last) = parsed.failures.last_mut() {
                    last.message = trimmed.chars().take(240).collect();
                }
                continue;
            }
            match last_failure_index(&parsed, "javascript-error") {
                Some(position) if parsed.failures[position].message.is_empty() => {
                    parsed.failures[position].message = trimmed.chars().take(240).collect();
                }
                Some(_) => {}
                None => {
                    if parsed.failures.len() < MAX_FAILURES {
                        parsed.failures.push(LogFailure {
                            kind: "javascript-error".to_string(),
                            message: trimmed.chars().take(240).collect(),
                            test: None,
                            frames: Vec::new(),
                        });
                    }
                }
            }
            continue;
        }
        if trimmed.ends_with(':') && pending_function.is_some() {
            continue;
        }
        pending_function = None;
    }
    for failure in &mut parsed.failures {
        if failure.message.is_empty() {
            failure.message = failure.kind.clone();
        }
    }
    parsed
}

fn is_external_path(file: &str) -> bool {
    let lower = file.to_ascii_lowercase();
    lower.starts_with('<')
        || lower.contains("/rustc/")
        || lower.contains("/rustlib/")
        || lower.contains("/.cargo/")
        || lower.contains("/cargo/registry/")
        || lower.contains("site-packages")
        || lower.contains("node_modules/")
        || lower.contains("/usr/lib/")
        || lower.contains("/usr/local/lib/")
}

fn resolve_workspace_file(workspace: &Path, file: &str) -> Option<(PathBuf, String)> {
    let raw = Path::new(file);
    let candidate = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        workspace.join(raw)
    };
    if !candidate.is_file() {
        return None;
    }
    let display = candidate
        .strip_prefix(workspace)
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|_| candidate.to_string_lossy().to_string());
    Some((candidate, display))
}

fn source_context(path: &Path, line: usize, context: usize) -> Vec<ContextLine> {
    let Ok(metadata) = fs::metadata(path) else {
        return Vec::new();
    };
    if metadata.len() > MAX_SOURCE_BYTES {
        return Vec::new();
    }
    let Ok(content) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let lines: Vec<&str> = content.lines().collect();
    if lines.is_empty() || line == 0 {
        return Vec::new();
    }
    let center = (line - 1).min(lines.len() - 1);
    let start = center.saturating_sub(context);
    let end = (center + context + 1).min(lines.len());
    lines[start..end]
        .iter()
        .enumerate()
        .map(|(offset, text)| ContextLine {
            line: start + offset + 1,
            text: text.chars().take(240).collect(),
            marked: start + offset + 1 == line,
        })
        .collect()
}

fn find_test_definition(workspace: &Path, test: &str) -> Option<LogFrame> {
    let name = test.rsplit("::").next().unwrap_or(test).trim();
    if name.is_empty()
        || !name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    {
        return None;
    }
    let needle = format!("fn {name}(");
    let mut scanned = 0usize;
    for relative in walk_files(workspace) {
        if scanned >= 2000 {
            break;
        }
        let extension = relative
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if !matches!(
            extension.as_str(),
            "rs" | "py" | "js" | "ts" | "go" | "jsx" | "tsx"
        ) {
            continue;
        }
        let path = workspace.join(&relative);
        scanned += 1;
        let Ok(metadata) = fs::metadata(&path) else {
            continue;
        };
        if metadata.len() > MAX_SOURCE_BYTES {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        for (index, line) in content.lines().enumerate() {
            if line.contains(&needle) {
                return Some(frame(
                    &relative.to_string_lossy(),
                    index + 1,
                    None,
                    Some(name.to_string()),
                    "test-definition",
                ));
            }
        }
    }
    None
}

fn last_commit(workspace: &Path, file: &str) -> Option<LastCommit> {
    let output = git_ops::run_git(
        workspace,
        &["log", "-1", "--format=%h%x1f%an%x1f%aI%x1f%s", "--", file],
    )
    .ok()?;
    let line = output.lines().next()?.trim();
    let mut fields = line.split('\x1f');
    let short = fields.next()?.trim().to_string();
    if short.is_empty() {
        return None;
    }
    Some(LastCommit {
        short,
        author: fields.next().unwrap_or_default().trim().to_string(),
        date: fields.next().unwrap_or_default().trim().to_string(),
        subject: fields.next().unwrap_or_default().trim().to_string(),
    })
}

fn frame_reason(origin: &str) -> &'static str {
    match origin {
        "rust-panic" => "panic location",
        "test-definition" => "test definition",
        "backtrace" => "backtrace frame",
        "python-exception" => "traceback frame",
        "javascript-error" => "javascript stack frame",
        "go-panic" => "go panic frame",
        "compiler" => "compiler error location",
        _ => "log location",
    }
}

fn frame_priority(origin: &str) -> i64 {
    match origin {
        "rust-panic" => 120,
        "test-definition" => 110,
        "python-exception" => 95,
        "go-panic" => 95,
        "javascript-error" => 95,
        "rust-test-failure" => 85,
        "compiler" => 85,
        _ => 50,
    }
}

pub fn analyze_log(log: &str, workspace: &Path, options: &FailureLogOptions) -> FailureLogReport {
    let context_lines = options.context.min(20);
    let top = options.top.clamp(1, 10);
    let mut parsed = parse_log(log);
    let mut warnings: Vec<String> = Vec::new();
    if log.chars().count() > MAX_INPUT_CHARS {
        warnings.push(format!(
            "log truncated to the first {MAX_INPUT_CHARS} characters"
        ));
    }
    if parsed.failures.is_empty() && !parsed.generic.is_empty() {
        let frames = std::mem::take(&mut parsed.generic);
        parsed.failures.push(LogFailure {
            kind: "generic".to_string(),
            message: "location references found in log".to_string(),
            test: None,
            frames,
        });
    }
    for failure in &mut parsed.failures {
        if let Some(test) = failure.test.clone() {
            let has_definition = failure
                .frames
                .iter()
                .any(|frame| frame.origin == "test-definition");
            if !has_definition {
                if let Some(definition) = find_test_definition(workspace, &test) {
                    failure.frames.insert(0, definition);
                }
            }
        }
    }
    let mut frames: Vec<ResolvedFrame> = Vec::new();
    for (failure_index, failure) in parsed.failures.iter().enumerate() {
        for (position, raw) in failure.frames.iter().enumerate() {
            let external = is_external_path(&raw.file);
            let resolved = if external {
                None
            } else {
                resolve_workspace_file(workspace, &raw.file)
            };
            let (exists, display_file) = match resolved {
                Some((_, display)) => (true, display),
                None => (false, raw.file.clone()),
            };
            let context = if exists {
                let path = if Path::new(&display_file).is_absolute() {
                    PathBuf::from(&display_file)
                } else {
                    workspace.join(&display_file)
                };
                source_context(&path, raw.line, context_lines)
            } else {
                Vec::new()
            };
            frames.push(ResolvedFrame {
                file: display_file,
                line: raw.line,
                column: raw.column,
                function: raw.function.clone(),
                origin: raw.origin.clone(),
                failure: failure_index,
                position,
                exists,
                external,
                context,
            });
        }
    }
    if !frames.is_empty() && frames.iter().all(|frame| frame.external) {
        warnings.push("every frame points outside the workspace".to_string());
    }
    let mut scored: Vec<(i64, usize)> = frames
        .iter()
        .enumerate()
        .map(|(index, frame)| {
            let mut score = frame_priority(&frame.origin);
            score -= (frame.position as i64).min(20) * 2;
            if frame.exists {
                score += 50;
            } else if !frame.external {
                score -= 20;
            }
            if frame.external {
                score -= 200;
            }
            (score, index)
        })
        .collect();
    scored.sort_by(|left, right| right.0.cmp(&left.0).then_with(|| left.1.cmp(&right.1)));
    let mut commit_cache: HashMap<String, Option<LastCommit>> = HashMap::new();
    let mut culprits: Vec<Culprit> = Vec::new();
    for (score, index) in scored {
        if culprits.len() >= top {
            break;
        }
        let frame = &frames[index];
        if culprits
            .iter()
            .any(|existing| existing.file == frame.file && existing.line == frame.line)
        {
            continue;
        }
        let commit = commit_cache
            .entry(frame.file.clone())
            .or_insert_with(|| last_commit(workspace, &frame.file))
            .clone();
        let mut reason = frame_reason(&frame.origin).to_string();
        if !frame.exists && !frame.external {
            reason.push_str(" (file not found in workspace)");
        }
        if frame.external {
            reason.push_str(" (external frame)");
        }
        if let Some(function) = &frame.function {
            reason.push_str(&format!(" in {function}"));
        }
        culprits.push(Culprit {
            rank: culprits.len() + 1,
            file: frame.file.clone(),
            line: frame.line,
            score,
            reason,
            context: frame.context.clone(),
            last_commit: commit,
        });
    }
    FailureLogReport {
        failures: parsed.failures,
        frames,
        culprits,
        warnings,
    }
}

fn origin_label(origin: &str) -> &'static str {
    match origin {
        "rust-panic" => "panic",
        "backtrace" => "backtrace",
        "python-exception" => "python",
        "javascript-error" => "js",
        "go-panic" => "go",
        "compiler" => "compiler",
        "test-definition" => "test",
        _ => "generic",
    }
}

pub fn format_report(report: &FailureLogReport) -> String {
    let mut out = String::new();
    if report.failures.is_empty() {
        out.push_str("no failures detected in log\n");
        for warning in &report.warnings {
            out.push_str(&format!("warning: {warning}\n"));
        }
        return out;
    }
    out.push_str(&format!(
        "failure log: {} failure(s), {} frame(s), {} culprit(s)\n",
        report.failures.len(),
        report.frames.len(),
        report.culprits.len()
    ));
    for (index, failure) in report.failures.iter().enumerate() {
        out.push_str(&format!(
            "\nfailure {}: {} ({})\n",
            index + 1,
            failure.kind,
            truncate_text(&failure.message, 200)
        ));
        if let Some(test) = &failure.test {
            out.push_str(&format!("  test: {test}\n"));
        }
        for frame in report.frames.iter().filter(|frame| frame.failure == index) {
            let location = match frame.column {
                Some(column) => format!("{}:{}:{}", frame.file, frame.line, column),
                None => format!("{}:{}", frame.file, frame.line),
            };
            let function = frame
                .function
                .as_deref()
                .map(|name| format!("  in {name}"))
                .unwrap_or_default();
            let status = if frame.exists {
                ""
            } else if frame.external {
                " [external]"
            } else {
                " [missing]"
            };
            out.push_str(&format!(
                "  [{}] {}{}{}\n",
                origin_label(&frame.origin),
                location,
                function,
                status
            ));
        }
    }
    if !report.culprits.is_empty() {
        out.push_str("\nlikely culprit(s):\n");
        for culprit in &report.culprits {
            out.push_str(&format!(
                "{}. {}:{} (score {}, {})\n",
                culprit.rank, culprit.file, culprit.line, culprit.score, culprit.reason
            ));
            for line in &culprit.context {
                let marker = if line.marked { ">" } else { " " };
                out.push_str(&format!("   {marker} {:>4} | {}\n", line.line, line.text));
            }
            match &culprit.last_commit {
                Some(commit) => out.push_str(&format!(
                    "   last commit: {} {} ({}) {}\n",
                    commit.short,
                    commit.date,
                    commit.author,
                    truncate_text(&commit.subject, 120)
                )),
                None => out.push_str("   last commit: none found\n"),
            }
        }
    }
    for warning in &report.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    out
}

fn truncate_text(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut short: String = text.chars().take(max_chars).collect();
    short.push('…');
    short
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn temp_workspace(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tipple-failure-log-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("src/lib.rs"),
            "pub fn parse(input: &str) -> usize {\n    let items: Vec<&str> = input.split(',').collect();\n    items[5].len()\n}\n\npub fn caller() -> usize {\n    parse(\"a,b\")\n}\n",
        )
        .unwrap();
        root
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn parses_rust_panic_with_backtrace_and_git_context() {
        let workspace = temp_workspace("panic");
        git(&workspace, &["init", "-q"]);
        git(&workspace, &["config", "commit.gpgsign", "false"]);
        git(&workspace, &["add", "."]);
        git(&workspace, &["commit", "-q", "-m", "Add parser"]);
        let log = "running 1 test\nthread 'main' panicked at src/lib.rs:3:5:\nindex out of bounds: the len is 2 but the index is 5\nstack backtrace:\n   0: rust_begin_unwind\n             at /rustc/abc/library/std/src/panicking.rs:665:5\n   1: core::panicking::panic_fmt\n             at /rustc/abc/library/core/src/panicking.rs:74:14\n   2: demo::parse\n             at ./src/lib.rs:3:5\n   3: demo::caller\n             at ./src/lib.rs:7:5\n";
        let report = analyze_log(log, &workspace, &FailureLogOptions::default());
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].kind, "rust-panic");
        assert!(report.failures[0].message.contains("index out of bounds"));
        assert_eq!(report.frames.len(), 4);
        assert_eq!(report.culprits.len(), 3);
        let top = &report.culprits[0];
        assert_eq!(top.file, "src/lib.rs");
        assert_eq!(top.line, 3);
        assert!(top.reason.contains("panic location"));
        assert!(top.context.iter().any(|line| line.marked && line.line == 3));
        let commit = top.last_commit.as_ref().expect("commit");
        assert_eq!(commit.subject, "Add parser");
        let text = format_report(&report);
        assert!(text.contains("likely culprit(s)"));
        assert!(text.contains("src/lib.rs:3"));
        let _ = fs::remove_dir_all(&workspace);
    }

    #[test]
    fn parses_rust_test_failure_and_resolves_definition() {
        let workspace = temp_workspace("testfail");
        fs::write(
            workspace.join("src/tests.rs"),
            "#[test]\nfn parses_commas() {\n    assert_eq!(1, 2);\n}\n",
        )
        .unwrap();
        let log = "running 1 test\ntest tests::parses_commas ... FAILED\n\nfailures:\n\n---- tests::parses_commas stdout ----\nthread 'tests::parses_commas' panicked at src/tests.rs:3:5:\nassertion `left == right` failed\n  left: 1\n right: 2\n\nfailures:\n    tests::parses_commas\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n";
        let report = analyze_log(log, &workspace, &FailureLogOptions::default());
        assert_eq!(report.failures.len(), 1);
        assert_eq!(
            report.failures[0].test.as_deref(),
            Some("tests::parses_commas")
        );
        assert!(report.failures[0].message.contains("assertion"));
        let top = &report.culprits[0];
        assert_eq!(top.file, "src/tests.rs");
        assert_eq!(top.line, 3);
        assert!(report
            .frames
            .iter()
            .any(|frame| frame.origin == "test-definition" && frame.file == "src/tests.rs"));
        let _ = fs::remove_dir_all(&workspace);
    }

    #[test]
    fn parses_python_javascript_and_go_traces() {
        let workspace = temp_workspace("multi");
        fs::write(workspace.join("app.py"), "def run():\n    return 1 / 0\n").unwrap();
        let python = "Traceback (most recent call last):\n  File \"app.py\", line 2, in run\n    return 1 / 0\nZeroDivisionError: division by zero\n";
        let report = analyze_log(python, &workspace, &FailureLogOptions::default());
        assert_eq!(report.failures[0].kind, "python-exception");
        assert!(report.failures[0].message.contains("ZeroDivisionError"));
        assert_eq!(report.culprits[0].file, "app.py");
        assert_eq!(report.culprits[0].line, 2);
        assert!(report.culprits[0].reason.contains("run"));

        let js = "TypeError: cannot read properties of undefined (reading 'x')\n    at render (src/view.ts:14:9)\n    at process (node_modules/thing/index.js:3:1)\n";
        let report = analyze_log(js, &workspace, &FailureLogOptions::default());
        assert_eq!(report.failures[0].kind, "javascript-error");
        assert!(report.failures[0].message.contains("TypeError"));
        assert!(report
            .frames
            .iter()
            .any(|frame| frame.file == "src/view.ts" && !frame.exists));
        assert!(report.frames.iter().any(|frame| frame.external));

        let go = "panic: runtime error: index out of range [3] with length 3\n\ngoroutine 1 [running]:\nmain.apply(0xc000012345)\n\t/workspace/main.go:12 +0x1d\n";
        let report = analyze_log(go, &workspace, &FailureLogOptions::default());
        assert_eq!(report.failures[0].kind, "go-panic");
        assert_eq!(report.frames[0].file, "/workspace/main.go");
        assert_eq!(report.frames[0].line, 12);
        assert!(!report.frames[0].exists);
    }

    #[test]
    fn parses_compiler_errors_and_test_failure_names() {
        let workspace = temp_workspace("compiler");
        let log = "error[E0308]: mismatched types\n --> src/lib.rs:6:5\n  |\n6 |     parse(\"a,b\")\n  |     ^^^^^^^^^^^^^ expected usize\n";
        let report = analyze_log(log, &workspace, &FailureLogOptions::default());
        assert_eq!(report.failures[0].kind, "compiler");
        assert!(report.failures[0].message.contains("E0308"));
        assert_eq!(report.culprits[0].file, "src/lib.rs");
        assert_eq!(report.culprits[0].line, 6);
        let generic = "nightly build log\nsrc/lib.rs:3:5\n";
        let report = analyze_log(generic, &workspace, &FailureLogOptions::default());
        assert_eq!(report.failures[0].kind, "generic");
        assert_eq!(report.culprits[0].line, 3);
    }

    #[test]
    fn garbage_input_never_panics() {
        let workspace = temp_workspace("garbage");
        let xlong = "X".repeat(20_000);
        let samples = [
            "",
            "\0\0\0\0",
            "thread 'a' panicked at '",
            "panicked at ::::",
            "at ` ``` (()",
            "File \"\", line 0, in",
            "test  ... FAILED",
            "-------",
            xlong.as_str(),
        ];
        for sample in samples {
            let owned = sample.to_string();
            let report = analyze_log(&owned, &workspace, &FailureLogOptions::default());
            let _ = format_report(&report);
        }
        let huge = "(\n".repeat(4_000);
        let report = analyze_log(&huge, &workspace, &FailureLogOptions::default());
        assert!(!format_report(&report).is_empty());
        let unicode = "thread 'a' panicked at pássaro.rs:1:1:\n♥\n".to_string();
        let report = analyze_log(
            &unicode,
            &workspace,
            &FailureLogOptions {
                context: 99,
                top: 99,
            },
        );
        assert!(report.failures.len() <= MAX_FAILURES);
        let _ = fs::remove_dir_all(&workspace);
    }

    #[test]
    fn parses_locations_with_columns_and_windows_paths() {
        assert_eq!(
            parse_location("at src/foo.rs:12:5"),
            Some(("src/foo.rs".to_string(), 12, Some(5)))
        );
        assert!(parse_location("File \"app.py\", line 2, in run").is_none());
        assert_eq!(
            parse_location("C:\\work\\main.rs:7:1"),
            Some(("C:\\work\\main.rs".to_string(), 7, Some(1)))
        );
        assert_eq!(parse_location("no location here"), None);
        assert_eq!(parse_location("src/foo.rs:0:1"), None);
    }
}
