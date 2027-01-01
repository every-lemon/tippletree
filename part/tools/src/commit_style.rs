use std::collections::BTreeMap;
use std::path::Path;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::git_ops;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitStyle {
    pub total: usize,
    pub conventional: usize,
    pub prefix_patterns: Vec<(String, usize)>,
    pub max_subject_length: usize,
    pub average_subject_length: usize,
    pub uppercase_subjects: usize,
    pub imperative_subjects: usize,
    pub with_body: usize,
    pub trailers: Vec<String>,
    pub suggested_template: Option<String>,
    pub notes: Vec<String>,
}

fn conventional_regex() -> Option<&'static Regex> {
    use std::sync::OnceLock;
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z]+(\([a-z0-9_-]+\))?!?: ").ok())
        .as_ref()
}

fn is_merge_subject(subject: &str) -> bool {
    let lower = subject.to_ascii_lowercase();
    lower.starts_with("merge pull request")
        || lower.starts_with("merge branch")
        || lower.starts_with("merge remote-tracking")
}

fn is_imperative_first_word(word: &str) -> bool {
    let word = word.trim_end_matches(|ch: char| !ch.is_alphabetic());
    matches!(
        word,
        "Add"
            | "Added"
            | "Fix"
            | "Fixed"
            | "Update"
            | "Updated"
            | "Change"
            | "Changed"
            | "Remove"
            | "Removed"
            | "Refactor"
            | "Improve"
            | "Implement"
            | "Document"
            | "Move"
            | "Rename"
            | "Edit"
            | "Edited"
            | "Merge"
            | "Merged"
            | "Bump"
    )
}

fn prefix_pattern(subject: &str) -> Option<String> {
    let mut words = subject.split_whitespace();
    let first = words.next()?;
    let second = words.next()?;
    if second.eq_ignore_ascii_case("for") && is_imperative_first_word(first) {
        return Some(format!("{first} for"));
    }
    None
}

pub fn analyze_subjects(subjects: &[String]) -> CommitStyle {
    let mut style = CommitStyle::default();
    let mut prefixes: BTreeMap<String, usize> = BTreeMap::new();
    let mut lengths: Vec<usize> = Vec::new();
    let conventional = conventional_regex();
    let mut subjects = subjects
        .iter()
        .map(|subject| subject.trim().to_string())
        .filter(|subject| !subject.is_empty() && !is_merge_subject(subject))
        .collect::<Vec<_>>();
    if subjects.is_empty() {
        style
            .notes
            .push("no non-merge commits found in history".to_string());
        return style;
    }
    style.total = subjects.len();
    for subject in &subjects {
        lengths.push(subject.chars().count());
        if subject
            .chars()
            .next()
            .map(|ch| ch.is_uppercase())
            .unwrap_or(false)
        {
            style.uppercase_subjects += 1;
        }
        if subject
            .split_whitespace()
            .next()
            .map(is_imperative_first_word)
            .unwrap_or(false)
        {
            style.imperative_subjects += 1;
        }
        if conventional
            .map(|regex| regex.is_match(subject))
            .unwrap_or(false)
        {
            style.conventional += 1;
        }
        if let Some(prefix) = prefix_pattern(subject) {
            *prefixes.entry(prefix).or_insert(0) += 1;
        }
    }
    style.max_subject_length = lengths.iter().copied().max().unwrap_or(0);
    style.average_subject_length = if lengths.is_empty() {
        0
    } else {
        lengths.iter().sum::<usize>() / lengths.len()
    };
    let mut prefix_patterns: Vec<(String, usize)> = prefixes.into_iter().collect();
    prefix_patterns.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    style.prefix_patterns = prefix_patterns;
    let half = style.total / 2;
    if style.conventional > half {
        let example = subjects
            .iter()
            .find(|subject| {
                conventional
                    .map(|regex| regex.is_match(subject))
                    .unwrap_or(false)
            })
            .cloned()
            .unwrap_or_default();
        let kind = example
            .split_once('(')
            .or_else(|| example.split_once(':'))
            .map(|(prefix, _)| prefix.trim().to_string())
            .filter(|prefix| !prefix.is_empty())
            .unwrap_or_else(|| "feat".to_string());
        style.suggested_template = Some(format!("{kind}(scope): <summary>"));
        style.notes.push(format!(
            "{}/{} subjects use conventional commits (type(scope): summary)",
            style.conventional, style.total
        ));
    } else if let Some((prefix, count)) = style.prefix_patterns.first().cloned() {
        if count > half {
            style.suggested_template = Some(format!("{prefix} <short description>"));
            style.notes.push(format!(
                "{count}/{} subjects start with `{prefix}`",
                style.total
            ));
        }
    }
    if style.suggested_template.is_none() {
        style
            .notes
            .push("no dominant subject pattern: history mixes conventions".to_string());
    }
    if style.uppercase_subjects == style.total {
        style
            .notes
            .push("subjects always start with a capital letter".to_string());
    }
    if style.average_subject_length > 0 {
        style.notes.push(format!(
            "subjects average {} characters (longest {})",
            style.average_subject_length, style.max_subject_length
        ));
    }
    subjects.clear();
    style
}

