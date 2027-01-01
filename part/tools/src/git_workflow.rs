use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const STACK_FILE: &str = "tipple-stack.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StackEntry {
    pub parent: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct StackMap {
    entries: BTreeMap<String, StackEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StackSubmitOptions {
    pub draft: bool,
    pub dry_run: bool,
    pub title: Option<String>,
}

fn git_output(repo: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("git failed to start: {err}"))
}

fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let output = git_output(repo, args)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let message = if stderr.is_empty() { stdout } else { stderr };
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            message.lines().next().unwrap_or("unknown error")
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git_dir(repo: &Path) -> Result<PathBuf, String> {
    let raw = git(repo, &["rev-parse", "--git-common-dir"])?
        .trim()
        .to_string();
    let path = PathBuf::from(raw);
    Ok(if path.is_absolute() {
        path
    } else {
        repo.join(path)
    })
}

fn stack_path(repo: &Path) -> Result<PathBuf, String> {
    Ok(git_dir(repo)?.join(STACK_FILE))
}

fn load_stack(repo: &Path) -> Result<StackMap, String> {
    let path = stack_path(repo)?;
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(StackMap::default()),
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    serde_json::from_str(&text)
        .map_err(|err| format!("{}: invalid stack file: {err}", path.display()))
}

fn save_stack(repo: &Path, stack: &StackMap) -> Result<(), String> {
    let path = stack_path(repo)?;
    let text = serde_json::to_string_pretty(stack).map_err(|err| err.to_string())?;
    fs::write(&path, text).map_err(|err| format!("{}: {err}", path.display()))
}

fn current_branch(repo: &Path) -> Result<String, String> {
    let branch = git(repo, &["rev-parse", "--abbrev-ref", "HEAD"])?
        .trim()
        .to_string();
    if branch.is_empty() || branch == "HEAD" {
        return Err("repository is in detached HEAD state; name a branch".to_string());
    }
    Ok(branch)
}

fn validate_branch_name(repo: &Path, branch: &str) -> Result<String, String> {
    let branch = branch.trim();
    if branch.is_empty() {
        return Err("branch name is empty".to_string());
    }
    let output = git_output(repo, &["check-ref-format", "--branch", branch])?;
    if !output.status.success() {
        return Err(format!("`{branch}` is not a valid branch name"));
    }
    Ok(branch.to_string())
}

fn branch_exists(repo: &Path, branch: &str) -> bool {
    git(
        repo,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{branch}"),
        ],
    )
    .is_ok()
}

fn resolve_branch<'a>(repo: &Path, branch: Option<&'a str>) -> Result<String, String> {
    match branch.map(str::trim).filter(|value| !value.is_empty()) {
        Some(branch) => Ok(branch.to_string()),
        None => current_branch(repo),
    }
}

fn chain_for(stack: &StackMap, branch: &str) -> Vec<String> {
    let mut chain = vec![branch.to_string()];
    let mut cursor = branch.to_string();
    while let Some(entry) = stack.entries.get(&cursor) {
        if entry.parent == cursor || chain.contains(&entry.parent) {
            break;
        }
        if stack.entries.contains_key(&entry.parent) {
            chain.push(entry.parent.clone());
            cursor = entry.parent.clone();
        } else {
            break;
        }
    }
    chain.reverse();
    chain
}

fn shell_arg(value: &str) -> String {
    if !value.is_empty()
        && value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | '/' | ':'))
    {
        return value.to_string();
    }
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub fn stack_create(repo: &Path, branch: &str, base: Option<&str>) -> Result<Value, String> {
    let branch = validate_branch_name(repo, branch)?;
    if branch_exists(repo, &branch) {
        return Err(format!(
            "branch `{branch}` already exists; switch to it or pick a new name"
        ));
    }
    let base = match base.map(str::trim).filter(|value| !value.is_empty()) {
        Some(base) => base.to_string(),
        None => current_branch(repo)?,
    };
    git(
        repo,
        &["rev-parse", "--verify", &format!("{base}^{{commit}}")],
    )
    .map_err(|_| format!("base revision `{base}` does not exist"))?;
    git(repo, &["switch", "-c", &branch, &base])?;
    let mut stack = load_stack(repo)?;
    stack.entries.insert(
        branch.clone(),
        StackEntry {
            parent: base.clone(),
        },
    );
    save_stack(repo, &stack)?;
    Ok(json!({
        "action": "create",
        "branch": branch,
        "base": base,
    }))
}

