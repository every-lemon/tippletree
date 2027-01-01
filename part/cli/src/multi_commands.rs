use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::{MultiArgs, Output};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoOutcome {
    pub repo: String,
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
    let repos = match resolve_repos(&args.repos, &cwd) {
        Ok(repos) => repos,
        Err(err) => return Output::error(format!("tipple multi: {err}")),
    };
    if repos.is_empty() {
        return Output::error(
            "tipple multi: no repositories configured; pass --repo <path> or add [multi_repo] repos to config.toml"
                .to_string(),
        );
    }
    let mut outcomes: Vec<RepoOutcome> = Vec::new();
    for repo in &repos {
        let mut outcome = RepoOutcome {
            repo: repo.display().to_string(),
            run_exit: 0,
            pr_url: None,
            error: None,
        };
        match run_in_repo(repo, &prompt) {
            Ok(exit) => outcome.run_exit = exit,
            Err(err) => {
                outcome.run_exit = 1;
                outcome.error = Some(err);
            }
        }
        outcomes.push(outcome);
    }
    if !args.no_pr {
        let base = tipple_config::load()
            .ok()
            .and_then(|config| config.multi_repo.base)
            .filter(|value| !value.trim().is_empty());
        for (outcome, repo) in outcomes.iter_mut().zip(repos.iter()) {
            if outcome.run_exit != 0 {
                continue;
            }
            let options = tipple_tools::AutoPrOptions {
                branch_prefix: "tipple/".to_string(),
                base: base.clone(),
                title: Some(pr_title(&prompt)),
                body: Some(pr_body(&prompt, &[])),
                ..tipple_tools::AutoPrOptions::default()
            };
            match tipple_tools::create_auto_pr(repo, &options) {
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
    if args.json {
        match serde_json::to_string_pretty(&outcomes) {
            Ok(text) => return Output::ok(format!("{text}\n")),
            Err(err) => return Output::error(format!("tipple multi: {err}")),
        }
    }
    Output::ok(summary(&outcomes))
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
        resolved.push(path);
    }
    resolved.dedup();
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

fn summary(outcomes: &[RepoOutcome]) -> String {
    let mut text = String::new();
    for outcome in outcomes {
        let state = if outcome.run_exit == 0 {
            "ok".to_string()
        } else {
            format!("failed (exit {})", outcome.run_exit)
        };
        text.push_str(&format!("{}\t{state}", outcome.repo));
        if let Some(url) = &outcome.pr_url {
            text.push_str(&format!("\t{url}"));
        }
        if let Some(error) = &outcome.error {
            text.push_str(&format!("\t{error}"));
        }
        text.push('\n');
    }
    let urls = outcomes
        .iter()
        .filter(|outcome| outcome.pr_url.is_some())
        .count();
    text.push_str(&format!(
        "{} repositories, {} pull requests\n",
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
            "[workspace]\nbase = \"main\"\nbranch = \"feature/retry\"\n\n[[repo]]\nname = \"api\"\npath = \"../api\"\n\n[[repo]]\nname = \"web\"\npath = \"../web\"\nbranch = \"feature/web\"\n",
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
                run_exit: 0,
                pr_url: Some("https://example/pr/1".to_string()),
                error: None,
            },
            RepoOutcome {
                repo: "/repos/b".to_string(),
                run_exit: 1,
                pr_url: None,
                error: Some("boom".to_string()),
            },
        ];
        let text = summary(&outcomes);
        assert!(text.contains("/repos/a\tok\thttps://example/pr/1"));
        assert!(text.contains("/repos/b\tfailed (exit 1)\tboom"));
        assert!(text.contains("2 repositories, 1 pull requests"));
    }
}
