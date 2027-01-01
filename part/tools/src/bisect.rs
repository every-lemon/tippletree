use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

static WORKTREE_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct BisectOptions {
    pub test: String,
    pub good: Option<String>,
    pub bad: Option<String>,
    pub max_steps: usize,
    pub timeout_ms: u64,
}

impl Default for BisectOptions {
    fn default() -> Self {
        Self {
            test: String::new(),
            good: None,
            bad: None,
            max_steps: 20,
            timeout_ms: 120_000,
        }
    }
}

fn git(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|err| format!("git failed to start: {err}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            stderr.trim().lines().next().unwrap_or("unknown error")
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn resolve_commit(cwd: &Path, rev: &str) -> Result<String, String> {
    Ok(git(
        cwd,
        &["rev-parse", "--verify", &format!("{rev}^{{commit}}")],
    )?
    .trim()
    .to_string())
}

fn commit_subject(cwd: &Path, sha: &str) -> String {
    git(cwd, &["show", "-s", "--format=%s", sha])
        .map(|text| text.trim().to_string())
        .unwrap_or_default()
}

fn is_ancestor(cwd: &Path, ancestor: &str, descendant: &str) -> bool {
    git(cwd, &["merge-base", "--is-ancestor", ancestor, descendant]).is_ok()
}

fn short(sha: &str) -> String {
    sha.chars().take(10).collect()
}

struct WorktreeGuard {
    repo: PathBuf,
    path: PathBuf,
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        let _ = Command::new("git")
            .args([
                "worktree",
                "remove",
                "--force",
                &self.path.to_string_lossy(),
            ])
            .current_dir(&self.repo)
            .output();
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

async fn test_commit(
    repo: &Path,
    sha: &str,
    test: &str,
    timeout_ms: u64,
) -> Result<(bool, u128), String> {
    let counter = WORKTREE_COUNTER.fetch_add(1, Ordering::SeqCst);
    let path = std::env::temp_dir().join(format!(
        "tipple-bisect-{}-{}-{}",
        std::process::id(),
        counter,
        short(sha)
    ));
    let _ = std::fs::remove_dir_all(&path);
    git(
        repo,
        &[
            "worktree",
            "add",
            "--detach",
            "--force",
            &path.to_string_lossy(),
            sha,
        ],
    )?;
    let _guard = WorktreeGuard {
        repo: repo.to_path_buf(),
        path: path.clone(),
    };
    let started = Instant::now();
    let child = tokio::process::Command::new("bash")
        .arg("-c")
        .arg(test)
        .current_dir(&path)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|err| format!("test command failed to start: {err}"))?;
    let timeout = if timeout_ms == 0 { 120_000 } else { timeout_ms };
    let passed = match tokio::time::timeout(
        Duration::from_millis(timeout),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(output)) => output.status.success(),
        Ok(Err(_)) => false,
        Err(_) => false,
    };
    Ok((passed, started.elapsed().as_millis()))
}

pub async fn run_bisect(workspace: &Path, options: &BisectOptions) -> Result<Value, String> {
    if options.test.trim().is_empty() {
        return Err("bisect requires a test command".to_string());
    }
    git(workspace, &["rev-parse", "--is-inside-work-tree"])?;
    let bad = resolve_commit(workspace, options.bad.as_deref().unwrap_or("HEAD"))?;
    let mut steps: Vec<Value> = Vec::new();
    let mut attempts = 0usize;
    let max_steps = options.max_steps.max(1);

    let (bad_passed, bad_duration) =
        test_commit(workspace, &bad, &options.test, options.timeout_ms).await?;
    attempts += 1;
    steps.push(json!({
        "sha": short(&bad),
        "subject": commit_subject(workspace, &bad),
        "passed": bad_passed,
        "duration_ms": bad_duration,
        "role": "bad",
    }));
    if bad_passed {
        return Err(format!(
            "the check passes at {} ({}); nothing to bisect",
            short(&bad),
            commit_subject(workspace, &bad)
        ));
    }

    let good = match &options.good {
        Some(good) => {
            let sha = resolve_commit(workspace, good)?;
            if sha == bad {
                return Err("good and bad resolve to the same commit".to_string());
            }
            if !is_ancestor(workspace, &sha, &bad) {
                return Err(format!(
                    "good commit {} is not an ancestor of bad {}",
                    short(&sha),
                    short(&bad)
                ));
            }
            let (passed, duration) =
                test_commit(workspace, &sha, &options.test, options.timeout_ms).await?;
            attempts += 1;
            steps.push(json!({
                "sha": short(&sha),
                "subject": commit_subject(workspace, &sha),
                "passed": passed,
                "duration_ms": duration,
                "role": "good",
            }));
            if !passed {
                return Err(format!(
                    "the check fails at good commit {} ({}); pick an earlier good revision",
                    short(&sha),
                    commit_subject(workspace, &sha)
                ));
            }
            sha
        }
        None => {
            let mut cursor = bad.clone();
            let mut found = None;
            for _ in 0..max_steps.min(30) {
                let parent = match git(workspace, &["rev-parse", "--verify", &format!("{cursor}^")])
                {
                    Ok(value) => value.trim().to_string(),
                    Err(_) => break,
                };
                if attempts >= max_steps {
                    break;
                }
                let (passed, duration) =
                    test_commit(workspace, &parent, &options.test, options.timeout_ms).await?;
                attempts += 1;
                steps.push(json!({
                    "sha": short(&parent),
                    "subject": commit_subject(workspace, &parent),
                    "passed": passed,
                    "duration_ms": duration,
                    "role": "search-good",
                }));
                if passed {
                    found = Some(parent);
                    break;
                }
                cursor = parent;
            }
            match found {
                Some(sha) => sha,
                None => {
                    return Ok(json!({
                        "found": false,
                        "reason": "no passing commit found while walking first-parent history",
                        "bad": {"sha": bad, "short": short(&bad), "subject": commit_subject(workspace, &bad)},
                        "attempts": attempts,
                        "steps": steps,
                    }))
                }
            }
        }
    };

    let list_text = git(
        workspace,
        &[
            "rev-list",
            "--first-parent",
            "--reverse",
            &format!("{good}..{bad}"),
        ],
    )?;
    let commits: Vec<String> = list_text
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    if commits.is_empty() {
        return Err("no commits between good and bad".to_string());
    }
    let mut low = 0usize;
    let mut high = commits.len() - 1;
    let mut culprit_index = commits.len() - 1;
    let mut converged = false;
    while low <= high {
        if attempts >= max_steps {
            break;
        }
        let mid = (low + high) / 2;
        let sha = &commits[mid];
        if sha == &bad || sha == &good {
            if sha == &bad {
                culprit_index = mid;
                converged = true;
                break;
            }
            low = mid + 1;
            continue;
        }
        let (passed, duration) =
            test_commit(workspace, sha, &options.test, options.timeout_ms).await?;
        attempts += 1;
        steps.push(json!({
            "sha": short(sha),
            "subject": commit_subject(workspace, sha),
            "passed": passed,
            "duration_ms": duration,
            "role": "bisect",
        }));
        if passed {
            low = mid + 1;
        } else {
            culprit_index = mid;
            converged = true;
            high = mid.saturating_sub(1);
            if mid == 0 {
                break;
            }
        }
    }
    let culprit = commits
        .get(culprit_index)
        .cloned()
        .unwrap_or_else(|| bad.clone());
    if low > high || high == usize::MAX {
        converged = true;
    }
    let found = low > high || converged;
    let detail = git(
        workspace,
        &[
            "show",
            "-s",
            "--format=%H%x1f%an%x1f%ad%x1f%s",
            "--date=iso",
            &culprit,
        ],
    )
    .unwrap_or_default();
    let mut fields = detail.trim().split('\x1f');
    let culprit_sha = fields.next().unwrap_or(&culprit).to_string();
    let culprit_author = fields.next().unwrap_or("").to_string();
    let culprit_date = fields.next().unwrap_or("").to_string();
    let culprit_subject = fields.next().unwrap_or("").to_string();
    let patch = git(
        workspace,
        &["show", "--stat", "--patch", "--format=", &culprit],
    )
    .unwrap_or_default();
    let diff: String = patch.chars().take(4000).collect();
    let remaining: Vec<String> = if found {
        Vec::new()
    } else {
        commits.iter().skip(low).map(|sha| short(sha)).collect()
    };
    Ok(json!({
        "found": found,
        "culprit": {
            "sha": culprit_sha,
            "short": short(&culprit_sha),
            "subject": culprit_subject,
            "author": culprit_author,
            "date": culprit_date,
        },
        "good": {"sha": good, "short": short(&good), "subject": commit_subject(workspace, &good)},
        "bad": {"sha": bad, "short": short(&bad), "subject": commit_subject(workspace, &bad)},
        "attempts": attempts,
        "max_steps": max_steps,
        "steps": steps,
        "diff": diff,
        "candidates": remaining,
        "revert_hint": format!("git revert {}", short(&culprit)),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn commit_file(dir: &Path, content: &str, message: &str) -> String {
        std::fs::write(dir.join("app.txt"), content).unwrap();
        run_git(dir, &["add", "app.txt"]);
        run_git(dir, &["commit", "-m", message]);
        git(dir, &["rev-parse", "HEAD"]).unwrap().trim().to_string()
    }

    fn synthetic_repo(name: &str) -> (PathBuf, Vec<String>) {
        let dir = std::env::temp_dir().join(format!("tipple-bisect-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run_git(&dir, &["init", "-q"]);
        run_git(&dir, &["config", "user.email", "test@example.com"]);
        run_git(&dir, &["config", "user.name", "Test User"]);
        std::fs::write(dir.join("check.sh"), "! grep -q broken app.txt\n").unwrap();
        run_git(&dir, &["add", "check.sh"]);
        run_git(&dir, &["commit", "-m", "initial"]);
        let mut commits = Vec::new();
        commits.push(commit_file(&dir, "ok\n", "first good"));
        commits.push(commit_file(&dir, "still ok\n", "second good"));
        commits.push(commit_file(&dir, "broken\n", "introduce broken"));
        commits.push(commit_file(&dir, "broken again\n", "touch broken"));
        (dir, commits)
    }

    #[tokio::test]
    async fn bisects_synthetic_history_to_culprit() {
        let (dir, commits) = synthetic_repo("history");
        let options = BisectOptions {
            test: "sh check.sh".to_string(),
            good: Some(commits[0].clone()),
            bad: Some(commits[3].clone()),
            max_steps: 10,
            timeout_ms: 5_000,
        };
        let result = run_bisect(&dir, &options).await.unwrap();
        assert_eq!(result["found"], true);
        assert_eq!(result["culprit"]["sha"], commits[2]);
        assert_eq!(result["culprit"]["subject"], "introduce broken");
        assert!(result["diff"].as_str().unwrap().contains("broken"));
        assert_eq!(
            result["revert_hint"],
            format!("git revert {}", &commits[2][..10])
        );
        let branch_before = git(&dir, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(branch_before.trim(), commits[3]);
        let worktrees = git(&dir, &["worktree", "list"]).unwrap();
        assert_eq!(worktrees.lines().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn finds_good_commit_when_omitted() {
        let (dir, commits) = synthetic_repo("autogood");
        let options = BisectOptions {
            test: "sh check.sh".to_string(),
            good: None,
            bad: None,
            max_steps: 10,
            timeout_ms: 5_000,
        };
        let result = run_bisect(&dir, &options).await.unwrap();
        assert_eq!(result["found"], true);
        assert_eq!(result["culprit"]["sha"], commits[2]);
        assert_eq!(result["good"]["sha"], commits[1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn passing_bad_commit_is_rejected() {
        let dir = std::env::temp_dir().join(format!("tipple-bisect-pass-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        run_git(&dir, &["init", "-q"]);
        run_git(&dir, &["config", "user.email", "test@example.com"]);
        run_git(&dir, &["config", "user.name", "Test User"]);
        commit_file(&dir, "ok\n", "good");
        let options = BisectOptions {
            test: "sh -c 'exit 0'".to_string(),
            good: None,
            bad: None,
            max_steps: 5,
            timeout_ms: 5_000,
        };
        let error = run_bisect(&dir, &options).await.unwrap_err();
        assert!(error.contains("nothing to bisect"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
