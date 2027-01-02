use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStatusEntry {
    pub path: String,
    pub index_status: String,
    pub worktree_status: String,
    pub status: String,
}

impl GitStatusEntry {
    pub fn staged(&self) -> bool {
        self.index_status != " " && self.index_status != "?"
    }

    pub fn unstaged(&self) -> bool {
        self.worktree_status != " " && self.worktree_status != "?"
    }

    pub fn untracked(&self) -> bool {
        self.index_status == "?" && self.worktree_status == "?"
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitStatusReport {
    pub root: Option<String>,
    pub branch: Option<String>,
    pub entries: Vec<GitStatusEntry>,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
}

impl GitStatusReport {
    pub fn clean(&self) -> bool {
        self.entries.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBranchInfo {
    pub name: String,
    pub current: bool,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStashEntry {
    pub index: usize,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRemoteInfo {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitWorktreeInfo {
    pub path: String,
    pub head: String,
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBlameLine {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub line: usize,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitConflictReport {
    pub operation: Option<String>,
    pub conflicts: Vec<String>,
}

impl GitConflictReport {
    pub fn in_progress(&self) -> bool {
        self.operation.is_some() || !self.conflicts.is_empty()
    }
}

pub fn run_git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("git failed to start: {err}"))?;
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

pub fn discover_repo(cwd: &Path) -> Option<PathBuf> {
    run_git(cwd, &["rev-parse", "--show-toplevel"])
        .ok()
        .map(|value| PathBuf::from(value.trim()))
        .filter(|path| !path.as_os_str().is_empty())
}

pub fn current_branch(cwd: &Path) -> Option<String> {
    run_git(cwd, &["rev-parse", "--abbrev-ref", "HEAD"])
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn parse_porcelain(output: &str) -> Vec<GitStatusEntry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        if line.len() < 4 {
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let index = chars.first().copied().unwrap_or(' ');
        let worktree = chars.get(1).copied().unwrap_or(' ');
        let raw_path = line.get(3..).unwrap_or("").trim();
        let path = raw_path
            .rfind(" -> ")
            .map(|position| raw_path[position + 4..].to_string())
            .unwrap_or_else(|| raw_path.to_string());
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

pub fn status(cwd: &Path) -> Result<GitStatusReport, String> {
    let output = run_git(cwd, &["status", "--porcelain=v1"])?;
    let entries = parse_porcelain(&output);
    let staged = entries.iter().filter(|entry| entry.staged()).count();
    let unstaged = entries.iter().filter(|entry| entry.unstaged()).count();
    let untracked = entries.iter().filter(|entry| entry.untracked()).count();
    Ok(GitStatusReport {
        root: discover_repo(cwd).map(|path| path.display().to_string()),
        branch: current_branch(cwd),
        entries,
        staged,
        unstaged,
        untracked,
    })
}

pub fn parse_branches(output: &str) -> Vec<GitBranchInfo> {
    output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\u{1f}').collect();
            if fields.len() < 4 {
                return None;
            }
            Some(GitBranchInfo {
                name: fields[0].to_string(),
                current: fields[1].trim() == "*",
                upstream: (!fields[2].is_empty()).then(|| fields[2].to_string()),
                ahead: track_count(fields[3], "ahead"),
                behind: track_count(fields[3], "behind"),
            })
        })
        .collect()
}

pub fn branches(cwd: &Path) -> Result<Vec<GitBranchInfo>, String> {
    let output = run_git(
        cwd,
        &[
            "branch",
            "--format=%(refname:short)%1f%(HEAD)%1f%(upstream:short)%1f%(upstream:track,nobracket)",
        ],
    )?;
    Ok(output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\u{1f}').collect();
            if fields.len() < 4 {
                return None;
            }
            let track = fields[3];
            let ahead = track_count(track, "ahead");
            let behind = track_count(track, "behind");
            Some(GitBranchInfo {
                name: fields[0].to_string(),
                current: fields[1].trim() == "*",
                upstream: (!fields[2].is_empty()).then(|| fields[2].to_string()),
                ahead,
                behind,
            })
        })
        .collect())
}

fn track_count(track: &str, name: &str) -> usize {
    track
        .split(',')
        .find_map(|part| {
            let part = part.trim();
            part.strip_prefix(&format!("{name} "))
                .and_then(|value| value.trim().parse().ok())
        })
        .unwrap_or(0)
}

pub fn parse_stash_list(output: &str) -> Vec<GitStashEntry> {
    output
        .lines()
        .enumerate()
        .map(|(index, line)| GitStashEntry {
            index,
            message: line.to_string(),
        })
        .collect()
}

pub fn stash_list(cwd: &Path) -> Result<Vec<GitStashEntry>, String> {
    let output = run_git(cwd, &["stash", "list"])?;
    Ok(parse_stash_list(&output))
}

pub fn parse_remotes(output: &str) -> Vec<GitRemoteInfo> {
    output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\u{1f}').collect();
            (fields.len() >= 2).then(|| GitRemoteInfo {
                name: fields[0].to_string(),
                url: fields[1].to_string(),
            })
        })
        .collect()
}

pub fn remotes(cwd: &Path) -> Result<Vec<GitRemoteInfo>, String> {
    let output = run_git(cwd, &["remote", "-v"])?;
    let mut seen = Vec::new();
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else { continue };
        let Some(url) = parts.next() else { continue };
        if !seen
            .iter()
            .any(|remote: &GitRemoteInfo| remote.name == name)
        {
            seen.push(GitRemoteInfo {
                name: name.to_string(),
                url: url.to_string(),
            });
        }
    }
    Ok(seen)
}

pub fn parse_worktrees(output: &str) -> Vec<GitWorktreeInfo> {
    let mut worktrees = Vec::new();
    for block in output.split("\n\n") {
        let mut path = None;
        let mut head = String::new();
        let mut branch = None;
        let mut detached = false;
        let mut bare = false;
        for line in block.lines() {
            if let Some(value) = line.strip_prefix("worktree ") {
                path = Some(value.to_string());
            } else if let Some(value) = line.strip_prefix("HEAD ") {
                head = value.to_string();
            } else if let Some(value) = line.strip_prefix("branch ") {
                branch = Some(value.trim_start_matches("refs/heads/").to_string());
            } else if line == "detached" {
                detached = true;
            } else if line == "bare" {
                bare = true;
            }
        }
        if let Some(path) = path {
            worktrees.push(GitWorktreeInfo {
                path,
                head,
                branch,
                detached,
                bare,
            });
        }
    }
    worktrees
}

pub fn worktrees(cwd: &Path) -> Result<Vec<GitWorktreeInfo>, String> {
    let output = run_git(cwd, &["worktree", "list", "--porcelain"])?;
    Ok(parse_worktrees(&output))
}

pub fn parse_blame(output: &str) -> Vec<GitBlameLine> {
    let mut lines = Vec::new();
    let mut hash = String::new();
    let mut author = String::new();
    let mut date = String::new();
    for line in output.lines() {
        if let Some(value) = line.strip_prefix('\t') {
            lines.push(GitBlameLine {
                hash: hash.split(' ').next().unwrap_or("").to_string(),
                author: author.clone(),
                date: date.clone(),
                line: lines.len() + 1,
                text: value.to_string(),
            });
            continue;
        }
        if let Some(value) = line.strip_prefix("author ") {
            author = value.to_string();
        } else if let Some(value) = line.strip_prefix("author-time ") {
            date = value.to_string();
        } else if line.len() >= 40 && line.chars().take(40).all(|ch| ch.is_ascii_hexdigit()) {
            hash = line.to_string();
        }
    }
    lines
}

pub fn blame(
    cwd: &Path,
    path: &str,
    start: Option<u32>,
    end: Option<u32>,
) -> Result<Vec<GitBlameLine>, String> {
    let mut args = vec!["blame".to_string(), "--line-porcelain".to_string()];
    if let (Some(start), Some(end)) = (start, end) {
        args.push("-L".to_string());
        args.push(format!("{start},{end}"));
    }
    args.push("--".to_string());
    args.push(path.to_string());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = run_git(cwd, &refs)?;
    Ok(parse_blame(&output))
}

pub fn conflict_report(cwd: &Path) -> GitConflictReport {
    let operation =
        if cwd.join(".git/rebase-merge").exists() || cwd.join(".git/rebase-apply").exists() {
            Some("rebase".to_string())
        } else if cwd.join(".git/MERGE_HEAD").exists() {
            Some("merge".to_string())
        } else if cwd.join(".git/CHERRY_PICK_HEAD").exists() {
            Some("cherry-pick".to_string())
        } else {
            None
        };
    let conflicts = run_git(cwd, &["diff", "--name-only", "--diff-filter=U"])
        .map(|output| {
            output
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    GitConflictReport {
        operation,
        conflicts,
    }
}

pub fn suggest_commit_message(entries: &[GitStatusEntry], amend: bool) -> String {
    if amend {
        return "Updated last commit".to_string();
    }
    if entries.is_empty() {
        return "Updated workspace".to_string();
    }
    let new_only = entries
        .iter()
        .all(|entry| entry.untracked() || entry.index_status == "A");
    let verb = if new_only { "Added" } else { "Updated" };
    if entries.len() == 1 {
        format!("{verb} {}", entries[0].path)
    } else if entries.len() <= 3 {
        let names: Vec<&str> = entries.iter().map(|entry| entry.path.as_str()).collect();
        format!("{verb} {}", names.join(", "))
    } else {
        format!("{verb} {} files", entries.len())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommitInfo {
    pub hash: String,
    pub author: String,
    pub date: String,
    pub subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDiffHunk {
    pub header: String,
    pub lines: Vec<String>,
}

fn run_git_with_stdin(cwd: &Path, args: &[&str], input: &str) -> Result<String, String> {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("git failed to start: {err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let output = child
        .wait_with_output()
        .map_err(|err| format!("git failed: {err}"))?;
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

pub fn diff_text(cwd: &Path, path: &str, staged: bool) -> Result<String, String> {
    let mut args = vec!["diff"];
    if staged {
        args.push("--cached");
    }
    args.push("--");
    args.push(path);
    run_git(cwd, &args)
}

pub fn parse_diff_hunks(diff: &str) -> Vec<GitDiffHunk> {
    let mut hunks: Vec<GitDiffHunk> = Vec::new();
    let mut current: Option<GitDiffHunk> = None;
    for line in diff.lines() {
        if line.starts_with("@@ ") {
            if let Some(hunk) = current.take() {
                hunks.push(hunk);
            }
            current = Some(GitDiffHunk {
                header: line.to_string(),
                lines: Vec::new(),
            });
        } else if let Some(hunk) = current.as_mut() {
            if line.starts_with("diff --git") || line.starts_with("index ") {
                if let Some(hunk) = current.take() {
                    hunks.push(hunk);
                }
            } else {
                hunk.lines.push(line.to_string());
            }
        }
    }
    if let Some(hunk) = current {
        hunks.push(hunk);
    }
    hunks
}

fn patch_for_hunk(path: &str, hunk: &GitDiffHunk, line_index: Option<usize>) -> String {
    let mut lines = vec![
        format!("--- a/{path}"),
        format!("+++ b/{path}"),
        hunk.header.clone(),
    ];
    if let Some(line_index) = line_index {
        if let Some(selected) = hunk.lines.get(line_index) {
            if selected.starts_with('+') || selected.starts_with('-') {
                let changed = hunk
                    .lines
                    .iter()
                    .filter(|line| line.starts_with('+') || line.starts_with('-'))
                    .count();
                if changed == 1 {
                    lines.extend(hunk.lines.iter().cloned());
                } else {
                    let old_count = hunk
                        .lines
                        .iter()
                        .filter(|line| !line.starts_with('+'))
                        .count();
                    let new_count = hunk
                        .lines
                        .iter()
                        .filter(|line| !line.starts_with('-'))
                        .count();
                    let marker = selected.chars().next().unwrap_or(' ');
                    let old_new = if marker == '+' {
                        (old_count, new_count.saturating_sub(1))
                    } else {
                        (old_count.saturating_sub(1), new_count)
                    };
                    let mut header_parts = hunk.header.split_whitespace();
                    let old_part = header_parts.nth(1).unwrap_or("-0,0");
                    let new_part = header_parts.next().unwrap_or("+0,0");
                    let old_start = old_part
                        .trim_start_matches('-')
                        .split(',')
                        .next()
                        .unwrap_or("0");
                    let new_start = new_part
                        .trim_start_matches('+')
                        .split(',')
                        .next()
                        .unwrap_or("0");
                    let (old_count_new, new_count_new) = old_new;
                    lines[2] =
                        format!("@@ -{old_start},{old_count_new} +{new_start},{new_count_new} @@");
                    for line in &hunk.lines {
                        if line == selected || line.starts_with(' ') {
                            lines.push(line.clone());
                        } else if (selected.starts_with('+') && line.starts_with('-'))
                            || (selected.starts_with('-') && line.starts_with('+'))
                        {
                            lines.push(format!(" {}", &line[1..]));
                        }
                    }
                }
            }
        }
    } else {
        lines.extend(hunk.lines.iter().cloned());
    }
    let mut patch = lines.join("\n");
    patch.push('\n');
    patch
}

pub fn stage_paths(cwd: &Path, paths: &[String]) -> Result<String, String> {
    if paths.is_empty() {
        return Err("no paths given".to_string());
    }
    let mut args = vec!["add".to_string(), "--".to_string()];
    args.extend(paths.iter().cloned());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git(cwd, &refs)?;
    Ok(format!("staged {}", paths.join(", ")))
}

pub fn unstage_paths(cwd: &Path, paths: &[String]) -> Result<String, String> {
    if paths.is_empty() {
        return Err("no paths given".to_string());
    }
    let mut args = vec![
        "reset".to_string(),
        "-q".to_string(),
        "HEAD".to_string(),
        "--".to_string(),
    ];
    args.extend(paths.iter().cloned());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_git(cwd, &refs)?;
    Ok(format!("unstaged {}", paths.join(", ")))
}

pub fn discard_paths(cwd: &Path, paths: &[String]) -> Result<String, String> {
    if paths.is_empty() {
        return Err("no paths given".to_string());
    }
    let root = std::fs::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    for path in paths {
        let candidate = Path::new(path);
        if candidate.is_absolute()
            || candidate
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Err(format!("path must stay inside the workspace: {path}"));
        }
        let full = cwd.join(candidate);
        let parent = full.parent().unwrap_or(cwd);
        if let Ok(parent) = std::fs::canonicalize(parent) {
            if !parent.starts_with(&root) {
                return Err(format!("path must stay inside the workspace: {path}"));
            }
        }
    }
    for path in paths {
        let full = cwd.join(path);
        let tracked = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args(["ls-files", "--error-unmatch", "--", path])
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if tracked {
            run_git(cwd, &["checkout", "--", path])?;
        } else if full.exists() {
            std::fs::remove_file(&full).map_err(|err| format!("cannot remove {path}: {err}"))?;
        }
    }
    Ok(format!("discarded {}", paths.join(", ")))
}

pub fn stage_hunk(
    cwd: &Path,
    path: &str,
    hunk_index: usize,
    line_index: Option<usize>,
) -> Result<String, String> {
    let diff = diff_text(cwd, path, false)?;
    let hunks = parse_diff_hunks(&diff);
    let hunk = hunks
        .get(hunk_index)
        .ok_or_else(|| format!("hunk {hunk_index} not found for {path}"))?;
    let patch = patch_for_hunk(path, hunk, line_index);
    run_git_with_stdin(
        cwd,
        &[
            "apply",
            "--cached",
            "--unidiff-zero",
            "--whitespace=nowarn",
            "-",
        ],
        &patch,
    )?;
    Ok(format!("staged hunk {} in {path}", hunk_index + 1))
}

pub fn unstage_hunk(cwd: &Path, path: &str, hunk_index: usize) -> Result<String, String> {
    let diff = diff_text(cwd, path, true)?;
    let hunks = parse_diff_hunks(&diff);
    let hunk = hunks
        .get(hunk_index)
        .ok_or_else(|| format!("staged hunk {hunk_index} not found for {path}"))?;
    let patch = patch_for_hunk(path, hunk, None);
    run_git_with_stdin(
        cwd,
        &[
            "apply",
            "--cached",
            "--reverse",
            "--unidiff-zero",
            "--whitespace=nowarn",
            "-",
        ],
        &patch,
    )?;
    Ok(format!("unstaged hunk {} in {path}", hunk_index + 1))
}

pub fn revert_hunk(cwd: &Path, path: &str, hunk_index: usize) -> Result<String, String> {
    let diff = diff_text(cwd, path, false)?;
    let hunks = parse_diff_hunks(&diff);
    let hunk = hunks
        .get(hunk_index)
        .ok_or_else(|| format!("hunk {hunk_index} not found for {path}"))?;
    let patch = patch_for_hunk(path, hunk, None);
    run_git_with_stdin(
        cwd,
        &[
            "apply",
            "--reverse",
            "--unidiff-zero",
            "--whitespace=nowarn",
            "-",
        ],
        &patch,
    )?;
    Ok(format!("reverted hunk {} in {path}", hunk_index + 1))
}

pub fn checkout_branch(cwd: &Path, name: &str) -> Result<String, String> {
    run_git(cwd, &["checkout", name])?;
    Ok(format!("switched to {name}"))
}

pub fn create_branch(cwd: &Path, name: &str) -> Result<String, String> {
    run_git(cwd, &["checkout", "-b", name])?;
    Ok(format!("created and switched to {name}"))
}

pub fn delete_branch(cwd: &Path, name: &str, force: bool) -> Result<String, String> {
    if force {
        run_git(cwd, &["branch", "-D", name])?;
    } else {
        run_git(cwd, &["branch", "-d", name])?;
    }
    Ok(format!("deleted branch {name}"))
}

pub fn commit(cwd: &Path, message: &str, amend: bool, staged_only: bool) -> Result<String, String> {
    if message.trim().is_empty() {
        return Err("commit message must not be empty".to_string());
    }
    if !staged_only {
        run_git(cwd, &["add", "-A"])?;
    }
    let mut args = vec!["commit", "-m", message.trim()];
    if amend {
        args.push("--amend");
    }
    let output = run_git(cwd, &args)?;
    Ok(output.lines().next().unwrap_or("committed").to_string())
}

pub fn stash_push(cwd: &Path, message: Option<&str>) -> Result<String, String> {
    match message.filter(|value| !value.trim().is_empty()) {
        Some(message) => run_git(cwd, &["stash", "push", "-u", "-m", message.trim()])?,
        None => run_git(cwd, &["stash", "push", "-u"])?,
    };
    Ok("stashed changes".to_string())
}

pub fn stash_pop(cwd: &Path) -> Result<String, String> {
    run_git(cwd, &["stash", "pop"])?;
    Ok("popped stash".to_string())
}

pub fn stash_apply(cwd: &Path, index: usize) -> Result<String, String> {
    run_git(cwd, &["stash", "apply", &format!("stash@{{{index}}}")])?;
    Ok(format!("applied stash@{index}"))
}

pub fn stash_drop(cwd: &Path, index: usize) -> Result<String, String> {
    run_git(cwd, &["stash", "drop", &format!("stash@{{{index}}}")])?;
    Ok(format!("dropped stash@{index}"))
}

fn network_command(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("git failed to start: {err}"))?;
    let mut lines = Vec::new();
    for line in String::from_utf8_lossy(&output.stderr).lines() {
        if !line.trim().is_empty() {
            lines.push(line.to_string());
        }
    }
    for line in String::from_utf8_lossy(&output.stdout).lines() {
        if !line.trim().is_empty() {
            lines.push(line.to_string());
        }
    }
    let text = lines.join("\n");
    if !output.status.success() {
        return Err(if text.is_empty() {
            format!(
                "git exited with status {}",
                output.status.code().unwrap_or(-1)
            )
        } else {
            text
        });
    }
    Ok(if text.is_empty() {
        "done".to_string()
    } else {
        text
    })
}

pub fn fetch(cwd: &Path) -> Result<String, String> {
    network_command(cwd, &["fetch", "--all", "--prune"])
}

pub fn pull(cwd: &Path) -> Result<String, String> {
    network_command(cwd, &["pull", "--rebase"])
}

pub fn push(cwd: &Path) -> Result<String, String> {
    network_command(cwd, &["push"])
}

pub fn create_pr(cwd: &Path) -> Result<String, String> {
    let report = crate::auto_pr::create_auto_pr(cwd, &crate::auto_pr::AutoPrOptions::default())?;
    Ok(crate::auto_pr::format_report(&report))
}

pub fn log_list(cwd: &Path, limit: usize) -> Result<Vec<GitCommitInfo>, String> {
    let format = "--pretty=format:%H%x1f%an%x1f%ar%x1f%s";
    let count = format!("-n{}", limit.max(1));
    let output = run_git(cwd, &["log", count.as_str(), format])?;
    Ok(output
        .lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split('\u{1f}').collect();
            (fields.len() >= 4).then(|| GitCommitInfo {
                hash: fields[0].to_string(),
                author: fields[1].to_string(),
                date: fields[2].to_string(),
                subject: fields[3].to_string(),
            })
        })
        .collect())
}

pub fn resolve_conflict(cwd: &Path, path: &str, side: &str) -> Result<String, String> {
    let flag = match side {
        "ours" => "--ours",
        "theirs" => "--theirs",
        _ => return Err(format!("unknown conflict side: {side}")),
    };
    run_git(cwd, &["checkout", flag, "--", path])?;
    run_git(cwd, &["add", "--", path])?;
    Ok(format!("took {side} for {path}"))
}

pub fn mark_resolved(cwd: &Path, path: &str) -> Result<String, String> {
    run_git(cwd, &["add", "--", path])?;
    Ok(format!("marked {path} resolved"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discard_refuses_paths_outside_the_workspace() {
        let root = std::env::temp_dir().join(format!(
            "tipple-discard-scope-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let outside = root.join("outside.txt");
        std::fs::write(&outside, "keep\n").unwrap();
        let error = discard_paths(&repo, &["../outside.txt".to_string()]).unwrap_err();
        assert!(error.contains("inside the workspace"), "{error}");
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&root, repo.join("linked")).unwrap();
            let error = discard_paths(&repo, &["linked/outside.txt".to_string()]).unwrap_err();
            assert!(error.contains("inside the workspace"), "{error}");
            assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep\n");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_porcelain_categories_and_renames() {
        let entries = parse_porcelain(
            "M  staged.txt\n M unstaged.txt\n?? new.txt\nR  old.txt -> newname.txt\n",
        );
        assert_eq!(entries.len(), 4);
        assert!(entries[0].staged());
        assert!(!entries[0].unstaged());
        assert!(entries[1].unstaged());
        assert!(entries[2].untracked());
        assert_eq!(entries[3].path, "newname.txt");
    }

    #[test]
    fn parses_branches_stash_remotes_worktrees_and_blame() {
        let branches = parse_branches(
            "main\u{1f}*\u{1f}origin/main\u{1f}ahead 2, behind 1\nfeature\u{1f} \u{1f}\u{1f}\n",
        );
        assert_eq!(branches.len(), 2);
        assert!(branches[0].current);
        assert_eq!(branches[0].ahead, 2);
        assert_eq!(branches[0].behind, 1);

        let stash = parse_stash_list("stash@{0}: WIP on main: abc test\n");
        assert_eq!(stash[0].index, 0);
        assert!(stash[0].message.contains("WIP"));

        let remotes = parse_remotes("origin\u{1f}https://example.com/repo.git\n");
        assert_eq!(remotes[0].name, "origin");

        let worktrees = parse_worktrees("worktree /tmp/main\nHEAD abc\nbranch refs/heads/main\n\nworktree /tmp/feat\nHEAD def\ndetached\n");
        assert_eq!(worktrees.len(), 2);
        assert_eq!(worktrees[0].branch.as_deref(), Some("main"));
        assert!(worktrees[1].detached);

        let blame = parse_blame("abcdef0123456789abcdef0123456789abcdef01 1 1 1\nauthor Alice\nauthor-time 1700000000\n\tlet value = 1;\n");
        assert_eq!(blame[0].author, "Alice");
        assert_eq!(blame[0].text, "let value = 1;");
    }

    fn git(dir: &Path, args: &[&str]) -> String {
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
        String::from_utf8_lossy(&output.stdout).to_string()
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
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.email", "test@example.com"]);
        git(&dir, &["config", "user.name", "Test"]);
        dir
    }

    #[test]
    fn parse_diff_hunks_keeps_lines_starting_with_dashes() {
        let diff = "diff --git a/q.sql b/q.sql\nindex 1111111..2222222 100644\n--- a/q.sql\n+++ b/q.sql\n@@ -1,2 +1,1 @@\n--- old comment\n select 1;\n";
        let hunks = parse_diff_hunks(diff);
        assert_eq!(hunks.len(), 1);
        assert_eq!(hunks[0].header, "@@ -1,2 +1,1 @@");
        assert_eq!(
            hunks[0].lines,
            vec!["--- old comment".to_string(), " select 1;".to_string()]
        );
        let added =
            "diff --git a/q.rs b/q.rs\n--- a/q.rs\n+++ b/q.rs\n@@ -1,1 +1,2 @@\n keep\n+++ extra\n";
        let hunks = parse_diff_hunks(added);
        assert_eq!(hunks.len(), 1);
        assert_eq!(
            hunks[0].lines,
            vec![" keep".to_string(), "+++ extra".to_string()]
        );
    }

    #[test]
    fn stage_unstage_hunk_and_branch_actions_work_in_repo() {
        let dir = temp_repo("actions");
        std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Initial"]);
        std::fs::write(dir.join("a.txt"), "ONE\ntwo\nthree\n").unwrap();
        let diff = diff_text(&dir, "a.txt", false).unwrap();
        let hunks = parse_diff_hunks(&diff);
        assert!(!hunks.is_empty());
        stage_hunk(&dir, "a.txt", 0, None).unwrap();
        let report = status(&dir).unwrap();
        assert_eq!(report.staged, 1);
        unstage_hunk(&dir, "a.txt", 0).unwrap();
        assert_eq!(status(&dir).unwrap().staged, 0);
        stage_paths(&dir, &["a.txt".to_string()]).unwrap();
        assert_eq!(status(&dir).unwrap().staged, 1);
        commit(&dir, "Updated a.txt", false, true).unwrap();
        assert!(status(&dir).unwrap().clean());
        create_branch(&dir, "feature").unwrap();
        assert_eq!(current_branch(&dir).as_deref(), Some("feature"));
        checkout_branch(&dir, "master")
            .or_else(|_| checkout_branch(&dir, "main"))
            .unwrap();
        delete_branch(&dir, "feature", false).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stash_and_conflict_detection_work_in_repo() {
        let dir = temp_repo("stash");
        std::fs::write(dir.join("f.txt"), "base\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Initial"]);
        std::fs::write(dir.join("f.txt"), "changed\n").unwrap();
        stash_push(&dir, Some("wip")).unwrap();
        let stashes = stash_list(&dir).unwrap();
        assert_eq!(stashes.len(), 1);
        assert!(stashes[0].message.contains("wip"));
        stash_pop(&dir).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("f.txt")).unwrap(),
            "changed\n"
        );
        commit(&dir, "Updated f", false, false).unwrap();
        create_branch(&dir, "other").unwrap();
        std::fs::write(dir.join("f.txt"), "other\n").unwrap();
        commit(&dir, "Updated other", false, false).unwrap();
        checkout_branch(&dir, "main")
            .or_else(|_| checkout_branch(&dir, "master"))
            .unwrap();
        std::fs::write(dir.join("f.txt"), "main\n").unwrap();
        commit(&dir, "Updated main", false, false).unwrap();
        let output = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["merge", "other"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        let report = conflict_report(&dir);
        assert!(report.conflicts.contains(&"f.txt".to_string()));
        resolve_conflict(&dir, "f.txt", "ours").unwrap();
        assert!(!conflict_report(&dir)
            .conflicts
            .contains(&"f.txt".to_string()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn proposes_house_style_commit_messages() {
        let entries = parse_porcelain("?? a.txt\n?? b.txt\n");
        assert_eq!(
            suggest_commit_message(&entries, false),
            "Added a.txt, b.txt"
        );
        let entries = parse_porcelain("M  a.txt\n");
        assert_eq!(suggest_commit_message(&entries, false), "Updated a.txt");
        assert_eq!(
            suggest_commit_message(&entries, true),
            "Updated last commit"
        );
    }
}
