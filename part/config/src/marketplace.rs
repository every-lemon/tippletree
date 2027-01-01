use std::collections::BTreeSet;
use std::fs;

use serde::{Deserialize, Serialize};

use crate::plugins::validate_extension_name;

pub const MARKETPLACE_INDEX_VERSION: u32 = 1;
pub const MARKETPLACE_KINDS: &[&str] = &["plugin", "skill", "theme"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketplaceConfig {
    pub index: Option<String>,
}

impl Default for MarketplaceConfig {
    fn default() -> Self {
        Self { index: None }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarketplaceEntry {
    pub name: String,
    pub version: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    pub source: String,
    #[serde(default)]
    pub sha256: String,
    #[serde(default)]
    pub tags: Vec<String>,
}

fn default_kind() -> String {
    "plugin".to_string()
}

impl MarketplaceEntry {
    pub fn matches(&self, needle: &str) -> bool {
        self.name.to_ascii_lowercase().contains(needle)
            || self.version.to_ascii_lowercase().contains(needle)
            || self.description.to_ascii_lowercase().contains(needle)
            || self.author.to_ascii_lowercase().contains(needle)
            || self
                .tags
                .iter()
                .any(|tag| tag.to_ascii_lowercase().contains(needle))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketplaceIndex {
    pub version: u32,
    pub updated: String,
    pub plugins: Vec<MarketplaceEntry>,
}

impl Default for MarketplaceIndex {
    fn default() -> Self {
        Self {
            version: MARKETPLACE_INDEX_VERSION,
            updated: String::new(),
            plugins: Vec::new(),
        }
    }
}

pub fn parse_index(text: &str, label: &str) -> Result<MarketplaceIndex, String> {
    let index: MarketplaceIndex = serde_json::from_str(text)
        .map_err(|err| format!("cannot parse marketplace index {label}: {err}"))?;
    validate_index(&index, label)?;
    Ok(index)
}

pub fn validate_index(index: &MarketplaceIndex, label: &str) -> Result<(), String> {
    if index.version > MARKETPLACE_INDEX_VERSION {
        return Err(format!(
            "marketplace index {label} uses version {} but this build supports {MARKETPLACE_INDEX_VERSION}",
            index.version
        ));
    }
    if index.plugins.is_empty() {
        return Err(format!("marketplace index {label} lists no plugins"));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for entry in &index.plugins {
        validate_entry(entry, label)?;
        if !seen.insert(entry.name.to_ascii_lowercase()) {
            return Err(format!(
                "marketplace index {label} lists `{}` more than once",
                entry.name
            ));
        }
    }
    Ok(())
}

pub fn validate_entry(entry: &MarketplaceEntry, label: &str) -> Result<(), String> {
    validate_extension_name("plugin", &entry.name)
        .map_err(|err| format!("marketplace index {label}: {err}"))?;
    if entry.version.trim().is_empty() {
        return Err(format!(
            "marketplace index {label}: `{}` has no version",
            entry.name
        ));
    }
    let kind = entry.kind.trim().to_ascii_lowercase();
    if !MARKETPLACE_KINDS.contains(&kind.as_str()) {
        return Err(format!(
            "marketplace index {label}: `{}` has unknown kind `{}` (use plugin, skill, or theme)",
            entry.name, entry.kind
        ));
    }
    if entry.source.trim().is_empty() {
        return Err(format!(
            "marketplace index {label}: `{}` has no source",
            entry.name
        ));
    }
    let sha = entry.sha256.trim();
    if !sha.is_empty() && (sha.len() != 64 || !sha.chars().all(|ch| ch.is_ascii_hexdigit())) {
        return Err(format!(
            "marketplace index {label}: `{}` has an invalid sha256 (want 64 hex characters)",
            entry.name
        ));
    }
    Ok(())
}

pub fn search_index<'a>(index: &'a MarketplaceIndex, query: &str) -> Vec<&'a MarketplaceEntry> {
    let needle = query.trim().to_ascii_lowercase();
    let mut entries: Vec<&MarketplaceEntry> = index
        .plugins
        .iter()
        .filter(|entry| needle.is_empty() || entry.matches(&needle))
        .collect();
    entries.sort_by(|left, right| {
        left.name
            .to_ascii_lowercase()
            .cmp(&right.name.to_ascii_lowercase())
    });
    entries
}

pub fn find_entry<'a>(index: &'a MarketplaceIndex, name: &str) -> Option<&'a MarketplaceEntry> {
    let key = name.trim().to_ascii_lowercase();
    index
        .plugins
        .iter()
        .find(|entry| entry.name.eq_ignore_ascii_case(&key))
}

pub fn compare_versions(left: &str, right: &str) -> std::cmp::Ordering {
    let left = left.trim().trim_start_matches(['v', 'V']);
    let right = right.trim().trim_start_matches(['v', 'V']);
    let mut left_parts = left.split('.');
    let mut right_parts = right.split('.');
    loop {
        match (left_parts.next(), right_parts.next()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (Some(a), Some(b)) => {
                if a == b {
                    continue;
                }
                let ordering = match (a.parse::<u64>(), b.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => std::cmp::Ordering::Greater,
                    (Err(_), Ok(_)) => std::cmp::Ordering::Less,
                    (Err(_), Err(_)) => a.cmp(b),
                };
                if ordering != std::cmp::Ordering::Equal {
                    return ordering;
                }
            }
            (Some(a), None) => {
                return if a.parse::<u64>().is_ok() {
                    std::cmp::Ordering::Greater
                } else {
                    std::cmp::Ordering::Less
                };
            }
            (None, Some(b)) => {
                return if b.parse::<u64>().is_ok() {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Greater
                };
            }
        }
    }
}

pub fn is_newer_version(candidate: &str, installed: &str) -> bool {
    compare_versions(candidate, installed) == std::cmp::Ordering::Greater
}

pub fn load_index_file(path: &std::path::Path) -> Result<MarketplaceIndex, String> {
    let text = fs::read_to_string(path)
        .map_err(|err| format!("cannot read marketplace index {}: {err}", path.display()))?;
    parse_index(&text, &path.display().to_string())
}

pub fn is_remote_source(source: &str) -> bool {
    let source = source.trim();
    source.starts_with("https://") || source.starts_with("http://")
}

pub fn local_index_path(source: &str) -> Option<std::path::PathBuf> {
    let source = source.trim();
    if let Some(rest) = source.strip_prefix("file://") {
        return Some(std::path::PathBuf::from(rest));
    }
    if is_remote_source(source) {
        return None;
    }
    Some(std::path::PathBuf::from(source))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_index() -> MarketplaceIndex {
        MarketplaceIndex {
            version: 1,
            updated: "2027-01-01".to_string(),
            plugins: vec![
                MarketplaceEntry {
                    name: "rust-review".to_string(),
                    version: "1.0.0".to_string(),
                    kind: "plugin".to_string(),
                    description: "Review Rust diffs".to_string(),
                    author: "every-lemon".to_string(),
                    source: "https://example.test/rust-review-1.0.0.tar.gz".to_string(),
                    sha256: "a".repeat(64),
                    tags: vec!["rust".to_string(), "review".to_string()],
                },
                MarketplaceEntry {
                    name: "commit-style".to_string(),
                    version: "0.2.0".to_string(),
                    kind: "skill".to_string(),
                    description: "Learn the repo's commit style".to_string(),
                    author: "every-lemon".to_string(),
                    source: "https://example.test/commit-style-0.2.0.tar.gz".to_string(),
                    sha256: String::new(),
                    tags: vec!["git".to_string()],
                },
            ],
        }
    }

    #[test]
    fn parses_and_validates_an_index() {
        let text = serde_json::to_string(&sample_index()).unwrap();
        let index = parse_index(&text, "test-index").unwrap();
        assert_eq!(index.plugins.len(), 2);
        assert_eq!(index.plugins[0].kind, "plugin");
        assert_eq!(index.plugins[1].kind, "skill");
    }

    #[test]
    fn rejects_bad_indexes() {
        let mut index = sample_index();
        index.version = 99;
        assert!(validate_index(&index, "v2")
            .unwrap_err()
            .contains("supports 1"));
        let mut index = sample_index();
        index.plugins[0].sha256 = "xyz".to_string();
        assert!(validate_index(&index, "sha")
            .unwrap_err()
            .contains("invalid sha256"));
        let mut index = sample_index();
        index.plugins[0].version = " ".to_string();
        assert!(validate_index(&index, "ver")
            .unwrap_err()
            .contains("has no version"));
        let mut index = sample_index();
        index.plugins[0].kind = "binary".to_string();
        assert!(validate_index(&index, "kind")
            .unwrap_err()
            .contains("unknown kind"));
        let mut index = sample_index();
        index.plugins[1].name = "rust-review".to_string();
        assert!(validate_index(&index, "dupe")
            .unwrap_err()
            .contains("more than once"));
        let mut index = sample_index();
        index.plugins[0].name = " rust-review ".to_string();
        assert!(validate_index(&index, "spaces")
            .unwrap_err()
            .contains("whitespace"));
        let mut index = sample_index();
        index.plugins.clear();
        assert!(validate_index(&index, "empty")
            .unwrap_err()
            .contains("no plugins"));
        assert!(parse_index("{not json", "broken")
            .unwrap_err()
            .contains("cannot parse marketplace index"));
    }

    #[test]
    fn searches_names_descriptions_tags_and_authors() {
        let index = sample_index();
        assert_eq!(search_index(&index, "").len(), 2);
        let hits = search_index(&index, "rust");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "rust-review");
        assert_eq!(search_index(&index, "commit style")[0].name, "commit-style");
        assert_eq!(search_index(&index, "git")[0].name, "commit-style");
        assert!(search_index(&index, "zzz").is_empty());
        assert_eq!(
            find_entry(&index, "Rust-Review").map(|e| e.name.as_str()),
            Some("rust-review")
        );
        assert!(find_entry(&index, "missing").is_none());
    }

    #[test]
    fn distinguishes_local_and_remote_sources() {
        assert!(is_remote_source("https://example.test/index.json"));
        assert!(!is_remote_source("/tmp/index.json"));
        assert_eq!(
            local_index_path("file:///tmp/index.json"),
            Some(std::path::PathBuf::from("/tmp/index.json"))
        );
        assert_eq!(local_index_path("https://example.test/index.json"), None);
    }

    #[test]
    fn orders_versions() {
        assert!(is_newer_version("1.2.0", "1.0.0"));
        assert!(is_newer_version("1.10.0", "1.9.9"));
        assert!(is_newer_version("2.0", "1.9.9"));
        assert!(is_newer_version("1.0.1", "1.0"));
        assert!(is_newer_version("v1.1.0", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.0"));
        assert!(!is_newer_version("1.0.0", "1.0.1"));
        assert!(compare_versions("1.0.0", "1.0.0-rc1") == std::cmp::Ordering::Greater);
        assert!(is_newer_version("1.0.0", "0.9.9"));
    }

    #[test]
    fn loads_an_index_from_a_file() {
        let path = std::env::temp_dir().join(format!(
            "tipple-marketplace-index-{}.json",
            std::process::id()
        ));
        fs::write(&path, serde_json::to_string(&sample_index()).unwrap()).unwrap();
        let index = load_index_file(&path).unwrap();
        assert_eq!(index.plugins.len(), 2);
        let missing = load_index_file(std::path::Path::new("/nonexistent/index.json")).unwrap_err();
        assert!(missing.contains("cannot read marketplace index"));
        let _ = fs::remove_file(&path);
    }
}
