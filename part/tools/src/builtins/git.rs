use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::truncate_output;

const MAX_DIFF_CHARS: usize = 100_000;
const GIT_TIMEOUT_MS: u64 = 15_000;

async fn run_git(ctx: &ToolContext, args: &[String]) -> Result<String, String> {
    run_git_with_input(ctx, args, None).await
}

async fn run_git_with_input(
    ctx: &ToolContext,
    args: &[String],
    input: Option<&str>,
) -> Result<String, String> {
    let cwd = match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root().to_path_buf(),
        None => ctx.cwd.clone(),
    };
    let mut command = tokio::process::Command::new("git");
    command
        .args(args)
        .current_dir(&cwd)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(sandbox) = &ctx.sandbox {
        command.env_clear();
        command.env("GIT_TERMINAL_PROMPT", "0");
        command.env("PATH", std::env::var("PATH").unwrap_or_default());
        for (key, value) in sandbox.scrubbed_env() {
            if key != "PATH" {
                command.env(key, value);
            }
        }
    }
    if let Some(text) = input {
        use tokio::io::AsyncWriteExt;
        let mut child = command
            .spawn()
            .map_err(|err| format!("git failed to start: {err}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes()).await;
            let _ = stdin.shutdown().await;
        }
        let output = match tokio::time::timeout(
            Duration::from_millis(GIT_TIMEOUT_MS),
            child.wait_with_output(),
        )
        .await
        {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => return Err(format!("git failed to run: {err}")),
            Err(_) => return Err("git command timed out".to_string()),
        };
        return finish_output(output);
    }
    let output =
        match tokio::time::timeout(Duration::from_millis(GIT_TIMEOUT_MS), command.output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(err)) => return Err(format!("git failed to start: {err}")),
            Err(_) => return Err("git command timed out".to_string()),
        };
    finish_output(output)
}

fn finish_output(output: std::process::Output) -> Result<String, String> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let message = if stderr.is_empty() { stdout } else { stderr };
        return Err(if message.is_empty() {
            format!(
                "git exited with status {}",
                output.status.code().unwrap_or(-1)
            )
        } else {
            message
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn validate_path_arg(ctx: &ToolContext, path: &str) -> Result<(String, PathBuf), ToolError> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err(ToolError::InvalidArgs("path is empty".to_string()));
    }
    if trimmed.starts_with('-') {
        return Err(ToolError::InvalidArgs(
            "path must not start with '-'".to_string(),
        ));
    }
    if trimmed.contains('\0') {
        return Err(ToolError::InvalidArgs(
            "path contains a NUL byte".to_string(),
        ));
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        return Err(ToolError::InvalidArgs(
            "path must be relative to the workspace".to_string(),
        ));
    }
    if candidate.components().any(|component| {
        matches!(
            component,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return Err(ToolError::InvalidArgs(
            "path must stay inside the workspace".to_string(),
        ));
    }
    let resolved = ctx.cwd.join(candidate);
    if let Some(sandbox) = &ctx.sandbox {
        sandbox
            .check_path(&resolved.to_string_lossy(), tipple_sandbox::PathMode::Read)
            .map_err(|err| ToolError::Denied(err.to_string()))?;
    }
    Ok((trimmed.to_string(), resolved))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStatusEntry {
    pub path: String,
    pub index_status: String,
    pub worktree_status: String,
    pub status: String,
}

pub fn parse_porcelain(output: &str) -> Vec<GitStatusEntry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        if line.len() < 4 {
            continue;
        }
        let index = line.chars().next().unwrap_or(' ');
        let worktree = line.chars().nth(1).unwrap_or(' ');
        let path = line.get(3..).unwrap_or("").to_string();
        let mut status = String::new();
        if index != ' ' && index != '?' {
            status.push(index);
        }
        if worktree != ' ' && worktree != '?' {
            status.push(worktree);
        }
        if index == '?' && worktree == '?' {
            status.push_str("??");
        }
        entries.push(GitStatusEntry {
            path,
            index_status: index.to_string(),
            worktree_status: worktree.to_string(),
            status,
        });
    }
    entries
}

pub struct GitStatusTool;

#[async_trait::async_trait]
impl Tool for GitStatusTool {
    fn name(&self) -> &str {
        "git_status"
    }

    fn description(&self) -> &str {
        "Show structured git status entries for the current workspace"
    }

    fn input_schema(&self) -> Value {
        json!({"type": "object", "properties": {}})
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, _input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let output = match run_git(ctx, &["status".to_string(), "--porcelain=v1".to_string()]).await
        {
            Ok(output) => output,
            Err(message) => {
                return Ok(ToolOutput::error(ToolKind::Other, "git_status", message));
            }
        };
        let entries = parse_porcelain(&output);
        let payload = json!({
            "clean": entries.is_empty(),
            "count": entries.len(),
            "branch": crate::git_ops::current_branch(workspace_root(ctx)),
            "root": crate::git_ops::discover_repo(workspace_root(ctx)).map(|path| path.display().to_string()),
            "entries": entries.iter().map(|entry| json!({
                "path": entry.path,
                "index_status": entry.index_status,
                "worktree_status": entry.worktree_status,
                "status": entry.status,
                "staged": entry.index_status != " " && entry.index_status != "?",
                "unstaged": entry.worktree_status != " " && entry.worktree_status != "?",
                "untracked": entry.index_status == "?" && entry.worktree_status == "?",
            })).collect::<Vec<_>>()
        });
        let content = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
        let preview = format!(
            "{} changed file{}",
            entries.len(),
            if entries.len() == 1 { "" } else { "s" }
        );
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Other, "git status").with_preview(preview),
        ))
    }
}

pub struct GitDiffTool;

#[async_trait::async_trait]
impl Tool for GitDiffTool {
    fn name(&self) -> &str {
        "git_diff"
    }

