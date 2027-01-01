use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::git_ops;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoPrOptions {
    pub branch_prefix: String,
    pub branch: Option<String>,
    pub base: Option<String>,
    pub draft: bool,
    pub labels: Vec<String>,
    pub title: Option<String>,
    pub body: Option<String>,
    pub issue: Option<String>,
    pub commit_message: Option<String>,
    pub verification: Vec<String>,
    pub create_branch: bool,
}

impl Default for AutoPrOptions {
    fn default() -> Self {
        Self {
            branch_prefix: "tipple/".to_string(),
            branch: None,
            base: None,
            draft: false,
            labels: Vec::new(),
            title: None,
            body: None,
            issue: None,
            commit_message: None,
            verification: Vec::new(),
            create_branch: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AutoPrReport {
    pub branch: String,
    pub base: String,
    pub title: String,
    pub body: String,
    pub commit: Option<String>,
    pub committed: bool,
    pub pushed: bool,
    pub url: Option<String>,
    pub existing: bool,
    pub dirty_included: bool,
    pub instructions: Option<String>,
    #[serde(default)]
    pub protection: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrConventions {
    pub commit_template: Option<String>,
    pub body_footer: Option<String>,
}

pub fn read_conventions(cwd: &Path) -> PrConventions {
    let root = git_ops::run_git(cwd, &["rev-parse", "--show-toplevel"])
        .map(|value| value.trim().to_string())
        .ok()
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| cwd.to_path_buf());
    let mut conventions = PrConventions::default();
    for name in ["TIPPLE.md", ".tippletree/conventions.md"] {
        let path = root.join(name);
        let Ok(contents) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in contents.lines() {
            let trimmed = line.trim().trim_start_matches(['-', '*', ' ']).trim();
            let lower = trimmed.to_ascii_lowercase();
            if conventions.commit_template.is_none() && lower.starts_with("commit subject:") {
                if let Some(value) = trimmed.split_once(':').map(|(_, v)| v.trim()) {
                    if !value.is_empty() {
                        conventions.commit_template = Some(value.trim_matches('"').to_string());
                    }
                }
            }
            if conventions.body_footer.is_none() && lower.starts_with("pr footer:") {
                if let Some(value) = trimmed.split_once(':').map(|(_, v)| v.trim()) {
                    if !value.is_empty() {
                        conventions.body_footer = Some(value.to_string());
                    }
                }
            }
        }
    }
    conventions
}

fn capture(program: &str, args: &[&str], cwd: &Path) -> Result<(bool, String, String), String> {
    let output = Command::new(program)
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

fn git_ok(cwd: &Path, args: &[&str]) -> bool {
    capture("git", args, cwd)
        .map(|(ok, _, _)| ok)
        .unwrap_or(false)
}

pub fn default_base(cwd: &Path) -> String {
    if let Ok((true, stdout, _)) = capture(
        "git",
        &[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ],
        cwd,
    ) {
        if let Some(name) = stdout.trim().strip_prefix("origin/") {
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    for candidate in ["main", "master"] {
        let reference = format!("refs/heads/{candidate}");
        if git_ok(cwd, &["rev-parse", "--verify", "--quiet", &reference]) {
            return candidate.to_string();
        }
    }
    "main".to_string()
}

pub fn slugify(text: &str) -> String {
    let cleaned = text
        .trim_start_matches("Added for ")
        .trim_start_matches("Changed for ")
        .trim_start_matches("Edited for ");
    let mut words = Vec::new();
    for word in cleaned.split(|ch: char| !ch.is_alphanumeric()) {
        if word.is_empty() {
            continue;
        }
        words.push(word.to_ascii_lowercase());
        if words.len() >= 6 {
            break;
        }
    }
    let joined = words.join("-");
    let trimmed: String = joined.chars().take(48).collect();
    let trimmed = trimmed.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "changes".to_string()
    } else {
        trimmed
    }
}

fn summarize(title: &str) -> String {
    let words: Vec<&str> = title
        .split_whitespace()
        .filter(|word| !word.is_empty())
        .take(5)
        .collect();
    if words.is_empty() {
        "task changes".to_string()
    } else {
        words.join(" ").to_ascii_lowercase()
    }
}

fn commit_subject(title: &str, conventions: &PrConventions) -> String {
    let summary = summarize(title);
    match conventions.commit_template.as_deref() {
        Some(template) if template.contains('<') => {
            let start = template.find('<').unwrap_or(0);
            let end = template.rfind('>').unwrap_or(template.len());
            if end > start {
                return format!("{}{}{}", &template[..start], summary, &template[end + 1..]);
            }
            format!("{template} {summary}")
        }
        Some(template) if !template.trim().is_empty() => format!("{template} {summary}"),
        _ => format!("Added for {summary}"),
    }
}

fn unique_branch(cwd: &Path, desired: &str) -> String {
    if !git_ok(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{desired}"),
        ],
    ) {
        return desired.to_string();
    }
    for suffix in 2..100 {
        let candidate = format!("{desired}-{suffix}");
        if !git_ok(
            cwd,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{candidate}"),
            ],
        ) {
            return candidate;
        }
    }
    format!("{desired}-{}", std::process::id())
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn instructions_text(
    cwd: &Path,
    branch: &str,
    base: &str,
    title: &str,
    body: &str,
    labels: &[String],
    draft: bool,
    problem: &str,
) -> String {
    let mut label_args = String::new();
    for label in labels {
        label_args.push_str(&format!(" --label {}", quote(label)));
    }
    let draft_arg = if draft { " --draft" } else { "" };
    format!(
        "{problem}\nRun:\n  cd {}\n  git push -u origin {}\n  gh pr create --base {} --head {} --title {} --body {}{}{}",
        cwd.display(),
        branch,
        base,
        branch,
        quote(title),
        quote(body),
        label_args,
        draft_arg
    )
}

fn extract_url(text: &str) -> Option<String> {
    for token in text.split_whitespace() {
        if let Some(index) = token.find("https://") {
            let candidate = token[index..]
                .trim_end_matches(|ch: char| matches!(ch, '.' | ',' | ')' | ']' | '"' | '\''));
            if !candidate.is_empty() {
                return Some(candidate.to_string());
            }
        }
    }
    None
}

fn changed_files(cwd: &Path, base: &str) -> Vec<String> {
    if let Ok((true, stdout, _)) = capture(
        "git",
        &["diff", "--name-only", &format!("{base}...HEAD")],
        cwd,
    ) {
        return stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
    }
    if let Ok((true, stdout, _)) = capture("git", &["diff", "--name-only", "HEAD~1..HEAD"], cwd) {
        return stdout
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect();
    }
    Vec::new()
}

fn build_body(
    title: &str,
    files: &[String],
    options: &AutoPrOptions,
    conventions: &PrConventions,
    dirty_included: bool,
) -> String {
    let mut body = String::new();
    body.push_str("## Summary\n\n");
    body.push_str(&format!("- {}\n", title.trim()));
    if !files.is_empty() {
        let preview: Vec<&str> = files.iter().take(6).map(String::as_str).collect();
        let more = if files.len() > preview.len() {
            format!(" (+{} more)", files.len() - preview.len())
        } else {
            String::new()
        };
        body.push_str(&format!(
            "- Changed {} file{}: {}{}\n",
            files.len(),
            if files.len() == 1 { "" } else { "s" },
            preview.join(", "),
            more
        ));
    }
    if dirty_included {
        body.push_str("- Includes uncommitted changes that were present in the working tree\n");
    }
    body.push_str("\n## Verification\n\n");
    if options.verification.is_empty() {
        body.push_str("- Not run\n");
    } else {
        for step in &options.verification {
            body.push_str(&format!("- {}\n", step.trim()));
        }
    }
    if let Some(issue) = options
        .issue
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let reference = issue.trim_start_matches('#');
        body.push_str(&format!("\nCloses #{reference}\n"));
    }
    if let Some(footer) = &conventions.body_footer {
        body.push_str(&format!("\n{}\n", footer.trim()));
    }
    body
}

pub fn create_auto_pr(cwd: &Path, options: &AutoPrOptions) -> Result<AutoPrReport, String> {
    let Some(repo) = git_ops::discover_repo(cwd) else {
        return Err(format!("no git repository in {}", cwd.display()));
    };
    let base = options
        .base
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| default_base(&repo));
    let status_before = git_ops::status(&repo)?;
    let dirty = !status_before.entries.is_empty();
    let current = git_ops::current_branch(&repo).filter(|name| !name.is_empty());
    let conventions = read_conventions(&repo);
    let dirty_paths: Vec<String> = status_before
        .entries
        .iter()
        .map(|entry| entry.path.clone())
        .collect();
    let title = options
        .title
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| {
            if let Some(first) = dirty_paths.first() {
                let stem = Path::new(first)
                    .file_stem()
                    .and_then(|value| value.to_str())
                    .unwrap_or(first.as_str());
                format!("Update {stem}")
            } else {
                "Update workspace".to_string()
            }
        });
    let slug = slugify(&title);
    let branch = match options
        .branch
        .clone()
        .filter(|value| !value.trim().is_empty())
    {
        Some(name) => name.trim().to_string(),
        None => {
            if current.as_deref() == Some(base.as_str()) || current.is_none() {
                format!("{}{}", options.branch_prefix, slug)
            } else {
                current
                    .clone()
                    .unwrap_or_else(|| format!("{}{}", options.branch_prefix, slug))
            }
        }
    };
    if current.as_deref() == Some(base.as_str()) || current.is_none() {
        if !options.create_branch {
            return Err(format!(
                "refusing to commit or push on default branch `{base}`; pass a branch name"
            ));
        }
        let target = unique_branch(&repo, &branch);
        let created = capture("git", &["checkout", "-b", &target], &repo);
        match created {
            Ok((true, _, _)) => {}
            Ok((false, stdout, stderr)) => {
                return Err(format!("cannot create branch {target}: {stdout} {stderr}"));
            }
            Err(err) => return Err(err),
        }
        return finish(
            &repo,
            &target,
            &base,
            &title,
            options,
            &conventions,
            dirty,
            dirty_paths,
        );
    }
    if branch != current.as_deref().unwrap_or_default() {
        if git_ok(
            &repo,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("refs/heads/{branch}"),
            ],
        ) {
            let switched = capture("git", &["checkout", &branch], &repo);
            match switched {
                Ok((true, _, _)) => {}
                Ok((false, stdout, stderr)) => {
                    return Err(format!("cannot switch to {branch}: {stdout} {stderr}"));
                }
                Err(err) => return Err(err),
            }
        } else {
            let created = capture("git", &["checkout", "-b", &branch], &repo);
            match created {
                Ok((true, _, _)) => {}
                Ok((false, stdout, stderr)) => {
                    return Err(format!("cannot create branch {branch}: {stdout} {stderr}"));
                }
                Err(err) => return Err(err),
            }
        }
    }
    finish(
        &repo,
        &branch,
        &base,
        &title,
        options,
        &conventions,
        dirty,
        dirty_paths,
    )
}

