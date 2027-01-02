use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::first_lines;

pub(crate) struct PatchFile {
    pub(crate) old_path: Option<String>,
    pub(crate) new_path: Option<String>,
    pub(crate) hunks: Vec<Hunk>,
}

pub(crate) struct Hunk {
    pub(crate) old_start: usize,
    pub(crate) lines: Vec<HunkLine>,
    pub(crate) no_trailing_newline: bool,
}

pub(crate) enum HunkLine {
    Context(String),
    Remove(String),
    Add(String),
}

pub struct ApplyPatchTool;

fn parse_patch_path(raw: &str) -> Option<String> {
    let path = raw.split('\t').next().unwrap_or(raw).trim();
    if path == "/dev/null" || path.is_empty() {
        return None;
    }
    let stripped = path
        .strip_prefix("a/")
        .or_else(|| path.strip_prefix("b/"))
        .unwrap_or(path);
    Some(stripped.to_string())
}

fn parse_hunk_header(line: &str) -> Result<(usize, usize, usize, usize), String> {
    let body = line
        .strip_prefix("@@ ")
        .ok_or_else(|| format!("invalid hunk header: {line}"))?;
    let body = body
        .split(" @@")
        .next()
        .ok_or_else(|| format!("invalid hunk header: {line}"))?;
    let mut parts = body.split_whitespace();
    let old = parts
        .next()
        .and_then(|part| part.strip_prefix('-'))
        .ok_or_else(|| format!("invalid hunk header: {line}"))?;
    let new = parts
        .next()
        .and_then(|part| part.strip_prefix('+'))
        .ok_or_else(|| format!("invalid hunk header: {line}"))?;
    let (old_start, old_count) = parse_range(old)?;
    let (new_start, new_count) = parse_range(new)?;
    Ok((old_start, old_count, new_start, new_count))
}

fn parse_range(raw: &str) -> Result<(usize, usize), String> {
    let mut parts = raw.split(',');
    let start = parts
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or_else(|| format!("invalid range: {raw}"))?;
    let count = match parts.next() {
        Some(value) => value
            .parse::<usize>()
            .map_err(|_| format!("invalid range: {raw}"))?,
        None => 1,
    };
    Ok((start, count))
}

pub(crate) fn parse_patch(text: &str) -> Result<Vec<PatchFile>, String> {
    let raw_lines: Vec<&str> = text.lines().collect();
    let mut files = Vec::new();
    let mut seen_paths: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < raw_lines.len() {
        let line = raw_lines[index];
        if line.starts_with("diff --git ") || line.starts_with("index ") {
            index += 1;
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            let old_path = parse_patch_path(rest);
            index += 1;
            if index >= raw_lines.len() || !raw_lines[index].starts_with("+++ ") {
                return Err("expected +++ header".to_string());
            }
            let new_path = parse_patch_path(&raw_lines[index][4..]);
            index += 1;
            let mut hunks = Vec::new();
            while index < raw_lines.len() && raw_lines[index].starts_with("@@ ") {
                let (old_start, old_count, _new_start, new_count) =
                    parse_hunk_header(raw_lines[index])?;
                index += 1;
                let mut lines = Vec::new();
                let mut old_seen = 0usize;
                let mut new_seen = 0usize;
                let mut no_trailing_newline = false;
                let mut last_new_side = false;
                while index < raw_lines.len() {
                    let hunk_line = raw_lines[index];
                    let counts_done = old_seen >= old_count && new_seen >= new_count;
                    if hunk_line.starts_with("@@ ") || hunk_line.starts_with("diff --git ") {
                        break;
                    }
                    if counts_done && !hunk_line.starts_with('\\') {
                        break;
                    }
                    if hunk_line.starts_with('\\') {
                        if last_new_side {
                            no_trailing_newline = true;
                        }
                        index += 1;
                        continue;
                    }
                    if let Some(rest) = hunk_line.strip_prefix('+') {
                        lines.push(HunkLine::Add(rest.to_string()));
                        new_seen += 1;
                        last_new_side = true;
                    } else if let Some(rest) = hunk_line.strip_prefix('-') {
                        lines.push(HunkLine::Remove(rest.to_string()));
                        old_seen += 1;
                        last_new_side = false;
                    } else if let Some(rest) = hunk_line.strip_prefix(' ') {
                        lines.push(HunkLine::Context(rest.to_string()));
                        old_seen += 1;
                        new_seen += 1;
                        last_new_side = true;
                    } else if hunk_line.is_empty() {
                        lines.push(HunkLine::Context(String::new()));
                        old_seen += 1;
                        new_seen += 1;
                        last_new_side = true;
                    } else {
                        return Err(format!("invalid hunk line: {hunk_line}"));
                    }
                    index += 1;
                }
                if old_seen != old_count || new_seen != new_count {
                    return Err(format!(
                        "hunk line counts do not match header (-{old_count} +{new_count})"
                    ));
                }
                hunks.push(Hunk {
                    old_start,
                    lines,
                    no_trailing_newline,
                });
            }
            if hunks.is_empty() && old_path.is_some() && new_path.is_some() {
                return Err("file section has no hunks".to_string());
            }
            let target = new_path.clone().or_else(|| old_path.clone());
            if let Some(target) = target {
                if seen_paths.contains(&target) {
                    return Err(format!(
                        "patch touches {target} more than once; split it into separate patches"
                    ));
                }
                seen_paths.push(target);
            }
            files.push(PatchFile {
                old_path,
                new_path,
                hunks,
            });
        } else if line.trim().is_empty() {
            index += 1;
        } else {
            return Err(format!("unexpected patch line: {line}"));
        }
    }
    if files.is_empty() {
        return Err("patch contains no file sections".to_string());
    }
    Ok(files)
}

