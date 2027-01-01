use std::collections::BTreeMap;
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::git_ops;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NarrativeOptions {
    pub base: Option<String>,
    pub title: Option<String>,
    pub issue: Option<String>,
    pub verification: Vec<String>,
    pub note: Option<String>,
    pub footer: Option<String>,
    pub max_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub status: String,
    pub added: u32,
    pub removed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeGroup {
    pub area: String,
    pub files: usize,
    pub added: u32,
    pub removed: u32,
    pub highlights: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrNarrative {
    pub title: String,
    pub base: String,
    pub branch: String,
    pub commits: Vec<String>,
    pub files: Vec<ChangedFile>,
    pub groups: Vec<ChangeGroup>,
    pub summary: Vec<String>,
    pub verification: Vec<String>,
    pub risks: Vec<String>,
    pub issue: Option<String>,
    pub body: String,
}

pub fn issue_code_from_branch(branch: &str) -> Option<String> {
    let regex = Regex::new(r"[A-Z][A-Z0-9]{1,9}-[0-9]+").ok()?;
    regex
        .find(branch)
        .map(|matched| matched.as_str().to_string())
}

pub fn area_for(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() >= 2 && parts[0] == "part" {
        return format!("part/{}", parts[1]);
    }
    if parts.len() >= 2 && parts[0] == ".github" {
        return ".github".to_string();
    }
    if parts.len() >= 2 {
        return format!("{}/", parts[0]);
    }
    "root".to_string()
}

fn status_label(code: &str) -> &'static str {
    match code.chars().next().unwrap_or('M') {
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        _ => "modified",
    }
}

pub fn parse_changes(numstat: &str, statuses: &str) -> Vec<ChangedFile> {
    let mut labels: BTreeMap<String, String> = BTreeMap::new();
    for line in statuses.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 2 {
            let code = parts[0].trim();
            let path = parts
                .last()
                .map(|value| value.trim().to_string())
                .unwrap_or_default();
            if !path.is_empty() {
                labels.insert(path, status_label(code).to_string());
            }
        }
    }
    let mut files = Vec::new();
    for line in numstat.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() < 3 {
            continue;
        }
        let added = parts[0].parse::<u32>().unwrap_or(0);
        let removed = parts[1].parse::<u32>().unwrap_or(0);
        let path = parts[2..].join("\t");
        let status = labels
            .get(&path)
            .cloned()
            .unwrap_or_else(|| "modified".to_string());
        files.push(ChangedFile {
            path,
            status,
            added,
            removed,
        });
    }
    files
}

pub fn group_changes(files: &[ChangedFile]) -> Vec<ChangeGroup> {
    let mut groups: BTreeMap<String, ChangeGroup> = BTreeMap::new();
    for file in files {
        let area = area_for(&file.path);
        let entry = groups.entry(area.clone()).or_insert_with(|| ChangeGroup {
            area,
            files: 0,
            added: 0,
            removed: 0,
            highlights: Vec::new(),
        });
        entry.files += 1;
        entry.added += file.added;
        entry.removed += file.removed;
        if entry.highlights.len() < 3 {
            entry.highlights.push(file.path.clone());
        }
    }
    let mut groups: Vec<ChangeGroup> = groups.into_values().collect();
    groups.sort_by(|a, b| b.files.cmp(&a.files).then_with(|| a.area.cmp(&b.area)));
    groups
}

fn crate_name(root: &Path, area: &str) -> Option<String> {
    let cargo = root.join(area).join("Cargo.toml");
    let contents = std::fs::read_to_string(cargo).ok()?;
    for line in contents.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("name") {
            if let Some(value) = rest.trim_start().strip_prefix('=') {
                let name = value.trim().trim_matches('"').to_string();
                if !name.is_empty() {
                    return Some(name);
                }
            }
        }
    }
    None
}

