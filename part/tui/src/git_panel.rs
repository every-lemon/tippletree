use std::path::Path;

use tipple_tools::git_ops;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitAction {
    Status,
    Stage(String),
    Unstage(String),
    StageHunk {
        path: String,
        hunk: usize,
        line: Option<usize>,
    },
    RevertHunk {
        path: String,
        hunk: usize,
    },
    Discard {
        path: String,
        confirmed: bool,
    },
    Checkout(String),
    CreateBranch(String),
    DeleteBranch(String),
    Commit {
        message: String,
        amend: bool,
        staged_only: bool,
    },
    StashPush(Option<String>),
    StashList,
    StashPop,
    StashApply(usize),
    StashDrop(usize),
    Fetch,
    Pull,
    Push,
    CreatePr,
    Conflicts,
    Resolve {
        path: String,
        side: String,
    },
    Log(usize),
    Blame(String),
}

#[derive(Debug, Clone, Default)]
pub struct GitPanelData {
    pub status: Option<git_ops::GitStatusReport>,
    pub branches: Vec<git_ops::GitBranchInfo>,
    pub stashes: Vec<git_ops::GitStashEntry>,
    pub conflicts: Vec<String>,
    pub operation: Option<String>,
    pub log: Vec<git_ops::GitCommitInfo>,
}

pub fn refresh_git_panel(cwd: &Path) -> GitPanelData {
    let Ok(status) = git_ops::status(cwd) else {
        return GitPanelData::default();
    };
    let branches = git_ops::branches(cwd).unwrap_or_default();
    let stashes = git_ops::stash_list(cwd).unwrap_or_default();
    let report = git_ops::conflict_report(cwd);
    let log = git_ops::log_list(cwd, 10).unwrap_or_default();
    GitPanelData {
        status: Some(status),
        branches,
        stashes,
        conflicts: report.conflicts,
        operation: report.operation,
        log,
    }
}

pub fn execute_git_action(cwd: &Path, action: &GitAction) -> Result<String, String> {
    if git_ops::discover_repo(cwd).is_none() {
        return Err("no git repository".to_string());
    }
    match action {
        GitAction::Status => git_ops::status(cwd).map(|report| {
            let branch = report.branch.unwrap_or_else(|| "detached".to_string());
            let mut text = format!(
                "{branch} · {} staged, {} unstaged, {} untracked\n",
                report.staged, report.unstaged, report.untracked
            );
            for entry in report.entries {
                text.push_str(&format!(" {} {}\n", entry.status, entry.path));
            }
            text
        }),
        GitAction::Stage(path) => git_ops::stage_paths(cwd, std::slice::from_ref(path)),
        GitAction::Unstage(path) => git_ops::unstage_paths(cwd, std::slice::from_ref(path)),
        GitAction::StageHunk { path, hunk, line } => git_ops::stage_hunk(cwd, path, *hunk, *line),
        GitAction::RevertHunk { path, hunk } => git_ops::revert_hunk(cwd, path, *hunk),
        GitAction::Discard { path, confirmed } => {
            if !*confirmed {
                Err("discard requires confirmation".to_string())
            } else {
                git_ops::discard_paths(cwd, std::slice::from_ref(path))
            }
        }
        GitAction::Checkout(name) => git_ops::checkout_branch(cwd, name),
        GitAction::CreateBranch(name) => git_ops::create_branch(cwd, name),
        GitAction::DeleteBranch(name) => git_ops::delete_branch(cwd, name, false),
        GitAction::Commit {
            message,
            amend,
            staged_only,
        } => git_ops::commit(cwd, message, *amend, *staged_only),
        GitAction::StashPush(message) => git_ops::stash_push(cwd, message.as_deref()),
        GitAction::StashList => git_ops::stash_list(cwd).map(|stashes| {
            stashes
                .iter()
                .map(|stash| format!("stash@{{{}}}: {}\n", stash.index, stash.message))
                .collect::<String>()
        }),
        GitAction::StashPop => git_ops::stash_pop(cwd),
        GitAction::StashApply(index) => git_ops::stash_apply(cwd, *index),
        GitAction::StashDrop(index) => git_ops::stash_drop(cwd, *index),
        GitAction::Fetch => git_ops::fetch(cwd),
        GitAction::Pull => git_ops::pull(cwd),
        GitAction::Push => git_ops::push(cwd),
        GitAction::CreatePr => git_ops::create_pr(cwd),
        GitAction::Conflicts => {
            let report = git_ops::conflict_report(cwd);
            if report.conflicts.is_empty() {
                Ok("no conflicts\n".to_string())
            } else {
                Ok(format!(
                    "{}{}",
                    report
                        .operation
                        .map(|op| format!("operation: {op}\n"))
                        .unwrap_or_default(),
                    report.conflicts.join("\n")
                ))
            }
        }
        GitAction::Resolve { path, side } => git_ops::resolve_conflict(cwd, path, side),
        GitAction::Log(limit) => git_ops::log_list(cwd, *limit).map(|commits| {
            commits
                .into_iter()
                .map(|commit| {
                    format!(
                        "{} {} — {}\n",
                        &commit.hash[..7.min(commit.hash.len())],
                        commit.subject,
                        commit.author
                    )
                })
                .collect::<String>()
        }),
        GitAction::Blame(path) => git_ops::blame(cwd, path, None, None).map(|lines| {
            lines
                .into_iter()
                .map(|line| {
                    format!(
                        "{} {} {}: {}\n",
                        &line.hash[..7.min(line.hash.len())],
                        line.author,
                        line.line,
                        line.text
                    )
                })
                .collect::<String>()
        }),
    }
}