pub(crate) fn apply_hunks(
    content: &str,
    hunks: &[Hunk],
    force_trailing_newline: bool,
) -> Result<String, String> {
    let mut had_trailing = content.ends_with('\n') || content.is_empty() || force_trailing_newline;
    let mut delta: i64 = 0;
    let ending = if uses_crlf(content) { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = if content.is_empty() {
        Vec::new()
    } else {
        content
            .strip_suffix('\n')
            .unwrap_or(content)
            .split('\n')
            .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
            .collect()
    };
    for hunk in hunks {
        let expected: Vec<String> = hunk
            .lines
            .iter()
            .filter_map(|line| match line {
                HunkLine::Context(value) | HunkLine::Remove(value) => Some(value.clone()),
                HunkLine::Add(_) => None,
            })
            .collect();
        let replacement: Vec<String> = hunk
            .lines
            .iter()
            .filter_map(|line| match line {
                HunkLine::Context(value) | HunkLine::Add(value) => Some(value.clone()),
                HunkLine::Remove(_) => None,
            })
            .collect();
        let preferred = if expected.is_empty() {
            (hunk.old_start as i64 + delta).max(0) as usize
        } else {
            (hunk.old_start as i64 - 1 + delta).max(0) as usize
        };
        let position = if expected.is_empty() {
            if preferred > lines.len() {
                None
            } else {
                Some(preferred)
            }
        } else if expected.len() > lines.len() {
            None
        } else {
            let max_start = lines.len() - expected.len();
            let mut order: Vec<usize> = Vec::new();
            if preferred <= max_start {
                order.push(preferred);
            }
            for candidate in 0..=max_start {
                if candidate != preferred {
                    order.push(candidate);
                }
            }
            order
                .into_iter()
                .find(|start| lines[*start..*start + expected.len()] == expected[..])
        };
        let start = position.ok_or_else(|| "hunk context not found".to_string())?;
        let ends_at_eof = start + expected.len() == lines.len();
        let keeps_last_line = !replacement.is_empty();
        delta += replacement.len() as i64 - expected.len() as i64;
        lines.splice(start..start + expected.len(), replacement);
        if ends_at_eof {
            had_trailing = !hunk.no_trailing_newline && keeps_last_line;
        } else if hunk.no_trailing_newline {
            had_trailing = false;
        }
    }
    let mut result = lines.join(ending);
    if had_trailing && !result.is_empty() {
        result.push_str(ending);
    }
    Ok(result)
}

fn uses_crlf(content: &str) -> bool {
    let crlf = content.matches("\r\n").count();
    let newlines = content.matches('\n').count();
    crlf > 0 && crlf * 2 >= newlines
}

enum PlannedFile {
    Add {
        resolved: PathBuf,
        label: String,
        content: String,
        overwritten: Option<Vec<u8>>,
    },
    Delete {
        resolved: PathBuf,
        label: String,
        original: String,
    },
    Update {
        old_resolved: PathBuf,
        new_resolved: PathBuf,
        label: String,
        content: String,
        original: String,
        overwritten: Option<Vec<u8>>,
    },
}

fn plan_file(file: &PatchFile, ctx: &ToolContext, force: bool) -> Result<PlannedFile, ToolError> {
    match (&file.old_path, &file.new_path) {
        (None, Some(new_path)) => {
            let resolved = ctx.check_path(new_path, PathMode::Write)?;
            if !force && resolved.is_file() {
                return Err(ToolError::Other(format!(
                    "{new_path}: file already exists (add target)"
                )));
            }
            let content = apply_hunks("", &file.hunks, true).map_err(ToolError::InvalidArgs)?;
            let overwritten = if resolved.is_file() {
                tipple_sandbox::read_file_no_follow(&resolved).ok()
            } else {
                None
            };
            Ok(PlannedFile::Add {
                resolved,
                label: new_path.clone(),
                content,
                overwritten,
            })
        }
        (Some(old_path), None) => {
            let resolved = ctx.check_path(old_path, PathMode::Write)?;
            if is_symlink_at(ctx, old_path) {
                return Err(ToolError::InvalidArgs(format!(
                    "refusing to delete symlink: {old_path}"
                )));
            }
            let original = tipple_sandbox::read_to_string_no_follow(&resolved).map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    ToolError::NotFound(format!("file not found: {old_path}"))
                } else {
                    ToolError::Io(err.to_string())
                }
            })?;
            if !file.hunks.is_empty() {
                apply_hunks(&original, &file.hunks, false).map_err(ToolError::InvalidArgs)?;
            }
            Ok(PlannedFile::Delete {
                resolved,
                label: old_path.clone(),
                original,
            })
        }
        (Some(old_path), Some(new_path)) => {
            let old_resolved = ctx.check_path(old_path, PathMode::Write)?;
            let new_resolved = ctx.check_path(new_path, PathMode::Write)?;
            if old_resolved != new_resolved && new_resolved.exists() && !force {
                return Err(ToolError::Other(format!(
                    "{new_path}: file already exists (rename target)"
                )));
            }
            let original =
                tipple_sandbox::read_to_string_no_follow(&old_resolved).map_err(|err| {
                    if err.kind() == std::io::ErrorKind::NotFound {
                        ToolError::NotFound(format!("file not found: {old_path}"))
                    } else {
                        ToolError::Io(err.to_string())
                    }
                })?;
            let content =
                apply_hunks(&original, &file.hunks, false).map_err(ToolError::InvalidArgs)?;
            let overwritten = if old_resolved != new_resolved {
                tipple_sandbox::read_file_no_follow(&new_resolved).ok()
            } else {
                None
            };
            Ok(PlannedFile::Update {
                old_resolved,
                new_resolved,
                label: new_path.clone(),
                content,
                original,
                overwritten,
            })
        }
        (None, None) => Err(ToolError::InvalidArgs(
            "patch file section has no paths".to_string(),
        )),
    }
}