pub fn infer_verification(root: &Path, files: &[ChangedFile], provided: &[String]) -> Vec<String> {
    if !provided.is_empty() {
        return provided
            .iter()
            .map(|step| step.trim().to_string())
            .filter(|step| !step.is_empty())
            .collect();
    }
    if files.is_empty() {
        return vec!["No changed files detected".to_string()];
    }
    let mut steps: Vec<String> = Vec::new();
    let mut crates: Vec<String> = Vec::new();
    let mut docs_only = true;
    let mut workflow = false;
    for file in files {
        let path = file.path.as_str();
        if path.ends_with(".rs") || path.ends_with("Cargo.toml") || path.ends_with("Cargo.lock") {
            docs_only = false;
        }
        if path.starts_with(".github/workflows/") {
            workflow = true;
        }
        if path.starts_with("part/") {
            let area = area_for(path);
            if let Some(name) = crate_name(root, &area) {
                if !crates.contains(&name) {
                    crates.push(name);
                }
            }
        }
    }
    if docs_only {
        return vec!["Docs/config only: no test run needed".to_string()];
    }
    if crates.len() == 1 {
        steps.push(format!("cargo test -p {}", crates[0]));
    } else if !crates.is_empty() {
        let flags: Vec<String> = crates.iter().map(|name| format!("-p {name}")).collect();
        steps.push(format!("cargo test {}", flags.join(" ")));
    } else {
        steps.push("cargo test --workspace".to_string());
    }
    if files
        .iter()
        .any(|file| file.path == "part/tools/src/lib.rs")
    {
        steps.push("python3 scripts/check-core-panics.py".to_string());
    }
    if workflow {
        steps.push("CI: watch the workflow run on this pull request".to_string());
    }
    steps
}

pub fn infer_risks(files: &[ChangedFile]) -> Vec<String> {
    let mut risks: Vec<String> = Vec::new();
    let mut push = |text: &str| {
        if !risks.iter().any(|existing| existing == text) {
            risks.push(text.to_string());
        }
    };
    if files
        .iter()
        .any(|file| file.path.starts_with(".github/workflows/"))
    {
        push("CI workflow change: the gate itself is modified");
    }
    if files
        .iter()
        .any(|file| file.path.starts_with("part/config/src"))
    {
        push("Config surface changed: check defaults, validation, and docs");
    }
    if files.iter().any(|file| {
        let lower = file.path.to_ascii_lowercase();
        lower.contains("safeguard") || lower.contains("secret") || lower.contains("auth")
    }) {
        push("Touches security-sensitive code: review carefully");
    }
    if files
        .iter()
        .any(|file| file.path.ends_with("Cargo.toml") || file.path.ends_with("Cargo.lock"))
    {
        push("Dependency manifest changed");
    }
    let removed: u32 = files.iter().map(|file| file.removed).sum();
    if removed >= 300 {
        push(&format!(
            "Large removals ({removed} lines): confirm nothing is lost"
        ));
    }
    if files.len() > 20 {
        push(&format!(
            "Broad change set ({} files): review by area",
            files.len()
        ));
    }
    risks
}

