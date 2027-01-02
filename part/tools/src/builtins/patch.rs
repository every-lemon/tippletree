use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use tipple_config::Permission;
use tipple_sandbox::PathMode;

use crate::builtins::apply_patch::{apply_hunks, parse_patch, HunkLine, PatchFile};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::first_lines;

const CONTEXT_LINES: usize = 2;
const MAX_DIFF_CELLS: usize = 4_000_000;

pub struct PatchTool;

enum StepOp {
    Write(String),
    Remove,
}

struct Step {
    label: String,
    path: PathBuf,
    op: StepOp,
    previous: Option<Vec<u8>>,
}

struct FileChange {
    action: &'static str,
    label: String,
    added: usize,
    removed: usize,
    before: Option<String>,
    after: Option<String>,
    steps: Vec<Step>,
    conflicts: Vec<String>,
}

fn count_changes(file: &PatchFile) -> (usize, usize) {
    let mut added = 0;
    let mut removed = 0;
    for hunk in &file.hunks {
        for line in &hunk.lines {
            match line {
                HunkLine::Add(_) => added += 1,
                HunkLine::Remove(_) => removed += 1,
                HunkLine::Context(_) => {}
            }
        }
    }
    (added, removed)
}

fn read_existing(path: &Path) -> Result<Option<String>, String> {
    match tipple_sandbox::read_to_string_no_follow(path) {
        Ok(content) => Ok(Some(content)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err.to_string()),
    }
}

