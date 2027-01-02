use std::path::Path;

use tipple_config::{
    load_index_file, parse_index, parse_index_lenient, search_index, LenientIndex,
    MarketplaceEntry, MarketplaceIndex,
};

use crate::Output;

fn refuse_plain_http_index(source: &str) -> Result<(), String> {
    if tipple_config::is_plain_http_source(source) {
        return Err(format!(
            "marketplace index {source} is served over plain http; use an https:// URL (http is only allowed for localhost)"
        ));
    }
    Ok(())
}

pub async fn load_index_from(source: &str) -> Result<MarketplaceIndex, String> {
    let source = source.trim();
    if source.is_empty() {
        return Err(
            "no marketplace index configured; set [marketplace] index in config.toml or pass --index"
                .to_string(),
        );
    }
    if tipple_config::is_remote_source(source) {
        refuse_plain_http_index(source)?;
        let text = tipple_tools::fetch_text(source, 15).await?;
        return parse_index(&text, source);
    }
    let path =
        tipple_config::local_index_path(source).unwrap_or_else(|| Path::new(source).to_path_buf());
    load_index_file(&path)
}

fn short_hash(hash: &str) -> String {
    hash.chars().take(12).collect()
}

pub fn format_marketplace_entries(entries: &[&MarketplaceEntry], query: Option<&str>) -> String {
    if entries.is_empty() {
        return match query.map(str::trim).filter(|value| !value.is_empty()) {
            Some(query) => format!("no marketplace entries match `{query}`\n"),
            None => "the marketplace index lists no plugins\n".to_string(),
        };
    }
    let mut out = String::new();
    for entry in entries {
        let author = if entry.author.trim().is_empty() {
            String::new()
        } else {
            format!("  by {}", entry.author)
        };
        out.push_str(&format!(
            "{} {}  {}  {}{}\n",
            entry.name, entry.version, entry.kind, entry.description, author
        ));
        let hash = if entry.sha256.trim().is_empty() {
            "no sha256".to_string()
        } else {
            format!("sha256 {}", short_hash(entry.sha256.trim()))
        };
        out.push_str(&format!("  {}  {hash}\n", entry.source));
        if !entry.tags.is_empty() {
            out.push_str(&format!("  tags: {}\n", entry.tags.join(", ")));
        }
    }
    out
}

fn configured_index_source(index: Option<&str>) -> Result<String, String> {
    let source = match index {
        Some(index) => index.to_string(),
        None => tipple_config::load()
            .map_err(|err| format!("{err}"))?
            .marketplace
            .index
            .clone()
            .unwrap_or_default(),
    };
    let source = source.trim().to_string();
    if source.is_empty() {
        return Err(
            "no marketplace index configured; set [marketplace] index in config.toml or pass --index"
                .to_string(),
        );
    }
    Ok(source)
}

pub async fn configured_index(index: Option<&str>) -> Result<MarketplaceIndex, String> {
    let source = configured_index_source(index)?;
    load_index_from(&source).await
}

pub async fn load_index_lenient(source: &str) -> Result<LenientIndex, String> {
    let source = source.trim();
    if source.is_empty() {
        return Err(
            "no marketplace index configured; set [marketplace] index in config.toml or pass --index"
                .to_string(),
        );
    }
    if tipple_config::is_remote_source(source) {
        refuse_plain_http_index(source)?;
        let text = tipple_tools::fetch_text(source, 15).await?;
        return parse_index_lenient(&text, source);
    }
    let path =
        tipple_config::local_index_path(source).unwrap_or_else(|| Path::new(source).to_path_buf());
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("cannot read marketplace index {}: {err}", path.display()))?;
    parse_index_lenient(&text, &path.display().to_string())
}

pub fn configured_public_key(public_key: Option<&str>) -> Result<Option<String>, String> {
    let key = match public_key.map(str::trim).filter(|value| !value.is_empty()) {
        Some(key) => key.to_string(),
        None => tipple_config::load()
            .map_err(|err| format!("{err}"))?
            .marketplace
            .public_key
            .unwrap_or_default(),
    };
    let key = key.trim().to_string();
    if key.is_empty() {
        return Ok(None);
    }
    tipple_config::validate_public_key(&key)?;
    Ok(Some(key))
}

fn record_verified_source(source: &str, index: &MarketplaceIndex) -> Result<(), String> {
    if !tipple_config::is_remote_source(source) {
        return Ok(());
    }
    let config_dir = tipple_config::paths().config_dir;
    tipple_config::record_verified_index(&config_dir, source, &index.updated)
}

pub async fn configured_index_verified(
    index: Option<&str>,
    public_key: Option<&str>,
) -> Result<MarketplaceIndex, String> {
    let source = configured_index_source(index)?;
    let key = configured_public_key(public_key)?;
    if key.is_none() && tipple_config::is_remote_source(&source) {
        return Err(format!(
            "marketplace index {source} is fetched over the network but no marketplace public key is configured; set [marketplace] public_key in config.toml to verify it"
        ));
    }
    let index = load_index_from(&source).await?;
    if let Some(key) = key {
        tipple_config::verify_index_signature(&index, &key)?;
        record_verified_source(&source, &index)?;
    }
    Ok(index)
}

pub async fn configured_index_verified_lenient(
    index: Option<&str>,
    public_key: Option<&str>,
) -> Result<LenientIndex, String> {
    let source = configured_index_source(index)?;
    let key = configured_public_key(public_key)?;
    if key.is_none() && tipple_config::is_remote_source(&source) {
        return Err(format!(
            "marketplace index {source} is fetched over the network but no marketplace public key is configured; set [marketplace] public_key in config.toml to verify it"
        ));
    }
    let lenient = load_index_lenient(&source).await?;
    if let Some(key) = key {
        tipple_config::verify_index_signature(&lenient.index, &key)?;
        record_verified_source(&source, &lenient.index)?;
    }
    Ok(lenient)
}