fn commit_subjects(repo: &Path, base: &str) -> Vec<String> {
    git_ops::run_git(repo, &["log", "--format=%s", &format!("{base}..HEAD")])
        .map(|output| {
            output
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .take(10)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn detect_changes(repo: &Path, base: &str) -> Vec<ChangedFile> {
    let range = format!("{base}...HEAD");
    let numstat = git_ops::run_git(repo, &["diff", "--numstat", &range]).unwrap_or_default();
    let statuses = git_ops::run_git(repo, &["diff", "--name-status", &range]).unwrap_or_default();
    let files = parse_changes(&numstat, &statuses);
    if !files.is_empty() {
        return files;
    }
    let index = git_ops::run_git(repo, &["diff", "--cached", "--numstat"]).unwrap_or_default();
    let index_status =
        git_ops::run_git(repo, &["diff", "--cached", "--name-status"]).unwrap_or_default();
    parse_changes(&index, &index_status)
}

fn issue_line(issue: &str) -> String {
    let trimmed = issue.trim().trim_start_matches('#');
    if trimmed.chars().all(|ch| ch.is_ascii_digit()) && !trimmed.is_empty() {
        format!("Closes #{trimmed}")
    } else {
        format!("Fixes {trimmed}")
    }
}

pub fn build_narrative(cwd: &Path, options: &NarrativeOptions) -> Result<PrNarrative, String> {
    let repo = git_ops::discover_repo(cwd)
        .ok_or_else(|| format!("no git repository in {}", cwd.display()))?;
    let base = options
        .base
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| crate::auto_pr::default_base(&repo));
    let branch = git_ops::current_branch(&repo).unwrap_or_default();
    let commits = commit_subjects(&repo, &base);
    let files = detect_changes(&repo, &base);
    let groups = group_changes(&files);
    let title = options
        .title
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| commits.first().cloned())
        .or_else(|| {
            let trimmed = branch.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        })
        .unwrap_or_else(|| "Update workspace".to_string());
    let issue = options
        .issue
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| issue_code_from_branch(&branch));
    let added: u32 = files.iter().map(|file| file.added).sum();
    let removed: u32 = files.iter().map(|file| file.removed).sum();
    let verification = infer_verification(&repo, &files, &options.verification);
    let risks = infer_risks(&files);
    let mut summary: Vec<String> = Vec::new();
    summary.push(title.trim().to_string());
    if !files.is_empty() {
        summary.push(format!(
            "{} file{} changed across {} area{} (+{} -{})",
            files.len(),
            if files.len() == 1 { "" } else { "s" },
            groups.len(),
            if groups.len() == 1 { "" } else { "s" },
            added,
            removed
        ));
    }
    for subject in commits.iter().take(4) {
        if !summary.iter().any(|line| line == subject) {
            summary.push(format!("Commit: {subject}"));
        }
    }
    if let Some(note) = options
        .note
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        summary.push(note.to_string());
    }
    let mut body = String::new();
    body.push_str("## Summary\n\n");
    for line in &summary {
        body.push_str(&format!("- {line}\n"));
    }
    if !groups.is_empty() {
        body.push_str("\n## Changes\n\n");
        let max_groups = if options.max_files == 0 {
            8
        } else {
            options.max_files
        };
        for group in groups.iter().take(max_groups) {
            let highlights: Vec<&str> = group
                .highlights
                .iter()
                .map(|path| path.rsplit('/').next().unwrap_or(path))
                .collect();
            body.push_str(&format!(
                "- `{}`: {} file{} (+{} -{}) — {}\n",
                group.area,
                group.files,
                if group.files == 1 { "" } else { "s" },
                group.added,
                group.removed,
                highlights.join(", ")
            ));
        }
        if groups.len() > max_groups {
            body.push_str(&format!(
                "- ...and {} more area(s)\n",
                groups.len() - max_groups
            ));
        }
    }
    body.push_str("\n## Verification\n\n");
    for step in &verification {
        body.push_str(&format!("- {step}\n"));
    }
    if !risks.is_empty() {
        body.push_str("\n## Risks\n\n");
        for risk in &risks {
            body.push_str(&format!("- {risk}\n"));
        }
    }
    if let Some(issue) = &issue {
        body.push_str(&format!("\n{}\n", issue_line(issue)));
    }
    if let Some(footer) = options
        .footer
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        body.push_str(&format!("\n{footer}\n"));
    }
    Ok(PrNarrative {
        title,
        base,
        branch,
        commits,
        files,
        groups,
        summary,
        verification,
        risks,
        issue,
        body,
    })
}