    fn description(&self) -> &str {
        "Show a size-capped unified git diff, optionally scoped to a path or staged changes; structured returns files, hunks, and line counts as JSON"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Optional relative path to diff"},
                "staged": {"type": "boolean", "description": "Show staged changes instead of working tree"},
                "structured": {"type": "boolean", "description": "Return parsed files, hunks, and line counts as JSON"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let staged = input
            .get("staged")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let structured = input
            .get("structured")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut args = vec!["diff".to_string(), "--no-color".to_string()];
        if staged {
            args.push("--cached".to_string());
        }
        if let Some(path) = input.get("path").and_then(Value::as_str) {
            let (path, _) = validate_path_arg(ctx, path)?;
            args.push("--".to_string());
            args.push(path);
        }
        let output = match run_git(ctx, &args).await {
            Ok(output) => output,
            Err(message) => {
                return Ok(ToolOutput::error(ToolKind::Other, "git_diff", message));
            }
        };
        if structured {
            let (text, cut) = cap_diff(&output, MAX_DIFF_CHARS);
            let mut payload = parse_unified_diff(&text);
            if cut {
                payload["truncated"] = json!(true);
            }
            let preview = format!(
                "{} file(s), +{} -{}",
                payload["stats"]["files"],
                payload["stats"]["additions"],
                payload["stats"]["deletions"]
            );
            let content =
                serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
            return Ok(ToolOutput::new(
                content,
                ToolDisplay::new(ToolKind::Other, "git diff").with_preview(preview),
            ));
        }
        let truncated = truncate_output(&output, MAX_DIFF_CHARS);
        let mut display = ToolDisplay::new(
            ToolKind::Other,
            if staged {
                "git diff --staged"
            } else {
                "git diff"
            },
        )
        .with_preview(truncated.lines().next().unwrap_or("").to_string());
        if !truncated.is_empty() {
            display = display.with_diff(truncated.clone());
        }
        let content = if truncated.trim().is_empty() {
            "no changes".to_string()
        } else {
            truncated
        };
        Ok(ToolOutput::new(content, display))
    }
}

pub struct GitLogTool;

#[async_trait::async_trait]
impl Tool for GitLogTool {
    fn name(&self) -> &str {
        "git_log"
    }

    fn description(&self) -> &str {
        "Show the most recent git commits with hash, author, email, date, subject, body, and optional changed files"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "n": {"type": "integer", "description": "Number of commits (default 10, max 100)"},
                "skip": {"type": "integer", "description": "Skip this many commits for paging"},
                "path": {"type": "string", "description": "Only commits that touch this path"},
                "author": {"type": "string", "description": "Only commits by this author"},
                "files": {"type": "boolean", "description": "Include the changed file names for each commit"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let n = input
            .get("n")
            .and_then(Value::as_u64)
            .unwrap_or(10)
            .clamp(1, 100);
        let skip = input.get("skip").and_then(Value::as_u64).unwrap_or(0);
        let include_files = input.get("files").and_then(Value::as_bool).unwrap_or(false);
        let mut args = vec![
            "log".to_string(),
            format!("-{n}"),
            format!("--skip={skip}"),
            "--pretty=format:%x1e%H%x1f%an%x1f%ae%x1f%aI%x1f%s%x1f%b".to_string(),
        ];
        if include_files {
            args.push("--name-only".to_string());
        }
        if let Some(author) = input.get("author").and_then(Value::as_str) {
            let author = author.trim();
            if !author.is_empty() {
                if author.starts_with('-') {
                    return Err(ToolError::InvalidArgs("invalid author".to_string()));
                }
                args.push(format!("--author={author}"));
            }
        }
        if let Some(path) = input.get("path").and_then(Value::as_str) {
            let (path, _) = validate_path_arg(ctx, path)?;
            args.push("--".to_string());
            args.push(path);
        }
        let output = match run_git(ctx, &args).await {
            Ok(output) => output,
            Err(message) => {
                return Ok(ToolOutput::error(ToolKind::Other, "git_log", message));
            }
        };
        let mut commits = Vec::new();
        for record in output.split('\u{1e}') {
            if record.trim().is_empty() {
                continue;
            }
            let (header, rest) = match record.split_once('\n') {
                Some((header, rest)) => (header, rest),
                None => (record, ""),
            };
            let fields: Vec<&str> = header.splitn(6, '\u{1f}').collect();
            if fields.len() < 5 {
                continue;
            }
            let mut commit = json!({
                "hash": fields[0],
                "author": fields[1],
                "email": fields[2],
                "date": fields[3],
                "subject": fields[4],
            });
            let body = fields.get(5).copied().unwrap_or("").trim();
            if !body.is_empty() {
                commit["body"] = json!(body);
            }
            if include_files {
                let files: Vec<&str> = rest
                    .lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .collect();
                commit["files"] = json!(files);
            }
            commits.push(commit);
        }
        let payload = json!({"count": commits.len(), "commits": commits});
        let content = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
        let preview = format!(
            "{} commit{}",
            commits.len(),
            if commits.len() == 1 { "" } else { "s" }
        );
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Other, "git log").with_preview(preview),
        ))
    }
}

fn cap_diff(text: &str, max_chars: usize) -> (String, bool) {
    let total = text.chars().count();
    if total <= max_chars {
        return (text.to_string(), false);
    }
    let mut kept = String::new();
    let mut used = 0usize;
    for line in text.lines() {
        let length = line.chars().count() + 1;
        if used + length > max_chars {
            break;
        }
        kept.push_str(line);
        kept.push('\n');
        used += length;
    }
    (kept, true)
}

#[derive(Default)]
struct DiffFileBuilder {
    old: Option<String>,
    new: Option<String>,
    deleted: bool,
    renamed: bool,
    binary: bool,
    additions: usize,
    deletions: usize,
    hunks: Vec<Value>,
}

struct HunkBuilder {
    header: String,
    old_start: usize,
    old_lines: usize,
    new_start: usize,
    new_lines: usize,
    remaining: usize,
    lines: Vec<String>,
}

impl HunkBuilder {
    fn new(
        line: &str,
        old_start: usize,
        old_lines: usize,
        new_start: usize,
        new_lines: usize,
    ) -> Self {
        Self {
            header: line.to_string(),
            old_start,
            old_lines,
            new_start,
            new_lines,
            remaining: old_lines + new_lines,
            lines: Vec::new(),
        }
    }

