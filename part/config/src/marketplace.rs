use std::collections::BTreeSet;
use std::fs;

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};

use crate::plugins::validate_extension_name;

pub const MARKETPLACE_INDEX_VERSION: u32 = 1;
pub const MARKETPLACE_KINDS: &[&str] = &["plugin", "skill", "theme"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketplaceConfig {
    pub index: Option<String>,
    pub public_key: Option<String>,
}

impl Default for MarketplaceConfig {
    fn default() -> Self {
        Self {
            index: None,
            public_key: None,
        }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
}

impl Default for MarketplaceIndex {
    fn default() -> Self {
        Self {
            version: MARKETPLACE_INDEX_VERSION,
            updated: String::new(),
            plugins: Vec::new(),
            signature: None,
        }
    }
}

pub fn parse_index(text: &str, label: &str) -> Result<MarketplaceIndex, String> {
    let index: MarketplaceIndex = serde_json::from_str(text)
        .map_err(|err| format!("cannot parse marketplace index {label}: {err}"))?;
    validate_index(&index, label)?;
    Ok(index)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LenientIndex {
    pub index: MarketplaceIndex,
    pub valid: MarketplaceIndex,
    pub invalid: Vec<(String, String)>,
}

pub fn parse_index_lenient(text: &str, label: &str) -> Result<LenientIndex, String> {
    let index: MarketplaceIndex = serde_json::from_str(text)
        .map_err(|err| format!("cannot parse marketplace index {label}: {err}"))?;
    if index.version > MARKETPLACE_INDEX_VERSION {
        return Err(format!(
            "marketplace index {label} uses version {} but this build supports {MARKETPLACE_INDEX_VERSION}",
            index.version
        ));
    }
    let mut valid = MarketplaceIndex {
        version: index.version,
        updated: index.updated.clone(),
        plugins: Vec::new(),
        signature: index.signature.clone(),
    };
    let mut invalid: Vec<(String, String)> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for entry in &index.plugins {
        let key = entry.name.to_ascii_lowercase();
        if !seen.insert(key) {
            invalid.push((
                entry.name.clone(),
                format!(
                    "marketplace index {label} lists `{}` more than once",
                    entry.name
                ),
            ));
            continue;
        }
        match validate_entry(entry, label) {
            Ok(()) => valid.plugins.push(entry.clone()),
            Err(err) => invalid.push((entry.name.clone(), err)),
        }
    }
    Ok(LenientIndex {
        index,
        valid,
        invalid,
    })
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

pub fn canonical_entry_bytes(entry: &MarketplaceEntry) -> Result<Vec<u8>, String> {
    let mut unsigned = entry.clone();
    unsigned.signature = None;
    serde_json::to_vec(&unsigned)
        .map_err(|err| format!("cannot serialize marketplace entry `{}`: {err}", entry.name))
}

pub fn canonical_index_bytes(index: &MarketplaceIndex) -> Result<Vec<u8>, String> {
    let mut unsigned = index.clone();
    unsigned.signature = None;
    serde_json::to_vec(&unsigned)
        .map_err(|err| format!("cannot serialize marketplace index: {err}"))
}

fn decode_hex_field(value: &str, expected_len: usize, label: &str) -> Result<Vec<u8>, String> {
    let trimmed = value.trim();
    let trimmed = trimmed.strip_prefix("0x").unwrap_or(trimmed);
    if trimmed.len() != expected_len * 2 {
        return Err(format!(
            "invalid ed25519 {label}: expected {} hex characters, got {}",
            expected_len * 2,
            trimmed.len()
        ));
    }
    hex::decode(trimmed).map_err(|_| format!("invalid ed25519 {label}: expected hex characters"))
}

pub fn validate_public_key(public_key: &str) -> Result<(), String> {
    let bytes = decode_hex_field(public_key, 32, "public key")?;
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    VerifyingKey::from_bytes(&key)
        .map(|_| ())
        .map_err(|err| format!("invalid ed25519 public key: {err}"))
}

pub fn verify_ed25519_signature(
    public_key: &str,
    message: &[u8],
    signature: &str,
    label: &str,
) -> Result<(), String> {
    let key_bytes = decode_hex_field(public_key, 32, "public key")?;
    let mut key = [0u8; 32];
    key.copy_from_slice(&key_bytes);
    let verifying_key = VerifyingKey::from_bytes(&key)
        .map_err(|err| format!("invalid ed25519 public key: {err}"))?;
    let signature_bytes = decode_hex_field(signature, 64, "signature")?;
    let mut raw_signature = [0u8; 64];
    raw_signature.copy_from_slice(&signature_bytes);
    let signature = Signature::from_bytes(&raw_signature);
    verifying_key
        .verify_strict(message, &signature)
        .map_err(|_| format!("invalid ed25519 signature for {label}"))
}

pub fn verify_index_signature(index: &MarketplaceIndex, public_key: &str) -> Result<(), String> {
    if public_key.trim().is_empty() {
        return Err("marketplace public key is empty".to_string());
    }
    validate_public_key(public_key)?;
    let index_signature = index
        .signature
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(signature) = index_signature {
        let payload = canonical_index_bytes(index)?;
        verify_ed25519_signature(public_key, &payload, signature, "marketplace index")?;
    }
    let mut signed_entries = 0usize;
    for entry in &index.plugins {
        let signature = entry
            .signature
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(signature) = signature {
            let payload = canonical_entry_bytes(entry)?;
            verify_ed25519_signature(
                public_key,
                &payload,
                signature,
                &format!("marketplace entry `{}`", entry.name),
            )?;
            signed_entries += 1;
        } else if index_signature.is_none() {
            return Err(format!(
                "marketplace entry `{}` is missing a signature and the index is not signed",
                entry.name
            ));
        }
    }
    if index_signature.is_none() && signed_entries == 0 {
        return Err(
            "marketplace index is missing a signature for the configured public key".to_string(),
        );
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

const INDEX_STATE_FILE: &str = "marketplace-index-state.json";

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerifiedIndexState {
    pub updated: std::collections::BTreeMap<String, String>,
}

impl VerifiedIndexState {
    fn path(config_dir: &std::path::Path) -> std::path::PathBuf {
        config_dir.join(INDEX_STATE_FILE)
    }

    fn load(config_dir: &std::path::Path) -> Self {
        fs::read_to_string(Self::path(config_dir))
            .ok()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save(&self, config_dir: &std::path::Path) -> Result<(), String> {
        fs::create_dir_all(config_dir)
            .map_err(|err| format!("cannot create {}: {err}", config_dir.display()))?;
        let path = Self::path(config_dir);
        let body = serde_json::to_string_pretty(self)
            .map_err(|err| format!("cannot render {}: {err}", path.display()))?;
        fs::write(&path, format!("{body}\n"))
            .map_err(|err| format!("cannot write {}: {err}", path.display()))
    }
}

fn index_date(value: &str) -> Option<&str> {
    let date = value.trim().get(..10)?;
    let bytes = date.as_bytes();
    let shaped = bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes.iter().enumerate().all(|(index, byte)| {
            if index == 4 || index == 7 {
                *byte == b'-'
            } else {
                byte.is_ascii_digit()
            }
        });
    shaped.then_some(date)
}

pub fn record_verified_index(
    config_dir: &std::path::Path,
    source: &str,
    updated: &str,
) -> Result<(), String> {
    let Some(current) = index_date(updated) else {
        return Ok(());
    };
    let mut state = VerifiedIndexState::load(config_dir);
    if let Some(previous_date) = state
        .updated
        .get(source)
        .and_then(|value| index_date(value))
    {
        if current < previous_date {
            return Err(format!(
                "marketplace index {source} is dated {current}, older than the last verified index {previous_date}; refusing a replayed index"
            ));
        }
    }
    if state.updated.get(source).map(String::as_str) != Some(current) {
        state
            .updated
            .insert(source.to_string(), current.to_string());
        state.save(config_dir)?;
    }
    Ok(())
}

fn plain_http_host(source: &str) -> Option<&str> {
    let rest = source.strip_prefix("http://")?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    if let Some(inner) = host_port.strip_prefix('[') {
        return inner.split(']').next();
    }
    Some(host_port.split(':').next().unwrap_or(host_port))
}

pub fn is_plain_http_source(source: &str) -> bool {
    match plain_http_host(source.trim()) {
        Some(host) => !matches!(
            host.to_ascii_lowercase().as_str(),
            "localhost" | "127.0.0.1" | "::1"
        ),
        None => false,
    }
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
                    signature: None,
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
                    signature: None,
                },
            ],
            signature: None,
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
    fn flags_plain_http_sources_except_loopback() {
        assert!(is_plain_http_source("http://example.test/demo.tar.gz"));
        assert!(is_plain_http_source("http://user:pass@example.test:8080/x"));
        assert!(!is_plain_http_source("https://example.test/demo.tar.gz"));
        assert!(!is_plain_http_source("http://localhost:8080/demo.tar.gz"));
        assert!(!is_plain_http_source("http://127.0.0.1:9/demo.tar.gz"));
        assert!(!is_plain_http_source("http://[::1]:8080/demo.tar.gz"));
        assert!(!is_plain_http_source("file:///tmp/demo.tar.gz"));
        assert!(!is_plain_http_source("/tmp/demo.tar.gz"));
    }

    #[test]
    fn lenient_parse_keeps_valid_entries_and_reports_the_rest() {
        let mut index = sample_index();
        index.plugins[0].sha256 = "xyz".to_string();
        let text = serde_json::to_string(&index).unwrap();
        let parsed = parse_index_lenient(&text, "lenient").unwrap();
        assert_eq!(parsed.index.plugins.len(), 2);
        assert_eq!(parsed.valid.plugins.len(), 1);
        assert_eq!(parsed.valid.plugins[0].name, "commit-style");
        assert_eq!(parsed.invalid.len(), 1);
        assert_eq!(parsed.invalid[0].0, "rust-review");
        assert!(parsed.invalid[0].1.contains("invalid sha256"), "{parsed:?}");

        let mut duplicate = sample_index();
        duplicate.plugins[1].name = "Rust-Review".to_string();
        let text = serde_json::to_string(&duplicate).unwrap();
        let parsed = parse_index_lenient(&text, "dupe").unwrap();
        assert_eq!(parsed.valid.plugins.len(), 1);
        assert_eq!(parsed.invalid.len(), 1);
        assert!(parsed.invalid[0].1.contains("more than once"));

        let mut future = sample_index();
        future.version = 99;
        let text = serde_json::to_string(&future).unwrap();
        assert!(parse_index_lenient(&text, "v99")
            .unwrap_err()
            .contains("supports 1"));
        assert!(parse_index_lenient("{not json", "broken")
            .unwrap_err()
            .contains("cannot parse marketplace index"));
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

    fn signing_key() -> ed25519_dalek::SigningKey {
        use ed25519_dalek::SigningKey;
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn public_key_hex(key: &ed25519_dalek::SigningKey) -> String {
        hex::encode(key.verifying_key().to_bytes())
    }

    fn sign_index(index: &mut MarketplaceIndex, key: &ed25519_dalek::SigningKey) {
        use ed25519_dalek::Signer;
        let payload = canonical_index_bytes(index).unwrap();
        index.signature = Some(hex::encode(key.sign(&payload).to_bytes()));
    }

    #[test]
    fn verifies_signed_index_and_rejects_tampering() {
        let key = signing_key();
        let public_key = public_key_hex(&key);
        assert_eq!(public_key.len(), 64);
        validate_public_key(&public_key).unwrap();
        let mut index = sample_index();
        sign_index(&mut index, &key);
        verify_index_signature(&index, &public_key).unwrap();

        let mut tampered = index.clone();
        tampered.plugins[0].description = "changed".to_string();
        let error = verify_index_signature(&tampered, &public_key).unwrap_err();
        assert!(
            error.contains("invalid ed25519 signature for marketplace index"),
            "{error}"
        );

        let mut missing = index.clone();
        missing.signature = None;
        let error = verify_index_signature(&missing, &public_key).unwrap_err();
        assert!(error.contains("missing a signature"), "{error}");

        let mut bad = index.clone();
        bad.signature = Some("00".repeat(64));
        let error = verify_index_signature(&bad, &public_key).unwrap_err();
        assert!(
            error.contains("invalid ed25519 signature for marketplace index"),
            "{error}"
        );
        assert!(validate_public_key("abcd")
            .unwrap_err()
            .contains("expected 64 hex characters"));
    }

    #[test]
    fn verifies_per_entry_signatures_and_rejects_unsigned_entries() {
        use ed25519_dalek::Signer;
        let key = signing_key();
        let public_key = public_key_hex(&key);
        let mut index = sample_index();
        for entry in &mut index.plugins {
            let payload = canonical_entry_bytes(entry).unwrap();
            entry.signature = Some(hex::encode(key.sign(&payload).to_bytes()));
        }
        verify_index_signature(&index, &public_key).unwrap();

        let mut tampered = index.clone();
        tampered.plugins[1].version = "9.9.9".to_string();
        let error = verify_index_signature(&tampered, &public_key).unwrap_err();
        assert!(
            error.contains("invalid ed25519 signature for marketplace entry `commit-style`"),
            "{error}"
        );

        let mut unsigned = index.clone();
        unsigned.plugins[0].signature = None;
        let error = verify_index_signature(&unsigned, &public_key).unwrap_err();
        assert!(
            error.contains("entry `rust-review` is missing a signature"),
            "{error}"
        );
    }

    #[test]
    fn rejects_a_replayed_older_index() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-index-state-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let source = "https://example.test/index.json";
        record_verified_index(&dir, source, "2027-01-02").unwrap();
        record_verified_index(&dir, source, "2027-01-02").unwrap();
        let error = record_verified_index(&dir, source, "2027-01-01").unwrap_err();
        assert!(
            error.contains("older than the last verified index 2027-01-02"),
            "{error}"
        );
        record_verified_index(&dir, source, "2027-02-01").unwrap();
        let other = record_verified_index(&dir, "https://other.test/index.json", "2026-01-01");
        assert!(other.is_ok());
        assert!(record_verified_index(&dir, source, "").is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}
