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
    let cwd = match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root().to_path_buf(),
        None => ctx.cwd.clone(),
    };
    let mut command = tokio::process::Command::new("git");
    command
        .args(args)
        .current_dir(&cwd)
        .stdin(Stdio::null())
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
    let output = match tokio::time::timeout(
        Duration::from_millis(GIT_TIMEOUT_MS),
        command.output(),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(format!("git failed to start: {err}")),
        Err(_) => return Err("git command timed out".to_string()),
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let message = if stderr.is_empty() { stdout } else { stderr };
        return Err(if message.is_empty() {
            format!("git exited with status {}", output.status.code().unwrap_or(-1))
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
        return Err(ToolError::InvalidArgs("path contains a NUL byte".to_string()));
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        return Err(ToolError::InvalidArgs(
            "path must be relative to the workspace".to_string(),
        ));
    }
    if candidate
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
    {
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
        let index = line.chars().nth(0).unwrap_or(' ');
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
        let output = match run_git(ctx, &["status".to_string(), "--porcelain=v1".to_string()]).await {
            Ok(output) => output,
            Err(message) => {
                return Ok(ToolOutput::error(ToolKind::Other, "git_status", message));
            }
        };
        let entries = parse_porcelain(&output);
        let payload = json!({
            "clean": entries.is_empty(),
            "count": entries.len(),
            "entries": entries.iter().map(|entry| json!({
                "path": entry.path,
                "index_status": entry.index_status,
                "worktree_status": entry.worktree_status,
                "status": entry.status,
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
        "Show a size-capped unified git diff, optionally scoped to a path or staged changes"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {"type": "string", "description": "Optional relative path to diff"},
                "staged": {"type": "boolean", "description": "Show staged changes instead of working tree"}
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
        let truncated = truncate_output(&output, MAX_DIFF_CHARS);
        let mut display = ToolDisplay::new(
            ToolKind::Other,
            if staged { "git diff --staged" } else { "git diff" },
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
        "Show the most recent git commits with hash, author, date, and subject"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "n": {"type": "integer", "description": "Number of commits (default 10, max 100)"}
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
        let args = vec![
            "log".to_string(),
            format!("-{n}"),
            "--pretty=format:%H%x1f%an%x1f%aI%x1f%s".to_string(),
        ];
        let output = match run_git(ctx, &args).await {
            Ok(output) => output,
            Err(message) => {
                return Ok(ToolOutput::error(ToolKind::Other, "git_log", message));
            }
        };
        let mut commits = Vec::new();
        for line in output.lines() {
            let fields: Vec<&str> = line.split('\u{1f}').collect();
            if fields.len() < 4 {
                continue;
            }
            commits.push(json!({
                "hash": fields[0],
                "author": fields[1],
                "date": fields[2],
                "subject": fields[3],
            }));
        }
        let payload = json!({"count": commits.len(), "commits": commits});
        let content = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
        let preview = format!("{} commit{}", commits.len(), if commits.len() == 1 { "" } else { "s" });
        Ok(ToolOutput::new(
            content,
            ToolDisplay::new(ToolKind::Other, "git log").with_preview(preview),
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
    async fn status_diff_log_work_in_temp_repo() {
        let dir = temp_repo("tools");
        fs::write(dir.join("file.txt"), "first\nsecond\n").unwrap();
        fs::write(dir.join("new.txt"), "new\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let status = GitStatusTool
            .execute(json!({}), &ctx)
            .await
            .unwrap();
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
        let log = GitLogTool
            .execute(json!({"n": 5}), &ctx)
            .await
            .unwrap();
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