    fn into_value(self) -> Value {
        json!({
            "header": self.header,
            "old_start": self.old_start,
            "old_lines": self.old_lines,
            "new_start": self.new_start,
            "new_lines": self.new_lines,
            "lines": self.lines,
        })
    }
}

fn clean_diff_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed == "/dev/null" {
        return None;
    }
    let trimmed = trimmed.trim_matches('"');
    let stripped = trimmed
        .strip_prefix("a/")
        .or_else(|| trimmed.strip_prefix("b/"))
        .unwrap_or(trimmed);
    Some(stripped.to_string())
}

fn parse_hunk_header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let rest = line.strip_prefix("@@ -")?;
    let end = rest.find(" @@")?;
    let (old, new) = rest[..end].split_once(" +")?;
    let range = |text: &str| -> Option<(usize, usize)> {
        match text.split_once(',') {
            Some((start, length)) => Some((start.parse().ok()?, length.parse().ok()?)),
            None => Some((text.parse().ok()?, 1)),
        }
    };
    let (old_start, old_lines) = range(old)?;
    let (new_start, new_lines) = range(new)?;
    Some((old_start, old_lines, new_start, new_lines))
}

fn split_git_header(line: &str) -> (Option<String>, Option<String>) {
    let rest = line.strip_prefix("diff --git ").unwrap_or("");
    match rest.rfind(" b/") {
        Some(index) => (
            clean_diff_path(&rest[..index]),
            Some(rest[index + 3..].to_string()),
        ),
        None => (None, None),
    }
}

fn finish_diff_file(file: DiffFileBuilder) -> Value {
    let path = file
        .new
        .clone()
        .or_else(|| file.old.clone())
        .unwrap_or_default();
    let status = if file.deleted || file.new.is_none() {
        "deleted"
    } else if file.old.is_none() {
        "added"
    } else if file.renamed || file.old != file.new {
        "renamed"
    } else {
        "modified"
    };
    let mut value = json!({
        "path": path,
        "status": status,
        "additions": file.additions,
        "deletions": file.deletions,
        "hunks": file.hunks,
    });
    if let Some(old) = &file.old {
        if *old != path {
            value["old_path"] = json!(old);
        }
    }
    if file.binary {
        value["binary"] = json!(true);
    }
    value
}

fn parse_unified_diff(text: &str) -> Value {
    let mut files: Vec<Value> = Vec::new();
    let mut current: Option<DiffFileBuilder> = None;
    let mut hunk: Option<HunkBuilder> = None;
    for line in text.lines() {
        if line.starts_with("diff --git ") {
            if let Some(mut file) = current.take() {
                if let Some(open) = hunk.take() {
                    file.hunks.push(open.into_value());
                }
                files.push(finish_diff_file(file));
            }
            let (old, new) = split_git_header(line);
            current = Some(DiffFileBuilder {
                old,
                new,
                ..Default::default()
            });
            continue;
        }
        let Some(file) = current.as_mut() else {
            continue;
        };
        if let Some(active) = hunk.as_mut() {
            if active.remaining > 0 {
                if line.starts_with('\\') {
                    active.lines.push(line.to_string());
                    continue;
                }
                match line.chars().next() {
                    Some('+') => file.additions += 1,
                    Some('-') => file.deletions += 1,
                    _ => {}
                }
                active.lines.push(line.to_string());
                active.remaining -= 1;
                continue;
            }
            if let Some(done) = hunk.take() {
                file.hunks.push(done.into_value());
            }
        }
        if line.starts_with("@@") {
            if let Some((old_start, old_lines, new_start, new_lines)) = parse_hunk_header(line) {
                hunk = Some(HunkBuilder::new(
                    line, old_start, old_lines, new_start, new_lines,
                ));
            }
            continue;
        }
        if line.starts_with("new file mode") {
            file.old = None;
            continue;
        }
        if line.starts_with("deleted file mode") {
            file.deleted = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("rename from ") {
            file.old = Some(rest.trim().to_string());
            file.renamed = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("rename to ") {
            file.new = Some(rest.trim().to_string());
            file.renamed = true;
            continue;
        }
        if line.starts_with("Binary files ") && line.ends_with(" differ") {
            file.binary = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            file.old = clean_diff_path(rest);
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            file.new = clean_diff_path(rest);
            continue;
        }
    }
    if let Some(mut file) = current.take() {
        if let Some(open) = hunk.take() {
            file.hunks.push(open.into_value());
        }
        files.push(finish_diff_file(file));
    }
    let additions: usize = files
        .iter()
        .map(|file| file["additions"].as_u64().unwrap_or(0) as usize)
        .sum();
    let deletions: usize = files
        .iter()
        .map(|file| file["deletions"].as_u64().unwrap_or(0) as usize)
        .sum();
    json!({
        "files": files,
        "stats": {
            "files": files.len(),
            "additions": additions,
            "deletions": deletions,
        }
    })
}

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn text(value: Value) -> String {
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
}

fn git_output(name: &'static str, content: String, preview: Option<String>) -> ToolOutput {
    let preview = preview.unwrap_or_else(|| content.lines().next().unwrap_or("").to_string());
    ToolOutput::new(
        content,
        ToolDisplay::new(ToolKind::Other, name).with_preview(preview),
    )
}

fn safe_name<'a>(kind: &str, value: Option<&'a str>) -> Result<&'a str, ToolError> {
    let value = value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| ToolError::InvalidArgs(format!("{kind} is required")))?;
    if value.starts_with('-') || value.contains('\0') || value.contains(' ') {
        return Err(ToolError::InvalidArgs(format!("invalid {kind}")));
    }
    Ok(value)
}

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|value| (*value).to_string()).collect()
}

pub struct GitBlameTool;

#[async_trait::async_trait]
impl Tool for GitBlameTool {
    fn name(&self) -> &str {
        "git_blame"
    }