#[allow(clippy::too_many_arguments)]
fn finish(
    repo: &Path,
    branch: &str,
    base: &str,
    title: &str,
    options: &AutoPrOptions,
    conventions: &PrConventions,
    dirty: bool,
    dirty_paths: Vec<String>,
) -> Result<AutoPrReport, String> {
    let mut commit_hash = None;
    if dirty {
        let subject = options
            .commit_message
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| commit_subject(title, conventions));
        let output = git_ops::commit(repo, &subject, false, false)?;
        commit_hash = Some(output);
    } else {
        let range = format!("{base}..HEAD");
        let ahead = capture("git", &["rev-list", "--count", &range], repo)
            .map(|(ok, stdout, _)| {
                if ok {
                    stdout.trim().parse::<usize>().unwrap_or(0)
                } else {
                    0
                }
            })
            .unwrap_or(0);
        if ahead == 0 {
            return Err("nothing to commit or open a pull request for".to_string());
        }
    }
    let files = changed_files(repo, base);
    let files = if files.is_empty() { dirty_paths } else { files };
    let body = match options
        .body
        .clone()
        .filter(|value| !value.trim().is_empty())
    {
        Some(body) => {
            let mut text = body;
            if let Some(issue) = options
                .issue
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty())
            {
                let reference = issue.trim_start_matches('#');
                if !text.contains(&format!("#{reference}")) {
                    text.push_str(&format!("\n\nCloses #{reference}"));
                }
            }
            text
        }
        None => {
            let narrative_options = crate::pr_narrative::NarrativeOptions {
                base: Some(base.to_string()),
                title: Some(title.to_string()),
                issue: options.issue.clone(),
                verification: options.verification.clone(),
                note: if dirty {
                    Some(
                        "Includes uncommitted changes that were present in the working tree"
                            .to_string(),
                    )
                } else {
                    None
                },
                footer: conventions.body_footer.clone(),
                ..crate::pr_narrative::NarrativeOptions::default()
            };
            match crate::pr_narrative::build_narrative(repo, &narrative_options) {
                Ok(narrative) => narrative.body,
                Err(_) => build_body(title, &files, options, conventions, dirty),
            }
        }
    };
    let mut report = AutoPrReport {
        branch: branch.to_string(),
        base: base.to_string(),
        title: title.to_string(),
        body: body.clone(),
        commit: commit_hash,
        committed: dirty,
        pushed: false,
        url: None,
        existing: false,
        dirty_included: dirty,
        instructions: None,
        protection: None,
    };
    let push_args = ["push", "-u", "origin", branch];
    match capture("git", &push_args, repo) {
        Ok((true, _, _)) => report.pushed = true,
        Ok((false, stdout, stderr)) => {
            let problem = format!(
                "push failed: {}",
                if stderr.is_empty() { stdout } else { stderr }
            );
            report.instructions = Some(instructions_text(
                repo,
                branch,
                base,
                title,
                &body,
                &options.labels,
                options.draft,
                &problem,
            ));
            return Ok(report);
        }
        Err(err) => {
            report.instructions = Some(instructions_text(
                repo,
                branch,
                base,
                title,
                &body,
                &options.labels,
                options.draft,
                &err,
            ));
            return Ok(report);
        }
    }
    let gh = std::env::var("TIPPLETREE_GH_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "gh".to_string());
    let auth = capture(&gh, &["auth", "status"], repo);
    let auth_ok = match auth {
        Ok((ok, _, _)) => ok,
        Err(err) => {
            report.instructions = Some(instructions_text(
                repo,
                branch,
                base,
                title,
                &body,
                &options.labels,
                options.draft,
                &format!("gh CLI unavailable ({err})"),
            ));
            return Ok(report);
        }
    };
    if !auth_ok {
        report.instructions = Some(instructions_text(
            repo,
            branch,
            base,
            title,
            &body,
            &options.labels,
            options.draft,
            "gh is not authenticated; run `gh auth login`",
        ));
        return Ok(report);
    }
    let base_label = base.to_string();
    let mut args: Vec<&str> = vec![
        "pr",
        "create",
        "--title",
        title,
        "--body",
        &body,
        "--base",
        &base_label,
        "--head",
        branch,
    ];
    if options.draft {
        args.push("--draft");
    }
    let label_args: Vec<String> = options
        .labels
        .iter()
        .map(|label| label.trim().to_string())
        .filter(|label| !label.is_empty())
        .collect();
    for label in &label_args {
        args.push("--label");
        args.push(label);
    }
    report.protection = crate::signing::branch_protection(repo, Some(base), None)
        .ok()
        .and_then(|status| crate::signing::protection_summary(&status));
    match capture(&gh, &args, repo) {
        Ok((true, stdout, _)) => {
            report.url = extract_url(&stdout).or_else(|| Some(stdout));
            Ok(report)
        }
        Ok((false, stdout, stderr)) => {
            let combined = format!("{stdout}\n{stderr}");
            if combined.to_ascii_lowercase().contains("already exists") {
                report.existing = true;
                report.url = extract_url(&combined);
                Ok(report)
            } else {
                Err(format!("gh pr create failed: {}", combined.trim()))
            }
        }
        Err(err) => {
            report.instructions = Some(instructions_text(
                repo,
                branch,
                base,
                title,
                &body,
                &options.labels,
                options.draft,
                &err,
            ));
            Ok(report)
        }
    }
}

