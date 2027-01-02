use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tipple_config::ReleaseConfig;

use crate::changelog::{self, ChangelogCommit, ChangelogOptions};
use crate::git_ops;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VersionBump {
    Patch,
    Minor,
    Major,
}

impl VersionBump {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_lowercase().as_str() {
            "patch" | "fix" | "bugfix" => Some(VersionBump::Patch),
            "minor" | "feature" | "feat" => Some(VersionBump::Minor),
            "major" | "breaking" => Some(VersionBump::Major),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            VersionBump::Patch => "patch",
            VersionBump::Minor => "minor",
            VersionBump::Major => "major",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseOptions {
    pub bump: Option<VersionBump>,
    pub version: Option<String>,
    pub date: Option<String>,
    pub from: Option<String>,
    pub tag_prefix: String,
    pub version_file: String,
    pub changelog_file: String,
    pub repo_url: Option<String>,
    pub write_changelog: bool,
    pub commit: bool,
    pub tag: bool,
    pub commit_message: String,
    pub notes_file: Option<String>,
    pub allow_dirty: bool,
}

impl Default for ReleaseOptions {
    fn default() -> Self {
        Self {
            bump: None,
            version: None,
            date: None,
            from: None,
            tag_prefix: "v".to_string(),
            version_file: "Cargo.toml".to_string(),
            changelog_file: "CHANGELOG.md".to_string(),
            repo_url: None,
            write_changelog: true,
            commit: true,
            tag: true,
            commit_message: "Release {tag}".to_string(),
            notes_file: None,
            allow_dirty: false,
        }
    }
}

impl ReleaseOptions {
    pub fn from_config(config: &ReleaseConfig) -> Self {
        Self {
            tag_prefix: config.tag_prefix.clone(),
            version_file: config.version_file.clone(),
            changelog_file: config.changelog_file.clone(),
            commit: config.commit,
            tag: config.tag,
            commit_message: config.commit_message.clone(),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleasePlan {
    pub current_version: String,
    pub next_version: String,
    pub tag: String,
    pub date: String,
    pub range: String,
    pub commits: Vec<ChangelogCommit>,
    pub changelog: String,
    pub notes: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseOutcome {
    pub plan: ReleasePlan,
    pub applied: bool,
    pub files_written: Vec<String>,
    pub tag_created: bool,
    pub commit: Option<String>,
    pub notes_path: Option<String>,
}

pub fn parse_version(value: &str) -> Option<(u64, u64, u64)> {
    let trimmed = value.trim().trim_start_matches('v');
    let core = trimmed.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

pub fn bump_version(current: &str, bump: VersionBump) -> Result<String, String> {
    let (major, minor, patch) = parse_version(current)
        .ok_or_else(|| format!("cannot parse current version `{current}`"))?;
    Ok(match bump {
        VersionBump::Major => format!("{}.0.0", major + 1),
        VersionBump::Minor => format!("{major}.{}.0", minor + 1),
        VersionBump::Patch => format!("{major}.{minor}.{}", patch + 1),
    })
}

pub fn normalize_version(value: &str) -> Result<String, String> {
    let trimmed = value.trim().trim_start_matches('v');
    let (major, minor, patch) = parse_version(trimmed)
        .ok_or_else(|| format!("`{trimmed}` is not a major.minor.patch version"))?;
    let suffix = match trimmed.find(['-', '+']) {
        Some(index) => &trimmed[index..],
        None => "",
    };
    if suffix.chars().any(|ch| ch.is_whitespace()) {
        return Err(format!("`{trimmed}` is not a major.minor.patch version"));
    }
    Ok(format!("{major}.{minor}.{patch}{suffix}"))
}

fn split_prerelease(value: &str) -> (&str, Option<&str>) {
    let trimmed = value.trim().trim_start_matches('v');
    let core = match trimmed.find('+') {
        Some(index) => &trimmed[..index],
        None => trimmed,
    };
    match core.find('-') {
        Some(index) => (&core[..index], Some(&core[index + 1..])),
        None => (core, None),
    }
}

fn compare_prerelease(left: &str, right: &str) -> Ordering {
    let mut left_parts = left.split('.');
    let mut right_parts = right.split('.');
    loop {
        match (left_parts.next(), right_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(a), Some(b)) => {
                let ordering = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => a.cmp(b),
                };
                if ordering != Ordering::Equal {
                    return ordering;
                }
            }
        }
    }
}

pub fn compare_versions(left: &str, right: &str) -> Option<Ordering> {
    let (left_core, left_pre) = split_prerelease(left);
    let (right_core, right_pre) = split_prerelease(right);
    let left_parts = parse_version(left_core)?;
    let right_parts = parse_version(right_core)?;
    match left_parts.cmp(&right_parts) {
        Ordering::Equal => {}
        other => return Some(other),
    }
    Some(match (left_pre, right_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => compare_prerelease(a, b),
    })
}

pub fn read_version(dir: &Path, version_file: &str) -> Result<String, String> {
    let path = resolve_path(dir, version_file);
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("failed to read {}: {err}", path.display()))?;
    parse_manifest_version(&text).ok_or_else(|| format!("no version found in {}", path.display()))
}

pub fn parse_manifest_version(text: &str) -> Option<String> {
    let mut section = String::new();
    let mut workspace_version = None;
    let mut package_version = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed
                .trim_matches(|ch| ch == '[' || ch == ']')
                .trim()
                .to_string();
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() != "version" {
            continue;
        }
        let value = value.trim();
        let Some(version) = value
            .strip_prefix('"')
            .and_then(|rest| rest.split('"').next())
        else {
            continue;
        };
        match section.as_str() {
            "workspace.package" => workspace_version = Some(version.to_string()),
            "package" => package_version = Some(version.to_string()),
            _ => {}
        }
    }
    workspace_version.or(package_version)
}

pub fn set_manifest_version(text: &str, next: &str) -> Option<String> {
    replace_version_in_section(text, "workspace.package", next)
        .or_else(|| replace_version_in_section(text, "package", next))
}

fn replace_version_in_section(text: &str, target: &str, next: &str) -> Option<String> {
    let mut section = String::new();
    let mut replaced = None;
    let mut out = String::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed
                .trim_matches(|ch| ch == '[' || ch == ']')
                .trim()
                .to_string();
        } else if replaced.is_none() && section == target {
            if let Some((key, value)) = trimmed.split_once('=') {
                if key.trim() == "version" && value.trim().starts_with('"') {
                    let indent: String = line.chars().take_while(|ch| ch.is_whitespace()).collect();
                    out.push_str(&format!("{indent}version = \"{next}\""));
                    out.push('\n');
                    replaced = Some(());
                    continue;
                }
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    replaced.map(|_| out)
}

fn workspace_members(manifest: &str) -> Vec<String> {
    let mut members = Vec::new();
    let mut in_workspace = false;
    let mut collecting = false;
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_workspace = trimmed == "[workspace]";
            collecting = false;
            continue;
        }
        if !in_workspace {
            continue;
        }
        if collecting {
            for quoted in trimmed.split('"').skip(1).step_by(2) {
                members.push(quoted.trim().trim_end_matches('/').to_string());
            }
            if trimmed.contains(']') {
                collecting = false;
            }
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            if key.trim() == "members" {
                for quoted in value.split('"').skip(1).step_by(2) {
                    members.push(quoted.trim().trim_end_matches('/').to_string());
                }
                collecting = !value.contains(']');
            }
        }
    }
    members
}

fn package_name(manifest: &str) -> Option<String> {
    let mut section = String::new();
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            section = trimmed
                .trim_matches(|ch| ch == '[' || ch == ']')
                .trim()
                .to_string();
            continue;
        }
        if section != "package" {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        if key.trim() != "name" {
            continue;
        }
        let value = value.trim();
        return value
            .strip_prefix('"')
            .and_then(|rest| rest.split('"').next())
            .map(str::to_string);
    }
    None
}

fn workspace_crate_names(dir: &Path, manifest: &str) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(name) = package_name(manifest) {
        names.push(name);
    }
    for member in workspace_members(manifest) {
        let path = resolve_path(dir, &format!("{member}/Cargo.toml"));
        if let Ok(text) = std::fs::read_to_string(path) {
            if let Some(name) = package_name(&text) {
                names.push(name);
            }
        }
    }
    names
}

