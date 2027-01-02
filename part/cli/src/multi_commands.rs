use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::{MultiArgs, Output};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoOutcome {
    pub repo: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default)]
    pub commit: Option<String>,
    pub run_exit: i32,
    pub pr_url: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RepoListing {
    pub name: String,
    pub path: String,
    pub branch: Option<String>,
    pub current_branch: Option<String>,
    pub exists: bool,
    pub role: Option<String>,
}

pub fn list_command(args: &MultiArgs) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let manifest_path = match &args.manifest {
        Some(path) => path.clone(),
        None => match tipple_config::find_repo_manifest(&cwd) {
            Some(path) => path,
            None => {
                return Output::error(format!(
                    "tipple multi: no repository manifest found in {} or its parents; create {} or pass --manifest <file>",
                    cwd.display(),
                    tipple_config::REPO_MANIFEST_FILE
                ))
            }
        },
    };
    let manifest = match tipple_config::load_manifest(&manifest_path) {
        Ok(manifest) => manifest,
        Err(err) => return Output::error(format!("tipple multi: {err}")),
    };
    let listings: Vec<RepoListing> = manifest
        .repo
        .iter()
        .map(|entry| {
            let dir = tipple_config::resolve_repo_dir(&manifest_path, entry);
            RepoListing {
                name: entry.name.clone(),
                path: dir.display().to_string(),
                branch: entry
                    .branch_name(&manifest.workspace)
                    .map(|branch| branch.to_string()),
                current_branch: tipple_config::current_git_branch(&dir),
                exists: dir.is_dir(),
                role: entry.role.clone(),
            }
        })
        .collect();
    if args.json {
        match serde_json::to_string_pretty(&listings) {
            Ok(text) => return Output::ok(format!("{text}\n")),
            Err(err) => return Output::error(format!("tipple multi: {err}")),
        }
    }
    let mut out = String::new();
    for listing in &listings {
        out.push_str(&format!(
            "{}  {}  branch={}  current={}{}\n",
            listing.name,
            listing.path,
            listing.branch.as_deref().unwrap_or("-"),
            listing.current_branch.as_deref().unwrap_or("-"),
            if listing.exists { "" } else { "  (missing)" }
        ));
    }
    if out.is_empty() {
        out.push_str("the workspace manifest lists no repositories\n");
    }
    Output::ok(out)
}

