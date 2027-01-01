use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::git_ops;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrReviewOptions {
    pub repo: Option<String>,
    pub max_comments: usize,
    pub auto_apply: bool,
    pub ignore_users: Vec<String>,
    pub ignore_resolved: bool,
    pub request_review: bool,
}

impl Default for PrReviewOptions {
    fn default() -> Self {
        Self {
            repo: None,
            max_comments: 10,
            auto_apply: false,
            ignore_users: vec!["*[bot]".to_string()],
            ignore_resolved: true,
            request_review: true,
        }
    }
}

impl PrReviewOptions {
    pub fn from_config(config: &tipple_config::PrReviewConfig) -> Self {
        Self {
            repo: None,
            max_comments: config.max_comments,
            auto_apply: config.auto_apply,
            ignore_users: config.ignore_users.clone(),
            ignore_resolved: config.ignore_resolved,
            request_review: config.request_review,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewItem {
    pub id: String,
    pub thread_id: Option<String>,
    pub kind: String,
    pub author: String,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub start_line: Option<u32>,
    pub body: String,
    pub resolved: bool,
    pub actionable: bool,
    pub suggestion: Option<String>,
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewGroup {
    pub path: String,
    pub line: Option<u32>,
    pub items: Vec<ReviewItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedFix {
    pub comment_id: String,
    pub path: String,
    pub line: Option<u32>,
    pub reply: String,
    pub replied: bool,
    pub resolved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrReviewReport {
    pub number: u64,
    pub repo: String,
    pub head_ref: String,
    pub head_repo: String,
    pub pr_author: String,
    pub total_comments: usize,
    pub ignored: usize,
    pub groups: Vec<ReviewGroup>,
    pub dry_run: bool,
    pub applied: Vec<AppliedFix>,
    pub needs_attention: Vec<ReviewItem>,
    pub commit: Option<String>,
    pub pushed: bool,
    pub requested_reviewers: Vec<String>,
    pub messages: Vec<String>,
}

fn gh_program() -> String {
    std::env::var("TIPPLETREE_GH_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "gh".to_string())
}

fn gh(cwd: &Path, args: &[&str]) -> Result<(bool, String, String), String> {
    let program = gh_program();
    let output = Command::new(&program)
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("{program} failed to start: {err}"))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
}

fn gh_json(cwd: &Path, args: &[&str]) -> Result<Value, String> {
    let (ok, stdout, stderr) = gh(cwd, args)?;
    if !ok {
        return Err(if stderr.is_empty() { stdout } else { stderr });
    }
    parse_json_value(&stdout)
}

fn parse_json_value(text: &str) -> Result<Value, String> {
    if let Ok(value) = serde_json::from_str::<Value>(text) {
        return Ok(value);
    }
    let mut merged: Vec<Value> = Vec::new();
    let stream = serde_json::Deserializer::from_str(text).into_iter::<Value>();
    for item in stream {
        let value = item.map_err(|err| format!("invalid gh json: {err}"))?;
        match value {
            Value::Array(items) => merged.extend(items),
            other => merged.push(other),
        }
    }
    if merged.is_empty() {
        Err("gh returned no json".to_string())
    } else {
        Ok(Value::Array(merged))
    }
}

pub fn repo_from_remote(cwd: &Path) -> Option<String> {
    let remote = git_ops::run_git(cwd, &["remote", "get-url", "origin"]).ok()?;
    let url = remote.trim();
    let rest = if let Some(rest) = url.strip_prefix("git@github.com:") {
        rest
    } else if let Some(rest) = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
    {
        rest
    } else {
        return None;
    };
    let repo = rest.trim_end_matches(".git").trim_end_matches('/');
    if repo.matches('/').count() == 1 && !repo.starts_with('/') {
        Some(repo.to_string())
    } else {
        None
    }
}

fn wildcard_match(text: &str, pattern: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let pattern = pattern.to_ascii_lowercase();
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return text == pattern;
    }
    let mut remaining = text.as_str();
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        match remaining.find(part) {
            Some(position) => {
                if index == 0 && position != 0 {
                    return false;
                }
                remaining = &remaining[position + part.len()..];
            }
            None => return false,
        }
    }
    if let Some(last) = parts.last() {
        if !last.is_empty() && !text.ends_with(last) {
            return false;
        }
    }
    true
}

fn is_ignored_author(author: &str, patterns: &[String]) -> bool {
    patterns
        .iter()
        .map(|pattern| pattern.trim())
        .filter(|pattern| !pattern.is_empty())
        .any(|pattern| wildcard_match(author, pattern))
}

pub fn extract_suggestion(body: &str) -> Option<String> {
    let mut in_block = false;
    let mut lines: Vec<&str> = Vec::new();
    for line in body.lines() {
        let trimmed = line.trim_start();
        if !in_block {
            if trimmed.starts_with("```suggestion") {
                in_block = true;
            }
        } else if trimmed.trim_end() == "```" {
            return Some(lines.join("\n"));
        } else {
            lines.push(line);
        }
    }
    None
}

fn string_field(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn u32_field(value: &Value, key: &str) -> Option<u32> {
    value
        .get(key)
        .and_then(Value::as_u64)
        .and_then(|number| u32::try_from(number).ok())
}

fn comment_id(value: &Value) -> Option<String> {
    value
        .get("id")
        .and_then(Value::as_u64)
        .map(|id| id.to_string())
        .or_else(|| string_field(value, "node_id"))
}

fn fetch_threads(cwd: &Path, repo: &str, number: u64) -> BTreeMap<String, (String, bool)> {
    let mut threads = BTreeMap::new();
    let Some((owner, name)) = repo.split_once('/') else {
        return threads;
    };
    let query = format!(
        "query {{ repository(owner: \"{owner}\", name: \"{name}\") {{ pullRequest(number: {number}) {{ reviewThreads(first: 100) {{ nodes {{ id isResolved comments(first: 100) {{ nodes {{ databaseId }} }} }} }} }} }} }}"
    );
    let Ok(value) = gh_json(cwd, &["api", "graphql", "-f", &format!("query={query}")]) else {
        return threads;
    };
    let nodes = value
        .pointer("/data/repository/pullRequest/reviewThreads/nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for node in nodes {
        let Some(thread_id) = string_field(&node, "id") else {
            continue;
        };
        let resolved = node
            .get("isResolved")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(comments) = node.pointer("/comments/nodes").and_then(Value::as_array) {
            for comment in comments {
                if let Some(id) = comment.get("databaseId").and_then(Value::as_u64) {
                    threads.insert(id.to_string(), (thread_id.clone(), resolved));
                }
            }
        }
    }
    threads
}

fn fetch_comments(cwd: &Path, repo: &str, number: u64) -> Result<Vec<ReviewItem>, String> {
    let threads = fetch_threads(cwd, repo, number);
    let review_comments = gh_json(
        cwd,
        &[
            "api",
            "--paginate",
            &format!("repos/{repo}/pulls/{number}/comments"),
        ],
    )?;
    let mut items = Vec::new();
    for comment in review_comments.as_array().cloned().unwrap_or_default() {
        let Some(id) = comment_id(&comment) else {
            continue;
        };
        let author = comment
            .pointer("/user/login")
            .and_then(Value::as_str)
            .unwrap_or("ghost")
            .to_string();
        let body = comment
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let thread = threads.get(&id).cloned();
        let line = u32_field(&comment, "line").or_else(|| u32_field(&comment, "original_line"));
        let start_line = u32_field(&comment, "start_line")
            .or_else(|| u32_field(&comment, "original_start_line"));
        let suggestion = extract_suggestion(&body);
        items.push(ReviewItem {
            id,
            thread_id: thread.as_ref().map(|(thread_id, _)| thread_id.clone()),
            kind: "review".to_string(),
            author,
            path: string_field(&comment, "path"),
            line,
            start_line,
            actionable: suggestion.is_some() || comment.get("in_reply_to_id").is_none(),
            suggestion,
            url: string_field(&comment, "html_url"),
            resolved: thread.map(|(_, resolved)| resolved).unwrap_or(false),
            body,
        });
    }
    if let Ok(issue_comments) = gh_json(
        cwd,
        &[
            "api",
            "--paginate",
            &format!("repos/{repo}/issues/{number}/comments"),
        ],
    ) {
        for comment in issue_comments.as_array().cloned().unwrap_or_default() {
            let Some(id) = comment_id(&comment) else {
                continue;
            };
            let author = comment
                .pointer("/user/login")
                .and_then(Value::as_str)
                .unwrap_or("ghost")
                .to_string();
            let body = comment
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            items.push(ReviewItem {
                id,
                thread_id: None,
                kind: "issue".to_string(),
                author,
                path: None,
                line: None,
                start_line: None,
                actionable: false,
                suggestion: None,
                url: string_field(&comment, "html_url"),
                resolved: false,
                body,
            });
        }
    }
    Ok(items)
}

fn fetch_review_states(cwd: &Path, repo: &str, number: u64) -> Vec<(String, String)> {
    let Ok(value) = gh_json(
        cwd,
        &["api", &format!("repos/{repo}/pulls/{number}/reviews")],
    ) else {
        return Vec::new();
    };
    value
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|review| {
            let author = review
                .pointer("/user/login")
                .and_then(Value::as_str)
                .map(str::to_string)?;
            let state = string_field(&review, "state")?;
            Some((author, state))
        })
        .collect()
}

fn apply_suggestion(
    root: &Path,
    path: &str,
    start: Option<u32>,
    end: Option<u32>,
    suggestion: &str,
) -> Result<String, String> {
    let file = root.join(path);
    let content = fs::read_to_string(&file)
        .map_err(|err| format!("cannot read {}: {err}", file.display()))?;
    let trailing_newline = content.ends_with('\n');
    let lines: Vec<&str> = content.lines().collect();
    let end_line =
        end.or(start)
            .ok_or_else(|| format!("comment on {path} has no line number"))? as usize;
    let start_line = start.unwrap_or(end_line as u32) as usize;
    if start_line == 0 || end_line < start_line || end_line > lines.len() {
        return Err(format!(
            "suggestion on {path} targets lines {start_line}-{end_line} but the file has {} lines",
            lines.len()
        ));
    }
    let mut new_lines: Vec<String> = lines[..start_line - 1]
        .iter()
        .map(|line| line.to_string())
        .collect();
    new_lines.extend(suggestion.lines().map(str::to_string));
    new_lines.extend(lines[end_line..].iter().map(|line| line.to_string()));
    let mut output = new_lines.join("\n");
    if trailing_newline {
        output.push('\n');
    }
    fs::write(&file, output).map_err(|err| format!("cannot write {}: {err}", file.display()))?;
    Ok(format!("{}:{start_line}-{end_line}", path))
}

pub fn group_comments(items: &[ReviewItem]) -> Vec<ReviewGroup> {
    let mut grouped: BTreeMap<(String, Option<u32>), Vec<ReviewItem>> = BTreeMap::new();
    for item in items {
        let key = (
            item.path.clone().unwrap_or_else(|| "(general)".to_string()),
            item.line,
        );
        grouped.entry(key).or_default().push(item.clone());
    }
    grouped
        .into_iter()
        .map(|((path, line), items)| ReviewGroup { path, line, items })
        .collect()
}

fn format_item(item: &ReviewItem) -> String {
    let location = match (&item.path, item.line) {
        (Some(path), Some(line)) => format!("{path}:{line}"),
        (Some(path), None) => path.clone(),
        _ => "(general)".to_string(),
    };
    let tag = if item.suggestion.is_some() {
        "suggestion"
    } else if item.actionable {
        "needs attention"
    } else {
        "comment"
    };
    format!("[{tag}] {} — {}", item.author, location)
}

pub fn format_review_report(report: &PrReviewReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "PR #{} in {} ({} -> {}) · {} comment(s), {} ignored{}\n",
        report.number,
        report.repo,
        report.head_ref,
        report.head_repo,
        report.total_comments,
        report.ignored,
        if report.dry_run { " · dry run" } else { "" }
    ));
    if report.groups.is_empty() {
        out.push_str("no actionable review comments\n");
    }
    for group in &report.groups {
        let header = match group.line {
            Some(line) => format!("{}:{}", group.path, line),
            None => group.path.clone(),
        };
        out.push_str(&format!("{header}\n"));
        for item in &group.items {
            out.push_str(&format!("  {}\n", format_item(item)));
            for line in item.body.lines().take(6) {
                out.push_str(&format!("    {line}\n"));
            }
        }
    }
    if !report.applied.is_empty() {
        out.push_str(&format!("applied {} fix(es)\n", report.applied.len()));
        for fix in &report.applied {
            out.push_str(&format!(
                "  applied suggestion on {} (comment {}){}\n",
                fix.path,
                fix.comment_id,
                if fix.resolved { " · resolved" } else { "" }
            ));
        }
    }
    if !report.needs_attention.is_empty() {
        out.push_str(&format!(
            "{} comment(s) need manual or agent attention\n",
            report.needs_attention.len()
        ));
    }
    if let Some(commit) = &report.commit {
        out.push_str(&format!("commit {commit}\n"));
    }
    if report.pushed {
        out.push_str(&format!("pushed branch {}\n", report.head_ref));
    }
    if !report.requested_reviewers.is_empty() {
        out.push_str(&format!(
            "re-requested review from {}\n",
            report.requested_reviewers.join(", ")
        ));
    }
    out
}

pub fn review_pr(
    cwd: &Path,
    number: u64,
    options: &PrReviewOptions,
) -> Result<PrReviewReport, String> {
    let Some(repo_root) = git_ops::discover_repo(cwd) else {
        return Err(format!("no git repository in {}", cwd.display()));
    };
    let repo = options
        .repo
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| repo_from_remote(&repo_root))
        .ok_or_else(|| "cannot determine the GitHub repository from origin".to_string())?;
    let pr = gh_json(
        &repo_root,
        &["api", &format!("repos/{repo}/pulls/{number}")],
    )?;
    let head_ref = pr
        .pointer("/head/ref")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let head_repo = pr
        .pointer("/head/repo/full_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let pr_author = pr
        .pointer("/user/login")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if head_ref.is_empty() {
        return Err(format!("cannot resolve the head branch of PR #{number}"));
    }
    let mut messages: Vec<String> = Vec::new();
    let comments = fetch_comments(&repo_root, &repo, number)?;
    let total_comments = comments.len();
    let mut ignored = 0usize;
    let mut selected: Vec<ReviewItem> = Vec::new();
    for comment in comments {
        if is_ignored_author(&comment.author, &options.ignore_users) {
            ignored += 1;
            continue;
        }
        if options.ignore_resolved && comment.resolved {
            ignored += 1;
            continue;
        }
        if comment.body.trim().is_empty() {
            ignored += 1;
            continue;
        }
        selected.push(comment);
    }
    messages.push(format!(
        "fetched {total_comments} comment(s), {ignored} ignored, {} actionable candidate(s)",
        selected.len()
    ));
    selected.sort_by(|left, right| {
        (left.path.clone(), left.line).cmp(&(right.path.clone(), right.line))
    });
    let limit = if options.max_comments == 0 {
        selected.len()
    } else {
        options.max_comments.min(selected.len())
    };
    selected.truncate(limit);
    let groups = group_comments(&selected);
    let mut report = PrReviewReport {
        number,
        repo: repo.clone(),
        head_ref: head_ref.clone(),
        head_repo: head_repo.clone(),
        pr_author: pr_author.clone(),
        total_comments,
        ignored,
        groups,
        dry_run: !options.auto_apply,
        applied: Vec::new(),
        needs_attention: Vec::new(),
        commit: None,
        pushed: false,
        requested_reviewers: Vec::new(),
        messages,
    };
    if !options.auto_apply {
        return Ok(report);
    }
    let current = git_ops::current_branch(&repo_root).unwrap_or_default();
    if current != head_ref {
        return Err(format!(
            "current branch `{current}` does not match PR head `{head_ref}`; check out the PR branch before applying fixes"
        ));
    }
    if !head_repo.is_empty() && head_repo != repo {
        return Err(format!(
            "refusing to push to another person's branch: PR head repo `{head_repo}` differs from `{repo}`"
        ));
    }
    let mut applied: Vec<AppliedFix> = Vec::new();
    let mut needs_attention: Vec<ReviewItem> = Vec::new();
    let mut replies: Vec<(String, String)> = Vec::new();
    for group in &report.groups {
        for item in &group.items {
            let Some(suggestion) = item.suggestion.clone() else {
                if item.actionable && item.kind == "review" {
                    needs_attention.push(item.clone());
                }
                continue;
            };
            let Some(path) = item.path.clone() else {
                needs_attention.push(item.clone());
                continue;
            };
            match apply_suggestion(&repo_root, &path, item.start_line, item.line, &suggestion) {
                Ok(location) => {
                    let reply =
                        format!("Applied the suggested change from this comment ({location}).");
                    report
                        .messages
                        .push(format!("applied suggestion on {location}"));
                    applied.push(AppliedFix {
                        comment_id: item.id.clone(),
                        path,
                        line: item.line,
                        reply: reply.clone(),
                        replied: false,
                        resolved: false,
                    });
                    replies.push((item.id.clone(), reply));
                }
                Err(err) => {
                    report
                        .messages
                        .push(format!("could not apply comment {}: {err}", item.id));
                    needs_attention.push(item.clone());
                }
            }
        }
    }
    if !applied.is_empty() {
        let commit = git_ops::commit(&repo_root, "Changed for PR review fixes", false, false)?;
        report.commit = Some(commit);
        let pushed = run_git_network(&repo_root, &["push", "origin", &head_ref])?;
        report.pushed = true;
        report.messages.push(format!("pushed {head_ref}: {pushed}"));
    }
    for fix in applied.iter_mut() {
        let (_, reply) = replies
            .iter()
            .find(|(id, _)| id == &fix.comment_id)
            .cloned()
            .unwrap_or_default();
        if !reply.is_empty() {
            let endpoint = format!(
                "repos/{repo}/pulls/{number}/comments/{}/replies",
                fix.comment_id
            );
            let result = gh(
                &repo_root,
                &[
                    "api",
                    "-X",
                    "POST",
                    &endpoint,
                    "-f",
                    &format!("body={reply}"),
                ],
            );
            fix.replied = result.map(|(ok, _, _)| ok).unwrap_or(false);
            if fix.replied {
                report
                    .messages
                    .push(format!("replied to comment {}", fix.comment_id));
            }
        }
        let thread_id = report
            .groups
            .iter()
            .flat_map(|group| group.items.iter())
            .find(|item| item.id == fix.comment_id)
            .and_then(|item| item.thread_id.clone());
        if let Some(thread_id) = thread_id {
            let mutation = format!(
                "mutation {{ resolveReviewThread(input: {{threadId: \"{thread_id}\"}}) {{ thread {{ id isResolved }} }} }}"
            );
            let resolved = gh(
                &repo_root,
                &["api", "graphql", "-f", &format!("query={mutation}")],
            );
            fix.resolved = resolved.map(|(ok, _, _)| ok).unwrap_or(false);
            if fix.resolved {
                report.messages.push(format!("resolved thread {thread_id}"));
            }
        }
    }
    report.applied = applied;
    report.needs_attention = needs_attention;
    if options.request_review {
        let mut reviewers: Vec<String> = Vec::new();
        for (author, state) in fetch_review_states(&repo_root, &repo, number) {
            if state.eq_ignore_ascii_case("CHANGES_REQUESTED")
                && author != pr_author
                && !is_ignored_author(&author, &options.ignore_users)
                && !reviewers.contains(&author)
            {
                reviewers.push(author);
            }
        }
        for reviewer in &reviewers {
            let endpoint = format!("repos/{repo}/pulls/{number}/requested_reviewers");
            let result = gh(
                &repo_root,
                &[
                    "api",
                    "-X",
                    "POST",
                    &endpoint,
                    "-f",
                    &format!("reviewers[]={reviewer}"),
                ],
            );
            if result.map(|(ok, _, _)| ok).unwrap_or(false) {
                report.requested_reviewers.push(reviewer.clone());
                report
                    .messages
                    .push(format!("re-requested review from {reviewer}"));
            }
        }
    }
    Ok(report)
}

fn run_git_network(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("git failed to start: {err}"))?;
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if output.status.success() {
        Ok(if stdout.is_empty() {
            "pushed".to_string()
        } else {
            stdout
        })
    } else {
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    struct Fixture {
        root: PathBuf,
        repo: PathBuf,
        remote: PathBuf,
        gh_log: PathBuf,
        fixtures: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let root =
                std::env::temp_dir().join(format!("tipple-pr-review-{}-{id}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let repo = root.join("repo");
            let remote = root.join("remote.git");
            let fixtures = root.join("fixtures");
            fs::create_dir_all(&repo).unwrap();
            fs::create_dir_all(&fixtures).unwrap();
            git(&repo, &["init", "-q", "-b", "main"]);
            git(&repo, &["config", "user.email", "test@example.com"]);
            git(&repo, &["config", "user.name", "Test"]);
            fs::write(repo.join("lib.rs"), "one\ntwo\nthree\nfour\n").unwrap();
            git(&repo, &["add", "-A"]);
            git(&repo, &["commit", "-q", "-m", "Initial"]);
            git(&root, &["init", "-q", "--bare", "remote.git"]);
            git(
                &repo,
                &["remote", "add", "origin", remote.to_str().unwrap()],
            );
            git(&repo, &["push", "-q", "-u", "origin", "main"]);
            git(&repo, &["checkout", "-q", "-b", "feature"]);
            let gh_log = root.join("gh.log");
            let script = root.join("gh");
            fs::write(
                &script,
                "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$TIPPLETREE_GH_LOG\"\nargs=\"$*\"\ncase \"$args\" in\n  *graphql*) cat \"$TIPPLETREE_GH_FIXTURES/graphql.json\" ;;\n  *\"pulls/5/comments\"*)\n    case \"$args\" in *\"-X POST\"*) exit 0 ;; esac\n    cat \"$TIPPLETREE_GH_FIXTURES/comments.json\" ;;\n  *\"issues/5/comments\"*) cat \"$TIPPLETREE_GH_FIXTURES/issue_comments.json\" ;;\n  *\"pulls/5/reviews\"*)\n    case \"$args\" in *\"-X POST\"*) exit 0 ;; esac\n    cat \"$TIPPLETREE_GH_FIXTURES/reviews.json\" ;;\n  *\"pulls/5\"*) cat \"$TIPPLETREE_GH_FIXTURES/pr.json\" ;;\n  *\"-X POST\"*) exit 0 ;;\n  *) echo \"unsupported gh call: $args\" >&2; exit 1 ;;\nesac\n",
            )
            .unwrap();
            let status = Command::new("chmod")
                .arg("+x")
                .arg(&script)
                .status()
                .unwrap();
            assert!(status.success());
            let fixture = Self {
                root,
                repo,
                remote,
                gh_log,
                fixtures,
            };
            fixture.write_fixtures();
            fixture
        }

        fn write_fixtures(&self) {
            fs::write(
                self.fixtures.join("pr.json"),
                r#"{"number":5,"user":{"login":"tester"},"head":{"ref":"feature","repo":{"full_name":"acme/demo"}},"base":{"ref":"main"}}"#,
            )
            .unwrap();
            fs::write(
                self.fixtures.join("comments.json"),
                r#"[
                  {"id":101,"user":{"login":"alice"},"path":"lib.rs","line":2,"body":"Use three here\n```suggestion\nthree-updated\n```","html_url":"https://github.com/acme/demo/pull/5#discussion_r101"},
                  {"id":102,"user":{"login":"dependabot[bot]"},"path":"lib.rs","line":1,"body":"Bump something","html_url":"https://github.com/acme/demo/pull/5#discussion_r102"},
                  {"id":103,"user":{"login":"bob"},"path":"lib.rs","line":4,"body":"Already handled","html_url":"https://github.com/acme/demo/pull/5#discussion_r103"},
                  {"id":104,"user":{"login":"carol"},"path":"lib.rs","line":3,"body":"Please rename this variable","html_url":"https://github.com/acme/demo/pull/5#discussion_r104"}
                ]"#,
            )
            .unwrap();
            fs::write(self.fixtures.join("issue_comments.json"), "[]").unwrap();
            fs::write(
                self.fixtures.join("reviews.json"),
                r#"[{"user":{"login":"alice"},"state":"CHANGES_REQUESTED"},{"user":{"login":"dependabot[bot]"},"state":"CHANGES_REQUESTED"}]"#,
            )
            .unwrap();
            fs::write(
                self.fixtures.join("graphql.json"),
                r#"{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[
                  {"id":"PRRT_101","isResolved":false,"comments":{"nodes":[{"databaseId":101}]}},
                  {"id":"PRRT_102","isResolved":false,"comments":{"nodes":[{"databaseId":102}]}},
                  {"id":"PRRT_103","isResolved":true,"comments":{"nodes":[{"databaseId":103}]}},
                  {"id":"PRRT_104","isResolved":false,"comments":{"nodes":[{"databaseId":104}]}}
                ]}}}}}"#,
            )
            .unwrap();
        }

        fn set_env(&self) {
            std::env::set_var("TIPPLETREE_GH_BIN", self.root.join("gh"));
            std::env::set_var("TIPPLETREE_GH_LOG", &self.gh_log);
            std::env::set_var("TIPPLETREE_GH_FIXTURES", &self.fixtures);
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn dry_run_groups_actionable_comments_and_filters_bots_and_resolved() {
        let fixture = Fixture::new();
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        fixture.set_env();
        let options = PrReviewOptions {
            repo: Some("acme/demo".to_string()),
            ..PrReviewOptions::default()
        };
        let report = review_pr(&fixture.repo, 5, &options).unwrap();
        assert!(report.dry_run);
        assert_eq!(report.total_comments, 4);
        assert_eq!(report.ignored, 2);
        let ids: Vec<String> = report
            .groups
            .iter()
            .flat_map(|group| group.items.iter().map(|item| item.id.clone()))
            .collect();
        assert!(ids.contains(&"101".to_string()));
        assert!(ids.contains(&"104".to_string()));
        assert!(!ids.contains(&"102".to_string()));
        assert!(!ids.contains(&"103".to_string()));
        let suggestion_item = report
            .groups
            .iter()
            .flat_map(|group| group.items.iter())
            .find(|item| item.id == "101")
            .unwrap();
        assert_eq!(suggestion_item.suggestion.as_deref(), Some("three-updated"));
        assert!(suggestion_item.thread_id.as_deref() == Some("PRRT_101"));
        let manual_item = report
            .groups
            .iter()
            .flat_map(|group| group.items.iter())
            .find(|item| item.id == "104")
            .unwrap();
        assert!(manual_item.suggestion.is_none());
        assert!(report.applied.is_empty());
        assert!(!report.pushed);
    }

    #[test]
    fn applies_suggestion_replies_resolves_and_requests_review() {
        let fixture = Fixture::new();
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        fixture.set_env();
        let options = PrReviewOptions {
            auto_apply: true,
            repo: Some("acme/demo".to_string()),
            ..PrReviewOptions::default()
        };
        let report = review_pr(&fixture.repo, 5, &options).unwrap();
        assert!(!report.dry_run);
        assert_eq!(report.applied.len(), 1);
        let fix = &report.applied[0];
        assert_eq!(fix.comment_id, "101");
        assert!(fix.replied);
        assert!(fix.resolved);
        assert!(report.pushed);
        assert!(report.commit.is_some());
        let content = fs::read_to_string(fixture.repo.join("lib.rs")).unwrap();
        assert_eq!(content, "one\nthree-updated\nthree\nfour\n");
        assert_eq!(report.requested_reviewers, vec!["alice".to_string()]);
        assert_eq!(report.needs_attention.len(), 1);
        assert_eq!(report.needs_attention[0].id, "104");
        let log = fs::read_to_string(&fixture.gh_log).unwrap();
        assert!(log.contains("pulls/5/comments/101/replies"));
        assert!(log.contains("Applied the suggested change"));
        assert!(log.contains("resolveReviewThread"));
        assert!(log.contains("PRRT_101"));
        assert!(log.contains("requested_reviewers"));
        assert!(log.contains("reviewers[]=alice"));
        let remote = Command::new("git")
            .arg("-C")
            .arg(&fixture.remote)
            .args(["log", "--oneline", "feature"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&remote.stdout).contains("Changed for PR review fixes"));
    }

    #[test]
    fn refuses_to_apply_when_current_branch_differs_from_pr_head() {
        let fixture = Fixture::new();
        git(&fixture.repo, &["checkout", "-q", "main"]);
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        fixture.set_env();
        let options = PrReviewOptions {
            auto_apply: true,
            repo: Some("acme/demo".to_string()),
            ..PrReviewOptions::default()
        };
        let error = review_pr(&fixture.repo, 5, &options).unwrap_err();
        assert!(error.contains("does not match PR head"));
        let content = fs::read_to_string(fixture.repo.join("lib.rs")).unwrap();
        assert_eq!(content, "one\ntwo\nthree\nfour\n");
    }

    #[test]
    fn wildcard_and_suggestion_helpers_work() {
        assert!(wildcard_match("dependabot[bot]", "*[bot]"));
        assert!(wildcard_match("github-actions", "github-*"));
        assert!(!wildcard_match("alice", "*[bot]"));
        assert_eq!(
            extract_suggestion("please change\n```suggestion\nlet x = 1;\nlet y = 2;\n```\nthanks"),
            Some("let x = 1;\nlet y = 2;".to_string())
        );
        assert!(extract_suggestion("no suggestion here").is_none());
    }
}