fn is_symlink_at(ctx: &ToolContext, raw: &str) -> bool {
    let path = Path::new(raw);
    let candidate = if path.is_absolute() {
        path.to_path_buf()
    } else if let Some(sandbox) = &ctx.sandbox {
        sandbox.workspace_root().join(path)
    } else {
        ctx.cwd.join(path)
    };
    fs::symlink_metadata(candidate)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

fn planned_action(item: &PlannedFile) -> &'static str {
    match item {
        PlannedFile::Add { .. } => "add",
        PlannedFile::Delete { .. } => "delete",
        PlannedFile::Update {
            old_resolved,
            new_resolved,
            ..
        } => {
            if old_resolved == new_resolved {
                "update"
            } else {
                "rename"
            }
        }
    }
}

fn planned_label(item: &PlannedFile) -> &str {
    match item {
        PlannedFile::Add { label, .. }
        | PlannedFile::Delete { label, .. }
        | PlannedFile::Update { label, .. } => label,
    }
}

fn create_parent_directory(parent: Option<&Path>) -> Result<(), ToolError> {
    let Some(parent) = parent else {
        return Ok(());
    };
    fs::create_dir_all(parent).map_err(|err| {
        ToolError::Io(format!(
            "cannot create directory {}: {err}",
            parent.display()
        ))
    })
}

fn apply_planned(planned: &PlannedFile, ctx: &ToolContext) -> Result<(String, String), ToolError> {
    match planned {
        PlannedFile::Add {
            resolved,
            label,
            content,
            ..
        } => {
            create_parent_directory(resolved.parent())?;
            tipple_sandbox::write_file_no_follow(resolved, content.as_bytes())
                .map_err(|err| ToolError::Io(err.to_string()))?;
            ctx.record_content(resolved, content);
            Ok(("added".to_string(), label.clone()))
        }
        PlannedFile::Delete {
            resolved, label, ..
        } => match fs::remove_file(resolved) {
            Ok(()) => {
                ctx.forget_content(resolved);
                Ok(("deleted".to_string(), label.clone()))
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Err(ToolError::NotFound(format!("file not found: {label}")))
            }
            Err(err) => Err(ToolError::Io(err.to_string())),
        },
        PlannedFile::Update {
            old_resolved,
            new_resolved,
            label,
            content,
            ..
        } => {
            create_parent_directory(new_resolved.parent())?;
            tipple_sandbox::write_file_no_follow(new_resolved, content.as_bytes())
                .map_err(|err| ToolError::Io(err.to_string()))?;
            ctx.record_content(new_resolved, content);
            if old_resolved != new_resolved {
                let _ = fs::remove_file(old_resolved);
                ctx.forget_content(old_resolved);
            }
            Ok((
                if old_resolved == new_resolved {
                    "updated".to_string()
                } else {
                    "renamed".to_string()
                },
                label.clone(),
            ))
        }
    }
}

