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