fn tokenize_command(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut started = false;
    for ch in raw.chars() {
        match quote {
            Some(active) if ch == active => quote = None,
            Some(_) => current.push(ch),
            None => match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    started = true;
                }
                ch if ch.is_whitespace() => {
                    if started {
                        tokens.push(std::mem::take(&mut current));
                        started = false;
                    }
                }
                ch => {
                    current.push(ch);
                    started = true;
                }
            },
        }
    }
    if started {
        tokens.push(current);
    }
    tokens
}

pub fn run_git_command(cwd: &Path, raw: &str) -> Result<String, String> {
    let tokens = tokenize_command(raw);
    let command = tokens.first().map(String::as_str).unwrap_or("status");
    let rest: Vec<String> = tokens.iter().skip(1).cloned().collect();
    let sanitized: Vec<String> = rest
        .iter()
        .filter(|value| *value != "--yes")
        .cloned()
        .collect();
    let action = match command {
        "status" => GitAction::Status,
        "stage" | "add" => {
            if sanitized.len() >= 3 && sanitized[0] == "-p" {
                GitAction::StageHunk {
                    path: sanitized[1].clone(),
                    hunk: sanitized[2].parse().unwrap_or(0),
                    line: sanitized.get(3).and_then(|value| value.parse().ok()),
                }
            } else {
                GitAction::Stage(sanitized.first().cloned().unwrap_or_default())
            }
        }
        "unstage" | "reset" => GitAction::Unstage(sanitized.first().cloned().unwrap_or_default()),
        "discard" | "revert" => GitAction::Discard {
            path: sanitized.first().cloned().unwrap_or_default(),
            confirmed: rest.iter().any(|value| value == "--yes"),
        },
        "commit" => {
            let amend = sanitized.iter().any(|value| value == "--amend");
            let staged_only = sanitized.iter().any(|value| value == "--staged-only");
            let message_parts: Vec<String> = sanitized
                .iter()
                .filter(|value| !matches!(value.as_str(), "--amend" | "--staged-only" | "-m"))
                .cloned()
                .collect();
            let message = if message_parts.is_empty() {
                git_ops::status(cwd)
                    .map(|report| git_ops::suggest_commit_message(&report.entries, amend))
                    .unwrap_or_else(|_| "Updated workspace".to_string())
            } else {
                message_parts.join(" ")
            };
            GitAction::Commit {
                message,
                amend,
                staged_only,
            }
        }
        "branch" | "branches" => {
            if sanitized.is_empty() {
                return git_ops::branches(cwd).map(|branches| {
                    branches
                        .into_iter()
                        .map(|branch| {
                            format!(
                                "{}{} ↑{} ↓{}\n",
                                if branch.current { "*" } else { " " },
                                branch.name,
                                branch.ahead,
                                branch.behind
                            )
                        })
                        .collect::<String>()
                });
            }
            match sanitized[0].as_str() {
                "checkout" | "switch" => {
                    GitAction::Checkout(sanitized.get(1).cloned().unwrap_or_default())
                }
                "create" => GitAction::CreateBranch(sanitized.get(1).cloned().unwrap_or_default()),
                "delete" => GitAction::DeleteBranch(sanitized.get(1).cloned().unwrap_or_default()),
                other => GitAction::Checkout(other.to_string()),
            }
        }
        "stash" => match sanitized.first().map(String::as_str) {
            None | Some("list") => GitAction::StashList,
            Some("push") => GitAction::StashPush(sanitized.get(1).cloned()),
            Some("pop") => GitAction::StashPop,
            Some("apply") => GitAction::StashApply(
                sanitized
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0),
            ),
            Some("drop") => GitAction::StashDrop(
                sanitized
                    .get(1)
                    .and_then(|value| value.parse().ok())
                    .unwrap_or(0),
            ),
            Some(other) => return Err(format!("unknown stash subcommand: {other}")),
        },
        "fetch" => GitAction::Fetch,
        "pull" => GitAction::Pull,
        "push" => GitAction::Push,
        "pr" => GitAction::CreatePr,
        "conflicts" => GitAction::Conflicts,
        "resolve" => GitAction::Resolve {
            side: sanitized.first().cloned().unwrap_or_default(),
            path: sanitized.get(1).cloned().unwrap_or_default(),
        },
        "log" => GitAction::Log(
            sanitized
                .first()
                .and_then(|value| value.parse().ok())
                .unwrap_or(10),
        ),
        "blame" => GitAction::Blame(sanitized.first().cloned().unwrap_or_default()),
        other => return Err(format!("unknown git subcommand: {other}")),
    };
    execute_git_action(cwd, &action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {:?} failed", args);
    }

    fn repo(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-git-panel-{label}-{}-{}",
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
    fn panel_actions_stage_branch_commit_stash_and_conflict() {
        let dir = repo("panel");
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Initial"]);
        std::fs::write(dir.join("a.txt"), "two\n").unwrap();
        assert!(execute_git_action(
            &dir,
            &GitAction::Discard {
                path: "a.txt".to_string(),
                confirmed: false
            }
        )
        .is_err());
        execute_git_action(&dir, &GitAction::Stage("a.txt".to_string())).unwrap();
        let panel = refresh_git_panel(&dir);
        assert_eq!(panel.status.unwrap().staged, 1);
        execute_git_action(&dir, &GitAction::Unstage("a.txt".to_string())).unwrap();
        execute_git_action(
            &dir,
            &GitAction::StageHunk {
                path: "a.txt".to_string(),
                hunk: 0,
                line: None,
            },
        )
        .unwrap();
        execute_git_action(
            &dir,
            &GitAction::Commit {
                message: "Updated a.txt".to_string(),
                amend: false,
                staged_only: true,
            },
        )
        .unwrap();
        execute_git_action(&dir, &GitAction::CreateBranch("feature".to_string())).unwrap();
        execute_git_action(&dir, &GitAction::Checkout("main".to_string()))
            .or_else(|_| execute_git_action(&dir, &GitAction::Checkout("master".to_string())))
            .unwrap();
        std::fs::write(dir.join("b.txt"), "stash\n").unwrap();
        execute_git_action(&dir, &GitAction::StashPush(Some("wip".to_string()))).unwrap();
        assert!(!refresh_git_panel(&dir).stashes.is_empty());
        execute_git_action(&dir, &GitAction::StashPop).unwrap();
        let panel = refresh_git_panel(&dir);
        assert!(panel.status.is_some());
        assert!(execute_git_action(&dir, &GitAction::Conflicts).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn quoted_command_arguments_keep_spaces() {
        assert_eq!(
            tokenize_command("commit -m \"fixed quoted message\""),
            vec!["commit", "-m", "fixed quoted message"]
        );
        assert_eq!(
            tokenize_command("stage 'file name.txt'"),
            vec!["stage", "file name.txt"]
        );
    }

    #[test]
    fn no_repo_returns_clear_error() {
        let dir = std::env::temp_dir().join(format!("tipple-nogit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let error = execute_git_action(&dir, &GitAction::Status).unwrap_err();
        assert!(error.contains("no git repository"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