fn collect_trailers(bodies: &[String]) -> Vec<String> {
    let trailer = Regex::new(r"^([A-Za-z][A-Za-z0-9-]*):\s+\S").ok();
    let Some(trailer) = trailer else {
        return Vec::new();
    };
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for body in bodies {
        for line in body.lines() {
            if let Some(capture) = trailer.captures(line.trim()) {
                if let Some(name) = capture.get(1) {
                    *counts.entry(name.as_str().to_string()).or_insert(0) += 1;
                }
            }
        }
    }
    let mut trailers: Vec<String> = counts.into_iter().map(|(name, _)| name).collect();
    trailers.sort();
    trailers
}

pub fn learn_from_repo(cwd: &Path, limit: usize) -> Result<CommitStyle, String> {
    let repo = git_ops::discover_repo(cwd)
        .ok_or_else(|| format!("no git repository in {}", cwd.display()))?;
    let limit = if limit == 0 { 200 } else { limit };
    let output = git_ops::run_git(
        &repo,
        &[
            "log",
            "--no-merges",
            "--format=%s%x1f%b%x1e",
            "-n",
            &limit.to_string(),
        ],
    )?;
    let mut subjects: Vec<String> = Vec::new();
    let mut bodies: Vec<String> = Vec::new();
    for record in output.split('\x1e') {
        let record = record.trim_matches('\n');
        if record.is_empty() {
            continue;
        }
        let (subject, body) = match record.split_once('\x1f') {
            Some((subject, body)) => (subject.trim(), body.trim()),
            None => (record.trim(), ""),
        };
        subjects.push(subject.to_string());
        if !body.is_empty() {
            bodies.push(body.to_string());
        }
    }
    let mut style = analyze_subjects(&subjects);
    style.with_body = bodies.len();
    style.trailers = collect_trailers(&bodies);
    Ok(style)
}

pub fn format_style(style: &CommitStyle) -> String {
    let mut out = String::new();
    out.push_str(&format!("commits analysed: {}\n", style.total));
    if let Some(template) = &style.suggested_template {
        out.push_str(&format!("suggested template: {template}\n"));
    }
    if !style.prefix_patterns.is_empty() {
        let patterns: Vec<String> = style
            .prefix_patterns
            .iter()
            .take(5)
            .map(|(prefix, count)| format!("{prefix} ({count})"))
            .collect();
        out.push_str(&format!("prefix patterns: {}\n", patterns.join(", ")));
    }
    out.push_str(&format!(
        "conventional commits: {}/{}\n",
        style.conventional, style.total
    ));
    out.push_str(&format!(
        "subject length: avg {} max {}\n",
        style.average_subject_length, style.max_subject_length
    ));
    out.push_str(&format!(
        "capitalised: {}/{}, verb-first: {}/{}\n",
        style.uppercase_subjects, style.total, style.imperative_subjects, style.total
    ));
    out.push_str(&format!(
        "commits with body: {}/{}\n",
        style.with_body, style.total
    ));
    if !style.trailers.is_empty() {
        out.push_str(&format!("trailers: {}\n", style.trailers.join(", ")));
    }
    for note in &style.notes {
        out.push_str(&format!("  - {note}\n"));
    }
    out
}

fn area_for(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() >= 2 && parts[0] == "part" {
        return parts[1].to_string();
    }
    if parts.len() >= 2 && parts[0] == ".github" {
        return "github".to_string();
    }
    if parts.len() >= 2 {
        return parts[0].to_string();
    }
    "root".to_string()
}

fn describe_paths(paths: &[String]) -> String {
    let areas: std::collections::BTreeSet<String> =
        paths.iter().map(|path| area_for(path)).collect();
    let stem = |path: &str| -> String {
        Path::new(path)
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("change")
            .replace(['_', '-'], " ")
    };
    match paths {
        [] => "workspace change".to_string(),
        [single] => stem(single),
        many if areas.len() == 1 => {
            let area = areas.iter().next().cloned().unwrap_or_default();
            format!("{area} {}", stem(&many[0]))
        }
        many => format!("{} files", many.len()),
    }
}

pub fn suggest_subject(paths: &[String], style: &CommitStyle) -> String {
    let thing = describe_paths(paths);
    match &style.suggested_template {
        Some(template) if template.starts_with("type") || template.contains("(scope)") => {
            let kind = template.split('(').next().unwrap_or("feat").trim();
            let scope = paths
                .first()
                .map(|path| area_for(path))
                .unwrap_or_else(|| "workspace".to_string());
            format!("{kind}({scope}): {thing}")
        }
        Some(template) => {
            let prefix = template
                .split('<')
                .next()
                .unwrap_or("Updated for")
                .trim()
                .to_string();
            format!("{prefix} {thing}")
        }
        None => {
            let verb = if paths.is_empty() { "Updated" } else { "Added" };
            format!("{verb} {thing}")
        }
    }
}

