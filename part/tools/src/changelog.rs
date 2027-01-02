use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tipple_config::ChangelogConfig;

use crate::git_ops;
use crate::release::compare_versions;

const FIELD_SEPARATOR: char = '\u{1f}';

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogOptions {
    pub from: Option<String>,
    pub to: Option<String>,
    pub version: Option<String>,
    pub date: Option<String>,
    pub include_merges: bool,
    pub repo_url: Option<String>,
    pub file: String,
}

impl Default for ChangelogOptions {
    fn default() -> Self {
        Self {
            from: None,
            to: None,
            version: None,
            date: None,
            include_merges: false,
            repo_url: None,
            file: "CHANGELOG.md".to_string(),
        }
    }
}

impl ChangelogOptions {
    pub fn from_config(config: &ChangelogConfig) -> Self {
        Self {
            repo_url: config.repo_url.clone(),
            file: config.file.clone(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Added,
    Changed,
    Fixed,
    Removed,
}

impl ChangeKind {
    pub const ALL: [ChangeKind; 4] = [
        ChangeKind::Added,
        ChangeKind::Changed,
        ChangeKind::Fixed,
        ChangeKind::Removed,
    ];

    pub fn heading(self) -> &'static str {
        match self {
            ChangeKind::Added => "Added",
            ChangeKind::Changed => "Changed",
            ChangeKind::Fixed => "Fixed",
            ChangeKind::Removed => "Removed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogCommit {
    pub hash: String,
    pub subject: String,
    pub summary: String,
    pub kind: ChangeKind,
    pub pr: Option<u32>,
    pub author: String,
    pub date: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogSection {
    pub version: String,
    pub date: String,
    pub range: String,
    pub commits: Vec<ChangelogCommit>,
    pub markdown: String,
}

pub fn build_changelog(dir: &Path, options: &ChangelogOptions) -> Result<ChangelogSection, String> {
    let range = resolve_range(dir, options.from.as_deref(), options.to.as_deref())?;
    let commits = collect_commits(dir, options)?;
    let version = options
        .version
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("Unreleased")
        .to_string();
    let date = match options.date.as_deref().map(str::trim) {
        Some(value) if !value.is_empty() => value.to_string(),
        _ if is_unreleased(&version) => String::new(),
        _ => today_utc(),
    };
    let markdown = render_section(&version, &date, &commits, options.repo_url.as_deref());
    Ok(ChangelogSection {
        version,
        date,
        range,
        commits,
        markdown,
    })
}

pub fn write_changelog(
    dir: &Path,
    options: &ChangelogOptions,
) -> Result<(ChangelogSection, PathBuf), String> {
    let section = build_changelog(dir, options)?;
    let candidate = PathBuf::from(&options.file);
    let path = if candidate.is_absolute() {
        candidate
    } else {
        dir.join(candidate)
    };
    let existing = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(err) => return Err(format!("failed to read {}: {err}", path.display())),
    };
    let updated = insert_section(&existing, &section.markdown, &section.version);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    std::fs::write(&path, updated)
        .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    Ok((section, path))
}

pub fn resolve_range(dir: &Path, from: Option<&str>, to: Option<&str>) -> Result<String, String> {
    let to = to
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("HEAD");
    let from = match from.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) => Some(value.to_string()),
        None => latest_tag(dir, to)?,
    };
    Ok(match from {
        Some(from) => format!("{from}..{to}"),
        None => to.to_string(),
    })
}

fn latest_tag(dir: &Path, to: &str) -> Result<Option<String>, String> {
    match git_ops::run_git(dir, &["describe", "--tags", "--abbrev=0", to]) {
        Ok(output) => {
            let tag = output.trim().to_string();
            Ok(if tag.is_empty() { None } else { Some(tag) })
        }
        Err(_) => Ok(None),
    }
}

pub fn collect_commits(
    dir: &Path,
    options: &ChangelogOptions,
) -> Result<Vec<ChangelogCommit>, String> {
    let range = resolve_range(dir, options.from.as_deref(), options.to.as_deref())?;
    let pretty =
        format!("--pretty=format:%H{FIELD_SEPARATOR}%s{FIELD_SEPARATOR}%an{FIELD_SEPARATOR}%aI");
    let output = git_ops::run_git(dir, &["log", "--no-color", &pretty, &range])?;
    Ok(parse_log(&output, options.include_merges))
}

pub fn parse_log(output: &str, include_merges: bool) -> Vec<ChangelogCommit> {
    let mut commits = Vec::new();
    for line in output.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let mut fields = line.split(FIELD_SEPARATOR);
        let hash = fields.next().unwrap_or_default().trim().to_string();
        let subject = fields.next().unwrap_or_default().trim().to_string();
        let author = fields.next().unwrap_or_default().trim().to_string();
        let date = fields.next().unwrap_or_default().trim().to_string();
        if subject.is_empty() {
            continue;
        }
        if is_merge_subject(&subject) && !include_merges {
            continue;
        }
        let (kind, summary, pr) = classify_subject(&subject);
        if summary.is_empty() {
            continue;
        }
        commits.push(ChangelogCommit {
            hash,
            subject,
            summary,
            kind,
            pr,
            author,
            date,
        });
    }
    commits
}

pub fn is_merge_subject(subject: &str) -> bool {
    let lower = subject.trim().to_lowercase();
    lower.starts_with("merge pull request")
        || lower.starts_with("merge remote-tracking")
        || lower.starts_with("merge branch")
        || lower.starts_with("merge tag")
        || lower.starts_with("merge '")
        || (lower.starts_with("merged ") && lower.contains(" into "))
}

pub fn classify_subject(subject: &str) -> (ChangeKind, String, Option<u32>) {
    let trimmed = subject.trim();
    let (body, trailing_pr) = split_trailing_pr(trimmed);
    let (mut kind, mut rest) = (ChangeKind::Changed, body.trim());
    if let Some((conventional_kind, remainder)) = split_conventional(rest) {
        kind = conventional_kind;
        rest = remainder;
    } else if let Some((verb_kind, remainder)) = split_verb(rest) {
        kind = verb_kind;
        rest = remainder;
    }
    (
        kind,
        capitalize(rest),
        trailing_pr.or_else(|| first_pr(trimmed)),
    )
}

fn split_trailing_pr(subject: &str) -> (String, Option<u32>) {
    let trimmed = subject.trim();
    if !trimmed.ends_with(')') {
        return (trimmed.to_string(), None);
    }
    let Some(open) = trimmed.rfind("(#") else {
        return (trimmed.to_string(), None);
    };
    let digits = &trimmed[open + 2..trimmed.len() - 1];
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
        return (trimmed.to_string(), None);
    }
    match digits.parse::<u32>() {
        Ok(number) => (trimmed[..open].trim_end().to_string(), Some(number)),
        Err(_) => (trimmed.to_string(), None),
    }
}