pub fn stack_list(repo: &Path) -> Result<Value, String> {
    let stack = load_stack(repo)?;
    let entries: Vec<Value> = stack
        .entries
        .iter()
        .map(|(branch, entry)| {
            json!({
                "branch": branch,
                "parent": entry.parent,
                "chain": chain_for(&stack, branch),
            })
        })
        .collect();
    Ok(json!({ "entries": entries }))
}

pub fn stack_restack(repo: &Path, branch: Option<&str>) -> Result<Value, String> {
    let branch = resolve_branch(repo, branch)?;
    let stack = load_stack(repo)?;
    let Some(entry) = stack.entries.get(&branch) else {
        return Err(format!(
            "branch `{branch}` is not tracked in a stack; create one with `stack create`"
        ));
    };
    let parent = entry.parent.clone();
    git(repo, &["switch", &branch])?;
    let output = git_output(repo, &["rebase", &parent])?;
    if !output.status.success() {
        let _ = git(repo, &["rebase", "--abort"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "rebase of `{branch}` onto `{parent}` hit a conflict: {} (rebase aborted)",
            stderr
                .lines()
                .find(|line| !line.trim().is_empty())
                .unwrap_or("unknown error")
        ));
    }
    Ok(json!({
        "action": "restack",
        "branch": branch,
        "parent": parent,
        "rebased": true,
    }))
}

fn gh_output(repo: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    Command::new("gh")
        .args(args)
        .current_dir(repo)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("gh failed to start: {err}"))
}

pub fn stack_submit(
    repo: &Path,
    branch: Option<&str>,
    options: &StackSubmitOptions,
) -> Result<Value, String> {
    let branch = resolve_branch(repo, branch)?;
    let stack = load_stack(repo)?;
    if !stack.entries.contains_key(&branch) {
        return Err(format!(
            "branch `{branch}` is not tracked in a stack; create one with `stack create`"
        ));
    }
    let chain = chain_for(&stack, &branch);
    let mut submitted = Vec::new();
    for item in &chain {
        let base = stack
            .entries
            .get(item)
            .map(|entry| entry.parent.clone())
            .unwrap_or_default();
        let title = options.title.clone().unwrap_or_else(|| item.clone());
        if options.dry_run {
            submitted.push(json!({
                "branch": item,
                "base": base,
                "title": title,
                "push": format!("git push -u origin {item}"),
                "pr": format!(
                    "gh pr create --head {} --base {} --title {}",
                    shell_arg(item),
                    shell_arg(&base),
                    shell_arg(&title)
                ),
            }));
            continue;
        }
        git(repo, &["push", "-u", "origin", item])?;
        let mut args = vec![
            "pr", "create", "--head", item, "--base", &base, "--title", &title,
        ];
        if options.draft {
            args.push("--draft");
        }
        let output = gh_output(repo, &args)?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let message = if stderr.is_empty() { stdout } else { stderr };
            return Err(format!(
                "gh pr create failed for `{item}`: {}",
                message.lines().next().unwrap_or("unknown error")
            ));
        }
        submitted.push(json!({
            "branch": item,
            "base": base,
            "title": title,
            "url": String::from_utf8_lossy(&output.stdout).trim(),
        }));
    }
    Ok(json!({
        "action": "submit",
        "branch": branch,
        "dry_run": options.dry_run,
        "pull_requests": submitted,
    }))
}

pub fn cherry_pick(repo: &Path, commits: &[String]) -> Result<Value, String> {
    let commits: Vec<&str> = commits
        .iter()
        .map(|commit| commit.trim())
        .filter(|commit| !commit.is_empty())
        .collect();
    if commits.is_empty() {
        return Err("cherry-pick requires at least one commit".to_string());
    }
    if let Some(invalid) = commits.iter().find(|commit| commit.starts_with('-')) {
        return Err(format!(
            "invalid revision `{invalid}`: revisions cannot start with `-`"
        ));
    }
    let mut args = vec!["cherry-pick", "--"];
    args.extend(commits.iter());
    let output = git_output(repo, &args)?;
    if !output.status.success() {
        let conflicts = git(repo, &["diff", "--name-only", "--diff-filter=U"]).unwrap_or_default();
        let files: Vec<&str> = conflicts
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        let _ = git(repo, &["cherry-pick", "--abort"]);
        if files.is_empty() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "cherry-pick failed: {}",
                stderr
                    .lines()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("unknown error")
            ));
        }
        return Err(format!(
            "cherry-pick conflict in {} (aborted); resolve manually with `git cherry-pick`",
            files.join(", ")
        ));
    }
    let head = git(repo, &["rev-parse", "--short", "HEAD"])?
        .trim()
        .to_string();
    Ok(json!({
        "action": "cherry-pick",
        "picked": commits,
        "head": head,
    }))
}