fn rollback_planned(applied: &[&PlannedFile], ctx: &ToolContext) {
    for item in applied.iter().rev() {
        match item {
            PlannedFile::Add {
                resolved,
                overwritten,
                ..
            } => match overwritten {
                Some(previous) => {
                    let _ = tipple_sandbox::write_file_no_follow(resolved, previous.as_slice());
                    match std::str::from_utf8(previous) {
                        Ok(text) => ctx.record_content(resolved, text),
                        Err(_) => ctx.forget_content(resolved),
                    }
                }
                None => {
                    let _ = fs::remove_file(resolved);
                    ctx.forget_content(resolved);
                }
            },
            PlannedFile::Delete {
                resolved, original, ..
            } => {
                let _ = tipple_sandbox::write_file_no_follow(resolved, original.as_bytes());
                ctx.record_content(resolved, original);
            }
            PlannedFile::Update {
                old_resolved,
                new_resolved,
                original,
                overwritten,
                ..
            } => {
                if old_resolved == new_resolved {
                    let _ = tipple_sandbox::write_file_no_follow(new_resolved, original.as_bytes());
                    ctx.record_content(new_resolved, original);
                } else {
                    match overwritten {
                        Some(previous) => {
                            let _ = tipple_sandbox::write_file_no_follow(
                                new_resolved,
                                previous.as_slice(),
                            );
                            match std::str::from_utf8(previous) {
                                Ok(text) => ctx.record_content(new_resolved, text),
                                Err(_) => ctx.forget_content(new_resolved),
                            }
                        }
                        None => {
                            let _ = fs::remove_file(new_resolved);
                            ctx.forget_content(new_resolved);
                        }
                    }
                    let _ = tipple_sandbox::write_file_no_follow(old_resolved, original.as_bytes());
                    ctx.record_content(old_resolved, original);
                }
            }
        }
    }
}

#[async_trait::async_trait]
impl Tool for ApplyPatchTool {
    fn name(&self) -> &str {
        "apply_patch"
    }