fn plan_file(file: &PatchFile, ctx: &ToolContext, force: bool) -> Result<FileChange, ToolError> {
    let (added, removed) = count_changes(file);
    match (&file.old_path, &file.new_path) {
        (None, Some(new_path)) => {
            let resolved = ctx.check_path(new_path, PathMode::Write)?;
            let mut conflicts = Vec::new();
            let existing = read_existing(&resolved).unwrap_or(None);
            if existing.is_some() && !force {
                conflicts.push(format!("{new_path}: file already exists (add target)"));
            } else if !force {
                if let Err(message) = ctx.ensure_fresh(&resolved) {
                    conflicts.push(format!("{new_path}: {message}"));
                }
            }
            match apply_hunks("", &file.hunks, true) {
                Ok(content) => Ok(FileChange {
                    action: "add",
                    label: new_path.clone(),
                    added,
                    removed,
                    before: None,
                    after: Some(content.clone()),
                    steps: vec![Step {
                        label: new_path.clone(),
                        path: resolved,
                        op: StepOp::Write(content),
                        previous: None,
                    }],
                    conflicts,
                }),
                Err(message) => Ok(FileChange {
                    action: "add",
                    label: new_path.clone(),
                    added,
                    removed,
                    before: None,
                    after: None,
                    steps: Vec::new(),
                    conflicts: vec![format!("{new_path}: {message}")],
                }),
            }
        }
        (Some(old_path), None) => {
            let resolved = ctx.check_path(old_path, PathMode::Write)?;
            let existing = read_existing(&resolved).map_err(ToolError::Io)?;
            let mut conflicts = Vec::new();
            if existing.is_none() {
                conflicts.push(format!("{old_path}: file not found"));
            } else {
                if !force {
                    if let Err(message) = ctx.ensure_fresh(&resolved) {
                        conflicts.push(format!("{old_path}: {message}"));
                    }
                }
                if let Some(content) = &existing {
                    if !file.hunks.is_empty() {
                        match apply_hunks(content, &file.hunks, false) {
                            Ok(remaining) if remaining.is_empty() => {}
                            Ok(_) => conflicts.push(format!("{old_path}: hunk context not found")),
                            Err(message) => conflicts.push(format!("{old_path}: {message}")),
                        }
                    }
                }
            }
            if let Some(content) = existing.as_deref() {
                if !file.hunks.is_empty() {
                    if let Err(message) = apply_hunks(content, &file.hunks, false) {
                        conflicts.push(format!("{old_path}: {message}"));
                    }
                }
            }
            let before = existing.clone();
            Ok(FileChange {
                action: "delete",
                label: old_path.clone(),
                added,
                removed,
                before,
                after: None,
                steps: vec![Step {
                    label: old_path.clone(),
                    path: resolved,
                    op: StepOp::Remove,
                    previous: existing.map(String::into_bytes),
                }],
                conflicts,
            })
        }
        (Some(old_path), Some(new_path)) => {
            let old_resolved = ctx.check_path(old_path, PathMode::Write)?;
            let new_resolved = ctx.check_path(new_path, PathMode::Write)?;
            let original = read_existing(&old_resolved).map_err(ToolError::Io)?;
            let mut conflicts = Vec::new();
            match &original {
                None => conflicts.push(format!("{old_path}: file not found")),
                Some(_) => {
                    if !force {
                        if let Err(message) = ctx.ensure_fresh(&old_resolved) {
                            conflicts.push(format!("{old_path}: {message}"));
                        }
                    }
                    if old_resolved != new_resolved {
                        if !force {
                            if let Err(message) = ctx.ensure_fresh(&new_resolved) {
                                conflicts.push(format!("{new_path}: {message}"));
                            }
                        }
                        if new_resolved.exists() && !force {
                            conflicts
                                .push(format!("{new_path}: file already exists (rename target)"));
                        }
                    }
                }
            }
            let updated = match &original {
                Some(original) => apply_hunks(original, &file.hunks, false),
                None => Err("file not found".to_string()),
            };
            match (updated, &original) {
                (Ok(content), Some(original)) => {
                    let renamed = old_resolved != new_resolved;
                    let overwritten = if renamed {
                        fs::read(&new_resolved).ok()
                    } else {
                        None
                    };
                    let mut steps = vec![Step {
                        label: new_path.clone(),
                        path: new_resolved.clone(),
                        op: StepOp::Write(content.clone()),
                        previous: if renamed {
                            overwritten
                        } else {
                            Some(original.clone().into_bytes())
                        },
                    }];
                    if renamed {
                        steps.push(Step {
                            label: old_path.clone(),
                            path: old_resolved.clone(),
                            op: StepOp::Remove,
                            previous: Some(original.clone().into_bytes()),
                        });
                    }
                    Ok(FileChange {
                        action: if renamed { "rename" } else { "update" },
                        label: new_path.clone(),
                        added,
                        removed,
                        before: Some(original.clone()),
                        after: Some(content),
                        steps,
                        conflicts,
                    })
                }
                (Err(message), _) => {
                    conflicts.push(format!("{old_path}: {message}"));
                    Ok(FileChange {
                        action: "update",
                        label: new_path.clone(),
                        added,
                        removed,
                        before: None,
                        after: None,
                        steps: Vec::new(),
                        conflicts,
                    })
                }
                (Ok(_), None) => Ok(FileChange {
                    action: "update",
                    label: new_path.clone(),
                    added,
                    removed,
                    before: None,
                    after: None,
                    steps: Vec::new(),
                    conflicts,
                }),
            }
        }
        (None, None) => Err(ToolError::InvalidArgs(
            "patch file section has no paths".to_string(),
        )),
    }
}

