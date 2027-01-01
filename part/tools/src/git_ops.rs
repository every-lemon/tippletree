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
            format!("git exited with status {}", output.status.code().unwrap_or(-1))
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
        if !seen.iter().any(|remote: &GitRemoteInfo| remote.name == name) {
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
    let operation = if cwd.join(".git/rebase-merge").exists()
        || cwd.join(".git/rebase-apply").exists()
    {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_porcelain_categories_and_renames() {
        let entries = parse_porcelain("M  staged.txt\n M unstaged.txt\n?? new.txt\nR  old.txt -> newname.txt\n");
        assert_eq!(entries.len(), 4);
        assert!(entries[0].staged());
        assert!(!entries[0].unstaged());
        assert!(entries[1].unstaged());
        assert!(entries[2].untracked());
        assert_eq!(entries[3].path, "newname.txt");
    }

    #[test]
    fn parses_branches_stash_remotes_worktrees_and_blame() {
        let branches = parse_branches("main\u{1f}*\u{1f}origin/main\u{1f}ahead 2, behind 1\nfeature\u{1f} \u{1f}\u{1f}\n");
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

    #[test]
    fn proposes_house_style_commit_messages() {
        let entries = parse_porcelain("?? a.txt\n?? b.txt\n");
        assert_eq!(suggest_commit_message(&entries, false), "Added a.txt, b.txt");
        let entries = parse_porcelain("M  a.txt\n");
        assert_eq!(suggest_commit_message(&entries, false), "Updated a.txt");
        assert_eq!(suggest_commit_message(&entries, true), "Updated last commit");
    }
}