pub fn write_convention(cwd: &Path, template: &str) -> Result<String, String> {
    let repo = git_ops::discover_repo(cwd)
        .ok_or_else(|| format!("no git repository in {}", cwd.display()))?;
    let path = repo.join("TIPPLE.md");
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    if existing
        .lines()
        .any(|line| line.to_ascii_lowercase().contains("commit subject:"))
    {
        return Ok(format!(
            "{} already sets a commit subject convention",
            path.display()
        ));
    }
    let mut updated = existing;
    if updated.is_empty() {
        updated.push_str("# TIPPLE.md\n\nRepo conventions for the agent.\n\n");
    } else if !updated.ends_with('\n') {
        updated.push('\n');
    }
    updated.push_str(&format!("- commit subject: {template}\n"));
    std::fs::write(&path, updated)
        .map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    Ok(format!(
        "wrote `commit subject: {template}` to {}",
        path.display()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tipple-commit-style-{name}-{}", std::process::id()));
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

    #[test]
    fn detects_house_prefix_style() {
        let subjects = vec![
            "Added for issue tracker tools".to_string(),
            "Added for CI workflow".to_string(),
            "Changed for sidebar short tab labels".to_string(),
            "Merge pull request #130 from every-lemon/dap-debugger".to_string(),
        ];
        let style = analyze_subjects(&subjects);
        assert_eq!(style.total, 3);
        assert_eq!(style.conventional, 0);
        assert_eq!(style.prefix_patterns[0], ("Added for".to_string(), 2));
        assert_eq!(
            style.suggested_template.as_deref(),
            Some("Added for <short description>")
        );
        assert!(style.uppercase_subjects == 3);
        let text = format_style(&style);
        assert!(text.contains("suggested template: Added for <short description>"));
        assert!(text.contains("prefix patterns: Added for (2), Changed for (1)"));
    }

    #[test]
    fn detects_conventional_commits() {
        let subjects = vec![
            "feat(cli): add commit command".to_string(),
            "fix(tui): stop status bar clipping".to_string(),
            "fix(server): serialize issue payload".to_string(),
        ];
        let style = analyze_subjects(&subjects);
        assert_eq!(style.conventional, 3);
        assert_eq!(
            style.suggested_template.as_deref(),
            Some("feat(scope): <summary>")
        );
        let suggestion = suggest_subject(&["part/cli/src/lib.rs".to_string()], &style);
        assert!(suggestion.starts_with("feat(cli): "));
        assert!(suggestion.contains("lib"));
    }

    #[test]
    fn suggests_subject_in_house_style() {
        let subjects = vec![
            "Added for issue tracker tools".to_string(),
            "Added for CI workflow".to_string(),
        ];
        let style = analyze_subjects(&subjects);
        assert_eq!(
            suggest_subject(&["part/tools/src/commit_style.rs".to_string()], &style),
            "Added for commit style"
        );
        assert_eq!(
            suggest_subject(
                &[
                    "part/tools/src/a.rs".to_string(),
                    "part/tools/src/b.rs".to_string()
                ],
                &style
            ),
            "Added for tools a"
        );
        assert_eq!(
            suggest_subject(&["README.md".to_string()], &style),
            "Added for README"
        );
        let empty = analyze_subjects(&[]);
        assert!(empty.notes.iter().any(|note| note.contains("no non-merge")));
        assert_eq!(suggest_subject(&[], &empty), "Updated workspace change");
    }

    #[test]
    fn learns_from_repository_history_and_writes_convention() {
        let dir = temp_dir("history");
        git(&dir, &["init", "-q"]);
        git(&dir, &["config", "user.email", "test@example.com"]);
        git(&dir, &["config", "user.name", "Test"]);
        git(&dir, &["config", "commit.gpgsign", "false"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for first feature"]);
        std::fs::write(dir.join("b.txt"), "two\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(
            &dir,
            &[
                "commit",
                "-q",
                "-m",
                "Added for second feature\n\nSigned-off-by: Test <t@e.com>",
            ],
        );
        let style = learn_from_repo(&dir, 10).unwrap();
        assert_eq!(style.total, 2);
        assert_eq!(style.with_body, 1);
        assert_eq!(style.trailers, vec!["Signed-off-by".to_string()]);
        assert_eq!(
            style.suggested_template.as_deref(),
            Some("Added for <short description>")
        );
        let message = write_convention(&dir, "Added for <short description>").unwrap();
        assert!(message.contains("TIPPLE.md"));
        let contents = std::fs::read_to_string(dir.join("TIPPLE.md")).unwrap();
        assert!(contents.contains("- commit subject: Added for <short description>"));
        let again = write_convention(&dir, "Added for <short description>").unwrap();
        assert!(again.contains("already sets"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