pub async fn marketplace_verify(
    index: Option<&str>,
    public_key: Option<&str>,
    json: bool,
) -> Output {
    let public_key = match configured_public_key(public_key) {
        Ok(Some(key)) => key,
        Ok(None) => {
            return Output::error(
                "tipple plugins: no marketplace public key configured; set [marketplace] public_key in config.toml or pass --public-key"
                    .to_string(),
            )
        }
        Err(err) => return Output::error(format!("tipple plugins: {err}")),
    };
    let index = match configured_index(index).await {
        Ok(index) => index,
        Err(err) => return Output::error(format!("tipple plugins: {err}")),
    };
    match tipple_config::verify_index_signature(&index, &public_key) {
        Ok(()) => {
            if json {
                let body = serde_json::json!({
                    "verified": true,
                    "entries": index.plugins.len(),
                });
                return Output::ok(format!("{body}\n"));
            }
            Output::ok(format!(
                "verified marketplace index signatures ({} entries)\n",
                index.plugins.len()
            ))
        }
        Err(err) => Output::error(format!("tipple plugins: {err}")),
    }
}

pub async fn marketplace_search(query: Option<&str>, index: Option<&str>, json: bool) -> Output {
    let index = match configured_index(index).await {
        Ok(index) => index,
        Err(err) => return Output::error(format!("tipple plugins: {err}")),
    };
    let entries = search_index(&index, query.unwrap_or(""));
    if json {
        let body = serde_json::to_string_pretty(&entries).unwrap_or_else(|_| "[]".to_string());
        return Output::ok(format!("{body}\n"));
    }
    Output::ok(format_marketplace_entries(&entries, query))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tipple_config::MarketplaceEntry;

    fn entry(name: &str, version: &str, kind: &str) -> MarketplaceEntry {
        MarketplaceEntry {
            name: name.to_string(),
            version: version.to_string(),
            kind: kind.to_string(),
            description: "Does a thing".to_string(),
            author: "every-lemon".to_string(),
            source: format!("https://example.test/{name}-{version}.tar.gz"),
            sha256: "b".repeat(64),
            tags: vec!["rust".to_string()],
            signature: None,
        }
    }

    #[test]
    fn formats_search_results() {
        let first = entry("rust-review", "1.0.0", "plugin");
        let second = entry("commit-style", "0.2.0", "skill");
        let text = format_marketplace_entries(&[&first, &second], None);
        assert!(text.contains("rust-review 1.0.0  plugin  Does a thing  by every-lemon"));
        assert!(text.contains("  https://example.test/rust-review-1.0.0.tar.gz  sha256 bbbb"));
        assert!(text.contains("  tags: rust"));
        let none = format_marketplace_entries(&[], Some("nope"));
        assert_eq!(none, "no marketplace entries match `nope`\n");
        assert!(format_marketplace_entries(&[], None).contains("lists no plugins"));
    }

    #[tokio::test]
    async fn reports_a_missing_index_source() {
        let output = marketplace_search(None, Some(""), false).await;
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("no marketplace index configured"));
        let missing = marketplace_search(None, Some("/nonexistent/index.json"), false).await;
        assert_eq!(missing.code, 1);
        assert!(missing.stderr.contains("cannot read marketplace index"));
    }

    #[tokio::test]
    async fn verifies_signed_index_and_reports_bad_signatures() {
        use ed25519_dalek::Signer;
        let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
        let public_key = hex::encode(key.verifying_key().to_bytes());
        let mut index = MarketplaceIndex {
            version: 1,
            updated: "2027-01-01".to_string(),
            plugins: vec![entry("rust-review", "1.0.0", "plugin")],
            signature: None,
        };
        let payload = tipple_config::canonical_index_bytes(&index).unwrap();
        index.signature = Some(hex::encode(key.sign(&payload).to_bytes()));
        let path = std::env::temp_dir().join(format!(
            "tipple-signed-marketplace-{}.json",
            std::process::id()
        ));
        std::fs::write(&path, serde_json::to_string(&index).unwrap()).unwrap();
        let source = path.display().to_string();
        let output = marketplace_verify(Some(&source), Some(&public_key), true).await;
        assert_eq!(output.code, 0, "{}", output.stderr);
        let body: serde_json::Value = serde_json::from_str(&output.stdout).unwrap();
        assert_eq!(body["verified"], true);
        assert_eq!(body["entries"], 1);

        let mut tampered = index.clone();
        tampered.plugins[0].version = "9.9.9".to_string();
        std::fs::write(&path, serde_json::to_string(&tampered).unwrap()).unwrap();
        let output = marketplace_verify(Some(&source), Some(&public_key), false).await;
        assert_eq!(output.code, 1);
        assert!(
            output
                .stderr
                .contains("invalid ed25519 signature for marketplace index"),
            "{}",
            output.stderr
        );

        let mut unsigned = index.clone();
        unsigned.signature = None;
        std::fs::write(&path, serde_json::to_string(&unsigned).unwrap()).unwrap();
        let output = marketplace_verify(Some(&source), Some(&public_key), false).await;
        assert_eq!(output.code, 1);
        assert!(
            output.stderr.contains("missing a signature"),
            "{}",
            output.stderr
        );

        let output = marketplace_verify(Some(&source), Some("not-hex"), false).await;
        assert_eq!(output.code, 1);
        assert!(
            output.stderr.contains("invalid ed25519 public key"),
            "{}",
            output.stderr
        );
        let _ = std::fs::remove_file(&path);
    }
}