pub fn format_narrative(narrative: &PrNarrative) -> String {
    format!("# {}\n\n{}", narrative.title, narrative.body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tipple-narrative-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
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

    fn init_repo(dir: &Path) {
        git(dir, &["init", "-q"]);
        git(dir, &["config", "user.email", "test@example.com"]);
        git(dir, &["config", "user.name", "Test"]);
        git(dir, &["config", "commit.gpgsign", "false"]);
        git(dir, &["checkout", "-q", "-b", "main"]);
    }

    #[test]
    fn detects_issue_codes_and_areas() {
        assert_eq!(
            issue_code_from_branch("tipple/TIP-13-ci"),
            Some("TIP-13".to_string())
        );
        assert_eq!(issue_code_from_branch("tipple/cleanup"), None);
        assert_eq!(area_for("part/tools/src/lib.rs"), "part/tools");
        assert_eq!(area_for(".github/workflows/ci.yml"), ".github");
        assert_eq!(area_for("README.md"), "root");
    }

    #[test]
    fn parses_numstat_with_statuses() {
        let files = parse_changes(
            "10\t2\tpart/tools/src/a.rs\n-\t-\tdocs/img.png\n3\t0\tREADME.md\n",
            "M\tpart/tools/src/a.rs\nA\tdocs/img.png\nM\tREADME.md\n",
        );
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].status, "modified");
        assert_eq!(files[0].added, 10);
        assert_eq!(files[1].status, "added");
        assert_eq!(files[1].added, 0);
        let groups = group_changes(&files);
        assert_eq!(groups.len(), 3);
    }

    #[test]
    fn builds_narrative_from_diff_and_issue() {
        let dir = temp_dir("flow");
        init_repo(&dir);
        std::fs::create_dir_all(dir.join("part/demo/src")).unwrap();
        std::fs::write(
            dir.join("part/demo/Cargo.toml"),
            "[package]\nname = \"tipple-demo\"\nversion = \"0.0.1\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("part/demo/src/lib.rs"), "pub fn one() {}\n").unwrap();
        std::fs::write(dir.join("README.md"), "# Demo\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Initial"]);
        git(&dir, &["checkout", "-q", "-b", "tipple/demo-change"]);
        std::fs::write(
            dir.join("part/demo/src/lib.rs"),
            "pub fn one() {}\npub fn two() {}\n",
        )
        .unwrap();
        std::fs::write(dir.join("README.md"), "# Demo\n\nMore docs.\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for demo feature"]);
        let narrative = build_narrative(&dir, &NarrativeOptions::default()).unwrap();
        assert_eq!(narrative.base, "main");
        assert_eq!(narrative.title, "Added for demo feature");
        assert_eq!(narrative.files.len(), 2);
        assert_eq!(narrative.groups[0].area, "part/demo");
        assert!(narrative
            .verification
            .iter()
            .any(|step| step == "cargo test -p tipple-demo"));
        assert!(narrative.body.contains("## Summary"));
        assert!(narrative.body.contains("## Changes"));
        assert!(narrative.body.contains("## Verification"));
        assert!(narrative.body.contains("part/demo"));
        let text = format_narrative(&narrative);
        assert!(text.starts_with("# Added for demo feature"));
        let with_issue = build_narrative(
            &dir,
            &NarrativeOptions {
                issue: Some("TIP-13".to_string()),
                ..NarrativeOptions::default()
            },
        )
        .unwrap();
        assert!(with_issue.body.contains("Fixes TIP-13"));
        let numeric = build_narrative(
            &dir,
            &NarrativeOptions {
                issue: Some("#12".to_string()),
                ..NarrativeOptions::default()
            },
        )
        .unwrap();
        assert!(numeric.body.contains("Closes #12"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flags_risks_and_verification_heuristics() {
        let files = vec![
            ChangedFile {
                path: ".github/workflows/ci.yml".to_string(),
                status: "modified".to_string(),
                added: 20,
                removed: 2,
            },
            ChangedFile {
                path: "part/config/src/lib.rs".to_string(),
                status: "modified".to_string(),
                added: 30,
                removed: 5,
            },
        ];
        let risks = infer_risks(&files);
        assert!(risks.iter().any(|risk| risk.contains("CI workflow")));
        assert!(risks.iter().any(|risk| risk.contains("Config surface")));
        let docs = vec![ChangedFile {
            path: "docs/commands.md".to_string(),
            status: "modified".to_string(),
            added: 5,
            removed: 0,
        }];
        let steps = infer_verification(Path::new("."), &docs, &[]);
        assert_eq!(
            steps,
            vec!["Docs/config only: no test run needed".to_string()]
        );
        let custom = infer_verification(
            Path::new("."),
            &docs,
            &["cargo test --workspace".to_string()],
        );
        assert_eq!(custom, vec!["cargo test --workspace".to_string()]);
    }
}