fn unified_diff(label: &str, before: &str, after: &str) -> Vec<String> {
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let rows = old_lines.len();
    let columns = new_lines.len();
    if rows.saturating_mul(columns) > MAX_DIFF_CELLS {
        return vec![format!(
            "--- a/{label}\n+++ b/{label}\n(diff omitted: {rows} lines became {columns} lines)"
        )];
    }
    let mut table = vec![vec![0u32; columns + 1]; rows + 1];
    for row in (0..rows).rev() {
        for column in (0..columns).rev() {
            table[row][column] = if old_lines[row] == new_lines[column] {
                table[row + 1][column + 1] + 1
            } else {
                table[row + 1][column].max(table[row][column + 1])
            };
        }
    }
    let mut ops: Vec<(char, &str)> = Vec::new();
    let (mut row, mut column) = (0usize, 0usize);
    while row < rows && column < columns {
        if old_lines[row] == new_lines[column] {
            ops.push((' ', old_lines[row]));
            row += 1;
            column += 1;
        } else if table[row + 1][column] >= table[row][column + 1] {
            ops.push(('-', old_lines[row]));
            row += 1;
        } else {
            ops.push(('+', new_lines[column]));
            column += 1;
        }
    }
    while row < rows {
        ops.push(('-', old_lines[row]));
        row += 1;
    }
    while column < columns {
        ops.push(('+', new_lines[column]));
        column += 1;
    }
    let mut lines = vec![format!("--- a/{label}"), format!("+++ b/{label}")];
    let mut index = 0usize;
    while index < ops.len() {
        if ops[index].0 == ' ' {
            index += 1;
            continue;
        }
        let start = index.saturating_sub(CONTEXT_LINES);
        let mut last_change = index;
        let mut cursor = index;
        while cursor < ops.len() {
            if ops[cursor].0 != ' ' {
                last_change = cursor;
            }
            if cursor > last_change + CONTEXT_LINES {
                break;
            }
            cursor += 1;
        }
        let end = (last_change + 1 + CONTEXT_LINES).min(ops.len());
        for (symbol, text) in &ops[start..end] {
            lines.push(format!("{symbol}{text}"));
        }
        index = end;
    }
    lines
}

fn review_text(changes: &[FileChange]) -> String {
    let mut out = String::new();
    for change in changes {
        out.push_str(&format!(
            "{} {} (+{} -{})\n",
            change.action, change.label, change.added, change.removed
        ));
    }
    for change in changes {
        let before = change.before.clone().unwrap_or_default();
        let after = change.after.clone().unwrap_or_default();
        out.push_str(&unified_diff(&change.label, &before, &after).join("\n"));
        out.push('\n');
    }
    out
}

fn apply_all(changes: &[FileChange], ctx: &ToolContext) -> Result<usize, String> {
    let steps: Vec<&Step> = changes
        .iter()
        .flat_map(|change| change.steps.iter())
        .collect();
    let mut applied: Vec<&Step> = Vec::new();
    for step in steps {
        let outcome = match &step.op {
            StepOp::Write(content) => {
                if let Some(parent) = step.path.parent() {
                    if let Err(err) = fs::create_dir_all(parent) {
                        Err(format!(
                            "cannot create directory {}: {err}",
                            parent.display()
                        ))
                    } else {
                        tipple_sandbox::write_file_no_follow(&step.path, content.as_bytes())
                            .map_err(|err| err.to_string())
                    }
                } else {
                    tipple_sandbox::write_file_no_follow(&step.path, content.as_bytes())
                        .map_err(|err| err.to_string())
                }
            }
            StepOp::Remove => match fs::remove_file(&step.path) {
                Ok(()) => Ok(()),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(err) => Err(err.to_string()),
            },
        };
        match outcome {
            Ok(()) => applied.push(step),
            Err(err) => {
                let owned: Vec<&Step> = applied.clone();
                rollback_refs(&owned);
                return Err(format!(
                    "{}: {err}; rolled back {} step(s), no files changed",
                    step.label,
                    applied.len()
                ));
            }
        }
    }
    for change in changes {
        if let Some(after) = &change.after {
            for step in &change.steps {
                if matches!(step.op, StepOp::Write(_)) {
                    ctx.record_content(&step.path, after);
                }
            }
        }
        for step in &change.steps {
            if matches!(step.op, StepOp::Remove) {
                ctx.forget_content(&step.path);
            }
        }
    }
    Ok(applied.len())
}

fn rollback_refs(applied: &[&Step]) {
    for step in applied.iter().rev() {
        match (&step.op, &step.previous) {
            (StepOp::Write(_), Some(previous)) => {
                let _ = tipple_sandbox::write_file_no_follow(&step.path, previous.as_slice());
            }
            (StepOp::Write(_), None) => {
                let _ = fs::remove_file(&step.path);
            }
            (StepOp::Remove, Some(previous)) => {
                let _ = tipple_sandbox::write_file_no_follow(&step.path, previous.as_slice());
            }
            (StepOp::Remove, None) => {}
        }
    }
}