    fn description(&self) -> &str {
        "Show per-line git blame for a workspace file, optionally limited to a line range"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "start_line": {"type": "integer"},
                "end_line": {"type": "integer"}
            },
            "required": ["path"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let path = input
            .get("path")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("path is required".to_string()))?;
        let (path, _) = validate_path_arg(ctx, path)?;
        let mut args = strings(&["blame", "--line-porcelain"]);
        if let (Some(start), Some(end)) = (
            input.get("start_line").and_then(Value::as_u64),
            input.get("end_line").and_then(Value::as_u64),
        ) {
            args.push("-L".to_string());
            args.push(format!("{start},{end}"));
        }
        args.push("--".to_string());
        args.push(path.clone());
        let output = match run_git(ctx, &args).await {
            Ok(output) => output,
            Err(message) => return Ok(ToolOutput::error(ToolKind::Other, "git_blame", message)),
        };
        let lines = crate::git_ops::parse_blame(&output);
        let payload = json!({
            "path": path,
            "count": lines.len(),
            "lines": lines.iter().map(|line| json!({
                "hash": line.hash,
                "author": line.author,
                "date": line.date,
                "line": line.line,
                "text": line.text,
            })).collect::<Vec<_>>()
        });
        Ok(git_output("git blame", text(payload), None))
    }
}

pub struct GitBranchTool;

#[async_trait::async_trait]
impl Tool for GitBranchTool {
    fn name(&self) -> &str {
        "git_branch"
    }

    fn description(&self) -> &str {
        "List, create, switch, rename, or delete git branches"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "create", "switch", "delete", "rename"]},
                "name": {"type": "string"},
                "new_name": {"type": "string"},
                "force": {"type": "boolean"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let args: Vec<String> = match action {
            "list" => strings(&["branch", "--format=%(refname:short)%1f%(HEAD)%1f%(upstream:short)%1f%(upstream:track,nobracket)"]),
            "create" => {
                let name = safe_name("branch name", input.get("name").and_then(Value::as_str))?;
                strings(&["branch", "--", name])
            }
            "switch" => {
                let name = safe_name("branch name", input.get("name").and_then(Value::as_str))?;
                strings(&["switch", name])
            }
            "delete" => {
                let name = safe_name("branch name", input.get("name").and_then(Value::as_str))?;
                let flag = if input.get("force").and_then(Value::as_bool).unwrap_or(false) { "-D" } else { "-d" };
                strings(&["branch", flag, "--", name])
            }
            "rename" => {
                let name = safe_name("branch name", input.get("name").and_then(Value::as_str))?;
                let new_name = safe_name("new branch name", input.get("new_name").and_then(Value::as_str))?;
                strings(&["branch", "-m", name, new_name])
            }
            other => return Err(ToolError::InvalidArgs(format!("unknown branch action `{other}`"))),
        };
        match run_git(ctx, &args).await {
            Ok(output) => {
                let content = if action == "list" {
                    let branches = crate::git_ops::parse_branches(&output);
                    text(
                        json!({"count": branches.len(), "branches": branches.iter().map(|branch| json!({
                        "name": branch.name,
                        "current": branch.current,
                        "upstream": branch.upstream,
                        "ahead": branch.ahead,
                        "behind": branch.behind,
                    })).collect::<Vec<_>>()}),
                    )
                } else {
                    format!("git branch {action}: {}", output.trim())
                };
                Ok(git_output("git branch", content, None))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_branch", message)),
        }
    }
}

pub struct GitStageTool;

#[async_trait::async_trait]
impl Tool for GitStageTool {
    fn name(&self) -> &str {
        "git_stage"
    }

    fn description(&self) -> &str {
        "Stage or unstage files, or stage/unstage a single unified-diff hunk"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["stage", "unstage"]},
                "paths": {"type": "array", "items": {"type": "string"}},
                "hunk": {"type": "string", "description": "Unified diff hunk to apply to the index"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("stage");
        if let Some(hunk) = input.get("hunk").and_then(Value::as_str) {
            let mut args = strings(&["apply", "--cached", "--whitespace=nowarn"]);
            if action == "unstage" {
                args.push("--reverse".to_string());
            }
            args.push("-".to_string());
            return match run_git_with_input(ctx, &args, Some(hunk)).await {
                Ok(_) => Ok(git_output(
                    "git stage hunk",
                    format!("{action} hunk applied"),
                    None,
                )),
                Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_stage", message)),
            };
        }
        let paths: Vec<String> = input
            .get("paths")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if paths.is_empty() {
            return Err(ToolError::InvalidArgs(
                "paths or hunk is required".to_string(),
            ));
        }
        let mut validated = Vec::new();
        for path in paths {
            let (path, _) = validate_path_arg(ctx, &path)?;
            validated.push(path);
        }
        let mut args = if action == "unstage" {
            strings(&["restore", "--staged", "--"])
        } else {
            strings(&["add", "--"])
        };
        args.extend(validated);
        match run_git(ctx, &args).await {
            Ok(_) => Ok(git_output("git stage", format!("{action} complete"), None)),
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_stage", message)),
        }
    }
}

pub struct GitCommitTool;

#[async_trait::async_trait]
impl Tool for GitCommitTool {
    fn name(&self) -> &str {
        "git_commit"
    }