pub fn multi_command(args: MultiArgs) -> Output {
    if args.list {
        return list_command(&args);
    }
    let prompt = args.prompt.join(" ").trim().to_string();
    if prompt.is_empty() {
        return Output::usage("tipple multi: a prompt is required".to_string());
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let manifest = match load_workspace_manifest(&args, &cwd) {
        Ok(manifest) => manifest,
        Err(err) => return Output::error(format!("tipple multi: {err}")),
    };
    let targets = match resolve_targets(&args.repos, &cwd, manifest) {
        Ok(targets) => targets,
        Err(err) => return Output::error(format!("tipple multi: {err}")),
    };
    if targets.is_empty() {
        return Output::error(
            "tipple multi: no repositories configured; pass --repo <name|path>, add a workspace manifest, or list [multi_repo] repos in config.toml"
                .to_string(),
        );
    }
    let mut outcomes: Vec<RepoOutcome> = Vec::new();
    for target in &targets {
        let mut outcome = RepoOutcome {
            repo: target.path.display().to_string(),
            branch: target.branch.clone(),
            base: target.base.clone(),
            commit: None,
            run_exit: 0,
            pr_url: None,
            error: None,
        };
        if let Some(branch) = &target.branch {
            if let Err(err) = ensure_branch(&target.path, branch, target.base.as_deref()) {
                outcome.run_exit = 1;
                outcome.error = Some(err);
                outcomes.push(outcome);
                continue;
            }
        }
        match run_in_repo(&target.path, &prompt) {
            Ok(exit) => outcome.run_exit = exit,
            Err(err) => {
                outcome.run_exit = 1;
                outcome.error = Some(err);
            }
        }
        outcome.commit = head_commit(&target.path);
        outcomes.push(outcome);
    }
    if !args.no_pr {
        let config_base = tipple_config::load()
            .ok()
            .and_then(|config| config.multi_repo.base)
            .filter(|value| !value.trim().is_empty());
        for (outcome, target) in outcomes.iter_mut().zip(targets.iter()) {
            if outcome.run_exit != 0 {
                continue;
            }
            let options = pr_options(target, &prompt, config_base.as_deref());
            match tipple_tools::create_auto_pr(&target.path, &options) {
                Ok(report) => outcome.pr_url = report.url,
                Err(err) => outcome.error = Some(err),
            }
        }
    }
    let links: Vec<(String, String)> = outcomes
        .iter()
        .filter_map(|outcome| {
            outcome
                .pr_url
                .clone()
                .map(|url| (outcome.repo.clone(), url))
        })
        .collect();
    if links.len() > 1 {
        for (repo, url) in &links {
            let body = pr_body(&prompt, &links);
            if let Some(number) = url.rsplit('/').next() {
                let repo_name = repo.clone();
                if let Err(err) = link_pr(repo_path(&repo_name), number, &body) {
                    for outcome in outcomes.iter_mut() {
                        if &outcome.repo == repo {
                            outcome.error = Some(format!("linked pull request not updated: {err}"));
                        }
                    }
                }
            }
        }
    }
    let report = write_report(&outcomes, &tipple_config::paths().state_dir.join("multi"));
    if args.json {
        let report_path = report.as_ref().ok().map(PathBuf::as_path);
        match json_output(&outcomes, report_path) {
            Ok(text) => return report_output(&outcomes, format!("{text}\n")),
            Err(err) => return Output::error(format!("tipple multi: {err}")),
        }
    }
    let mut text = summary(&outcomes);
    match report {
        Ok(path) => text.push_str(&format!("report: {}\n", path.display())),
        Err(err) => text.push_str(&format!("report not written: {err}\n")),
    }
    report_output(&outcomes, text)
}

#[derive(Debug)]
struct Target {
    path: PathBuf,
    branch: Option<String>,
    base: Option<String>,
}

fn manifest_path(args: &MultiArgs, cwd: &Path) -> Option<PathBuf> {
    match &args.manifest {
        Some(path) => Some(path.clone()),
        None => tipple_config::find_repo_manifest(cwd),
    }
}

fn load_workspace_manifest(
    args: &MultiArgs,
    cwd: &Path,
) -> Result<Option<(PathBuf, tipple_config::RepoManifest)>, String> {
    let Some(path) = manifest_path(args, cwd) else {
        return Ok(None);
    };
    let manifest = tipple_config::load_manifest(&path)?;
    Ok(Some((path, manifest)))
}

fn manifest_target(
    manifest_path: &Path,
    manifest: &tipple_config::RepoManifest,
    entry: &tipple_config::RepoEntry,
) -> Target {
    Target {
        path: tipple_config::resolve_repo_dir(manifest_path, entry),
        branch: entry.branch_name(&manifest.workspace).map(str::to_string),
        base: manifest.workspace.base.clone(),
    }
}

fn resolve_targets(
    flags: &[PathBuf],
    cwd: &Path,
    manifest: Option<(PathBuf, tipple_config::RepoManifest)>,
) -> Result<Vec<Target>, String> {
    let Some((path, manifest)) = manifest else {
        return resolve_repos(flags, cwd).map(|repos| {
            repos
                .into_iter()
                .map(|path| Target {
                    path,
                    branch: None,
                    base: None,
                })
                .collect()
        });
    };
    let mut targets: Vec<Target> = Vec::new();
    let mut unmatched: Vec<PathBuf> = Vec::new();
    if flags.is_empty() {
        for entry in &manifest.repo {
            targets.push(manifest_target(&path, &manifest, entry));
        }
    } else {
        for flag in flags {
            let name = flag.to_string_lossy();
            let entry = manifest
                .repo
                .iter()
                .find(|entry| entry.name.eq_ignore_ascii_case(name.trim()))
                .or_else(|| {
                    let candidate = if flag.is_absolute() {
                        flag.clone()
                    } else {
                        cwd.join(flag)
                    };
                    manifest.repo.iter().find(|entry| {
                        let dir = tipple_config::resolve_repo_dir(&path, entry);
                        dir == candidate || cwd.join(&dir) == candidate
                    })
                });
            match entry {
                Some(entry) => targets.push(manifest_target(&path, &manifest, entry)),
                None => unmatched.push(flag.clone()),
            }
        }
        for target in resolve_repos(&unmatched, cwd)? {
            targets.push(Target {
                path: target,
                branch: None,
                base: None,
            });
        }
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut unique: Vec<Target> = Vec::new();
    for target in targets {
        if !target.path.is_dir() {
            return Err(format!("{} is not a directory", target.path.display()));
        }
        if seen.contains(&target.path) {
            continue;
        }
        seen.push(target.path.clone());
        unique.push(target);
    }
    Ok(unique)
}

fn ensure_branch(repo: &Path, branch: &str, base: Option<&str>) -> Result<(), String> {
    if tipple_config::current_git_branch(repo).as_deref() == Some(branch) {
        return Ok(());
    }
    let exists = Command::new("git")
        .current_dir(repo)
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/heads/{branch}"))
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false);
    let remote = Command::new("git")
        .current_dir(repo)
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/remotes/origin/{branch}"))
        .output()
        .map(|out| out.status.success())
        .unwrap_or(false);
    let mut command = Command::new("git");
    command.current_dir(repo);
    if exists {
        command.args(["checkout", branch]);
    } else if remote {
        command
            .args(["checkout", "-b", branch, "--track"])
            .arg(format!("origin/{branch}"));
    } else {
        command.args(["checkout", "-b", branch]);
        if let Some(base) = base.filter(|value| !value.trim().is_empty()) {
            command.arg(base);
        }
    }
    let output = command
        .output()
        .map_err(|err| format!("git is unavailable in {}: {err}", repo.display()))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "cannot check out branch {branch} in {}: {}",
        repo.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

fn repo_path(value: &str) -> &Path {
    Path::new(value)
}

fn resolve_repos(flags: &[PathBuf], cwd: &Path) -> Result<Vec<PathBuf>, String> {
    let mut repos: Vec<PathBuf> = flags.to_vec();
    if repos.is_empty() {
        if let Ok(config) = tipple_config::load() {
            for entry in &config.multi_repo.repos {
                if entry.trim().is_empty() {
                    continue;
                }
                repos.push(PathBuf::from(entry.trim()));
            }
        }
    }
    let mut resolved = Vec::new();
    for repo in repos {
        let path = if repo.is_absolute() {
            repo
        } else {
            cwd.join(repo)
        };
        if !path.is_dir() {
            return Err(format!("{} is not a directory", path.display()));
        }
        if !resolved.contains(&path) {
            resolved.push(path);
        }
    }
    Ok(resolved)
}

fn run_in_repo(repo: &Path, prompt: &str) -> Result<i32, String> {
    let exe = std::env::current_exe().map_err(|err| format!("cannot find tipple binary: {err}"))?;
    let status = Command::new(exe)
        .arg("run")
        .arg("--cwd")
        .arg(repo)
        .arg(prompt)
        .status()
        .map_err(|err| format!("failed to start tipple run in {}: {err}", repo.display()))?;
    Ok(status.code().unwrap_or(1))
}

fn link_pr(repo: &Path, number: &str, body: &str) -> Result<(), String> {
    let output = Command::new("gh")
        .current_dir(repo)
        .args(["pr", "edit", number, "--body", body])
        .output()
        .map_err(|err| format!("gh is unavailable: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
}

fn pr_title(prompt: &str) -> String {
    let line = prompt.lines().next().unwrap_or_default().trim();
    let mut title: String = line.chars().take(72).collect();
    if line.chars().count() > 72 {
        title.push_str("...");
    }
    if title.is_empty() {
        "Multi-repo change".to_string()
    } else {
        title
    }
}

fn pr_body(prompt: &str, links: &[(String, String)]) -> String {
    let mut body = format!("{prompt}\n");
    if links.is_empty() {
        body.push_str("\nPart of a multi-repo change; linked pull requests are added once every repository has one.\n");
        return body;
    }
    body.push_str("\n### Linked pull requests\n\n");
    for (repo, url) in links {
        body.push_str(&format!("- {}: {url}\n", repo));
    }
    body
}

fn pr_options(
    target: &Target,
    prompt: &str,
    config_base: Option<&str>,
) -> tipple_tools::AutoPrOptions {
    tipple_tools::AutoPrOptions {
        branch_prefix: "tipple/".to_string(),
        branch: target.branch.clone(),
        base: target
            .base
            .clone()
            .or_else(|| config_base.map(str::to_string)),
        title: Some(pr_title(prompt)),
        body: Some(pr_body(prompt, &[])),
        create_branch: true,
        ..tipple_tools::AutoPrOptions::default()
    }
}

fn json_output(outcomes: &[RepoOutcome], report: Option<&Path>) -> Result<String, String> {
    let failed = outcomes
        .iter()
        .any(|outcome| outcome.run_exit != 0 || outcome.error.is_some());
    let value = serde_json::json!({
        "failed": failed,
        "report": report.map(|path| path.display().to_string()),
        "repos": outcomes,
    });
    serde_json::to_string_pretty(&value).map_err(|err| err.to_string())
}

fn report_output(outcomes: &[RepoOutcome], text: String) -> Output {
    let failed = outcomes
        .iter()
        .any(|outcome| outcome.run_exit != 0 || outcome.error.is_some());
    Output {
        stdout: text,
        stderr: String::new(),
        code: if failed { 1 } else { 0 },
    }
}

fn head_commit(repo: &Path) -> Option<String> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let commit = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if commit.is_empty() {
        None
    } else {
        Some(commit)
    }
}

const REPORT_FILE: &str = "multi-report.md";

fn write_report(outcomes: &[RepoOutcome], dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir)
        .map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    let path = dir.join(REPORT_FILE);
    std::fs::write(&path, summary(outcomes))
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    Ok(path)
}

fn table_cell(value: &str) -> String {
    value.replace(['\n', '\r', '\t'], " ").trim().to_string()
}

fn summary(outcomes: &[RepoOutcome]) -> String {
    let mut text = String::from(
        "repo	branch	base	commit	state	pull request	error
",
    );
    for outcome in outcomes {
        let state = if outcome.run_exit == 0 {
            "ok".to_string()
        } else {
            format!("failed (exit {})", outcome.run_exit)
        };
        text.push_str(&format!(
            "{}	{}	{}	{}	{}	{}	{}
",
            table_cell(&outcome.repo),
            table_cell(outcome.branch.as_deref().unwrap_or("-")),
            table_cell(outcome.base.as_deref().unwrap_or("-")),
            table_cell(outcome.commit.as_deref().unwrap_or("-")),
            table_cell(&state),
            table_cell(outcome.pr_url.as_deref().unwrap_or("-")),
            table_cell(outcome.error.as_deref().unwrap_or("-"))
        ));
    }
    let urls = outcomes
        .iter()
        .filter(|outcome| outcome.pr_url.is_some())
        .count();
    text.push_str(&format!(
        "{} repositories, {} pull requests
",
        outcomes.len(),
        urls
    ));
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("tipple-multi-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn lists_repositories_from_the_workspace_manifest() {
        let root = temp_dir("manifest");
        let api = root.join("api");
        std::fs::create_dir_all(api.join(".git")).unwrap();
        std::fs::write(api.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::create_dir_all(root.join(".tippletree")).unwrap();
        let manifest = root.join(".tippletree").join("repos.toml");
        std::fs::write(
            &manifest,
            "[workspace]\nbase = \"main\"\nbranch = \"feature/retry\"\n\n[[repo]]\nname = \"api\"\npath = \"api\"\n\n[[repo]]\nname = \"web\"\npath = \"web\"\nbranch = \"feature/web\"\n",
        )
        .unwrap();

        let output = list_command(&MultiArgs {
            prompt: Vec::new(),
            repos: Vec::new(),
            no_pr: false,
            json: false,
            list: true,
            manifest: Some(manifest.clone()),
        });
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(
            output.stdout.contains("api ") && output.stdout.contains("branch=feature/retry"),
            "{}",
            output.stdout
        );
        assert!(
            output.stdout.contains("branch=feature/web") && output.stdout.contains("(missing)"),
            "{}",
            output.stdout
        );

        let json = list_command(&MultiArgs {
            prompt: Vec::new(),
            repos: Vec::new(),
            no_pr: false,
            json: true,
            list: true,
            manifest: Some(manifest),
        });
        assert_eq!(json.code, 0, "{}", json.stderr);
        let value: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
        assert_eq!(value[0]["name"], serde_json::json!("api"));
        assert_eq!(value[0]["current_branch"], serde_json::json!("main"));
        assert_eq!(value[0]["exists"], serde_json::json!(true));
        assert_eq!(value[1]["exists"], serde_json::json!(false));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn list_reports_a_missing_manifest() {
        let root = temp_dir("no-manifest");
        let output = list_command(&MultiArgs {
            prompt: Vec::new(),
            repos: Vec::new(),
            no_pr: false,
            json: false,
            list: true,
            manifest: Some(root.join("nope.toml")),
        });
        assert_eq!(output.code, 1);
        assert!(
            output.stderr.contains("cannot read repo manifest"),
            "{}",
            output.stderr
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_repos_rejects_missing_directories() {
        let root = temp_dir("missing");
        assert!(resolve_repos(&[root.join("nope")], &root).is_err());
    }

    #[test]
    fn resolve_repos_dedups_and_makes_paths_absolute() {
        let root = temp_dir("dedup");
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        let repos = resolve_repos(
            &[PathBuf::from("a"), PathBuf::from("a"), PathBuf::from("b")],
            &root,
        )
        .unwrap();
        assert_eq!(repos.len(), 2);
        assert!(repos[0].is_absolute());
    }

    #[test]
    fn resolve_repos_dedups_non_adjacent_repositories() {
        let root = temp_dir("dedup-non-adjacent");
        std::fs::create_dir_all(root.join("a")).unwrap();
        std::fs::create_dir_all(root.join("b")).unwrap();
        let repos = resolve_repos(
            &[PathBuf::from("a"), PathBuf::from("b"), PathBuf::from("a")],
            &root,
        )
        .unwrap();
        assert_eq!(repos.len(), 2);
        assert_eq!(repos[0], root.join("a"));
        assert_eq!(repos[1], root.join("b"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pr_title_truncates_long_prompts() {
        let title = pr_title(&"a".repeat(120));
        assert_eq!(title.chars().count(), 75);
        assert!(title.ends_with("..."));
        assert_eq!(pr_title("  "), "Multi-repo change");
    }

    #[test]
    fn pr_body_lists_linked_pull_requests() {
        let links = vec![
            ("/repos/a".to_string(), "https://example/pr/1".to_string()),
            ("/repos/b".to_string(), "https://example/pr/2".to_string()),
        ];
        let body = pr_body("rename the flag", &links);
        assert!(body.contains("rename the flag"));
        assert!(body.contains("### Linked pull requests"));
        assert!(body.contains("- /repos/a: https://example/pr/1"));
        assert!(body.contains("- /repos/b: https://example/pr/2"));
    }

    #[test]
    fn summary_reports_each_repository() {
        let outcomes = vec![
            RepoOutcome {
                repo: "/repos/a".to_string(),
                branch: Some("feature/retry".to_string()),
                base: Some("main".to_string()),
                commit: Some("abc1234".to_string()),
                run_exit: 0,
                pr_url: Some("https://example/pr/1".to_string()),
                error: None,
            },
            RepoOutcome {
                repo: "/repos/b".to_string(),
                branch: None,
                base: None,
                commit: None,
                run_exit: 1,
                pr_url: None,
                error: Some("boom".to_string()),
            },
        ];
        let text = summary(&outcomes);
        assert!(text.starts_with("repo\tbranch\tbase\tcommit\tstate\tpull request\terror\n"));
        assert!(
            text.contains("/repos/a\tfeature/retry\tmain\tabc1234\tok\thttps://example/pr/1\t-")
        );
        assert!(text.contains("/repos/b\t-\t-\t-\tfailed (exit 1)\t-\tboom"));
        assert!(text.contains("2 repositories, 1 pull requests"));
    }

    fn git_in(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .current_dir(dir)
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

    fn git_fixture(name: &str) -> PathBuf {
        let dir = temp_dir(name);
        git_in(&dir, &["init", "-q", "-b", "main"]);
        git_in(&dir, &["config", "user.email", "test@example.com"]);
        git_in(&dir, &["config", "user.name", "Test"]);
        git_in(&dir, &["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("README.md"), "fixture\n").unwrap();
        git_in(&dir, &["add", "-A"]);
        git_in(&dir, &["commit", "-q", "-m", "Added for fixture"]);
        dir
    }

    #[test]
    fn resolve_targets_uses_the_manifest_branches() {
        let root = temp_dir("targets");
        let api = root.join("api");
        std::fs::create_dir_all(&api).unwrap();
        std::fs::create_dir_all(root.join("web")).unwrap();
        let manifest_path = root.join("repos.toml");
        let manifest = tipple_config::parse_manifest(
            "[workspace]\nbase = \"main\"\nbranch = \"feature/retry\"\n\n[[repo]]\nname = \"api\"\npath = \"api\"\n\n[[repo]]\nname = \"web\"\npath = \"web\"\n",
            manifest_path.to_str().unwrap_or("repos.toml"),
        )
        .unwrap();
        let all =
            resolve_targets(&[], &root, Some((manifest_path.clone(), manifest.clone()))).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].path, api);
        assert_eq!(all[0].branch.as_deref(), Some("feature/retry"));
        assert_eq!(all[0].base.as_deref(), Some("main"));

        let picked = resolve_targets(
            &[PathBuf::from("api")],
            &root,
            Some((manifest_path.clone(), manifest)),
        )
        .unwrap();
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].path, api);
        assert_eq!(picked[0].branch.as_deref(), Some("feature/retry"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_targets_rejects_missing_manifest_directories() {
        let root = temp_dir("targets-missing");
        let manifest_path = root.join("repos.toml");
        let manifest = tipple_config::parse_manifest(
            "[[repo]]\nname = \"web\"\npath = \"web\"\n",
            manifest_path.to_str().unwrap_or("repos.toml"),
        )
        .unwrap();
        let err = resolve_targets(&[], &root, Some((manifest_path, manifest))).unwrap_err();
        assert!(err.contains("is not a directory"), "{err}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_branch_creates_a_branch_from_the_base() {
        let repo = git_fixture("ensure-branch");
        ensure_branch(&repo, "feature/retry", Some("main")).unwrap();
        assert_eq!(
            tipple_config::current_git_branch(&repo).as_deref(),
            Some("feature/retry")
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn ensure_branch_checks_out_an_existing_branch() {
        let repo = git_fixture("ensure-existing");
        git_in(&repo, &["branch", "feature/web"]);
        ensure_branch(&repo, "feature/web", Some("main")).unwrap();
        assert_eq!(
            tipple_config::current_git_branch(&repo).as_deref(),
            Some("feature/web")
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn ensure_branch_tracks_an_existing_remote_branch() {
        let root = temp_dir("ensure-remote");
        let origin = root.join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git_in(&origin, &["init", "-q", "--bare", "-b", "main"]);
        let seed = root.join("seed");
        std::fs::create_dir_all(&seed).unwrap();
        git_in(&seed, &["init", "-q", "-b", "main"]);
        git_in(&seed, &["config", "user.email", "test@example.com"]);
        git_in(&seed, &["config", "user.name", "Test"]);
        git_in(&seed, &["config", "commit.gpgsign", "false"]);
        std::fs::write(seed.join("README.md"), "fixture\n").unwrap();
        git_in(&seed, &["add", "-A"]);
        git_in(&seed, &["commit", "-q", "-m", "Added for fixture"]);
        git_in(
            &seed,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git_in(&seed, &["push", "-q", "origin", "main"]);
        git_in(&seed, &["checkout", "-q", "-b", "feature/retry"]);
        std::fs::write(seed.join("branch.txt"), "remote work\n").unwrap();
        git_in(&seed, &["add", "-A"]);
        git_in(&seed, &["commit", "-q", "-m", "Added for branch"]);
        git_in(&seed, &["push", "-q", "origin", "feature/retry"]);
        let clone = root.join("clone");
        let cloned = Command::new("git")
            .args(["clone", "-q"])
            .arg(&origin)
            .arg(&clone)
            .output()
            .unwrap();
        assert!(cloned.status.success());
        ensure_branch(&clone, "feature/retry", Some("main")).unwrap();
        assert_eq!(
            tipple_config::current_git_branch(&clone).as_deref(),
            Some("feature/retry")
        );
        assert!(clone.join("branch.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_branch_reports_a_missing_base() {
        let repo = git_fixture("ensure-missing-base");
        let err = ensure_branch(&repo, "feature/nope", Some("release")).unwrap_err();
        assert!(
            err.contains("cannot check out branch feature/nope"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn write_report_writes_the_summary_table() {
        let root = temp_dir("report");
        let outcomes = vec![RepoOutcome {
            repo: "/repos/a".to_string(),
            branch: Some("feature/retry".to_string()),
            base: Some("main".to_string()),
            commit: Some("abc1234".to_string()),
            run_exit: 0,
            pr_url: None,
            error: None,
        }];
        let path = write_report(&outcomes, &root).unwrap();
        assert_eq!(path, root.join("multi-report.md"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("/repos/a\tfeature/retry\tmain\tabc1234\tok"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn head_commit_reads_the_current_commit() {
        let repo = git_fixture("head-commit");
        let commit = head_commit(&repo).unwrap();
        assert!(commit.len() >= 7, "{commit}");
        let _ = std::fs::remove_dir_all(&repo);
    }

    #[test]
    fn report_output_exits_non_zero_when_a_repository_fails() {
        let ok = vec![RepoOutcome {
            repo: "/repos/a".to_string(),
            branch: None,
            base: None,
            commit: None,
            run_exit: 0,
            pr_url: None,
            error: None,
        }];
        assert_eq!(report_output(&ok, "done\n".to_string()).code, 0);
        let mut failed = ok.clone();
        failed[0].run_exit = 1;
        assert_eq!(report_output(&failed, "failed\n".to_string()).code, 1);
        let mut errored = ok.clone();
        errored[0].error = Some("boom".to_string());
        assert_eq!(report_output(&errored, "error\n".to_string()).code, 1);
        assert_eq!(
            report_output(&failed, "failed\n".to_string()).stdout,
            "failed\n"
        );
    }

    #[test]
    fn json_output_reports_the_failure_flag_and_repository_fields() {
        let outcomes = vec![
            RepoOutcome {
                repo: "/repos/a".to_string(),
                branch: Some("feature/retry".to_string()),
                base: Some("main".to_string()),
                commit: Some("abc1234".to_string()),
                run_exit: 0,
                pr_url: Some("https://example/pr/1".to_string()),
                error: None,
            },
            RepoOutcome {
                repo: "/repos/b".to_string(),
                branch: None,
                base: None,
                commit: None,
                run_exit: 1,
                pr_url: None,
                error: Some("boom".to_string()),
            },
        ];
        let text = json_output(&outcomes, Some(Path::new("/tmp/multi-report.md"))).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["failed"], serde_json::json!(true));
        assert_eq!(value["report"], serde_json::json!("/tmp/multi-report.md"));
        assert_eq!(
            value["repos"][0]["branch"],
            serde_json::json!("feature/retry")
        );
        assert_eq!(value["repos"][0]["base"], serde_json::json!("main"));
        assert_eq!(value["repos"][0]["commit"], serde_json::json!("abc1234"));
        assert_eq!(
            value["repos"][0]["pr_url"],
            serde_json::json!("https://example/pr/1")
        );
        assert_eq!(value["repos"][1]["run_exit"], serde_json::json!(1));
        let ok = json_output(&outcomes[..1], None).unwrap();
        let value: serde_json::Value = serde_json::from_str(&ok).unwrap();
        assert_eq!(value["failed"], serde_json::json!(false));
        assert_eq!(value["report"], serde_json::Value::Null);
    }

    #[test]
    fn resolve_targets_matches_manifest_entries_by_path() {
        let root = temp_dir("targets-by-path");
        let api = root.join("api");
        std::fs::create_dir_all(&api).unwrap();
        let manifest_path = root.join("repos.toml");
        let manifest = tipple_config::parse_manifest(
            "[workspace]\nbase = \"main\"\nbranch = \"feature/retry\"\n\n[[repo]]\nname = \"api\"\npath = \"api\"\n",
            manifest_path.to_str().unwrap_or("repos.toml"),
        )
        .unwrap();
        let picked = resolve_targets(
            &[PathBuf::from("api")],
            &root,
            Some((manifest_path, manifest)),
        )
        .unwrap();
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0].path, api);
        assert_eq!(picked[0].branch.as_deref(), Some("feature/retry"));
        assert_eq!(picked[0].base.as_deref(), Some("main"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_targets_runs_each_repository_once() {
        let root = temp_dir("targets-once");
        let api = root.join("api");
        std::fs::create_dir_all(&api).unwrap();
        let manifest_path = root.join("repos.toml");
        let manifest = tipple_config::parse_manifest(
            "[[repo]]\nname = \"api\"\npath = \"api\"\n\n[[repo]]\nname = \"api-alias\"\npath = \"api\"\n",
            manifest_path.to_str().unwrap_or("repos.toml"),
        )
        .unwrap();
        let all =
            resolve_targets(&[], &root, Some((manifest_path.clone(), manifest.clone()))).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].path, api);
        let named = resolve_targets(
            &[
                PathBuf::from("api"),
                PathBuf::from("api"),
                PathBuf::from("api-alias"),
            ],
            &root,
            Some((manifest_path, manifest)),
        )
        .unwrap();
        assert_eq!(named.len(), 1);
        assert_eq!(named[0].path, api);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pr_options_allow_creating_a_branch() {
        let target = Target {
            path: PathBuf::from("/repos/a"),
            branch: Some("feature/retry".to_string()),
            base: Some("main".to_string()),
        };
        let options = pr_options(&target, "rename the flag", Some("develop"));
        assert!(options.create_branch);
        assert_eq!(options.branch.as_deref(), Some("feature/retry"));
        assert_eq!(options.base.as_deref(), Some("main"));
        assert_eq!(options.title.as_deref(), Some("rename the flag"));
        let plain = Target {
            path: PathBuf::from("/repos/b"),
            branch: None,
            base: None,
        };
        let options = pr_options(&plain, "rename the flag", Some("develop"));
        assert!(options.create_branch);
        assert!(options.branch.is_none());
        assert_eq!(options.base.as_deref(), Some("develop"));
    }

    #[test]
    fn summary_keeps_multi_line_errors_on_one_row() {
        let outcomes = vec![RepoOutcome {
            repo: "/repos/a".to_string(),
            branch: None,
            base: None,
            commit: None,
            run_exit: 1,
            pr_url: None,
            error: Some("fatal: bad revision\nhint: check the branch\tname".to_string()),
        }];
        let text = summary(&outcomes);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[1].ends_with("fatal: bad revision hint: check the branch name"));
        assert_eq!(lines[1].matches('\t').count(), 6);
    }
}