pub fn format_report(report: &AutoPrReport) -> String {
    let mut out = String::new();
    if let Some(url) = &report.url {
        if report.existing {
            out.push_str(&format!("pull request already exists: {url}\n"));
        } else {
            out.push_str(&format!("pull request created: {url}\n"));
        }
    } else {
        out.push_str("pull request not created\n");
    }
    out.push_str(&format!(
        "branch {} -> {}  {}  {}\n",
        report.branch,
        report.base,
        if report.committed {
            "committed"
        } else {
            "no new commit"
        },
        if report.pushed {
            "pushed"
        } else {
            "not pushed"
        }
    ));
    if let Some(instructions) = &report.instructions {
        out.push_str(instructions);
        out.push('\n');
    }
    if let Some(protection) = &report.protection {
        out.push_str(&format!("note: {protection}\n"));
    }
    out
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

    struct TestRepo {
        dir: PathBuf,
        remote: PathBuf,
        gh: PathBuf,
    }

    impl TestRepo {
        fn new(label: &str) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let base = std::env::temp_dir().join(format!(
                "tipple-auto-pr-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&base);
            let dir = base.join("repo");
            let remote = base.join("remote.git");
            let bin = base.join("bin");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::create_dir_all(&bin).unwrap();
            git(&dir, &["init", "-q", "-b", "main"]);
            git(&dir, &["config", "user.email", "test@example.com"]);
            git(&dir, &["config", "user.name", "Test"]);
            std::fs::write(dir.join("README.md"), "hello\n").unwrap();
            git(&dir, &["add", "-A"]);
            git(&dir, &["commit", "-q", "-m", "Initial"]);
            git(&base, &["init", "-q", "--bare", "remote.git"]);
            git(&dir, &["remote", "add", "origin", remote.to_str().unwrap()]);
            git(&dir, &["push", "-q", "-u", "origin", "main"]);
            let gh = bin.join("gh");
            Self { dir, remote, gh }
        }

        fn write_gh(&self, script: &str) {
            std::fs::write(&self.gh, script).unwrap();
            let status = Command::new("chmod")
                .arg("+x")
                .arg(&self.gh)
                .status()
                .unwrap();
            assert!(status.success());
        }

        fn prepare_change(&self) {
            std::fs::write(self.dir.join("change.txt"), "changed\n").unwrap();
        }
    }

    impl Drop for TestRepo {
        fn drop(&mut self) {
            if let Some(parent) = self.dir.parent() {
                let _ = std::fs::remove_dir_all(parent);
            }
        }
    }

    #[test]
    fn slug_and_summary_are_stable() {
        assert_eq!(
            slugify("Added for session search index"),
            "session-search-index"
        );
        assert_eq!(slugify("  "), "changes");
        let conventions = PrConventions {
            commit_template: Some("Added for <3-5 word thing>".to_string()),
            body_footer: None,
        };
        assert_eq!(
            commit_subject("render cache fixes", &conventions),
            "Added for render cache fixes"
        );
        assert_eq!(
            commit_subject("render cache fixes", &PrConventions::default()),
            "Added for render cache fixes"
        );
    }

    #[test]
    fn creates_branch_commit_push_and_pr_with_fake_gh() {
        let repo = TestRepo::new("success");
        repo.prepare_change();
        repo.write_gh(
            "#!/bin/sh\nif [ \"$1\" = \"auth\" ]; then exit 0; fi\nif [ \"$1\" = \"pr\" ]; then echo \"https://github.com/acme/demo/pull/7\"; exit 0; fi\nexit 1\n",
        );
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        std::env::set_var("TIPPLETREE_GH_BIN", repo.gh.to_str().unwrap());
        let options = AutoPrOptions {
            title: Some("Add change file".to_string()),
            labels: vec!["enhancement".to_string()],
            verification: vec!["cargo test --workspace".to_string()],
            issue: Some("12".to_string()),
            ..AutoPrOptions::default()
        };
        let report = create_auto_pr(&repo.dir, &options).unwrap();
        assert_eq!(report.branch, "tipple/add-change-file");
        assert_eq!(report.base, "main");
        assert!(report.committed);
        assert!(report.pushed);
        assert_eq!(
            report.url.as_deref(),
            Some("https://github.com/acme/demo/pull/7")
        );
        assert!(report.body.contains("## Summary"));
        assert!(report.body.contains("## Verification"));
        assert!(report.body.contains("cargo test --workspace"));
        assert!(report.body.contains("Closes #12"));
        let branches = git_ops::branches(&repo.dir).unwrap();
        assert!(branches
            .iter()
            .any(|branch| branch.name == "tipple/add-change-file"));
        let current = git_ops::current_branch(&repo.dir).unwrap();
        assert_eq!(current, "tipple/add-change-file");
        let remote_refs = Command::new("git")
            .arg("-C")
            .arg(&repo.remote)
            .args(["branch", "--list"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&remote_refs.stdout).contains("tipple/add-change-file"));
    }

    #[test]
    fn unauthenticated_gh_returns_push_and_pr_instructions() {
        let repo = TestRepo::new("unauth");
        repo.prepare_change();
        repo.write_gh("#!/bin/sh\nexit 1\n");
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        std::env::set_var("TIPPLETREE_GH_BIN", repo.gh.to_str().unwrap());
        let options = AutoPrOptions {
            title: Some("Add change file".to_string()),
            ..AutoPrOptions::default()
        };
        let report = create_auto_pr(&repo.dir, &options).unwrap();
        assert!(report.pushed);
        assert!(report.url.is_none());
        let instructions = report.instructions.unwrap();
        assert!(instructions.contains("gh is not authenticated"));
        assert!(instructions.contains("git push -u origin tipple/add-change-file"));
        assert!(instructions.contains("gh pr create"));
    }

    #[test]
    fn existing_pr_is_reported_instead_of_failing() {
        let repo = TestRepo::new("exists");
        repo.prepare_change();
        repo.write_gh(
            "#!/bin/sh\nif [ \"$1\" = \"auth\" ]; then exit 0; fi\necho \"a pull request for branch already exists: https://github.com/acme/demo/pull/9\" >&2\nexit 1\n",
        );
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        std::env::set_var("TIPPLETREE_GH_BIN", repo.gh.to_str().unwrap());
        let options = AutoPrOptions {
            title: Some("Add change file".to_string()),
            ..AutoPrOptions::default()
        };
        let report = create_auto_pr(&repo.dir, &options).unwrap();
        assert!(report.existing);
        assert_eq!(
            report.url.as_deref(),
            Some("https://github.com/acme/demo/pull/9")
        );
    }

    #[test]
    fn missing_gh_binary_returns_instructions_after_push() {
        let repo = TestRepo::new("missing");
        repo.prepare_change();
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        std::env::set_var(
            "TIPPLETREE_GH_BIN",
            repo.dir.join("no-such-gh").to_str().unwrap(),
        );
        let options = AutoPrOptions {
            title: Some("Add change file".to_string()),
            ..AutoPrOptions::default()
        };
        let report = create_auto_pr(&repo.dir, &options).unwrap();
        assert!(report.pushed);
        assert!(report.instructions.unwrap().contains("gh CLI unavailable"));
    }

    #[test]
    fn refuses_default_branch_when_branch_creation_disabled() {
        let repo = TestRepo::new("protected");
        repo.prepare_change();
        let options = AutoPrOptions {
            title: Some("Add change file".to_string()),
            create_branch: false,
            ..AutoPrOptions::default()
        };
        let error = create_auto_pr(&repo.dir, &options).unwrap_err();
        assert!(error.contains("refusing to commit or push on default branch"));
        assert_eq!(git_ops::current_branch(&repo.dir).unwrap(), "main");
    }

    #[test]
    fn reads_conventions_from_tipple_md() {
        let repo = TestRepo::new("conventions");
        std::fs::write(
            repo.dir.join("TIPPLE.md"),
            "- commit subject: Changed for <3-5 word thing>\n- pr footer: house rules footer\n",
        )
        .unwrap();
        let conventions = read_conventions(&repo.dir);
        assert_eq!(
            conventions.commit_template.as_deref(),
            Some("Changed for <3-5 word thing>")
        );
        assert_eq!(
            conventions.body_footer.as_deref(),
            Some("house rules footer")
        );
    }
}