    fn description(&self) -> &str {
        "Commit staged changes, optionally amending the last commit; generates a house-style message when omitted"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "message": {"type": "string"},
                "amend": {"type": "boolean"},
                "all": {"type": "boolean"},
                "allow_empty": {"type": "boolean"},
                "allow_secrets": {"type": "boolean"},
                "scan": {"type": "boolean"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let amend = input.get("amend").and_then(Value::as_bool).unwrap_or(false);
        let all = input.get("all").and_then(Value::as_bool).unwrap_or(false);
        let allow_secrets = input
            .get("allow_secrets")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let scan_secrets = input.get("scan").and_then(Value::as_bool).unwrap_or(true);
        if scan_secrets && !allow_secrets {
            let report = match crate::commit::scan_staged_or_all(workspace_root(ctx), all) {
                Ok(report) => report,
                Err(message) => {
                    return Ok(ToolOutput::error(ToolKind::Other, "git_commit", message));
                }
            };
            if !report.clean() {
                return Ok(ToolOutput::error(
                    ToolKind::Other,
                    "git_commit",
                    format!(
                        "commit blocked: {} potential secret(s)\n{}",
                        report.findings.len(),
                        crate::commit::format_secret_scan(&report)
                    ),
                ));
            }
        }
        let message = match input
            .get("message")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(message) => message.to_string(),
            None => {
                let entries = crate::git_ops::status(workspace_root(ctx))
                    .map(|report| report.entries)
                    .unwrap_or_default();
                let staged: Vec<crate::git_ops::GitStatusEntry> = entries
                    .into_iter()
                    .filter(|entry| {
                        entry.staged() || input.get("all").and_then(Value::as_bool).unwrap_or(false)
                    })
                    .collect();
                crate::git_ops::suggest_commit_message(&staged, amend)
            }
        };
        if message.starts_with('-') || message.contains('\0') {
            return Err(ToolError::InvalidArgs("invalid commit message".to_string()));
        }
        let mut args = strings(&["commit", "-m"]);
        args.push(message);
        if amend {
            args.push("--amend".to_string());
        }
        if input.get("all").and_then(Value::as_bool).unwrap_or(false) {
            args.push("-a".to_string());
        }
        if input
            .get("allow_empty")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            args.push("--allow-empty".to_string());
        }
        match run_git(ctx, &args).await {
            Ok(output) => Ok(git_output("git commit", output.trim().to_string(), None)),
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_commit", message)),
        }
    }
}

pub struct GitStashTool;

#[async_trait::async_trait]
impl Tool for GitStashTool {
    fn name(&self) -> &str {
        "git_stash"
    }

    fn description(&self) -> &str {
        "List, push, pop, apply, drop, or clear git stashes"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "push", "pop", "apply", "drop", "clear"]},
                "message": {"type": "string"},
                "index": {"type": "integer"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let index = input.get("index").and_then(Value::as_u64).unwrap_or(0);
        let args: Vec<String> = match action {
            "list" => strings(&["stash", "list"]),
            "push" => {
                let mut args = strings(&["stash", "push"]);
                if let Some(message) = input
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                {
                    args.push("-m".to_string());
                    args.push(message.to_string());
                }
                args
            }
            "pop" => vec![
                "stash".to_string(),
                "pop".to_string(),
                format!("stash@{{{index}}}"),
            ],
            "apply" => vec![
                "stash".to_string(),
                "apply".to_string(),
                format!("stash@{{{index}}}"),
            ],
            "drop" => vec![
                "stash".to_string(),
                "drop".to_string(),
                format!("stash@{{{index}}}"),
            ],
            "clear" => strings(&["stash", "clear"]),
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown stash action `{other}`"
                )))
            }
        };
        match run_git(ctx, &args).await {
            Ok(output) => {
                let content = if action == "list" {
                    let entries = crate::git_ops::parse_stash_list(&output);
                    text(
                        json!({"count": entries.len(), "entries": entries.iter().map(|entry| json!({"index": entry.index, "message": entry.message})).collect::<Vec<_>>()}),
                    )
                } else {
                    output.trim().to_string()
                };
                Ok(git_output("git stash", content, None))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_stash", message)),
        }
    }
}

pub struct GitResetTool;

#[async_trait::async_trait]
impl Tool for GitResetTool {
    fn name(&self) -> &str {
        "git_reset"
    }

    fn description(&self) -> &str {
        "Reset commits or restore staged/working-tree paths"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["soft", "mixed", "hard", "restore-staged", "restore-worktree"]},
                "target": {"type": "string", "description": "Revision or path for reset/restore"},
                "paths": {"type": "array", "items": {"type": "string"}}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("mixed");
        let target = input
            .get("target")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let paths: Vec<String> = input
            .get("paths")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let args: Vec<String> = match action {
            "soft" | "mixed" | "hard" => {
                let target = target.unwrap_or("HEAD");
                if target.starts_with('-') {
                    return Err(ToolError::InvalidArgs("invalid reset target".to_string()));
                }
                vec![
                    "reset".to_string(),
                    format!("--{action}"),
                    target.to_string(),
                ]
            }
            "restore-staged" | "restore-worktree" => {
                if paths.is_empty() {
                    return Err(ToolError::InvalidArgs("paths is required".to_string()));
                }
                let mut validation = Vec::new();
                for path in paths {
                    let (path, _) = validate_path_arg(ctx, &path)?;
                    validation.push(path);
                }
                let mut args = if action == "restore-staged" {
                    strings(&["restore", "--staged", "--"])
                } else {
                    strings(&["restore", "--"])
                };
                args.extend(validation);
                args
            }
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown reset action `{other}`"
                )))
            }
        };
        match run_git(ctx, &args).await {
            Ok(output) => Ok(git_output("git reset", output.trim().to_string(), None)),
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_reset", message)),
        }
    }
}

pub struct GitTagTool;

#[async_trait::async_trait]
impl Tool for GitTagTool {
    fn name(&self) -> &str {
        "git_tag"
    }

    fn description(&self) -> &str {
        "List, create, or delete git tags"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "create", "delete"]},
                "name": {"type": "string"},
                "message": {"type": "string"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let args: Vec<String> = match action {
            "list" => strings(&["tag", "--list"]),
            "create" => {
                let name = safe_name("tag name", input.get("name").and_then(Value::as_str))?;
                if let Some(message) = input
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|value| !value.trim().is_empty())
                {
                    vec![
                        "tag".to_string(),
                        "-a".to_string(),
                        name.to_string(),
                        "-m".to_string(),
                        message.to_string(),
                    ]
                } else {
                    strings(&["tag", name])
                }
            }
            "delete" => {
                let name = safe_name("tag name", input.get("name").and_then(Value::as_str))?;
                strings(&["tag", "-d", name])
            }
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown tag action `{other}`"
                )))
            }
        };
        match run_git(ctx, &args).await {
            Ok(output) => Ok(git_output("git tag", output.trim().to_string(), None)),
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_tag", message)),
        }
    }
}