pub fn run_slash_command(repo: &Path, command: &str) -> Result<String, String> {
    let tokens: Vec<&str> = command.split_whitespace().collect();
    let Some(head) = tokens.first().copied() else {
        return Err("usage: stack create|restack|submit|list, cherry-pick <rev>..., bisect [--good rev] [--bad rev] <test>".to_string());
    };
    match head {
        "stack" => {
            let action = tokens.get(1).copied().unwrap_or("list");
            match action {
                "list" => {
                    let value = stack_list(repo)?;
                    Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
                }
                "create" => {
                    let branch = tokens
                        .get(2)
                        .ok_or_else(|| "usage: stack create <branch> [base]".to_string())?;
                    let base = tokens.get(3).copied();
                    let value = stack_create(repo, branch, base)?;
                    Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
                }
                "restack" => {
                    let value = stack_restack(repo, tokens.get(2).copied())?;
                    Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
                }
                "submit" => {
                    let mut branch = None;
                    let mut options = StackSubmitOptions::default();
                    for token in tokens.iter().skip(2) {
                        match *token {
                            "--draft" => options.draft = true,
                            "--dry-run" => options.dry_run = true,
                            other if other.starts_with("--") => {
                                return Err(format!("unknown stack submit flag: {other}"))
                            }
                            other => branch = Some(other),
                        }
                    }
                    let value = stack_submit(repo, branch, &options)?;
                    Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
                }
                other => Err(format!("unknown stack action: {other}")),
            }
        }
        "cherry-pick" => {
            let commits: Vec<String> = tokens
                .iter()
                .skip(1)
                .map(|value| value.to_string())
                .collect();
            let value = cherry_pick(repo, &commits)?;
            Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
        }
        "bisect" => {
            let mut good: Option<String> = None;
            let mut bad: Option<String> = None;
            let mut test_tokens = Vec::new();
            let mut index = 1;
            while index < tokens.len() {
                match tokens[index] {
                    "--good" => {
                        good = tokens.get(index + 1).map(|value| value.to_string());
                        index += 2;
                    }
                    "--bad" => {
                        bad = tokens.get(index + 1).map(|value| value.to_string());
                        index += 2;
                    }
                    other => {
                        test_tokens.push(other);
                        index += 1;
                    }
                }
            }
            let test = test_tokens.join(" ");
            if test.trim().is_empty() {
                return Err("usage: bisect [--good rev] [--bad rev] <test command>".to_string());
            }
            let options = crate::bisect::BisectOptions {
                test,
                good,
                bad,
                ..crate::bisect::BisectOptions::default()
            };
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|err| format!("bisect runtime failed: {err}"))?;
            let value = runtime.block_on(crate::bisect::run_bisect(repo, &options))?;
            Ok(serde_json::to_string_pretty(&value).unwrap_or_default())
        }
        other => Err(format!(
            "unknown workflow command `{other}`; use stack, cherry-pick, or bisect"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn git_run(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(dir)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .output()
            .expect("git available");
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn repo(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-git-workflow-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        git_run(&dir, &["init", "-q", "-b", "main"]);
        git_run(&dir, &["config", "user.name", "Test"]);
        git_run(&dir, &["config", "user.email", "test@example.com"]);
        fs::write(dir.join("base.txt"), "base\n").unwrap();
        git_run(&dir, &["add", "."]);
        git_run(&dir, &["commit", "-qm", "base"]);
        dir
    }

    fn commit_file(dir: &Path, name: &str, content: &str, message: &str) {
        fs::write(dir.join(name), content).unwrap();
        git_run(dir, &["add", name]);
        git_run(dir, &["commit", "-qm", message]);
    }

    #[test]
    fn stack_create_list_and_restack_rebase_onto_updated_parent() {
        let dir = repo("stack");
        let created = stack_create(&dir, "feature-a", Some("main")).unwrap();
        assert_eq!(created["branch"], "feature-a");
        commit_file(&dir, "a.txt", "a\n", "feature a");
        git_run(&dir, &["switch", "-q", "main"]);
        commit_file(&dir, "base.txt", "updated\n", "main moves");
        git_run(&dir, &["switch", "-q", "feature-a"]);
        let outcome = stack_restack(&dir, Some("feature-a")).unwrap();
        assert_eq!(outcome["rebased"], true);
        let log = git_run(&dir, &["log", "--oneline", "-3"]);
        assert!(log.contains("main moves"));
        assert!(log.contains("feature a"));

        let listed = stack_list(&dir).unwrap();
        let entries = listed["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["parent"], "main");

        let child = stack_create(&dir, "feature-b", Some("feature-a")).unwrap();
        assert_eq!(child["base"], "feature-a");
        let entries = stack_list(&dir).unwrap()["entries"]
            .as_array()
            .unwrap()
            .clone();
        let child_entry = entries
            .iter()
            .find(|entry| entry["branch"] == "feature-b")
            .unwrap();
        assert_eq!(child_entry["chain"], json!(["feature-a", "feature-b"]));
    }

    #[test]
    fn stack_create_rejects_existing_and_invalid_branches() {
        let dir = repo("stack-invalid");
        let duplicate = stack_create(&dir, "main", None);
        assert!(duplicate.is_err());
        assert!(duplicate.unwrap_err().contains("already exists"));
        let invalid = stack_create(&dir, "bad name", Some("main"));
        assert!(invalid.is_err());
    }

    #[test]
    fn stack_submit_dry_run_shell_quotes_titles() {
        let dir = repo("submit-quote");
        stack_create(&dir, "feature", Some("main")).unwrap();
        commit_file(&dir, "a.txt", "a\n", "feature a");
        let report = stack_submit(
            &dir,
            Some("feature"),
            &StackSubmitOptions {
                draft: false,
                dry_run: true,
                title: Some("Fix it's bug".to_string()),
            },
        )
        .unwrap();
        let pr = report["pull_requests"][0]["pr"].as_str().unwrap();
        assert!(
            pr.contains("--title 'Fix it'\\''s bug'"),
            "title was not shell-quoted: {pr}"
        );
    }

    #[test]
    fn stack_submit_dry_run_orders_the_whole_chain() {
        let dir = repo("submit");
        stack_create(&dir, "feature-a", Some("main")).unwrap();
        commit_file(&dir, "a.txt", "a\n", "feature a");
        stack_create(&dir, "feature-b", Some("feature-a")).unwrap();
        commit_file(&dir, "b.txt", "b\n", "feature b");
        let report = stack_submit(
            &dir,
            Some("feature-b"),
            &StackSubmitOptions {
                draft: true,
                dry_run: true,
                title: None,
            },
        )
        .unwrap();
        let pull_requests = report["pull_requests"].as_array().unwrap();
        assert_eq!(pull_requests.len(), 2);
        assert_eq!(pull_requests[0]["branch"], "feature-a");
        assert_eq!(pull_requests[0]["base"], "main");
        assert_eq!(pull_requests[1]["branch"], "feature-b");
        assert_eq!(pull_requests[1]["base"], "feature-a");
    }

    #[test]
    fn cherry_pick_rejects_option_like_revisions() {
        let dir = repo("cherry-pick-options");
        let error = cherry_pick(&dir, &["--abort".to_string()]).unwrap_err();
        assert!(error.contains("cannot start with `-`"), "{error}");
    }

    #[test]
    fn cherry_pick_applies_and_reports_conflicts() {
        let dir = repo("cherry-pick");
        stack_create(&dir, "feature", Some("main")).unwrap();
        commit_file(&dir, "feature.txt", "feature\n", "add feature");
        let sha_one = git_run(&dir, &["rev-parse", "HEAD"]).trim().to_string();
        stack_create(&dir, "other", Some("main")).unwrap();
        let picked = cherry_pick(&dir, &[sha_one.clone()]).unwrap();
        assert_eq!(picked["action"], "cherry-pick");
        assert!(dir.join("feature.txt").is_file());

        let conflict_sha = git_run(&dir, &["rev-parse", "HEAD"]).trim().to_string();
        git_run(&dir, &["switch", "-q", "main"]);
        commit_file(&dir, "feature.txt", "main version\n", "conflict base");
        let error = cherry_pick(&dir, &[conflict_sha]).unwrap_err();
        assert!(error.contains("conflict in feature.txt"), "{error}");
        let status = git_run(&dir, &["status", "--porcelain"]);
        assert!(!status.contains("UU"), "{status}");
    }

    #[test]
    fn slash_command_dispatches_stack_and_cherry_pick() {
        let dir = repo("slash");
        let created = run_slash_command(&dir, "stack create feature-a main").unwrap();
        assert!(created.contains("feature-a"));
        commit_file(&dir, "x.txt", "x\n", "x");
        let listed = run_slash_command(&dir, "stack list").unwrap();
        assert!(listed.contains("feature-a"));
        let sha = git_run(&dir, &["rev-parse", "HEAD"]).trim().to_string();
        git_run(&dir, &["switch", "-q", "main"]);
        let picked = run_slash_command(&dir, &format!("cherry-pick {sha}")).unwrap();
        assert!(picked.contains("cherry-pick"));
        assert!(run_slash_command(&dir, "nope").is_err());
    }
}