pub fn set_lock_versions(text: &str, crates: &[String], next: &str) -> Option<String> {
    let mut out = String::new();
    let mut in_package = false;
    let mut current = String::new();
    let mut replaced = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_package = trimmed == "[[package]]";
            if in_package {
                current.clear();
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if in_package {
            if let Some(name) = trimmed
                .strip_prefix("name = \"")
                .and_then(|rest| rest.strip_suffix('"'))
            {
                current = name.to_string();
            } else if trimmed.starts_with("version = \"")
                && crates.iter().any(|name| *name == current)
            {
                out.push_str(&format!("version = \"{next}\""));
                out.push('\n');
                replaced = true;
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    replaced.then_some(out)
}

pub fn render_release_notes(
    next_version: &str,
    date: &str,
    changelog: &str,
    previous_tag: Option<&str>,
    tag: &str,
    repo_url: Option<&str>,
) -> String {
    let mut body = String::new();
    for line in changelog.lines().skip(1) {
        body.push_str(line);
        body.push('\n');
    }
    let body = body.trim();
    let mut notes = format!("## Tipple {next_version} ({date})\n");
    if body.is_empty() {
        notes.push_str("\n_No changes._\n");
    } else {
        notes.push('\n');
        notes.push_str(body);
        notes.push('\n');
    }
    if let Some(base) = repo_url.map(str::trim).filter(|value| !value.is_empty()) {
        let base = base.trim_end_matches('/').trim_end_matches(".git");
        if let Some(previous) = previous_tag.filter(|tag| !tag.is_empty()) {
            notes.push_str(&format!(
                "\n**Full changelog**: {base}/compare/{previous}...{tag}\n"
            ));
        } else {
            notes.push_str(&format!(
                "\n**Full changelog**: {base}/releases/tag/{tag}\n"
            ));
        }
    }
    notes
}

fn notes_file(options: &ReleaseOptions, version: &str) -> String {
    options
        .notes_file
        .clone()
        .unwrap_or_else(|| format!("docs/releases/{version}.md"))
}

pub fn plan_release(dir: &Path, options: &ReleaseOptions) -> Result<ReleasePlan, String> {
    let current = read_version(dir, &options.version_file)?;
    let next = match options.version.as_deref().map(str::trim) {
        Some(version) if !version.is_empty() => normalize_version(version)?,
        _ => bump_version(&current, options.bump.unwrap_or(VersionBump::Patch))?,
    };
    if let Some(ordering) = compare_versions(&next, &current) {
        if ordering != Ordering::Greater {
            return Err(format!(
                "next version {next} must be greater than the current version {current}"
            ));
        }
    }
    let tag = format!("{}{}", options.tag_prefix, next);
    if tag_exists(dir, &tag)? {
        return Err(format!(
            "tag {tag} already exists; choose a new version or delete the tag first"
        ));
    }
    let date = options
        .date
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(changelog::today_utc);
    let previous_tag = match options.from.clone() {
        Some(from) => Some(from),
        None => latest_tag(dir).unwrap_or(None),
    };
    let changelog_options = ChangelogOptions {
        from: previous_tag.clone(),
        to: Some("HEAD".to_string()),
        version: Some(next.clone()),
        date: Some(date.clone()),
        include_merges: false,
        repo_url: options.repo_url.clone(),
        file: options.changelog_file.clone(),
    };
    let section = changelog::build_changelog(dir, &changelog_options)?;
    if section.commits.is_empty() {
        return Err(format!(
            "no commits in range {}; nothing to release",
            section.range
        ));
    }
    let notes = render_release_notes(
        &next,
        &date,
        &section.markdown,
        previous_tag.as_deref(),
        &tag,
        options.repo_url.as_deref(),
    );
    let mut files = vec![options.version_file.clone()];
    if resolve_path(dir, "Cargo.lock").exists() {
        files.push("Cargo.lock".to_string());
    }
    if options.write_changelog {
        files.push(options.changelog_file.clone());
    }
    files.push(notes_file(options, &next));
    Ok(ReleasePlan {
        current_version: current,
        next_version: next,
        tag,
        date,
        range: section.range,
        commits: section.commits,
        changelog: section.markdown,
        notes,
        files,
    })
}

fn tag_exists(dir: &Path, tag: &str) -> Result<bool, String> {
    let reference = format!("refs/tags/{tag}");
    Ok(git_ops::run_git(dir, &["rev-parse", "--verify", "--quiet", &reference]).is_ok())
}

fn latest_tag(dir: &Path) -> Result<Option<String>, String> {
    match git_ops::run_git(dir, &["describe", "--tags", "--abbrev=0", "HEAD"]) {
        Ok(output) => {
            let tag = output.trim().to_string();
            Ok(if tag.is_empty() { None } else { Some(tag) })
        }
        Err(_) => Ok(None),
    }
}

pub fn apply_release(dir: &Path, options: &ReleaseOptions) -> Result<ReleaseOutcome, String> {
    if options.tag && !options.commit {
        return Err(
            "cannot tag a release without committing it; pass --no-tag or drop --no-commit"
                .to_string(),
        );
    }
    if !options.allow_dirty {
        let status = git_ops::run_git(dir, &["status", "--porcelain"])?;
        if !status.trim().is_empty() {
            return Err(
                "working tree has uncommitted changes; commit or stash them first".to_string(),
            );
        }
    }
    let plan = plan_release(dir, options)?;
    let mut files_written = Vec::new();
    let version_path = resolve_path(dir, &options.version_file);
    let manifest = std::fs::read_to_string(&version_path)
        .map_err(|err| format!("failed to read {}: {err}", version_path.display()))?;
    let updated = set_manifest_version(&manifest, &plan.next_version).ok_or_else(|| {
        format!(
            "no [workspace.package] or [package] version line in {}",
            version_path.display()
        )
    })?;
    std::fs::write(&version_path, updated)
        .map_err(|err| format!("failed to write {}: {err}", version_path.display()))?;
    files_written.push(options.version_file.clone());
    let lock_path = resolve_path(dir, "Cargo.lock");
    if let Ok(lock) = std::fs::read_to_string(&lock_path) {
        let crates = workspace_crate_names(dir, &manifest);
        if let Some(updated) = set_lock_versions(&lock, &crates, &plan.next_version) {
            std::fs::write(&lock_path, updated)
                .map_err(|err| format!("failed to write {}: {err}", lock_path.display()))?;
            files_written.push("Cargo.lock".to_string());
        }
    }
    if options.write_changelog {
        let changelog_path = resolve_path(dir, &options.changelog_file);
        let existing = std::fs::read_to_string(&changelog_path).unwrap_or_default();
        let existing = changelog::strip_unreleased(&existing);
        let merged = changelog::insert_section(&existing, &plan.changelog, &plan.next_version);
        if let Some(parent) = changelog_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
        }
        std::fs::write(&changelog_path, merged)
            .map_err(|err| format!("failed to write {}: {err}", changelog_path.display()))?;
        files_written.push(options.changelog_file.clone());
    }
    let mut notes_path = None;
    let notes_file = notes_file(options, &plan.next_version);
    let path = resolve_path(dir, &notes_file);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    std::fs::write(&path, &plan.notes)
        .map_err(|err| format!("failed to write {}: {err}", path.display()))?;
    files_written.push(notes_file);
    notes_path = Some(path.to_string_lossy().into_owned());
    let mut commit = None;
    if options.commit {
        let mut add_args = vec!["add"];
        for file in &files_written {
            if !is_inside_repo(dir, &resolve_path(dir, file)) {
                continue;
            }
            add_args.push(file.as_str());
        }
        if add_args.len() > 1 {
            git_ops::run_git(dir, &add_args)?;
        }
        let message = options.commit_message.replace("{tag}", &plan.tag);
        git_ops::run_git(dir, &["commit", "-m", &message])?;
        let sha = git_ops::run_git(dir, &["rev-parse", "HEAD"])?;
        commit = Some(sha.trim().to_string());
    }
    let mut tag_created = false;
    if options.tag {
        git_ops::run_git(dir, &["tag", &plan.tag])?;
        tag_created = true;
    }
    Ok(ReleaseOutcome {
        plan,
        applied: true,
        files_written,
        tag_created,
        commit,
        notes_path,
    })
}

fn is_inside_repo(dir: &Path, path: &Path) -> bool {
    match (dir.canonicalize(), path.canonicalize()) {
        (Ok(dir), Ok(path)) => path.starts_with(dir),
        _ => !path.is_absolute(),
    }
}

fn resolve_path(dir: &Path, value: &str) -> PathBuf {
    let candidate = PathBuf::from(value);
    if candidate.is_absolute() {
        candidate
    } else {
        dir.join(candidate)
    }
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

    const MANIFEST: &str = "[workspace]\nresolver = \"2\"\nmembers = [\"part/cli\"]\n\n[workspace.package]\nversion = \"0.0.1\"\nedition = \"2021\"\n";

    #[test]
    fn bumps_and_normalizes_versions() {
        assert_eq!(bump_version("0.0.1", VersionBump::Patch).unwrap(), "0.0.2");
        assert_eq!(bump_version("0.0.1", VersionBump::Minor).unwrap(), "0.1.0");
        assert_eq!(bump_version("1.2.3", VersionBump::Major).unwrap(), "2.0.0");
        assert_eq!(
            bump_version("v1.2.3-rc.1", VersionBump::Patch).unwrap(),
            "1.2.4"
        );
        assert!(bump_version("nope", VersionBump::Patch).is_err());
        assert_eq!(normalize_version(" v0.2.0 ").unwrap(), "0.2.0");
        assert_eq!(normalize_version("v0.0.1-beta.1").unwrap(), "0.0.1-beta.1");
        assert!(normalize_version("0.2").is_err());
        assert_eq!(
            compare_versions("0.0.1-beta.2", "0.0.1-beta.1"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_versions("0.0.1", "0.0.1-beta.1"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_versions("0.0.1-beta.1", "0.0.1"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_versions("0.0.1-beta.1", "0.0.1-beta.1"),
            Some(Ordering::Equal)
        );
        assert_eq!(VersionBump::parse("minor"), Some(VersionBump::Minor));
        assert_eq!(VersionBump::parse("patch"), Some(VersionBump::Patch));
        assert_eq!(VersionBump::parse("huge"), None);
    }

    #[test]
    fn reads_and_rewrites_manifest_versions() {
        assert_eq!(parse_manifest_version(MANIFEST).as_deref(), Some("0.0.1"));
        assert_eq!(
            parse_manifest_version("[package]\nname = \"x\"\nversion = \"1.2.3\"\n").as_deref(),
            Some("1.2.3")
        );
        assert_eq!(
            parse_manifest_version("[package]\nversion.workspace = true\n"),
            None
        );
        let updated = set_manifest_version(MANIFEST, "0.1.0").unwrap();
        assert!(updated.contains("[workspace.package]\nversion = \"0.1.0\"\n"));
        assert!(!updated.contains("0.0.1"));
        let package =
            set_manifest_version("[package]\nname = \"x\"\nversion = \"1.2.3\"\n", "1.3.0")
                .unwrap();
        assert!(package.contains("version = \"1.3.0\""));
        assert!(set_manifest_version("[workspace]\nmembers = []\n", "1.0.0").is_none());
    }

    #[test]
    fn renders_notes_with_compare_link() {
        let changelog = "## 0.1.0 (2027-01-01)\n\n### Added\n\n- Changelog generation (#150)\n";
        let notes = render_release_notes(
            "0.1.0",
            "2027-01-01",
            changelog,
            Some("v0.0.1"),
            "v0.1.0",
            Some("https://github.com/tipplelabs/tippleagent"),
        );
        assert!(notes.starts_with(
            "## Tipple 0.1.0 (2027-01-01)\n\n### Added\n\n- Changelog generation (#150)\n"
        ));
        assert!(notes.contains(
            "**Full changelog**: https://github.com/tipplelabs/tippleagent/compare/v0.0.1...v0.1.0"
        ));
        let plain = render_release_notes(
            "0.1.0",
            "2027-01-01",
            "## 0.1.0 (2027-01-01)\n",
            None,
            "v0.1.0",
            None,
        );
        assert!(plain.contains("_No changes._"));
    }

    #[test]
    fn plans_a_release_from_history() {
        let dir = temp_dir("release-plan");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), MANIFEST).unwrap();
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "# Changelog\n\n## 0.0.1\n\nFirst release.\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for initial release"]);
        git(&dir, &["tag", "v0.0.1"]);
        commit(&dir, "a.txt", "Added for changelog generation (#150)");
        commit(&dir, "b.txt", "Fixed for flaky parser");

        let options = ReleaseOptions {
            bump: Some(VersionBump::Minor),
            date: Some("2027-01-01".into()),
            from: Some("v0.0.1".into()),
            repo_url: Some("https://github.com/tipplelabs/tippleagent".into()),
            ..ReleaseOptions::default()
        };
        let plan = plan_release(&dir, &options).unwrap();
        assert_eq!(plan.current_version, "0.0.1");
        assert_eq!(plan.next_version, "0.1.0");
        assert_eq!(plan.tag, "v0.1.0");
        assert_eq!(plan.date, "2027-01-01");
        assert_eq!(plan.commits.len(), 2);
        assert!(plan.changelog.starts_with("## 0.1.0 (2027-01-01)"));
        assert!(plan.notes.contains("## Tipple 0.1.0 (2027-01-01)"));
        assert!(plan.notes.contains("compare/v0.0.1...v0.1.0"));
        assert_eq!(
            plan.files,
            vec![
                "Cargo.toml".to_string(),
                "CHANGELOG.md".to_string(),
                "docs/releases/0.1.0.md".to_string()
            ]
        );

        let explicit = ReleaseOptions {
            version: Some("0.3.0".into()),
            ..options
        };
        let plan = plan_release(&dir, &explicit).unwrap();
        assert_eq!(plan.next_version, "0.3.0");
        assert_eq!(plan.tag, "v0.3.0");
    }

    #[test]
    fn applies_release_bumps_manifest_and_tags() {
        let dir = temp_dir("release-apply");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), MANIFEST).unwrap();
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "# Changelog\n\n## 0.0.1\n\nFirst release.\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for initial release"]);
        git(&dir, &["tag", "v0.0.1"]);
        commit(&dir, "a.txt", "Added for changelog generation (#150)");

        let options = ReleaseOptions {
            bump: Some(VersionBump::Patch),
            date: Some("2027-01-01".into()),
            from: Some("v0.0.1".into()),
            notes_file: Some("dist/notes.md".into()),
            ..ReleaseOptions::default()
        };
        let outcome = apply_release(&dir, &options).unwrap();
        assert!(outcome.applied);
        assert!(outcome.tag_created);
        assert!(outcome.commit.is_some());
        assert_eq!(outcome.plan.next_version, "0.0.2");
        let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(manifest.contains("version = \"0.0.2\""));
        let changelog = std::fs::read_to_string(dir.join("CHANGELOG.md")).unwrap();
        assert!(changelog.starts_with("# Changelog\n\n## 0.0.2 (2027-01-01)"));
        assert!(changelog.contains("## 0.0.1"));
        let notes = std::fs::read_to_string(dir.join("dist/notes.md")).unwrap();
        assert!(notes.contains("Tipple 0.0.2"));
        let tags = git_ops::run_git(&dir, &["tag", "--list"]).unwrap();
        assert!(tags.contains("v0.0.2"));
        let log = git_ops::run_git(&dir, &["log", "-1", "--pretty=%s"]).unwrap();
        assert_eq!(log.trim(), "Release v0.0.2");
        let status = git_ops::run_git(&dir, &["status", "--porcelain"]).unwrap();
        assert!(status.trim().is_empty());
    }

    #[test]
    fn applies_release_and_writes_the_notes_doc_into_the_commit() {
        let dir = temp_dir("release-notes-doc");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), MANIFEST).unwrap();
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "# Changelog\n\n## 0.0.1\n\nFirst release.\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for initial release"]);
        git(&dir, &["tag", "v0.0.1"]);
        commit(&dir, "a.txt", "Added for changelog generation (#150)");

        let options = ReleaseOptions {
            bump: Some(VersionBump::Patch),
            date: Some("2027-01-01".into()),
            from: Some("v0.0.1".into()),
            ..ReleaseOptions::default()
        };
        let outcome = apply_release(&dir, &options).unwrap();
        assert_eq!(outcome.plan.next_version, "0.0.2");
        assert_eq!(
            outcome.files_written,
            vec![
                "Cargo.toml".to_string(),
                "CHANGELOG.md".to_string(),
                "docs/releases/0.0.2.md".to_string()
            ]
        );
        let doc = std::fs::read_to_string(dir.join("docs/releases/0.0.2.md")).unwrap();
        assert!(doc.contains("## Tipple 0.0.2 (2027-01-01)"), "{doc}");
        assert!(doc.contains("Changelog generation"), "{doc}");
        let committed =
            git_ops::run_git(&dir, &["show", "--name-only", "--pretty=format:", "HEAD"]).unwrap();
        assert!(committed.contains("docs/releases/0.0.2.md"), "{committed}");
        let status = git_ops::run_git(&dir, &["status", "--porcelain"]).unwrap();
        assert!(status.trim().is_empty(), "{status}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn applies_release_with_a_notes_file_outside_the_repo() {
        let dir = temp_dir("release-notes-outside");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), MANIFEST).unwrap();
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "# Changelog\n\n## 0.0.1\n\nFirst release.\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for initial release"]);
        git(&dir, &["tag", "v0.0.1"]);
        commit(&dir, "a.txt", "Added for changelog generation (#150)");

        let outside =
            std::env::temp_dir().join(format!("tipple-release-notes-{}.md", std::process::id()));
        let options = ReleaseOptions {
            bump: Some(VersionBump::Patch),
            date: Some("2027-01-01".into()),
            from: Some("v0.0.1".into()),
            notes_file: Some(outside.to_string_lossy().into_owned()),
            ..ReleaseOptions::default()
        };
        let outcome = apply_release(&dir, &options).unwrap();
        assert!(outcome.tag_created);
        assert!(outcome.commit.is_some());
        let notes = std::fs::read_to_string(&outside).unwrap();
        assert!(notes.contains("Tipple 0.0.2"));
        let _ = std::fs::remove_file(&outside);
        let status = git_ops::run_git(&dir, &["status", "--porcelain"]).unwrap();
        assert!(status.trim().is_empty(), "{status}");
        let tags = git_ops::run_git(&dir, &["tag", "--list"]).unwrap();
        assert!(tags.contains("v0.0.2"));
    }

    #[test]
    fn rejects_empty_range_existing_tag_and_downgrades() {
        let dir = temp_dir("release-preflight");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), MANIFEST).unwrap();
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "# Changelog\n\n## 0.0.1\n\nFirst release.\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for initial release"]);
        git(&dir, &["tag", "v0.0.1"]);

        let empty = ReleaseOptions {
            bump: Some(VersionBump::Patch),
            from: Some("v0.0.1".into()),
            ..ReleaseOptions::default()
        };
        let error = plan_release(&dir, &empty).unwrap_err();
        assert!(error.contains("no commits"), "{error}");
        let error = apply_release(&dir, &empty).unwrap_err();
        assert!(error.contains("no commits"), "{error}");
        let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(manifest.contains("version = \"0.0.1\""));
        let tags = git_ops::run_git(&dir, &["tag", "--list"]).unwrap();
        assert_eq!(tags.trim(), "v0.0.1");

        commit(&dir, "a.txt", "Added for next feature");
        git(&dir, &["tag", "v0.2.0"]);
        let existing_tag = ReleaseOptions {
            version: Some("0.2.0".into()),
            from: Some("v0.0.1".into()),
            ..ReleaseOptions::default()
        };
        let error = plan_release(&dir, &existing_tag).unwrap_err();
        assert!(error.contains("already exists"), "{error}");

        let downgrade = ReleaseOptions {
            version: Some("0.0.0".into()),
            from: Some("v0.0.1".into()),
            ..ReleaseOptions::default()
        };
        let error = plan_release(&dir, &downgrade).unwrap_err();
        assert!(error.contains("greater than"), "{error}");

        let no_op = ReleaseOptions {
            version: Some("0.0.1".into()),
            from: Some("v0.0.1".into()),
            ..ReleaseOptions::default()
        };
        assert!(plan_release(&dir, &no_op).is_err());
    }

    #[test]
    fn applies_release_updates_the_lockfile_versions() {
        let dir = temp_dir("release-lock");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), MANIFEST).unwrap();
        std::fs::create_dir_all(dir.join("part/cli")).unwrap();
        std::fs::write(
            dir.join("part/cli/Cargo.toml"),
            "[package]\nname = \"tipple-cli\"\nversion.workspace = true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("Cargo.lock"),
            "[[package]]\nname = \"serde\"\nversion = \"0.0.1\"\n\n[[package]]\nname = \"tipple-cli\"\nversion = \"0.0.1\"\ndependencies = []\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "# Changelog\n\n## 0.0.1\n\nFirst release.\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for initial release"]);
        git(&dir, &["tag", "v0.0.1"]);
        commit(&dir, "a.txt", "Fixed for flaky parser");

        let options = ReleaseOptions {
            bump: Some(VersionBump::Patch),
            date: Some("2027-01-01".into()),
            from: Some("v0.0.1".into()),
            ..ReleaseOptions::default()
        };
        let plan = plan_release(&dir, &options).unwrap();
        assert!(plan.files.contains(&"Cargo.lock".to_string()));
        let outcome = apply_release(&dir, &options).unwrap();
        assert!(outcome.files_written.contains(&"Cargo.lock".to_string()));
        let lock = std::fs::read_to_string(dir.join("Cargo.lock")).unwrap();
        assert!(
            lock.contains("name = \"tipple-cli\"\nversion = \"0.0.2\""),
            "{lock}"
        );
        assert!(
            lock.contains("name = \"serde\"\nversion = \"0.0.1\""),
            "{lock}"
        );
        let status = git_ops::run_git(&dir, &["status", "--porcelain"]).unwrap();
        assert!(status.trim().is_empty());
    }

    #[test]
    fn applies_release_clears_the_stale_unreleased_section() {
        let dir = temp_dir("release-unreleased");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), MANIFEST).unwrap();
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "# Changelog\n\n## Unreleased\n\n### Fixed\n\n- Flaky parser\n\n## 0.0.1\n\nFirst release.\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for initial release"]);
        git(&dir, &["tag", "v0.0.1"]);
        commit(&dir, "a.txt", "Fixed for flaky parser");

        let options = ReleaseOptions {
            bump: Some(VersionBump::Patch),
            date: Some("2027-01-01".into()),
            from: Some("v0.0.1".into()),
            ..ReleaseOptions::default()
        };
        apply_release(&dir, &options).unwrap();
        let changelog = std::fs::read_to_string(dir.join("CHANGELOG.md")).unwrap();
        assert!(!changelog.contains("Unreleased"), "{changelog}");
        assert_eq!(
            changelog,
            "# Changelog\n\n## 0.0.2 (2027-01-01)\n\n### Fixed\n\n- Flaky parser\n\n## 0.0.1\n\nFirst release.\n"
        );
    }

    #[test]
    fn refuses_to_tag_a_release_it_did_not_commit() {
        let dir = temp_dir("release-no-commit-tag");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), MANIFEST).unwrap();
        std::fs::write(
            dir.join("CHANGELOG.md"),
            "# Changelog\n\n## 0.0.1\n\nFirst release.\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for initial release"]);
        git(&dir, &["tag", "v0.0.1"]);
        commit(&dir, "a.txt", "Fixed for flaky parser");

        let options = ReleaseOptions {
            bump: Some(VersionBump::Patch),
            date: Some("2027-01-01".into()),
            from: Some("v0.0.1".into()),
            commit: false,
            tag: true,
            ..ReleaseOptions::default()
        };
        let error = apply_release(&dir, &options).unwrap_err();
        assert!(error.contains("cannot tag a release without committing it"));
        let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        assert!(manifest.contains("version = \"0.0.1\""));
        let tags = git_ops::run_git(&dir, &["tag", "--list"]).unwrap();
        assert!(!tags.contains("v0.0.2"), "{tags}");

        let untagged = ReleaseOptions {
            tag: false,
            ..options
        };
        let outcome = apply_release(&dir, &untagged).unwrap();
        assert!(!outcome.tag_created);
        assert!(outcome.commit.is_none());
    }

    #[test]
    fn refuses_to_apply_on_a_dirty_tree() {
        let dir = temp_dir("release-dirty");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), MANIFEST).unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for initial release"]);
        std::fs::write(dir.join("dirty.txt"), "x").unwrap();
        let error = apply_release(&dir, &ReleaseOptions::default()).unwrap_err();
        assert!(error.contains("uncommitted changes"));
    }
}