pub struct GitRemoteTool;

#[async_trait::async_trait]
impl Tool for GitRemoteTool {
    fn name(&self) -> &str {
        "git_remote"
    }

    fn description(&self) -> &str {
        "List, add, remove, or rename git remotes"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "add", "remove", "rename"]},
                "name": {"type": "string"},
                "url": {"type": "string"},
                "new_name": {"type": "string"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let args: Vec<String> = match action {
            "list" => strings(&["remote", "-v"]),
            "add" => {
                let name = safe_name("remote name", input.get("name").and_then(Value::as_str))?;
                let url = safe_name("remote url", input.get("url").and_then(Value::as_str))?;
                strings(&["remote", "add", name, url])
            }
            "remove" => {
                let name = safe_name("remote name", input.get("name").and_then(Value::as_str))?;
                strings(&["remote", "remove", name])
            }
            "rename" => {
                let name = safe_name("remote name", input.get("name").and_then(Value::as_str))?;
                let new_name = safe_name(
                    "new remote name",
                    input.get("new_name").and_then(Value::as_str),
                )?;
                strings(&["remote", "rename", name, new_name])
            }
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown remote action `{other}`"
                )))
            }
        };
        match run_git(ctx, &args).await {
            Ok(output) => {
                let content = if action == "list" {
                    let remotes = crate::git_ops::remotes(workspace_root(ctx)).unwrap_or_default();
                    text(
                        json!({"count": remotes.len(), "remotes": remotes.iter().map(|remote| json!({"name": remote.name, "url": remote.url})).collect::<Vec<_>>()}),
                    )
                } else {
                    output.trim().to_string()
                };
                Ok(git_output("git remote", content, None))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_remote", message)),
        }
    }
}

pub struct GitSyncTool;

#[async_trait::async_trait]
impl Tool for GitSyncTool {
    fn name(&self) -> &str {
        "git_sync"
    }

    fn description(&self) -> &str {
        "Fetch, pull, or push changes with a remote"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["fetch", "pull", "push"]},
                "remote": {"type": "string"},
                "branch": {"type": "string"},
                "set_upstream": {"type": "boolean"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("fetch");
        let mut args = vec![action.to_string()];
        if let Some(remote) = input
            .get("remote")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            args.push(safe_name("remote", Some(remote))?.to_string());
        }
        if let Some(branch) = input
            .get("branch")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            let branch = safe_name("branch", Some(branch))?;
            if branch.starts_with('+') || branch.contains(':') {
                return Err(ToolError::InvalidArgs(format!(
                    "invalid branch `{branch}`: refspec syntax is not allowed"
                )));
            }
            args.push(branch.to_string());
        }
        if action == "push"
            && input
                .get("set_upstream")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            args.push("-u".to_string());
        }
        match run_git(ctx, &args).await {
            Ok(output) => Ok(git_output("git sync", output.trim().to_string(), None)),
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_sync", message)),
        }
    }
}

pub struct GitMergeTool;

#[async_trait::async_trait]
impl Tool for GitMergeTool {
    fn name(&self) -> &str {
        "git_merge"
    }

    fn description(&self) -> &str {
        "Merge a branch, abort a merge, or report merge conflicts"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["merge", "abort", "status"]},
                "branch": {"type": "string"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("status");
        let root = workspace_root(ctx);
        let args: Vec<String> = match action {
            "merge" => {
                let branch = safe_name("branch", input.get("branch").and_then(Value::as_str))?;
                strings(&["merge", "--no-edit", branch])
            }
            "abort" => strings(&["merge", "--abort"]),
            "status" => strings(&["status", "--short"]),
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown merge action `{other}`"
                )))
            }
        };
        let conflict = crate::git_ops::conflict_report(root);
        match run_git(ctx, &args).await {
            Ok(output) => {
                let payload = json!({
                    "ok": true,
                    "output": output.trim(),
                    "conflicts": conflict.conflicts,
                    "operation": conflict.operation,
                });
                Ok(git_output("git merge", text(payload), None))
            }
            Err(message) => {
                let payload = json!({
                    "ok": false,
                    "message": message,
                    "compiling": false,
                    "conflicts": conflict.conflicts,
                    "operation": conflict.operation,
                });
                Ok(git_output(
                    "git merge",
                    text(payload),
                    Some("merge conflict".to_string()),
                ))
            }
        }
    }
}

pub struct GitRebaseTool;

#[async_trait::async_trait]
impl Tool for GitRebaseTool {
    fn name(&self) -> &str {
        "git_rebase"
    }

    fn description(&self) -> &str {
        "Rebase onto a branch, continue, abort, or report rebase conflicts"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["rebase", "continue", "abort", "status"]},
                "onto": {"type": "string"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("status");
        let root = workspace_root(ctx);
        let args: Vec<String> = match action {
            "rebase" => {
                let onto = safe_name("onto", input.get("onto").and_then(Value::as_str))?;
                strings(&["rebase", onto])
            }
            "continue" => strings(&["rebase", "--continue"]),
            "abort" => strings(&["rebase", "--abort"]),
            "status" => strings(&["status", "--short"]),
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown rebase action `{other}`"
                )))
            }
        };
        let conflict = crate::git_ops::conflict_report(root);
        match run_git(ctx, &args).await {
            Ok(output) => {
                let payload = json!({
                    "ok": true,
                    "output": output.trim(),
                    "conflicts": conflict.conflicts,
                    "operation": conflict.operation,
                });
                Ok(git_output("git rebase", text(payload), None))
            }
            Err(message) => {
                let payload = json!({
                    "ok": false,
                    "message": message,
                    "conflicts": conflict.conflicts,
                    "operation": conflict.operation,
                });
                Ok(git_output(
                    "git rebase",
                    text(payload),
                    Some("rebase conflict".to_string()),
                ))
            }
        }
    }
}

pub struct GitWorktreeTool;

