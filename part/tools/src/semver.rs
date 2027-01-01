use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::git_ops;
use crate::release::{parse_version, VersionBump};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemverOptions {
    pub base: Option<String>,
    pub head: Option<String>,
}

impl Default for SemverOptions {
    fn default() -> Self {
        Self {
            base: None,
            head: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeClass {
    Breaking,
    Additive,
    Internal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiItem {
    pub crate_name: String,
    pub path: String,
    pub kind: String,
    pub name: String,
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiChange {
    pub crate_name: String,
    pub path: String,
    pub name: String,
    pub kind: String,
    pub class: ChangeClass,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemverReport {
    pub base: String,
    pub head: String,
    pub current_version: String,
    pub next_version: String,
    pub bump: VersionBump,
    pub breaking: Vec<ApiChange>,
    pub additive: Vec<ApiChange>,
    pub internal_files: usize,
    pub summary: String,
}

pub fn suggest_bump(current: &str, breaking: usize, additive: usize) -> VersionBump {
    let zero_major = parse_version(current)
        .map(|(major, _, _)| major == 0)
        .unwrap_or(false);
    if breaking > 0 {
        if zero_major {
            VersionBump::Minor
        } else {
            VersionBump::Major
        }
    } else if additive > 0 {
        if zero_major {
            VersionBump::Patch
        } else {
            VersionBump::Minor
        }
    } else {
        VersionBump::Patch
    }
}

pub fn bump_version(current: &str, bump: VersionBump) -> Option<String> {
    let (major, minor, patch) = parse_version(current)?;
    Some(match bump {
        VersionBump::Major => format!("{}.0.0", major + 1),
        VersionBump::Minor => format!("{major}.{}.0", minor + 1),
        VersionBump::Patch => format!("{major}.{minor}.{}", patch + 1),
    })
}

pub fn parse_public_items(source: &str, crate_name: &str, path: &str) -> Vec<ApiItem> {
    let mut items = Vec::new();
    for line in source.lines() {
        if !line.starts_with("pub ") {
            continue;
        }
        let trimmed = line.trim();
        let rest = trimmed.trim_start_matches("pub ");
        let rest = rest.trim_start_matches("(crate) ").trim_start();
        let mut parts = rest.splitn(2, char::is_whitespace);
        let keyword = parts.next().unwrap_or_default();
        if !matches!(
            keyword,
            "fn" | "struct" | "enum" | "trait" | "const" | "static" | "type" | "mod"
        ) {
            continue;
        }
        let after = parts.next().unwrap_or_default().trim();
        let name: String = after
            .chars()
            .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
            .collect();
        if name.is_empty() {
            continue;
        }
        let signature = trimmed
            .trim_end_matches('{')
            .trim_end()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        items.push(ApiItem {
            crate_name: crate_name.to_string(),
            path: path.to_string(),
            kind: keyword.to_string(),
            name,
            signature,
        });
    }
    items
}

fn workspace_members_at(root: &Path, reference: &str) -> Vec<String> {
    let manifest =
        git_ops::run_git(root, &["show", &format!("{reference}:Cargo.toml")]).unwrap_or_default();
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
                let name = quoted.trim().trim_end_matches('/').to_string();
                if !name.is_empty() {
                    members.push(name);
                }
            }
            if trimmed.contains(']') {
                collecting = false;
            }
            continue;
        }
        if let Some((key, value)) = trimmed.split_once('=') {
            if key.trim() == "members" {
                for quoted in value.split('"').skip(1).step_by(2) {
                    let name = quoted.trim().trim_end_matches('/').to_string();
                    if !name.is_empty() {
                        members.push(name);
                    }
                }
                collecting = !value.contains(']');
            }
        }
    }
    members.sort();
    members
}

fn version_at(root: &Path, reference: &str) -> String {
    let manifest =
        git_ops::run_git(root, &["show", &format!("{reference}:Cargo.toml")]).unwrap_or_default();
    let mut section = String::new();
    let mut workspace_version = None;
    let mut package_version = None;
    for line in manifest.lines() {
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
        let Some(version) = value
            .trim()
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
    workspace_version
        .or(package_version)
        .unwrap_or_else(|| "0.0.0".to_string())
}

fn crate_name_at(root: &Path, reference: &str, member: &str) -> String {
    let manifest = git_ops::run_git(root, &["show", &format!("{reference}:{member}/Cargo.toml")])
        .unwrap_or_default();
    manifest
        .lines()
        .find_map(|line| {
            let trimmed = line.trim();
            let rest = trimmed.strip_prefix("name")?;
            let rest = rest.trim_start().strip_prefix('=')?;
            rest.split('"').nth(1).map(str::to_string)
        })
        .unwrap_or_else(|| member.to_string())
}

fn collect_tree(
    root: &Path,
    reference: &str,
) -> Result<(BTreeMap<String, ApiItem>, Vec<String>), String> {
    let mut items = BTreeMap::new();
    let mut files = Vec::new();
    for member in workspace_members_at(root, reference) {
        let crate_name = crate_name_at(root, reference, &member);
        let listing = git_ops::run_git(
            root,
            &["ls-tree", "-r", "--name-only", reference, "--", &member],
        )?;
        for path in listing
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            if !path.ends_with(".rs") || !path.contains("/src/") {
                continue;
            }
            files.push(path.to_string());
            let source = git_ops::run_git(root, &["show", &format!("{reference}:{path}")])?;
            for item in parse_public_items(&source, &crate_name, path) {
                let key = format!("{}::{}::{}", item.crate_name, item.kind, item.name);
                items.insert(key, item);
            }
        }
    }
    files.sort();
    Ok((items, files))
}

fn count_changed_files(root: &Path, base: &str, head: &str) -> Result<usize, String> {
    let listing = git_ops::run_git(root, &["diff", "--name-only", base, head])?;
    Ok(listing
        .lines()
        .filter(|path| path.ends_with(".rs") && path.contains("/src/"))
        .count())
}

pub fn compare_refs(root: &Path, options: &SemverOptions) -> Result<SemverReport, String> {
    let head = options
        .head
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "HEAD".to_string());
    let base = match options
        .base
        .clone()
        .filter(|value| !value.trim().is_empty())
    {
        Some(value) => value,
        None => git_ops::run_git(root, &["describe", "--tags", "--abbrev=0", &head])
            .map(|value| value.trim().to_string())
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| format!("{head}~1")),
    };
    let (base_items, base_files) = collect_tree(root, &base)?;
    let (head_items, head_files) = collect_tree(root, &head)?;
    let mut breaking = Vec::new();
    let mut additive = Vec::new();
    for (key, base_item) in &base_items {
        match head_items.get(key) {
            None => breaking.push(ApiChange {
                crate_name: base_item.crate_name.clone(),
                path: base_item.path.clone(),
                name: base_item.name.clone(),
                kind: base_item.kind.clone(),
                class: ChangeClass::Breaking,
                detail: format!("removed {}", base_item.kind),
            }),
            Some(head_item) if head_item.signature != base_item.signature => {
                breaking.push(ApiChange {
                    crate_name: base_item.crate_name.clone(),
                    path: base_item.path.clone(),
                    name: base_item.name.clone(),
                    kind: base_item.kind.clone(),
                    class: ChangeClass::Breaking,
                    detail: format!(
                        "signature changed: `{}` -> `{}`",
                        base_item.signature, head_item.signature
                    ),
                })
            }
            Some(_) => {}
        }
    }
    for (key, head_item) in &head_items {
        if !base_items.contains_key(key) {
            additive.push(ApiChange {
                crate_name: head_item.crate_name.clone(),
                path: head_item.path.clone(),
                name: head_item.name.clone(),
                kind: head_item.kind.clone(),
                class: ChangeClass::Additive,
                detail: format!("added {}", head_item.kind),
            });
        }
    }
    breaking.sort_by(|a, b| a.name.cmp(&b.name));
    additive.sort_by(|a, b| a.name.cmp(&b.name));
    let changed_files = count_changed_files(root, &base, &head).unwrap_or_else(|_| {
        head_files
            .iter()
            .filter(|path| !base_files.contains(path))
            .count()
            + base_files
                .iter()
                .filter(|path| !head_files.contains(path))
                .count()
    });
    let current_version = version_at(root, &head);
    let bump = suggest_bump(&current_version, breaking.len(), additive.len());
    let next_version =
        bump_version(&current_version, bump).unwrap_or_else(|| current_version.clone());
    let summary = render_summary(
        &base,
        &head,
        &current_version,
        &next_version,
        bump,
        &breaking,
        &additive,
        changed_files,
    );
    Ok(SemverReport {
        base,
        head,
        current_version,
        next_version,
        bump,
        breaking,
        additive,
        internal_files: changed_files,
        summary,
    })
}

#[allow(clippy::too_many_arguments)]
fn render_summary(
    base: &str,
    head: &str,
    current: &str,
    next: &str,
    bump: VersionBump,
    breaking: &[ApiChange],
    additive: &[ApiChange],
    internal_files: usize,
) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "## API changes {base}..{head}\n\nSuggested bump: {current} -> {next} ({}), {} breaking, {} additive, {} changed files\n",
        bump.label(),
        breaking.len(),
        additive.len(),
        internal_files
    ));
    if !breaking.is_empty() {
        out.push_str("\n### Breaking\n\n");
        for change in breaking {
            out.push_str(&format!(
                "- `{}::{}` ({}) — {}\n",
                change.crate_name, change.name, change.kind, change.detail
            ));
        }
    }
    if !additive.is_empty() {
        out.push_str("\n### Added\n\n");
        for change in additive {
            out.push_str(&format!(
                "- `{}::{}` ({})\n",
                change.crate_name, change.name, change.kind
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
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

    const WORKSPACE: &str = "[workspace]\nmembers = [\n    \"part/alpha\",\n]\n\n[workspace.package]\nversion = \"0.2.0\"\n";

    #[test]
    fn classifies_bumps_for_stable_and_zero_major_versions() {
        assert_eq!(suggest_bump("1.2.3", 1, 0), VersionBump::Major);
        assert_eq!(suggest_bump("1.2.3", 0, 2), VersionBump::Minor);
        assert_eq!(suggest_bump("1.2.3", 0, 0), VersionBump::Patch);
        assert_eq!(suggest_bump("0.2.0", 1, 0), VersionBump::Minor);
        assert_eq!(suggest_bump("0.2.0", 0, 1), VersionBump::Patch);
        assert_eq!(
            bump_version("0.2.0", VersionBump::Minor).as_deref(),
            Some("0.3.0")
        );
        assert_eq!(
            bump_version("1.2.3", VersionBump::Major).as_deref(),
            Some("2.0.0")
        );
    }

    #[test]
    fn extracts_public_items_and_skips_private_ones() {
        let source = "pub fn add(a: i32, b: i32) -> i32 {\n    1\n}\n\nfn hidden() {}\n\npub struct Config {\n    pub value: i32,\n}\n\npub enum Kind {\n    A,\n}\n\npub use other::Thing;\n";
        let items = parse_public_items(source, "alpha", "part/alpha/src/lib.rs");
        let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, vec!["add", "Config", "Kind"]);
        assert_eq!(items[0].kind, "fn");
        assert_eq!(items[0].signature, "pub fn add(a: i32, b: i32) -> i32");
    }

    #[test]
    fn compares_two_refs_and_reports_breaking_and_additive_changes() {
        let dir = temp_dir("semver-fixture");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), WORKSPACE).unwrap();
        std::fs::create_dir_all(dir.join("part/alpha/src")).unwrap();
        std::fs::write(
            dir.join("part/alpha/Cargo.toml"),
            "[package]\nname = \"alpha\"\nversion.workspace = true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("part/alpha/src/lib.rs"),
            "pub fn parse(input: &str) -> usize {\n    input.len()\n}\n\npub struct Keep;\n\nfn private_helper() {}\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for alpha API"]);
        git(&dir, &["tag", "v0.2.0"]);

        std::fs::write(
            dir.join("part/alpha/src/lib.rs"),
            "pub fn parse(input: &str, strict: bool) -> usize {\n    input.len()\n}\n\npub struct Keep;\n\npub fn extra() -> bool {\n    true\n}\n\nfn private_helper() {}\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Changed for alpha API"]);

        let report = compare_refs(&dir, &SemverOptions::default()).unwrap();
        assert_eq!(report.base, "v0.2.0");
        assert_eq!(report.head, "HEAD");
        assert_eq!(report.current_version, "0.2.0");
        assert_eq!(report.breaking.len(), 1);
        assert_eq!(report.breaking[0].name, "parse");
        assert!(report.breaking[0].detail.contains("signature changed"));
        assert_eq!(report.additive.len(), 1);
        assert_eq!(report.additive[0].name, "extra");
        assert_eq!(report.bump, VersionBump::Minor);
        assert_eq!(report.next_version, "0.3.0");
        assert!(report.summary.contains("### Breaking"));
        assert!(report.summary.contains("`alpha::parse`"));
        assert!(report.summary.contains("### Added"));
        assert!(report.summary.contains("`alpha::extra`"));
    }

    #[test]
    fn reports_removed_items_as_breaking_and_majors_stable_versions() {
        let dir = temp_dir("semver-removed");
        init_repo(&dir);
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\n    \"part/alpha\",\n]\n\n[workspace.package]\nversion = \"1.4.0\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("part/alpha/src")).unwrap();
        std::fs::write(
            dir.join("part/alpha/Cargo.toml"),
            "[package]\nname = \"alpha\"\nversion.workspace = true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("part/alpha/src/lib.rs"),
            "pub fn parse(input: &str) -> usize {\n    input.len()\n}\n\npub fn gone() -> bool {\n    true\n}\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for alpha API"]);
        git(&dir, &["tag", "v1.4.0"]);
        std::fs::write(
            dir.join("part/alpha/src/lib.rs"),
            "pub fn parse(input: &str) -> usize {\n    input.len()\n}\n\npub fn fresh() {}\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Removed for alpha API"]);

        let report = compare_refs(&dir, &SemverOptions::default()).unwrap();
        assert_eq!(report.current_version, "1.4.0");
        assert_eq!(report.breaking.len(), 1);
        assert_eq!(report.breaking[0].name, "gone");
        assert_eq!(report.breaking[0].kind, "fn");
        assert_eq!(report.breaking[0].class, ChangeClass::Breaking);
        assert!(report.breaking[0].detail.contains("removed fn"));
        assert_eq!(report.additive.len(), 1);
        assert_eq!(report.additive[0].name, "fresh");
        assert_eq!(report.bump, VersionBump::Major);
        assert_eq!(report.next_version, "2.0.0");
        assert!(report.summary.contains("1.4.0 -> 2.0.0 (major)"));
    }

    #[test]
    fn falls_back_to_the_previous_commit_and_counts_changed_files() {
        let dir = temp_dir("semver-no-tag");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), WORKSPACE).unwrap();
        std::fs::create_dir_all(dir.join("part/alpha/src")).unwrap();
        std::fs::write(
            dir.join("part/alpha/Cargo.toml"),
            "[package]\nname = \"alpha\"\nversion.workspace = true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("part/alpha/src/lib.rs"),
            "pub fn parse(input: &str) -> usize {\n    input.len()\n}\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.md"), "first\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for alpha API"]);
        std::fs::write(
            dir.join("part/alpha/src/lib.rs"),
            "pub fn parse(input: &str) -> usize {\n    input.trim().len()\n}\n",
        )
        .unwrap();
        std::fs::write(dir.join("notes.md"), "second\n").unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Changed for alpha internals"]);

        let report = compare_refs(&dir, &SemverOptions::default()).unwrap();
        assert_eq!(report.base, "HEAD~1");
        assert_eq!(report.head, "HEAD");
        assert_eq!(report.internal_files, 1);
        assert!(report
            .summary
            .contains("0 breaking, 0 additive, 1 changed files"));

        let explicit = compare_refs(
            &dir,
            &SemverOptions {
                base: Some("HEAD~1".into()),
                head: Some("HEAD".into()),
            },
        )
        .unwrap();
        assert_eq!(explicit.base, "HEAD~1");
        assert!(explicit.breaking.is_empty());
    }

    #[test]
    fn serializes_change_classes_in_lowercase() {
        assert_eq!(
            serde_json::to_string(&ChangeClass::Breaking).unwrap(),
            "\"breaking\""
        );
        assert_eq!(
            serde_json::to_string(&ChangeClass::Additive).unwrap(),
            "\"additive\""
        );
        assert_eq!(
            serde_json::to_string(&ChangeClass::Internal).unwrap(),
            "\"internal\""
        );
    }

    #[test]
    fn reports_patch_bump_for_internal_only_changes() {
        let dir = temp_dir("semver-internal");
        init_repo(&dir);
        std::fs::write(dir.join("Cargo.toml"), WORKSPACE).unwrap();
        std::fs::create_dir_all(dir.join("part/alpha/src")).unwrap();
        std::fs::write(
            dir.join("part/alpha/Cargo.toml"),
            "[package]\nname = \"alpha\"\nversion.workspace = true\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("part/alpha/src/lib.rs"),
            "pub fn parse(input: &str) -> usize {\n    input.len()\n}\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Added for alpha API"]);
        git(&dir, &["tag", "v0.2.0"]);
        std::fs::write(
            dir.join("part/alpha/src/lib.rs"),
            "pub fn parse(input: &str) -> usize {\n    let trimmed = input.trim();\n    trimmed.len()\n}\n",
        )
        .unwrap();
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "Changed for alpha internals"]);

        let report = compare_refs(&dir, &SemverOptions::default()).unwrap();
        assert!(report.breaking.is_empty());
        assert!(report.additive.is_empty());
        assert_eq!(report.bump, VersionBump::Patch);
        assert_eq!(report.next_version, "0.2.1");
        assert!(report.summary.contains("0 breaking, 0 additive"));
    }
}