    fn description(&self) -> &str {
        "Apply a unified diff patch that adds, updates, or deletes workspace files"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "patch": {"type": "string", "description": "Unified diff text"},
                "dry_run": {
                    "type": "boolean",
                    "description": "Compute and report the changes without writing anything"
                },
                "force": {"type": "boolean", "description": "Bypass stale-read protection"}
            },
            "required": ["patch"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Allow)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let patch = input
            .get("patch")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::InvalidArgs("missing patch".to_string()))?;
        let dry_run = input
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let force = input.get("force").and_then(Value::as_bool).unwrap_or(false);
        let files = parse_patch(patch).map_err(ToolError::InvalidArgs)?;
        if !force {
            for file in &files {
                for raw_path in [file.old_path.as_deref(), file.new_path.as_deref()]
                    .into_iter()
                    .flatten()
                {
                    let resolved = ctx.check_path(raw_path, PathMode::Write)?;
                    if let Err(message) = ctx.ensure_fresh(&resolved) {
                        return Ok(ToolOutput::error(ToolKind::Edit, "apply_patch", message));
                    }
                }
            }
        }
        let mut planned = Vec::new();
        for file in &files {
            planned.push(plan_file(file, ctx, force)?);
        }
        if dry_run {
            let lines: Vec<String> = planned
                .iter()
                .map(|item| format!("would {} {}", planned_action(item), planned_label(item)))
                .collect();
            let content = lines.join("\n");
            let display = ToolDisplay::new(ToolKind::Edit, "apply_patch")
                .with_preview(first_lines(&content, 20))
                .with_diff(patch.to_string());
            return Ok(ToolOutput::new(
                format!(
                    "dry run: {} file(s) would change; nothing written\n{content}",
                    planned.len()
                ),
                display,
            ));
        }
        let mut summary = Vec::new();
        let mut applied: Vec<&PlannedFile> = Vec::new();
        for item in &planned {
            match apply_planned(item, ctx) {
                Ok((action, path)) => {
                    summary.push(format!("{action} {path}"));
                    applied.push(item);
                }
                Err(err) => {
                    rollback_planned(&applied, ctx);
                    return Err(err);
                }
            }
        }
        let content = summary.join("\n");
        let display = ToolDisplay::new(ToolKind::Edit, "apply_patch")
            .with_preview(first_lines(&content, 20))
            .with_diff(patch.to_string());
        Ok(ToolOutput::new(content, display))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tipple-patch-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[tokio::test]
    async fn dry_run_reports_the_planned_changes_without_writing() {
        let dir = temp_dir("dry-run");
        fs::write(dir.join("one.txt"), "alpha\nbeta\n").unwrap();
        let patch = "--- a/one.txt\n+++ b/one.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,1 @@\n+fresh\n";
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let output = tool
            .execute(json!({"patch": patch, "dry_run": true}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert!(
            output
                .content
                .contains("dry run: 2 file(s) would change; nothing written"),
            "{}",
            output.content
        );
        assert!(
            output.content.contains("would update one.txt"),
            "{}",
            output.content
        );
        assert!(
            output.content.contains("would add new.txt"),
            "{}",
            output.content
        );
        assert_eq!(
            fs::read_to_string(dir.join("one.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        assert!(!dir.join("new.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn applies_add_update_delete() {
        let dir = temp_dir("apply");
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let add = "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,2 @@\n+hello\n+world\n";
        let output = tool.execute(json!({"patch": add}), &ctx).await.unwrap();
        assert!(!output.is_error);
        assert_eq!(
            fs::read_to_string(dir.join("new.txt")).unwrap(),
            "hello\nworld\n"
        );

        let update = "--- a/new.txt\n+++ b/new.txt\n@@ -1,2 +1,2 @@\n hello\n-world\n+tipple\n";
        let output = tool.execute(json!({"patch": update}), &ctx).await.unwrap();
        assert!(output.content.contains("updated new.txt"));
        assert_eq!(
            fs::read_to_string(dir.join("new.txt")).unwrap(),
            "hello\ntipple\n"
        );

        let delete = "--- a/new.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-hello\n-tipple\n";
        let output = tool.execute(json!({"patch": delete}), &ctx).await.unwrap();
        assert!(output.content.contains("deleted new.txt"));
        assert!(!dir.join("new.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn refuses_to_delete_a_symlink() {
        let dir = temp_dir("symlink-delete");
        let target = dir.join("real.txt");
        fs::write(&target, "keep\n").unwrap();
        std::os::unix::fs::symlink(&target, dir.join("link.txt")).unwrap();
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let patch = "--- a/link.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-keep\n";
        let err = tool
            .execute(json!({"patch": patch}), &ctx)
            .await
            .unwrap_err();
        match err {
            ToolError::InvalidArgs(message) => {
                assert!(message.contains("refusing to delete symlink"), "{message}")
            }
            other => panic!("unexpected error: {other:?}"),
        }
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep\n");
        assert!(dir.join("link.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delete_with_unmatched_hunk_keeps_the_file() {
        let dir = temp_dir("delete-conflict");
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        fs::write(dir.join("gone.txt"), "actual\n").unwrap();
        let delete = "--- a/gone.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-bye\n";
        let err = tool
            .execute(json!({"patch": delete}), &ctx)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("hunk context not found"));
        assert_eq!(
            fs::read_to_string(dir.join("gone.txt")).unwrap(),
            "actual\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn inserts_zero_context_additions_after_the_header_line() {
        let patch = parse_patch("--- a/f.txt\n+++ b/f.txt\n@@ -2,0 +3 @@\n+X\n").unwrap();
        let updated = apply_hunks("a\nb\nc\n", &patch[0].hunks, false).unwrap();
        assert_eq!(updated, "a\nb\nX\nc\n");
        let top = parse_patch("--- a/f.txt\n+++ b/f.txt\n@@ -0,0 +1 @@\n+first\n").unwrap();
        let updated = apply_hunks("a\nb\n", &top[0].hunks, false).unwrap();
        assert_eq!(updated, "first\na\nb\n");
    }

    #[test]
    fn later_hunks_use_original_line_numbers_after_an_earlier_shift() {
        let patch = parse_patch(
            "--- a/f.txt\n+++ b/f.txt\n@@ -1,1 +1,2 @@\n alpha\n+inserted\n@@ -8,1 +9,1 @@\n-alpha\n+ALPHA\n",
        )
        .unwrap();
        let original = "alpha\nbeta\ngamma\npad\npad\npad\npad\nalpha\nbeta\ngamma\n";
        let updated = apply_hunks(original, &patch[0].hunks, false).unwrap();
        assert_eq!(
            updated,
            "alpha\ninserted\nbeta\ngamma\npad\npad\npad\npad\nALPHA\nbeta\ngamma\n"
        );
    }

    #[test]
    fn rejects_an_insertion_past_the_end_of_the_file() {
        let patch = parse_patch("--- a/f.txt\n+++ b/f.txt\n@@ -9,0 +10,1 @@\n+X\n").unwrap();
        let error = apply_hunks("a\nb\n", &patch[0].hunks, false).unwrap_err();
        assert!(error.contains("hunk context not found"), "{error}");
    }

    #[test]
    fn rejects_a_patch_that_touches_the_same_file_twice() {
        let patch = "--- a/f.txt\n+++ b/f.txt\n@@ -1,1 +1,1 @@\n-a\n+A\n--- a/f.txt\n+++ b/f.txt\n@@ -2,1 +2,1 @@\n-b\n+B\n";
        let error = match parse_patch(patch) {
            Ok(_) => panic!("expected the duplicate path to be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("f.txt"), "{error}");
        assert!(error.contains("more than once"), "{error}");
    }

    #[test]
    fn removing_the_no_newline_marker_adds_the_trailing_newline() {
        let patch = parse_patch(
            "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n a\n-b\n\\ No newline at end of file\n+b\n",
        )
        .unwrap();
        let updated = apply_hunks("a\nb", &patch[0].hunks, false).unwrap();
        assert_eq!(updated, "a\nb\n");
    }

    #[test]
    fn adding_the_no_newline_marker_drops_the_trailing_newline() {
        let patch = parse_patch(
            "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,2 @@\n a\n-b\n+b\n\\ No newline at end of file\n",
        )
        .unwrap();
        let updated = apply_hunks("a\nb\n", &patch[0].hunks, false).unwrap();
        assert_eq!(updated, "a\nb");
    }

    #[test]
    fn dropping_the_unterminated_last_line_keeps_the_previous_line_terminated() {
        let patch = parse_patch(
            "--- a/f.txt\n+++ b/f.txt\n@@ -1,2 +1,1 @@\n a\n-b\n\\ No newline at end of file\n",
        )
        .unwrap();
        let updated = apply_hunks("a\nb", &patch[0].hunks, false).unwrap();
        assert_eq!(updated, "a\n");
    }

    #[test]
    fn applies_hunks_to_crlf_files_and_keeps_crlf_endings() {
        let patch = parse_patch(
            "--- a/f.txt\n+++ b/f.txt\n@@ -1,1 +1,2 @@\n alpha\n+inserted\n@@ -8,1 +9,1 @@\n-alpha\n+ALPHA\n",
        )
        .unwrap();
        let original =
            "alpha\r\nbeta\r\ngamma\r\npad\r\npad\r\npad\r\npad\r\nalpha\r\nbeta\r\ngamma\r\n";
        let updated = apply_hunks(original, &patch[0].hunks, false).unwrap();
        assert_eq!(
            updated,
            "alpha\r\ninserted\r\nbeta\r\ngamma\r\npad\r\npad\r\npad\r\npad\r\nALPHA\r\nbeta\r\ngamma\r\n"
        );
    }

    #[tokio::test]
    async fn patches_a_crlf_file_without_converting_its_line_endings() {
        let dir = temp_dir("crlf");
        let file = dir.join("win.txt");
        fs::write(&file, "alpha\r\nbeta\r\ngamma\r\n").unwrap();
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let patch = "--- a/win.txt\n+++ b/win.txt\n@@ -1,3 +1,3 @@\n alpha\n-beta\n+BETA\n gamma\n";
        let output = tool.execute(json!({"patch": patch}), &ctx).await.unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "alpha\r\nBETA\r\ngamma\r\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn creates_missing_parent_directories_for_added_files() {
        let dir = temp_dir("parents");
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let patch = "--- /dev/null\n+++ b/deep/nested/new.txt\n@@ -0,0 +1,1 @@\n+hello\n";
        let output = tool.execute(json!({"patch": patch}), &ctx).await.unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert_eq!(
            fs::read_to_string(dir.join("deep/nested/new.txt")).unwrap(),
            "hello\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn names_the_directory_when_a_parent_cannot_be_created() {
        let dir = temp_dir("blocked-parent");
        fs::write(dir.join("blocker"), "x").unwrap();
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let patch = "--- /dev/null\n+++ b/blocker/new.txt\n@@ -0,0 +1,1 @@\n+hello\n";
        let error = tool.execute(json!({"patch": patch}), &ctx).await;
        match error {
            Err(ToolError::Io(message)) => {
                assert!(message.contains("cannot create directory"), "{message}");
                assert!(message.contains("blocker"), "{message}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn removes_lines_that_start_with_double_dash() {
        let dir = temp_dir("dashes");
        let file = dir.join("notes.md");
        fs::write(&file, "intro\n-- a comment\n---\noutro\n").unwrap();
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let patch =
            "--- a/notes.md\n+++ b/notes.md\n@@ -1,4 +1,2 @@\n intro\n--- a comment\n----\n outro\n";
        let output = tool.execute(json!({"patch": patch}), &ctx).await.unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("updated notes.md"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "intro\noutro\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn rejects_malformed_and_escaping_patches() {
        let dir = temp_dir("reject");
        let workspace = dir.join("workspace");
        fs::create_dir_all(&workspace).unwrap();
        let tool = ApplyPatchTool;
        let sandbox = std::sync::Arc::new(tipple_sandbox::Sandbox::new(&workspace));
        let ctx = ToolContext::new(&workspace).with_sandbox(sandbox);
        let malformed = tool
            .execute(
                json!({"patch": "--- a/x\n+++ b/x\n@@ -1,1 +1,1 @@\n+only add\n"}),
                &ctx,
            )
            .await;
        assert!(malformed.is_err());

        let escaping = "--- /dev/null\n+++ b/../escape.txt\n@@ -0,0 +1,1 @@\n+pwn\n";
        let output = tool.execute(json!({"patch": escaping}), &ctx).await;
        assert!(matches!(output, Err(ToolError::Denied(_))));
        assert!(!dir.join("escape.txt").exists());

        let escaping_via_patch = tool.execute(json!({"patch": "not a patch"}), &ctx).await;
        assert!(escaping_via_patch.is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn applies_patches_without_trailing_newlines() {
        let dir = temp_dir("no-newline");
        fs::write(dir.join("existing.txt"), "alpha\nbeta").unwrap();
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let add = "--- /dev/null\n+++ b/fresh.txt\n@@ -0,0 +1,1 @@\n+one line\n\\ No newline at end of file\n";
        let output = tool.execute(json!({"patch": add}), &ctx).await.unwrap();
        assert!(!output.is_error);
        assert_eq!(
            fs::read_to_string(dir.join("fresh.txt")).unwrap(),
            "one line"
        );

        let update =
            "--- a/existing.txt\n+++ b/existing.txt\n@@ -1,2 +1,2 @@\n-alpha\n+ALPHA\n beta\n\\ No newline at end of file\n";
        let output = tool.execute(json!({"patch": update}), &ctx).await.unwrap();
        assert!(!output.is_error);
        assert_eq!(
            fs::read_to_string(dir.join("existing.txt")).unwrap(),
            "ALPHA\nbeta"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_failing_later_section_leaves_earlier_files_untouched() {
        let dir = temp_dir("atomic");
        fs::write(dir.join("one.txt"), "alpha\nbeta\n").unwrap();
        fs::write(dir.join("three.txt"), "other\n").unwrap();
        let patch = "--- a/one.txt\n+++ b/one.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- a/three.txt\n+++ b/three.txt\n@@ -1,1 +1,1 @@\n-missing context\n+replacement\n";
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let error = tool
            .execute(json!({"patch": patch}), &ctx)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("hunk context not found"));
        assert_eq!(
            fs::read_to_string(dir.join("one.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("three.txt")).unwrap(),
            "other\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_write_failure_rolls_back_earlier_files() {
        let dir = temp_dir("rollback");
        fs::write(dir.join("one.txt"), "alpha\nbeta\n").unwrap();
        fs::write(dir.join("gone.txt"), "bye\n").unwrap();
        fs::create_dir_all(dir.join("blocked.txt")).unwrap();
        let patch = "--- a/one.txt\n+++ b/one.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- a/gone.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-bye\n--- /dev/null\n+++ b/blocked.txt\n@@ -0,0 +1,1 @@\n+new file\n";
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let error = tool
            .execute(json!({"patch": patch}), &ctx)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Is a directory"), "{error}");
        assert_eq!(
            fs::read_to_string(dir.join("one.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        assert_eq!(fs::read_to_string(dir.join("gone.txt")).unwrap(), "bye\n");
        assert!(dir.join("blocked.txt").is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn refuses_stale_patch_and_allows_force() {
        let dir = temp_dir("stale");
        let file = dir.join("sample.txt");
        fs::write(&file, "hello\nworld\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let read = crate::builtins::read::ReadTool;
        use crate::registry::Tool as _;
        read.execute(json!({"path": "sample.txt"}), &ctx)
            .await
            .unwrap();
        fs::write(&file, "external\nworld\n").unwrap();
        let tool = ApplyPatchTool;
        let patch =
            "--- a/sample.txt\n+++ b/sample.txt\n@@ -1,2 +1,2 @@\n-external\n+changed\n world\n";
        let refused = tool.execute(json!({"patch": patch}), &ctx).await.unwrap();
        assert!(refused.is_error);
        assert!(refused
            .content
            .contains("file changed since last read — re-read first"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "external\nworld\n");
        let forced = tool
            .execute(json!({"patch": patch, "force": true}), &ctx)
            .await
            .unwrap();
        assert!(!forced.is_error);
        assert_eq!(fs::read_to_string(&file).unwrap(), "changed\nworld\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn renaming_onto_an_existing_file_is_refused_without_force() {
        let dir = temp_dir("rename-existing");
        fs::write(dir.join("old.txt"), "alpha\nbeta\n").unwrap();
        fs::write(dir.join("new.txt"), "already here\n").unwrap();
        let patch = "--- a/old.txt\n+++ b/new.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n";
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let error = tool.execute(json!({"patch": patch}), &ctx).await;
        match error {
            Err(ToolError::Other(message)) => {
                assert!(message.contains("new.txt"), "{message}");
                assert!(message.contains("already exists"), "{message}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(dir.join("new.txt")).unwrap(),
            "already here\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("old.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        let forced = tool
            .execute(json!({"patch": patch, "force": true}), &ctx)
            .await
            .unwrap();
        assert!(!forced.is_error, "{}", forced.content);
        assert_eq!(
            fs::read_to_string(dir.join("new.txt")).unwrap(),
            "alpha\ngamma\n"
        );
        assert!(!dir.join("old.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_failed_later_section_restores_an_overwritten_rename_target() {
        let dir = temp_dir("rename-rollback");
        fs::write(dir.join("old.txt"), "alpha\nbeta\n").unwrap();
        fs::write(dir.join("new.txt"), "already here\n").unwrap();
        fs::create_dir_all(dir.join("blocked.txt")).unwrap();
        let patch = "--- a/old.txt\n+++ b/new.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- /dev/null\n+++ b/blocked.txt\n@@ -0,0 +1,1 @@\n+new file\n";
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let error = tool
            .execute(json!({"patch": patch, "force": true}), &ctx)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Is a directory"), "{error}");
        assert_eq!(
            fs::read_to_string(dir.join("new.txt")).unwrap(),
            "already here\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("old.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_failed_later_section_keeps_a_binary_rename_target() {
        let dir = temp_dir("rename-rollback-binary");
        fs::write(dir.join("old.txt"), "alpha\nbeta\n").unwrap();
        fs::write(dir.join("new.bin"), [0xff, 0x00, 0xfe, 0x01]).unwrap();
        fs::create_dir_all(dir.join("blocked.txt")).unwrap();
        let patch = "--- a/old.txt\n+++ b/new.bin\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- /dev/null\n+++ b/blocked.txt\n@@ -0,0 +1,1 @@\n+new file\n";
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let error = tool
            .execute(json!({"patch": patch, "force": true}), &ctx)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Is a directory"), "{error}");
        assert_eq!(
            fs::read(dir.join("new.bin")).unwrap(),
            vec![0xff, 0x00, 0xfe, 0x01]
        );
        assert_eq!(
            fs::read_to_string(dir.join("old.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn adding_onto_an_existing_file_is_refused_without_force() {
        let dir = temp_dir("add-existing");
        fs::write(dir.join("new.txt"), "already here\n").unwrap();
        let patch = "--- /dev/null\n+++ b/new.txt\n@@ -0,0 +1,1 @@\n+hello\n";
        let tool = ApplyPatchTool;
        let ctx = ToolContext::new(&dir);
        let error = tool.execute(json!({"patch": patch}), &ctx).await;
        match error {
            Err(ToolError::Other(message)) => {
                assert!(message.contains("new.txt"), "{message}");
                assert!(message.contains("already exists"), "{message}");
            }
            other => panic!("unexpected result: {other:?}"),
        }
        assert_eq!(
            fs::read_to_string(dir.join("new.txt")).unwrap(),
            "already here\n"
        );
        let forced = tool
            .execute(json!({"patch": patch, "force": true}), &ctx)
            .await
            .unwrap();
        assert!(!forced.is_error, "{}", forced.content);
        assert_eq!(fs::read_to_string(dir.join("new.txt")).unwrap(), "hello\n");
        let _ = fs::remove_dir_all(&dir);
    }

    struct PropertyRng(u64);

    impl PropertyRng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, limit: usize) -> usize {
            (self.next() % limit as u64) as usize
        }

        fn text(&mut self, alphabet: &[char], longest: usize) -> String {
            let length = self.below(longest);
            (0..length)
                .map(|_| alphabet[self.below(alphabet.len())])
                .collect()
        }
    }

    #[test]
    fn property_well_formed_patches_parse_to_their_single_change() {
        let alphabet: Vec<char> = "ab c-\t@\\+é~[]".chars().collect();
        let mut rng = PropertyRng(0x1234_5678_9abc_def0);
        for _ in 0..300 {
            let old = rng.text(&alphabet, 12);
            let new = rng.text(&alphabet, 12);
            let start = rng.below(400);
            let patch = format!(
                "--- a/docs/a.txt\n+++ b/docs/a.txt\n@@ -{start},1 +{start},1 @@\n-{old}\n+{new}\n"
            );
            let files = parse_patch(&patch).expect("well formed patch parses");
            assert_eq!(files.len(), 1);
            assert_eq!(files[0].old_path.as_deref(), Some("docs/a.txt"));
            assert_eq!(files[0].new_path.as_deref(), Some("docs/a.txt"));
            assert_eq!(files[0].hunks.len(), 1);
            let hunk = &files[0].hunks[0];
            assert_eq!(hunk.old_start, start);
            assert!(!hunk.no_trailing_newline);
            assert_eq!(hunk.lines.len(), 2);
            match (&hunk.lines[0], &hunk.lines[1]) {
                (HunkLine::Remove(removed), HunkLine::Add(added)) => {
                    assert_eq!(removed, &old);
                    assert_eq!(added, &new);
                }
                _ => panic!("unexpected hunk shape"),
            }
        }
    }

    #[test]
    fn property_arbitrary_patch_like_text_never_panics() {
        let prefixes = [
            "",
            " ",
            "+",
            "-",
            "@@ ",
            "--- ",
            "+++ ",
            "\\",
            "diff --git ",
        ];
        let alphabet: Vec<char> = "ab12 ,;+-@~[]\\é".chars().collect();
        let mut rng = PropertyRng(0xdead_beef_cafe_0001);
        for _ in 0..300 {
            let line_count = rng.below(10) + 1;
            let mut text = String::new();
            for _ in 0..line_count {
                let prefix = prefixes[rng.below(prefixes.len())];
                text.push_str(prefix);
                text.push_str(&rng.text(&alphabet, 10));
                text.push('\n');
            }
            if let Ok(files) = parse_patch(&text) {
                assert!(!files.is_empty());
                for file in &files {
                    assert!(file.old_path.is_some() || file.new_path.is_some());
                    for hunk in &file.hunks {
                        assert!(!hunk.lines.is_empty());
                    }
                }
            }
        }
    }
}