#[async_trait::async_trait]
impl Tool for GitWorktreeTool {
    fn name(&self) -> &str {
        "git_worktree"
    }

    fn description(&self) -> &str {
        "List, create, or remove git worktrees"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {"type": "string", "enum": ["list", "add", "remove"]},
                "path": {"type": "string"},
                "branch": {"type": "string"}
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let args: Vec<String> = match action {
            "list" => strings(&["worktree", "list", "--porcelain"]),
            "add" => {
                let (path, _) = validate_path_arg(
                    ctx,
                    input.get("path").and_then(Value::as_str).unwrap_or(""),
                )?;
                let mut args = strings(&["worktree", "add"]);
                args.push(path);
                if let Some(branch) = input
                    .get("branch")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                {
                    args.push(safe_name("branch", Some(branch))?.to_string());
                }
                args
            }
            "remove" => {
                let (path, _) = validate_path_arg(
                    ctx,
                    input.get("path").and_then(Value::as_str).unwrap_or(""),
                )?;
                strings(&["worktree", "remove", &path])
            }
            other => {
                return Err(ToolError::InvalidArgs(format!(
                    "unknown worktree action `{other}`"
                )))
            }
        };
        match run_git(ctx, &args).await {
            Ok(output) => {
                let content = if action == "list" {
                    let worktrees = crate::git_ops::parse_worktrees(&output);
                    text(
                        json!({"count": worktrees.len(), "worktrees": worktrees.iter().map(|worktree| json!({
                        "path": worktree.path,
                        "head": worktree.head,
                        "branch": worktree.branch,
                        "detached": worktree.detached,
                        "bare": worktree.bare,
                    })).collect::<Vec<_>>()}),
                    )
                } else {
                    output.trim().to_string()
                };
                Ok(git_output("git worktree", content, None))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_worktree", message)),
        }
    }
}

pub struct GitPrTool;

#[async_trait::async_trait]
impl Tool for GitPrTool {
    fn name(&self) -> &str {
        "git_pr"
    }