fn first_pr(subject: &str) -> Option<u32> {
    let mut rest = subject;
    while let Some(position) = rest.find('#') {
        let digits: String = rest[position + 1..]
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        if !digits.is_empty() {
            if let Ok(number) = digits.parse::<u32>() {
                return Some(number);
            }
        }
        rest = &rest[position + 1..];
    }
    None
}

fn split_conventional(body: &str) -> Option<(ChangeKind, &str)> {
    let colon = body.find(':')?;
    let head = &body[..colon];
    if head.is_empty() || head.contains(char::is_whitespace) {
        return None;
    }
    let head = head.trim_end_matches('!');
    let head = match head.split_once('(') {
        Some((kind, scope)) if scope.ends_with(')') => kind,
        Some(_) => return None,
        None => head,
    };
    let kind = match head.to_lowercase().as_str() {
        "feat" | "feature" | "add" => ChangeKind::Added,
        "fix" | "bugfix" => ChangeKind::Fixed,
        "revert" => ChangeKind::Removed,
        "docs" | "doc" | "refactor" | "perf" | "chore" | "test" | "tests" | "build" | "ci"
        | "style" => ChangeKind::Changed,
        _ => return None,
    };
    let rest = body[colon + 1..].trim();
    if rest.is_empty() {
        return None;
    }
    Some((kind, rest))
}

