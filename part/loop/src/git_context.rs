use std::path::Path;
use std::process::{Command, Stdio};

fn git(cwd: &Path, args: &[&str]) -> Option<String> {
    let path = std::env::var("PATH").unwrap_or_default();
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .env("PATH", path)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

pub async fn snapshot(cwd: &Path) -> Option<String> {
    let inside = git(cwd, &["rev-parse", "--is-inside-work-tree"])?;
    if inside.trim() != "true" {
        return None;
    }
    let branch = match git(cwd, &["rev-parse", "--abbrev-ref", "HEAD"]) {
        Some(branch) if branch.trim() != "HEAD" && !branch.trim().is_empty() => {
            branch.trim().to_string()
        }
        _ => git(cwd, &["rev-parse", "--short", "HEAD"])
            .map(|value| value.trim().to_string())
            .unwrap_or_else(|| "unknown".to_string()),
    };
    let status = git(cwd, &["status", "--porcelain=v1"]).unwrap_or_default();
    let changed: Vec<&str> = status
        .lines()
        .filter(|line| line.len() > 3)
        .filter_map(|line| line.get(3..).map(str::trim))
        .collect();
    let summary = if changed.is_empty() {
        "clean".to_string()
    } else {
        let shown: Vec<&str> = changed.iter().take(10).copied().collect();
        let more = if changed.len() > shown.len() {
            format!(" (+{} more)", changed.len() - shown.len())
        } else {
            String::new()
        };
        format!("{} changed: {}{}", changed.len(), shown.join(", "), more)
    };
    let log = git(cwd, &["log", "-3", "--pretty=format:%h %s"]).unwrap_or_default();
    let mut snapshot = format!("- branch: {branch}\n- changes: {summary}");
    if !log.trim().is_empty() {
        snapshot.push_str("\n- recent commits:");
        for line in log.lines().filter(|line| !line.trim().is_empty()) {
            snapshot.push_str(&format!("\n  - {}", line.trim()));
        }
    }
    Some(format!("Git snapshot:\n{snapshot}"))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "tipple-git-context-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn run_git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .args(args)
            .current_dir(dir)
            .status()
            .expect("git available");
        assert!(status.success(), "git {:?} failed", args);
    }

    #[tokio::test]
    async fn snapshot_is_none_outside_a_git_worktree() {
        let dir = temp_dir("none");
        assert_eq!(snapshot(&dir).await, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn snapshot_reports_branch_changes_and_recent_commits() {
        let dir = temp_dir("branch");
        run_git(&dir, &["init", "-b", "main"]);
        run_git(&dir, &["config", "user.name", "Test"]);
        run_git(&dir, &["config", "user.email", "test@example.com"]);
        fs::write(dir.join("base.txt"), "base\n").unwrap();
        run_git(&dir, &["add", "base.txt"]);
        run_git(&dir, &["commit", "-m", "initial commit"]);
        run_git(&dir, &["commit", "--allow-empty", "-m", "second commit"]);
        for index in 0..12 {
            fs::write(dir.join(format!("changed{index}.txt")), "x\n").unwrap();
        }
        let text = snapshot(&dir).await.expect("snapshot");
        assert!(text.starts_with("Git snapshot:\n"));
        assert!(text.contains("- branch: main"));
        assert!(text.contains("- changes: 12 changed:"));
        assert!(text.contains("(+2 more)"));
        assert!(text.contains("- recent commits:"));
        assert!(text.contains("- second commit"));
        assert!(text.contains("- initial commit"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn snapshot_handles_unborn_head_without_commits() {
        let dir = temp_dir("unborn");
        run_git(&dir, &["init", "-b", "main"]);
        fs::write(dir.join("untracked.txt"), "x\n").unwrap();
        let text = snapshot(&dir).await.expect("snapshot");
        assert!(text.contains("- branch: unknown"));
        assert!(text.contains("1 changed:"));
        assert!(!text.contains("- recent commits:"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn snapshot_marks_clean_worktree() {
        let dir = temp_dir("clean");
        run_git(&dir, &["init", "-b", "main"]);
        run_git(&dir, &["config", "user.name", "Test"]);
        run_git(&dir, &["config", "user.email", "test@example.com"]);
        fs::write(dir.join("base.txt"), "base\n").unwrap();
        run_git(&dir, &["add", "base.txt"]);
        run_git(&dir, &["commit", "-m", "initial"]);
        let text = snapshot(&dir).await.expect("snapshot");
        assert!(text.contains("- branch: main"));
        assert!(text.contains("- changes: clean"));
        let _ = fs::remove_dir_all(&dir);
    }
}
