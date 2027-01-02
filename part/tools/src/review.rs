use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tipple_sandbox::PathMode;

use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};
use crate::util::{first_lines, line_diff, path_to_display};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum HunkChoice {
    Approve,
    Reject,
    Edit(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewResponse {
    pub accepted: bool,
    pub choices: Vec<HunkChoice>,
}

impl ReviewResponse {
    pub fn approve_all(hunks: usize) -> Self {
        Self {
            accepted: true,
            choices: vec![HunkChoice::Approve; hunks],
        }
    }

    pub fn reject_all(hunks: usize) -> Self {
        Self {
            accepted: false,
            choices: vec![HunkChoice::Reject; hunks],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingHunk {
    pub old_start: usize,
    pub new_start: usize,
    pub old_lines: Vec<String>,
    pub new_lines: Vec<String>,
}

impl PendingHunk {
    pub fn header(&self) -> String {
        format!(
            "@@ -{},{} +{},{} @@",
            self.old_start + 1,
            self.old_lines.len(),
            self.new_start + 1,
            self.new_lines.len()
        )
    }

    pub fn render(&self) -> String {
        let mut out = self.header();
        out.push('\n');
        for line in &self.old_lines {
            out.push('-');
            out.push_str(line);
            out.push('\n');
        }
        for line in &self.new_lines {
            out.push('+');
            out.push_str(line);
            out.push('\n');
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingChange {
    pub tool: String,
    pub path: String,
    pub full_path: String,
    pub old_content: String,
    pub new_content: String,
    pub hunks: Vec<PendingHunk>,
}

impl PendingChange {
    pub fn summary(&self) -> String {
        format!(
            "{} {} · {} hunk{}",
            self.tool,
            self.path,
            self.hunks.len(),
            if self.hunks.len() == 1 { "" } else { "s" }
        )
    }
}

#[async_trait]
pub trait ChangeReviewer: Send + Sync {
    async fn review(&self, change: &PendingChange) -> ReviewResponse;
}

pub struct AutoApproveReviewer;

#[async_trait]
impl ChangeReviewer for AutoApproveReviewer {
    async fn review(&self, change: &PendingChange) -> ReviewResponse {
        ReviewResponse::approve_all(change.hunks.len())
    }
}

pub struct ReviewTool {
    inner: Arc<dyn Tool>,
    reviewer: Arc<dyn ChangeReviewer>,
}

impl ReviewTool {
    pub fn wrap(inner: Arc<dyn Tool>, reviewer: Arc<dyn ChangeReviewer>) -> Arc<dyn Tool> {
        if matches!(inner.name(), "write" | "edit") {
            Arc::new(Self { inner, reviewer })
        } else {
            inner
        }
    }
}

#[async_trait]
impl Tool for ReviewTool {
    fn name(&self) -> &str {
        self.inner.name()
    }

    fn description(&self) -> &str {
        self.inner.description()
    }

    fn input_schema(&self) -> Value {
        self.inner.input_schema()
    }

    fn is_available(&self) -> bool {
        self.inner.is_available()
    }

    fn default_permission(&self) -> Option<tipple_config::Permission> {
        self.inner.default_permission()
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let change = match preview_change(self.name(), &input, ctx).await {
            Some(Ok(change)) => change,
            _ => return self.inner.execute(input, ctx).await,
        };
        let response = self.reviewer.review(&change).await;
        if !response.accepted {
            return Ok(ToolOutput::error(
                ToolKind::Edit,
                change.path.clone(),
                "change rejected in review",
            ));
        }
        let applied = response
            .choices
            .iter()
            .filter(|choice| !matches!(choice, HunkChoice::Reject))
            .count();
        if applied == 0 {
            return Ok(ToolOutput::error(
                ToolKind::Edit,
                change.path.clone(),
                "all hunks rejected in review",
            ));
        }
        let content = apply_choices(&change, &response.choices);
        if let Some(parent) = PathBuf::from(&change.full_path).parent() {
            fs::create_dir_all(parent).map_err(|err| ToolError::Io(err.to_string()))?;
        }
        tipple_sandbox::write_file_no_follow(
            std::path::Path::new(&change.full_path),
            content.as_bytes(),
        )
        .map_err(|err| ToolError::Io(err.to_string()))?;
        ctx.record_content(&PathBuf::from(&change.full_path), &content);
        let diff = line_diff(&change.old_content, &content);
        let display = ToolDisplay::new(ToolKind::Edit, change.path.clone())
            .with_preview(first_lines(&content, 20))
            .with_diff(diff);
        Ok(ToolOutput::new(
            format!(
                "applied {applied} of {} hunks to {}",
                change.hunks.len(),
                change.path
            ),
            display,
        ))
    }
}

pub async fn preview_change(
    tool: &str,
    input: &Value,
    ctx: &ToolContext,
) -> Option<Result<PendingChange, ToolError>> {
    let path = input.get("path")?.as_str()?.to_string();
    let full_path = ctx.check_path(&path, PathMode::Write).ok()?;
    let old_content = match fs::read_to_string(&full_path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return None,
    };
    let new_content = match tool {
        "write" => input.get("content")?.as_str()?.to_string(),
        "edit" => {
            let old_string = input.get("old_string")?.as_str()?;
            let new_string = input.get("new_string")?.as_str()?;
            if old_string.is_empty() {
                return None;
            }
            let replace_all = input
                .get("replace_all")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let occurrences = old_content.matches(old_string).count();
            if occurrences == 0 || (occurrences > 1 && !replace_all) {
                return None;
            }
            if replace_all {
                old_content.replace(old_string, new_string)
            } else {
                old_content.replacen(old_string, new_string, 1)
            }
        }
        _ => return None,
    };
    if old_content == new_content {
        return None;
    }
    let hunks = diff_hunks(&old_content, &new_content);
    if hunks.is_empty() {
        return None;
    }
    Some(Ok(PendingChange {
        tool: tool.to_string(),
        path: path.clone(),
        full_path: path_to_display(&full_path),
        old_content,
        new_content,
        hunks,
    }))
}

pub fn apply_choices(change: &PendingChange, choices: &[HunkChoice]) -> String {
    let old_lines: Vec<&str> = if change.old_content.is_empty() {
        Vec::new()
    } else {
        change.old_content.lines().collect()
    };
    let mut result: Vec<String> = Vec::new();
    let mut cursor = 0usize;
    for (index, hunk) in change.hunks.iter().enumerate() {
        result.extend(
            old_lines
                .get(cursor..hunk.old_start)
                .unwrap_or(&[])
                .iter()
                .map(|line| (*line).to_string()),
        );
        let choice = choices.get(index).unwrap_or(&HunkChoice::Reject);
        match choice {
            HunkChoice::Approve => result.extend(hunk.new_lines.iter().cloned()),
            HunkChoice::Reject => result.extend(hunk.old_lines.iter().cloned()),
            HunkChoice::Edit(text) => {
                result.extend(text.lines().map(str::to_string));
            }
        }
        cursor = (hunk.old_start + hunk.old_lines.len()).min(old_lines.len());
    }
    result.extend(
        old_lines
            .get(cursor..)
            .unwrap_or(&[])
            .iter()
            .map(|line| (*line).to_string()),
    );
    let mut content = result.join("\n");
    if change.new_content.ends_with('\n') && !content.is_empty() {
        content.push('\n');
    }
    content
}

pub fn diff_hunks(old: &str, new: &str) -> Vec<PendingHunk> {
    let old_lines: Vec<&str> = if old.is_empty() {
        Vec::new()
    } else {
        old.lines().collect()
    };
    let new_lines: Vec<&str> = if new.is_empty() {
        Vec::new()
    } else {
        new.lines().collect()
    };
    if old_lines == new_lines {
        return Vec::new();
    }
    let diffs = if old_lines.len().saturating_mul(new_lines.len()) > 2_000_000 {
        vec![(0usize, old_lines.len(), 0usize, new_lines.len())]
    } else {
        lcs_regions(&old_lines, &new_lines)
    };
    diffs
        .into_iter()
        .map(|(old_start, old_end, new_start, new_end)| PendingHunk {
            old_start,
            new_start,
            old_lines: old_lines[old_start..old_end]
                .iter()
                .map(|line| (*line).to_string())
                .collect(),
            new_lines: new_lines[new_start..new_end]
                .iter()
                .map(|line| (*line).to_string())
                .collect(),
        })
        .collect()
}

fn lcs_regions(old: &[&str], new: &[&str]) -> Vec<(usize, usize, usize, usize)> {
    let n = old.len();
    let m = new.len();
    let mut table = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if old[i] == new[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let mut regions: Vec<(usize, usize, usize, usize)> = Vec::new();
    let mut i = 0usize;
    let mut j = 0usize;
    let mut current: Option<(usize, usize, usize, usize)> = None;
    while i < n || j < m {
        let equal = i < n && j < m && old[i] == new[j];
        if equal {
            if let Some(region) = current.take() {
                regions.push(region);
            }
            i += 1;
            j += 1;
            continue;
        }
        let delete = i < n && (j >= m || table[i + 1][j] >= table[i][j + 1]);
        let region = current.get_or_insert((i, i, j, j));
        if delete {
            i += 1;
            region.1 = i;
        } else {
            j += 1;
            region.3 = j;
        }
    }
    if let Some(region) = current {
        regions.push(region);
    }
    regions
        .into_iter()
        .filter(|(old_start, old_end, new_start, new_end)| {
            old_start < old_end || new_start < new_end
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::write::WriteTool;
    use serde_json::json;
    use std::sync::Mutex;

    struct MockReviewer {
        response: ReviewResponse,
        seen: Mutex<Vec<PendingChange>>,
    }

    #[async_trait]
    impl ChangeReviewer for MockReviewer {
        async fn review(&self, change: &PendingChange) -> ReviewResponse {
            self.seen.lock().unwrap().push(change.clone());
            self.response.clone()
        }
    }

    struct SwappingReviewer {
        target: PathBuf,
        outside: PathBuf,
        response: ReviewResponse,
    }

    #[async_trait]
    impl ChangeReviewer for SwappingReviewer {
        async fn review(&self, _change: &PendingChange) -> ReviewResponse {
            let _ = fs::remove_file(&self.target);
            #[cfg(unix)]
            let _ = std::os::unix::fs::symlink(&self.outside, &self.target);
            self.response.clone()
        }
    }

    fn workspace(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "tipple-review-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn hunks_split_separate_changes() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\ni\n";
        let new = "a\nB\nc\nd\ne\nf\ng\nH\ni\n";
        let hunks = diff_hunks(old, new);
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].old_lines, vec!["b"]);
        assert_eq!(hunks[0].new_lines, vec!["B"]);
        assert_eq!(hunks[1].old_lines, vec!["h"]);
        assert_eq!(hunks[1].new_lines, vec!["H"]);
    }

    #[tokio::test]
    async fn review_tool_applies_only_approved_hunks() {
        let dir = workspace("partial");
        let file = dir.join("sample.txt");
        fs::write(&file, "a\nb\nc\nd\ne\nf\ng\nh\ni\n").unwrap();
        let inner: Arc<dyn Tool> = Arc::new(WriteTool);
        let reviewer = Arc::new(MockReviewer {
            response: ReviewResponse {
                accepted: true,
                choices: vec![HunkChoice::Approve, HunkChoice::Reject],
            },
            seen: Mutex::new(Vec::new()),
        });
        let tool = ReviewTool::wrap(inner, reviewer.clone());
        let ctx = ToolContext::new(&dir);
        let output = tool
            .execute(
                json!({"path": "sample.txt", "content": "a\nB\nc\nd\ne\nf\ng\nH\ni\n"}),
                &ctx,
            )
            .await
            .unwrap();
        assert!(!output.is_error);
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "a\nB\nc\nd\ne\nf\ng\nh\ni\n"
        );
        let seen = reviewer.seen.lock().unwrap();
        assert_eq!(seen[0].hunks.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn review_tool_can_edit_a_hunk() {
        let dir = workspace("edit");
        let file = dir.join("sample.txt");
        fs::write(&file, "one\ntwo\n").unwrap();
        let inner: Arc<dyn Tool> = Arc::new(WriteTool);
        let reviewer = Arc::new(MockReviewer {
            response: ReviewResponse {
                accepted: true,
                choices: vec![HunkChoice::Edit("EDITED".to_string())],
            },
            seen: Mutex::new(Vec::new()),
        });
        let tool = ReviewTool::wrap(inner, reviewer);
        let ctx = ToolContext::new(&dir);
        tool.execute(json!({"path": "sample.txt", "content": "one\nTWO\n"}), &ctx)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "one\nEDITED\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn review_tool_rejects_without_writing() {
        let dir = workspace("reject");
        let file = dir.join("sample.txt");
        fs::write(&file, "original\n").unwrap();
        let inner: Arc<dyn Tool> = Arc::new(WriteTool);
        let reviewer = Arc::new(MockReviewer {
            response: ReviewResponse::reject_all(1),
            seen: Mutex::new(Vec::new()),
        });
        let tool = ReviewTool::wrap(inner, reviewer);
        let ctx = ToolContext::new(&dir);
        let output = tool
            .execute(json!({"path": "sample.txt", "content": "changed\n"}), &ctx)
            .await
            .unwrap();
        assert!(output.is_error);
        assert_eq!(fs::read_to_string(&file).unwrap(), "original\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn review_tool_refuses_a_symlink_swapped_in_during_review() {
        let dir = workspace("symlink-swap");
        let file = dir.join("sample.txt");
        fs::write(&file, "original\n").unwrap();
        let outside = std::env::temp_dir().join(format!(
            "tipple-review-outside-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(&outside, "keep\n").unwrap();
        let inner: Arc<dyn Tool> = Arc::new(WriteTool);
        let reviewer = Arc::new(SwappingReviewer {
            target: file.clone(),
            outside: outside.clone(),
            response: ReviewResponse {
                accepted: true,
                choices: vec![HunkChoice::Approve],
            },
        });
        let tool = ReviewTool::wrap(inner, reviewer);
        let ctx = ToolContext::new(&dir);
        let result = tool
            .execute(json!({"path": "sample.txt", "content": "changed\n"}), &ctx)
            .await;
        assert!(
            result.is_err(),
            "write through a swapped symlink should fail"
        );
        assert_eq!(fs::read_to_string(&outside).unwrap(), "keep\n");
        assert!(fs::symlink_metadata(&file)
            .unwrap()
            .file_type()
            .is_symlink());
        let _ = fs::remove_file(&outside);
        let _ = fs::remove_dir_all(&dir);
    }
}