fn split_verb(body: &str) -> Option<(ChangeKind, &str)> {
    let end = body
        .find(|ch: char| !ch.is_alphabetic())
        .unwrap_or(body.len());
    let verb = &body[..end];
    let kind = verb_kind(verb)?;
    let rest = body[end..].trim_start();
    let rest = rest.strip_prefix("for ").unwrap_or(rest);
    Some((kind, rest))
}

fn verb_kind(verb: &str) -> Option<ChangeKind> {
    let lower = verb.to_lowercase();
    match lower.as_str() {
        "added" | "add" | "adds" | "introduced" | "implemented" | "created" => {
            Some(ChangeKind::Added)
        }
        "changed" | "change" | "edited" | "edit" | "updated" | "update" | "merged" | "renamed"
        | "refactored" | "recovered" | "polished" | "switched" | "moved" | "bumped"
        | "improved" | "documented" | "split" | "rewrote" | "reworked" | "tidied" | "wired"
        | "extended" | "simplified" | "restored" => Some(ChangeKind::Changed),
        "fixed" | "fix" | "fixes" => Some(ChangeKind::Fixed),
        "removed" | "remove" | "removes" | "dropped" | "deleted" => Some(ChangeKind::Removed),
        _ => None,
    }
}

fn capitalize(text: &str) -> String {
    let trimmed = text.trim();
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

pub fn render_section(
    version: &str,
    date: &str,
    commits: &[ChangelogCommit],
    repo_url: Option<&str>,
) -> String {
    let heading = if is_unreleased(version) {
        "## Unreleased".to_string()
    } else if date.trim().is_empty() {
        format!("## {version}")
    } else {
        format!("## {} ({})", version, date.trim())
    };
    let mut out = format!("{heading}\n");
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut any = false;
    for kind in ChangeKind::ALL {
        let items: Vec<&ChangelogCommit> = commits
            .iter()
            .filter(|commit| commit.kind == kind)
            .filter(|commit| seen.insert(commit.summary.to_lowercase()))
            .collect();
        if items.is_empty() {
            continue;
        }
        any = true;
        out.push_str(&format!("\n### {}\n\n", kind.heading()));
        for commit in items {
            out.push_str(&format!(
                "- {}{}\n",
                commit.summary,
                pr_suffix(commit.pr, repo_url)
            ));
        }
    }
    if !any {
        out.push_str("\n_No changes._\n");
    }
    out
}

fn pr_suffix(pr: Option<u32>, repo_url: Option<&str>) -> String {
    let Some(pr) = pr else {
        return String::new();
    };
    match repo_url.map(str::trim).filter(|value| !value.is_empty()) {
        Some(base) => {
            let base = base.trim_end_matches('/').trim_end_matches(".git");
            format!(" ([#{pr}]({base}/pull/{pr}))")
        }
        None => format!(" (#{pr})"),
    }
}

pub fn strip_unreleased(existing: &str) -> String {
    let existing = existing.trim_start_matches('\u{feff}');
    let trimmed = existing.trim();
    if trimmed.is_empty() {
        return existing.to_string();
    }
    let (title, body) = split_title(trimmed);
    let body = strip_version_section(body, "Unreleased");
    let body = body.trim_matches('\n').trim();
    let mut out = String::new();
    if let Some(title) = title {
        out.push_str(title.trim_end());
        out.push('\n');
    }
    if !body.is_empty() {
        out.push('\n');
        out.push_str(body);
        out.push('\n');
    }
    out
}

pub fn insert_section(existing: &str, section: &str, version: &str) -> String {
    let section = section.trim();
    let existing = existing.trim_start_matches('\u{feff}');
    let existing_trimmed = existing.trim();
    if existing_trimmed.is_empty() {
        return format!("# Changelog\n\n{section}\n");
    }
    let (title, body) = split_title(existing_trimmed);
    let body = strip_version_section(body, version);
    let body = body.trim_matches('\n').trim();
    let body = merge_sections(body, section, version);
    let mut out = String::new();
    if let Some(title) = title {
        out.push_str(title.trim_end());
        out.push_str("\n\n");
    }
    out.push_str(&body);
    out.push('\n');
    out
}

fn merge_sections(body: &str, section: &str, version: &str) -> String {
    if body.trim().is_empty() {
        return section.to_string();
    }
    let lines: Vec<&str> = body.lines().collect();
    if version_rank(version).is_none() {
        return format!("{section}\n\n{body}");
    }
    let headings: Vec<(usize, String)> = lines
        .iter()
        .enumerate()
        .filter_map(|(index, line)| {
            heading_version(line)
                .filter(|other| version_rank(other).is_some())
                .map(|other| (index, other))
        })
        .collect();
    if !headings
        .iter()
        .any(|(_, other)| compare_versions(other, version) == Some(Ordering::Greater))
    {
        return format!("{section}\n\n{body}");
    }
    let insert_at = headings
        .iter()
        .find(|(_, other)| compare_versions(other, version) == Some(Ordering::Less))
        .map(|(index, _)| *index)
        .unwrap_or(lines.len());
    let mut out = String::new();
    let before = lines[..insert_at].join("\n");
    if !before.trim().is_empty() {
        out.push_str(before.trim_end());
        out.push_str("\n\n");
    }
    out.push_str(section);
    if insert_at < lines.len() {
        out.push_str("\n\n");
        out.push_str(lines[insert_at..].join("\n").trim_start_matches('\n'));
    }
    out
}

fn heading_version(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("## ")?;
    rest.split_whitespace().next().map(str::to_string)
}

fn version_rank(version: &str) -> Option<(u64, u64, u64)> {
    crate::release::parse_version(version.trim())
}

fn split_title(text: &str) -> (Option<&str>, &str) {
    if let Some(index) = text.find('\n') {
        let first = &text[..index];
        if first.starts_with("# ") {
            return (Some(first), &text[index + 1..]);
        }
    }
    (None, text)
}

fn strip_version_section(body: &str, version: &str) -> String {
    let lines: Vec<&str> = body.lines().collect();
    let Some(start) = lines
        .iter()
        .position(|line| heading_matches_version(line, version))
    else {
        return body.to_string();
    };
    let end = lines[start + 1..]
        .iter()
        .position(|line| line.starts_with("## "))
        .map(|index| start + 1 + index)
        .unwrap_or(lines.len());
    let mut out = String::new();
    out.push_str(&lines[..start].join("\n"));
    out.push('\n');
    out.push_str(&lines[end..].join("\n"));
    out
}

fn heading_matches_version(line: &str, version: &str) -> bool {
    let Some(rest) = line.trim().strip_prefix("## ") else {
        return false;
    };
    let rest = rest.trim();
    if is_unreleased(version) {
        return rest.eq_ignore_ascii_case("unreleased");
    }
    match rest.strip_prefix(version) {
        Some(tail) => tail.is_empty() || tail.starts_with(" ("),
        None => false,
    }
}

fn is_unreleased(version: &str) -> bool {
    version.trim().eq_ignore_ascii_case("unreleased")
}

pub fn today_utc() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds / 86_400;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tipple-{name}-{}", std::process::id()));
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
    }

    fn commit(dir: &Path, file: &str, message: &str) {
        std::fs::write(dir.join(file), message).unwrap();
        git(dir, &["add", file]);
        git(dir, &["commit", "-q", "-m", message]);
    }

    #[test]
    fn classifies_repo_subjects_and_extracts_pr_numbers() {
        let (kind, summary, pr) = classify_subject("Added for secret scan and commit (#132)");
        assert_eq!(kind, ChangeKind::Added);
        assert_eq!(summary, "Secret scan and commit");
        assert_eq!(pr, Some(132));

        let (kind, summary, _) = classify_subject("Changed for sidebar short tab labels");
        assert_eq!(kind, ChangeKind::Changed);
        assert_eq!(summary, "Sidebar short tab labels");

        let (kind, summary, _) = classify_subject("Fixed out come for second opinion field");
        assert_eq!(kind, ChangeKind::Fixed);
        assert_eq!(summary, "Out come for second opinion field");

        let (kind, summary, _) = classify_subject("Removed legacy parser");
        assert_eq!(kind, ChangeKind::Removed);
        assert_eq!(summary, "Legacy parser");

        let (kind, summary, _) = classify_subject("feat(release): changelog generation");
        assert_eq!(kind, ChangeKind::Added);
        assert_eq!(summary, "Changelog generation");

        let (kind, summary, _) = classify_subject("fix: crash on empty input");
        assert_eq!(kind, ChangeKind::Fixed);
        assert_eq!(summary, "Crash on empty input");

        let (kind, summary, _) = classify_subject("Polish the splash screen");
        assert_eq!(kind, ChangeKind::Changed);
        assert_eq!(summary, "Polish the splash screen");
    }

    #[test]
    fn merge_subjects_are_detected() {
        assert!(is_merge_subject(
            "Merge pull request #130 from every-lemon/dap-debugger"
        ));
        assert!(is_merge_subject(
            "Merge remote-tracking branch 'origin/main' into crash-recovery"
        ));
        assert!(is_merge_subject("Merged main into experience branch"));
        assert!(!is_merge_subject("Merged for attach live sessions"));
        assert!(!is_merge_subject("Added for merge conflict resolver"));
    }

    #[test]
    fn parses_log_and_skips_merges_by_default() {
        let log = [
            "aaaa\u{1f}Added for changelog generation (#150)\u{1f}Ada\u{1f}2027-01-01T10:00:00+00:00",
            "bbbb\u{1f}Merge pull request #149 from every-lemon/main\u{1f}Ada\u{1f}2027-01-01T09:00:00+00:00",
            "cccc\u{1f}Fixed for empty history\u{1f}Ada\u{1f}2027-01-01T08:00:00+00:00",
        ]
        .join("\n");
        let commits = parse_log(&log, false);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].kind, ChangeKind::Added);
        assert_eq!(commits[0].pr, Some(150));
        assert_eq!(commits[1].kind, ChangeKind::Fixed);
        let with_merges = parse_log(&log, true);
        assert_eq!(with_merges.len(), 3);
        assert_eq!(with_merges[1].pr, Some(149));
    }

    #[test]
    fn renders_grouped_markdown_with_links_and_dedupes() {
        let commits = vec![
            ChangelogCommit {
                hash: "a".into(),
                subject: "Added for changelog generation (#150)".into(),
                summary: "Changelog generation".into(),
                kind: ChangeKind::Added,
                pr: Some(150),
                author: "Ada".into(),
                date: "2027-01-01T10:00:00+00:00".into(),
            },
            ChangelogCommit {
                hash: "b".into(),
                subject: "Added for changelog generation (#151)".into(),
                summary: "Changelog generation".into(),
                kind: ChangeKind::Added,
                pr: Some(151),
                author: "Ada".into(),
                date: "2027-01-01T11:00:00+00:00".into(),
            },
            ChangelogCommit {
                hash: "c".into(),
                subject: "Fixed for empty history".into(),
                summary: "Empty history".into(),
                kind: ChangeKind::Fixed,
                pr: None,
                author: "Ada".into(),
                date: "2027-01-01T12:00:00+00:00".into(),
            },
        ];
        let rendered = render_section(
            "0.1.0",
            "2027-01-01",
            &commits,
            Some("https://github.com/TippleTree/tippleagent"),
        );
        let expected = "## 0.1.0 (2027-01-01)\n\n### Added\n\n- Changelog generation ([#150](https://github.com/TippleTree/tippleagent/pull/150))\n\n### Fixed\n\n- Empty history\n";
        assert_eq!(rendered, expected);
        let unreleased = render_section("Unreleased", "2027-01-01", &[], None);
        assert_eq!(unreleased, "## Unreleased\n\n_No changes._\n");
    }

    #[test]
    fn inserts_section_after_title_and_replaces_unreleased() {
        let existing = "# Changelog\n\n## 0.0.1\n\nFirst release.\n";
        let section = "## Unreleased\n\n### Added\n\n- Changelog generation\n";
        let updated = insert_section(existing, section, "Unreleased");
        let expected = "# Changelog\n\n## Unreleased\n\n### Added\n\n- Changelog generation\n\n## 0.0.1\n\nFirst release.\n";
        assert_eq!(updated, expected);
        let replaced = insert_section(
            &updated,
            "## Unreleased\n\n### Fixed\n\n- Empty history\n",
            "Unreleased",
        );
        let expected = "# Changelog\n\n## Unreleased\n\n### Fixed\n\n- Empty history\n\n## 0.0.1\n\nFirst release.\n";
        assert_eq!(replaced, expected);
        let versioned = insert_section(
            &updated,
            "## 0.1.0 (2027-01-01)\n\n### Added\n\n- Changelog generation\n",
            "0.1.0",
        );
        assert!(versioned.starts_with("# Changelog\n\n## 0.1.0 (2027-01-01)"));
        assert!(versioned.contains("## Unreleased"));
        let fresh = insert_section("", section, "Unreleased");
        assert_eq!(
            fresh,
            "# Changelog\n\n## Unreleased\n\n### Added\n\n- Changelog generation\n"
        );
    }

    #[test]
    fn replaces_existing_version_section() {
        let existing = "# Changelog\n\n## 0.0.1\n\nFirst release.\n\n## 0.0.0\n\nOlder.\n";
        let updated = insert_section(
            existing,
            "## 0.0.1 (2027-01-01)\n\n### Added\n\n- First release\n",
            "0.0.1",
        );
        let expected = "# Changelog\n\n## 0.0.1 (2027-01-01)\n\n### Added\n\n- First release\n\n## 0.0.0\n\nOlder.\n";
        assert_eq!(updated, expected);
        let untouched = insert_section(
            existing,
            "## 0.0.10 (2027-01-01)\n\n### Added\n\n- Later\n",
            "0.0.10",
        );
        assert!(untouched.starts_with("# Changelog\n\n## 0.0.10 (2027-01-01)"));
        assert!(untouched.contains("## 0.0.1\n\nFirst release.\n"));
    }

    #[test]
    fn keeps_version_order_when_rewriting_an_older_section() {
        let existing = "# Changelog\n\n## 0.2.0 (2027-02-01)\n\n### Added\n\n- Second\n\n## 0.1.0 (2027-01-01)\n\n### Fixed\n\n- First\n";
        let updated = insert_section(
            existing,
            "## 0.1.0 (2027-01-05)\n\n### Fixed\n\n- Backport\n",
            "0.1.0",
        );
        let expected = "# Changelog\n\n## 0.2.0 (2027-02-01)\n\n### Added\n\n- Second\n\n## 0.1.0 (2027-01-05)\n\n### Fixed\n\n- Backport\n";
        assert_eq!(updated, expected);

        let middle = insert_section(
            existing,
            "## 0.1.5 (2027-01-03)\n\n### Added\n\n- Between\n",
            "0.1.5",
        );
        let expected = "# Changelog\n\n## 0.2.0 (2027-02-01)\n\n### Added\n\n- Second\n\n## 0.1.5 (2027-01-03)\n\n### Added\n\n- Between\n\n## 0.1.0 (2027-01-01)\n\n### Fixed\n\n- First\n";
        assert_eq!(middle, expected);

        let newest = insert_section(
            existing,
            "## 0.3.0 (2027-03-01)\n\n### Added\n\n- Newest\n",
            "0.3.0",
        );
        assert!(newest.starts_with("# Changelog\n\n## 0.3.0 (2027-03-01)"));
        assert!(newest.contains("## 0.2.0 (2027-02-01)"));
    }

    #[test]
    fn orders_prerelease_sections_below_their_release() {
        let existing = "# Changelog\n\n## 0.0.1 (2027-02-01)\n\n### Added\n\n- Final\n\n## 0.0.1-beta.1 (2027-01-01)\n\n### Added\n\n- First beta\n";
        let updated = insert_section(
            existing,
            "## 0.0.1-beta.2 (2027-01-15)\n\n### Fixed\n\n- Beta fix\n",
            "0.0.1-beta.2",
        );
        let expected = "# Changelog\n\n## 0.0.1 (2027-02-01)\n\n### Added\n\n- Final\n\n## 0.0.1-beta.2 (2027-01-15)\n\n### Fixed\n\n- Beta fix\n\n## 0.0.1-beta.1 (2027-01-01)\n\n### Added\n\n- First beta\n";
        assert_eq!(updated, expected);

        let release = insert_section(
            existing,
            "## 0.0.1 (2027-02-05)\n\n### Added\n\n- Final again\n",
            "0.0.1",
        );
        assert!(release.starts_with("# Changelog\n\n## 0.0.1 (2027-02-05)"));
    }

    #[test]
    fn generates_changelog_from_a_tagged_repo() {
        let dir = temp_dir("changelog-repo");
        init_repo(&dir);
        commit(&dir, "a.txt", "Added for initial feature");
        git(&dir, &["tag", "v0.1.0"]);
        commit(&dir, "b.txt", "Added for changelog generation (#150)");
        commit(&dir, "c.txt", "Fixed for flaky parser");
        commit(&dir, "d.txt", "Removed legacy flag");
        let options = ChangelogOptions {
            repo_url: Some("https://github.com/TippleTree/tippleagent".into()),
            ..ChangelogOptions::default()
        };
        let section = build_changelog(&dir, &options).unwrap();
        assert_eq!(section.range, "v0.1.0..HEAD");
        assert_eq!(section.version, "Unreleased");
        assert_eq!(section.commits.len(), 3);
        assert!(section.markdown.contains("### Added"));
        assert!(section.markdown.contains(
            "- Changelog generation ([#150](https://github.com/TippleTree/tippleagent/pull/150))"
        ));
        assert!(section.markdown.contains("- Flaky parser"));
        assert!(section.markdown.contains("- Legacy flag"));
        assert!(!section.markdown.contains("Initial feature"));

        let scoped = ChangelogOptions {
            from: Some("v0.1.0".into()),
            to: Some("HEAD".into()),
            version: Some("0.2.0".into()),
            date: Some("2027-01-01".into()),
            ..ChangelogOptions::default()
        };
        let released = build_changelog(&dir, &scoped).unwrap();
        assert!(released.markdown.starts_with("## 0.2.0 (2027-01-01)"));
        assert_eq!(released.date, "2027-01-01");
    }

    #[test]
    fn writes_section_into_existing_changelog_file() {
        let dir = temp_dir("changelog-write");
        init_repo(&dir);
        commit(&dir, "a.txt", "Added for initial feature");
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "# Changelog\n\n## 0.0.1\n\nFirst.\n",
        )
        .unwrap();
        let options = ChangelogOptions {
            version: Some("0.0.2".into()),
            date: Some("2027-01-01".into()),
            ..ChangelogOptions::default()
        };
        let (_, path) = write_changelog(&dir, &options).unwrap();
        let written = std::fs::read_to_string(path).unwrap();
        assert!(written.starts_with(
            "# Changelog\n\n## 0.0.2 (2027-01-01)\n\n### Added\n\n- Initial feature\n"
        ));
        assert!(written.ends_with("## 0.0.1\n\nFirst.\n"));
    }

    #[test]
    fn today_is_formatted_as_iso_date() {
        let today = today_utc();
        assert_eq!(today.len(), 10);
        assert_eq!(&today[4..5], "-");
        assert_eq!(&today[7..8], "-");
    }
}