#[async_trait::async_trait]
impl Tool for PatchTool {
    fn name(&self) -> &str {
        "patch"
    }

    fn description(&self) -> &str {
        "Review and apply a unified diff atomically: every file is checked for conflicts first, and either all files change or none do"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "patch": {"type": "string", "description": "Unified diff text"},
                "apply": {
                    "type": "boolean",
                    "description": "Write the changes; when false (default) only the review is returned"
                },
                "dry_run": {
                    "type": "boolean",
                    "description": "Compute and show the diff without writing anything; wins over apply"
                },
                "force": {
                    "type": "boolean",
                    "description": "Bypass stale-read protection and overwrite existing add/rename targets"
                }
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
        let apply = input.get("apply").and_then(Value::as_bool).unwrap_or(false);
        let dry_run = input
            .get("dry_run")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let force = input.get("force").and_then(Value::as_bool).unwrap_or(false);
        let files = parse_patch(patch).map_err(ToolError::InvalidArgs)?;
        if files.is_empty() {
            return Err(ToolError::InvalidArgs(
                "patch contains no file sections".to_string(),
            ));
        }
        let mut changes = Vec::new();
        for file in &files {
            changes.push(plan_file(file, ctx, force)?);
        }
        let conflicts: Vec<String> = changes
            .iter()
            .flat_map(|change| change.conflicts.iter().cloned())
            .collect();
        if !conflicts.is_empty() {
            let message = format!(
                "patch conflicts; no files were changed:\n{}",
                conflicts.join("\n")
            );
            return Ok(ToolOutput::error(ToolKind::Edit, "patch", message));
        }
        let review = review_text(&changes);
        let display = ToolDisplay::new(ToolKind::Edit, "patch")
            .with_preview(first_lines(&review, 20))
            .with_diff(review.clone());
        if dry_run || !apply {
            let summary = if dry_run {
                format!(
                    "dry run: {} file(s) would change; nothing written\n{}\nrun again without \"dry_run\" and with \"apply\": true to write these changes",
                    changes.len(),
                    review
                )
            } else {
                format!(
                    "review only: {} file(s) would change; nothing written\n{}\nrun again with \"apply\": true to write these changes",
                    changes.len(),
                    review
                )
            };
            return Ok(ToolOutput::new(summary, display));
        }
        match apply_all(&changes, ctx) {
            Ok(steps) => {
                let summary = format!(
                    "applied {} file(s) ({steps} step(s)):\n{}",
                    changes.len(),
                    review
                );
                Ok(ToolOutput::new(summary, display))
            }
            Err(message) => Ok(ToolOutput::error(
                ToolKind::Edit,
                "patch",
                format!("patch failed: {message}"),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn read_existing_refuses_a_symlink() {
        let dir = std::env::temp_dir().join(format!("tipple-patch-link-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("target.txt");
        fs::write(&target, "content").unwrap();
        let link = dir.join("link.txt");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = read_existing(&link).unwrap_err();
        assert!(err.contains("Too many levels of symbolic links"), "{err}");
        assert_eq!(fs::read_to_string(&target).unwrap(), "content");
        let _ = fs::remove_dir_all(&dir);
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-patch-tool-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const TWO_FILES: &str = "--- a/one.txt\n+++ b/one.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- /dev/null\n+++ b/two.txt\n@@ -0,0 +1,1 @@\n+new file\n";

    #[tokio::test]
    async fn preview_shows_the_diff_without_writing() {
        let dir = temp_dir("preview");
        fs::write(dir.join("one.txt"), "alpha\nbeta\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let output = PatchTool
            .execute(json!({"patch": TWO_FILES}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("review only: 2 file(s)"));
        assert!(output.content.contains("--- a/one.txt"));
        assert!(output.content.contains("-beta"));
        assert!(output.content.contains("+gamma"));
        assert!(output.content.contains("apply\": true"));
        assert_eq!(
            fs::read_to_string(dir.join("one.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        assert!(!dir.join("two.txt").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn apply_writes_every_file() {
        let dir = temp_dir("apply");
        fs::write(dir.join("one.txt"), "alpha\nbeta\n").unwrap();
        let ctx = ToolContext::new(&dir);
        let output = PatchTool
            .execute(json!({"patch": TWO_FILES, "apply": true}), &ctx)
            .await
            .unwrap();
        assert!(!output.is_error);
        assert!(output.content.contains("applied 2 file(s)"));
        assert_eq!(
            fs::read_to_string(dir.join("one.txt")).unwrap(),
            "alpha\ngamma\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("two.txt")).unwrap(),
            "new file\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_conflict_in_one_file_leaves_all_files_untouched() {
        let dir = temp_dir("conflict");
        fs::write(dir.join("one.txt"), "alpha\nbeta\n").unwrap();
        fs::write(dir.join("three.txt"), "other\n").unwrap();
        let patch = "--- a/one.txt\n+++ b/one.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- a/three.txt\n+++ b/three.txt\n@@ -1,1 +1,1 @@\n-missing context\n+replacement\n";
        let ctx = ToolContext::new(&dir);
        let output = PatchTool
            .execute(json!({"patch": patch, "apply": true}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output
            .content
            .contains("patch conflicts; no files were changed"));
        assert!(output.content.contains("three.txt"));
        assert!(output.content.contains("hunk context not found"));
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
    async fn a_delete_with_unmatched_hunk_keeps_the_file() {
        let dir = temp_dir("delete-conflict");
        fs::write(dir.join("gone.txt"), "actual\n").unwrap();
        let patch = "--- a/gone.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-bye\n";
        let ctx = ToolContext::new(&dir);
        let output = PatchTool
            .execute(json!({"patch": patch, "apply": true}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("gone.txt"));
        assert!(output.content.contains("hunk context not found"));
        assert_eq!(
            fs::read_to_string(dir.join("gone.txt")).unwrap(),
            "actual\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_write_failure_rolls_back_earlier_files() {
        let dir = temp_dir("rollback");
        fs::write(dir.join("one.txt"), "alpha\nbeta\n").unwrap();
        fs::create_dir_all(dir.join("blocked.txt")).unwrap();
        let patch = "--- a/one.txt\n+++ b/one.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- /dev/null\n+++ b/blocked.txt\n@@ -0,0 +1,1 @@\n+new file\n";
        let ctx = ToolContext::new(&dir);
        let output = PatchTool
            .execute(json!({"patch": patch, "apply": true}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(output.content.contains("rolled back"));
        assert_eq!(
            fs::read_to_string(dir.join("one.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        assert!(dir.join("blocked.txt").is_dir());
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_failed_later_section_restores_an_overwritten_rename_target() {
        let dir = temp_dir("rename-rollback");
        fs::write(dir.join("old.txt"), "alpha\nbeta\n").unwrap();
        fs::write(dir.join("new.txt"), "already here\n").unwrap();
        fs::create_dir_all(dir.join("blocked.txt")).unwrap();
        let patch = "--- a/old.txt\n+++ b/new.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- /dev/null\n+++ b/blocked.txt\n@@ -0,0 +1,1 @@\n+new file\n";
        let ctx = ToolContext::new(&dir);
        let output = PatchTool
            .execute(json!({"patch": patch, "apply": true, "force": true}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error, "{}", output.content);
        assert!(output.content.contains("rolled back"));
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
        let ctx = ToolContext::new(&dir);
        let output = PatchTool
            .execute(json!({"patch": patch, "apply": true, "force": true}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error, "{}", output.content);
        assert!(output.content.contains("rolled back"));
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
    async fn dry_run_reports_the_diff_without_writing() {
        let dir = temp_dir("dry-run");
        fs::write(dir.join("one.txt"), "alpha\nbeta\n").unwrap();
        let patch = "--- a/one.txt\n+++ b/one.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n";
        let ctx = ToolContext::new(&dir);
        let output = PatchTool
            .execute(
                json!({"patch": patch, "apply": true, "dry_run": true}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error, "{}", output.content);
        assert!(
            output
                .content
                .contains("dry run: 1 file(s) would change; nothing written"),
            "{}",
            output.content
        );
        assert!(output.content.contains("-beta"), "{}", output.content);
        assert_eq!(
            fs::read_to_string(dir.join("one.txt")).unwrap(),
            "alpha\nbeta\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delete_and_rename_are_planned_atomically() {
        let dir = temp_dir("rename");
        fs::write(dir.join("old.txt"), "alpha\nbeta\n").unwrap();
        fs::write(dir.join("gone.txt"), "bye\n").unwrap();
        let patch = "--- a/old.txt\n+++ b/new.txt\n@@ -1,2 +1,2 @@\n alpha\n-beta\n+gamma\n--- a/gone.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-bye\n";
        let ctx = ToolContext::new(&dir);
        let preview = PatchTool
            .execute(json!({"patch": patch}), &ctx)
            .await
            .unwrap();
        assert!(preview.content.contains("rename new.txt"));
        assert!(preview.content.contains("delete gone.txt"));
        assert!(dir.join("old.txt").exists());
        assert!(dir.join("gone.txt").exists());
        let applied = PatchTool
            .execute(json!({"patch": patch, "apply": true}), &ctx)
            .await
            .unwrap();
        assert!(!applied.is_error);
        assert!(!dir.join("old.txt").exists());
        assert!(!dir.join("gone.txt").exists());
        assert_eq!(
            fs::read_to_string(dir.join("new.txt")).unwrap(),
            "alpha\ngamma\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn add_onto_an_existing_file_is_a_conflict_unless_forced() {
        let dir = temp_dir("exists");
        fs::write(dir.join("two.txt"), "already here\n").unwrap();
        let patch = "--- /dev/null\n+++ b/two.txt\n@@ -0,0 +1,1 @@\n+new file\n";
        let ctx = ToolContext::new(&dir);
        let refused = PatchTool
            .execute(json!({"patch": patch, "apply": true}), &ctx)
            .await
            .unwrap();
        assert!(refused.is_error);
        assert!(refused.content.contains("already exists"));
        assert_eq!(
            fs::read_to_string(dir.join("two.txt")).unwrap(),
            "already here\n"
        );
        let forced = PatchTool
            .execute(json!({"patch": patch, "apply": true, "force": true}), &ctx)
            .await
            .unwrap();
        assert!(!forced.is_error);
        assert_eq!(
            fs::read_to_string(dir.join("two.txt")).unwrap(),
            "new file\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn creates_missing_parent_directories_when_applying_a_new_file() {
        let dir = temp_dir("nested-parent");
        let patch = "--- /dev/null\n+++ b/missing/dir/file.txt\n@@ -0,0 +1,1 @@\n+new file\n";
        let ctx = ToolContext::new(&dir);
        let preview = PatchTool
            .execute(json!({"patch": patch}), &ctx)
            .await
            .unwrap();
        assert!(!preview.is_error, "{}", preview.content);
        assert!(!dir.join("missing").exists());
        let applied = PatchTool
            .execute(json!({"patch": patch, "apply": true}), &ctx)
            .await
            .unwrap();
        assert!(!applied.is_error, "{}", applied.content);
        assert_eq!(
            fs::read_to_string(dir.join("missing/dir/file.txt")).unwrap(),
            "new file\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_delete_with_mismatched_content_is_a_conflict() {
        let dir = temp_dir("delete-mismatch");
        fs::write(dir.join("gone.txt"), "actual\n").unwrap();
        let patch = "--- a/gone.txt\n+++ /dev/null\n@@ -1,1 +0,0 @@\n-bye\n";
        let ctx = ToolContext::new(&dir);
        let output = PatchTool
            .execute(json!({"patch": patch, "apply": true}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert!(
            output.content.contains("hunk context not found"),
            "{}",
            output.content
        );
        assert_eq!(
            fs::read_to_string(dir.join("gone.txt")).unwrap(),
            "actual\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