    fn description(&self) -> &str {
        "Create a pull request with the gh CLI when it is available"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "body": {"type": "string"},
                "base": {"type": "string"},
                "draft": {"type": "boolean"}
            },
            "required": ["title"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let title = input
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| ToolError::InvalidArgs("title is required".to_string()))?;
        let mut args = vec![
            "pr".to_string(),
            "create".to_string(),
            "--title".to_string(),
            title.to_string(),
        ];
        if let Some(body) = input
            .get("body")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty())
        {
            args.push("--body".to_string());
            args.push(body.to_string());
        }
        if let Some(base) = input
            .get("base")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            args.push("--base".to_string());
            args.push(base.to_string());
        }
        if input.get("draft").and_then(Value::as_bool).unwrap_or(false) {
            args.push("--draft".to_string());
        }
        let mut command = tokio::process::Command::new("gh");
        command
            .args(&args)
            .current_dir(workspace_root(ctx))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let output =
            match tokio::time::timeout(Duration::from_millis(GIT_TIMEOUT_MS), command.output())
                .await
            {
                Ok(Ok(output)) => output,
                Ok(Err(err)) => {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "git_pr",
                        format!("gh failed to start: {err}"),
                    ))
                }
                Err(_) => {
                    return Ok(ToolOutput::error(
                        ToolKind::Other,
                        "git_pr",
                        "gh command timed out".to_string(),
                    ))
                }
            };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let message = if stderr.is_empty() { stdout } else { stderr };
            return Ok(ToolOutput::error(ToolKind::Other, "git_pr", message));
        }
        Ok(git_output(
            "git pr",
            String::from_utf8_lossy(&output.stdout).trim().to_string(),
            None,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .output()
            .expect("git available");
        assert!(
            status.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&status.stderr)
        );
    }

    fn temp_repo(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-git-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.name", "Test User"]);
        git(&dir, &["config", "user.email", "test@example.com"]);
        fs::write(dir.join("file.txt"), "first\n").unwrap();
        git(&dir, &["add", "file.txt"]);
        git(&dir, &["commit", "-q", "-m", "Initial commit"]);
        dir
    }

    #[tokio::test]
    async fn structured_diff_reports_files_hunks_and_counts() {
        let dir = temp_repo("structured-diff");
        fs::write(dir.join("file.txt"), "changed\nsecond\n").unwrap();
        fs::write(dir.join("added.txt"), "new file\n").unwrap();
        git(&dir, &["add", "-A"]);
        let ctx = ToolContext::new(&dir);
        let output = GitDiffTool
            .execute(json!({"structured": true, "staged": true}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        let payload: Value = serde_json::from_str(&output.content).unwrap();
        assert_eq!(payload["stats"]["files"], 2);
        let files = payload["files"].as_array().unwrap();
        let changed = files
            .iter()
            .find(|file| file["path"] == "file.txt")
            .expect("file.txt in diff");
        assert_eq!(changed["status"], "modified");
        assert_eq!(changed["additions"], 2);
        assert_eq!(changed["deletions"], 1);
        let hunk = &changed["hunks"][0];
        assert_eq!(hunk["old_start"], 1);
        assert_eq!(hunk["new_start"], 1);
        let lines = hunk["lines"].as_array().unwrap();
        assert!(lines.iter().any(|line| line == "+changed"));
        assert!(lines.iter().any(|line| line == "+second"));
        assert!(lines.iter().any(|line| line == "-first"));
        let added = files
            .iter()
            .find(|file| file["path"] == "added.txt")
            .expect("added.txt in diff");
        assert_eq!(added["status"], "added");
        assert_eq!(added["additions"], 1);
        assert_eq!(payload["stats"]["additions"], 3);
        assert_eq!(payload["stats"]["deletions"], 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn git_log_reports_email_body_and_changed_files() {
        let dir = temp_repo("log-files");
        fs::write(dir.join("file.txt"), "second\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(
            &dir,
            &["commit", "-q", "-m", "Second commit", "-m", "Body line"],
        );
        let ctx = ToolContext::new(&dir);
        let output = GitLogTool
            .execute(json!({"n": 5, "files": true}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        let payload: Value = serde_json::from_str(&output.content).unwrap();
        let commits = payload["commits"].as_array().unwrap();
        assert_eq!(commits.len(), 2);
        let latest = &commits[0];
        assert_eq!(latest["subject"], "Second commit");
        assert_eq!(latest["author"], "Test User");
        assert_eq!(latest["email"], "test@example.com");
        assert_eq!(latest["body"], "Body line");
        let files = latest["files"].as_array().unwrap();
        assert!(files.iter().any(|file| file == "file.txt"));
        let filtered = GitLogTool
            .execute(json!({"n": 5, "author": "nobody"}), &ctx)
            .await
            .unwrap();
        let filtered: Value = serde_json::from_str(&filtered.content).unwrap();
        assert_eq!(filtered["count"], 0);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn sync_rejects_refspec_branch_arguments() {
        let dir = temp_repo("sync-refspec");
        let ctx = ToolContext::new(&dir);
        let error = GitSyncTool
            .execute(
                json!({"action": "push", "remote": "origin", "branch": ":main"}),
                &ctx,
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("refspec"), "{error}");
        let error = GitSyncTool
            .execute(json!({"action": "push", "branch": "+main"}), &ctx)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("refspec"), "{error}");
    }

    #[tokio::test]
    async fn worktree_paths_must_stay_inside_the_workspace() {
        let dir = temp_repo("worktree");
        let ctx = ToolContext::new(&dir);
        let error = GitWorktreeTool
            .execute(json!({"action": "add", "path": "../escape"}), &ctx)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("inside the workspace"),
            "{error}"
        );
        let added = GitWorktreeTool
            .execute(json!({"action": "add", "path": "wt-dir"}), &ctx)
            .await
            .unwrap();
        assert!(!added.is_error, "{}", added.content);
        let removed = GitWorktreeTool
            .execute(json!({"action": "remove", "path": "wt-dir"}), &ctx)
            .await
            .unwrap();
        assert!(!removed.is_error, "{}", removed.content);
    }

    #[tokio::test]
    async fn status_diff_log_work_in_temp_repo() {
        let dir = temp_repo("tools");
        fs::write(dir.join("file.txt"), "first\nsecond\n").unwrap();
        fs::write(dir.join("new.txt"), "new\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let status = GitStatusTool.execute(json!({}), &ctx).await.unwrap();
        assert!(!status.is_error);
        assert!(status.content.contains("file.txt"));
        assert!(status.content.contains("new.txt"));
        assert!(status.content.contains("worktree_status"));
        let diff = GitDiffTool
            .execute(json!({"path": "file.txt"}), &ctx)
            .await
            .unwrap();
        assert!(!diff.is_error);
        assert!(diff.content.contains("+second"));
        assert!(diff.display.diff.is_some());
        let log = GitLogTool.execute(json!({"n": 5}), &ctx).await.unwrap();
        assert!(!log.is_error);
        assert!(log.content.contains("Initial commit"));
        assert!(log.content.contains("Test User"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_paths_outside_workspace() {
        let dir = temp_repo("escape");
        let ctx = ToolContext::new(&dir);
        let parent = GitDiffTool
            .execute(json!({"path": "../outside"}), &ctx)
            .await;
        assert!(matches!(parent, Err(ToolError::InvalidArgs(_))));
        let absolute = GitDiffTool
            .execute(json!({"path": "/etc/passwd"}), &ctx)
            .await;
        assert!(matches!(absolute, Err(ToolError::InvalidArgs(_))));
        let flag = GitDiffTool
            .execute(json!({"path": "--output=/tmp/x"}), &ctx)
            .await;
        assert!(matches!(flag, Err(ToolError::InvalidArgs(_))));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn branch_stage_commit_stash_tag_and_blame_work() {
        let dir = temp_repo("advanced");
        let ctx = ToolContext::new(&dir);
        let branch = GitBranchTool
            .execute(json!({"action": "create", "name": "feature"}), &ctx)
            .await
            .unwrap();
        assert!(!branch.is_error);
        let switched = GitBranchTool
            .execute(json!({"action": "switch", "name": "feature"}), &ctx)
            .await
            .unwrap();
        assert!(!switched.is_error);
        fs::write(dir.join("new.txt"), "new\n").unwrap();
        let staged = GitStageTool
            .execute(json!({"action": "stage", "paths": ["new.txt"]}), &ctx)
            .await
            .unwrap();
        assert!(!staged.is_error);
        let committed = GitCommitTool.execute(json!({}), &ctx).await.unwrap();
        assert!(!committed.is_error);
        assert!(committed.content.contains("Added new.txt"));
        let blame = GitBlameTool
            .execute(json!({"path": "new.txt"}), &ctx)
            .await
            .unwrap();
        assert!(!blame.is_error);
        assert!(blame.content.contains("new.txt") || blame.content.contains("new"));
        fs::write(dir.join("new.txt"), "changed\n").unwrap();
        let stash = GitStashTool
            .execute(json!({"action": "push", "message": "wip"}), &ctx)
            .await
            .unwrap();
        assert!(!stash.is_error);
        let list = GitStashTool
            .execute(json!({"action": "list"}), &ctx)
            .await
            .unwrap();
        assert!(list.content.contains("wip"));
        let pop = GitStashTool
            .execute(json!({"action": "pop"}), &ctx)
            .await
            .unwrap();
        assert!(!pop.is_error);
        let tag = GitTagTool
            .execute(json!({"action": "create", "name": "v1"}), &ctx)
            .await
            .unwrap();
        assert!(!tag.is_error);
        let tags = GitTagTool
            .execute(json!({"action": "list"}), &ctx)
            .await
            .unwrap();
        assert!(tags.content.contains("v1"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn porcelain_parses_status_codes() {
        let entries = parse_porcelain(" M file.txt\n?? new.txt\nA  added.txt\n");
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].path, "file.txt");
        assert_eq!(entries[0].worktree_status, "M");
        assert_eq!(entries[1].status, "??");
        assert_eq!(entries[2].index_status, "A");
    }
}
