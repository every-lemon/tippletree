use std::path::Path;

use tipple_config::{
    load_index_file, parse_index, search_index, MarketplaceEntry, MarketplaceIndex,
};

use crate::Output;

pub async fn load_index_from(source: &str) -> Result<MarketplaceIndex, String> {
    let source = source.trim();
    if source.is_empty() {
        return Err(
            "no marketplace index configured; set [marketplace] index in config.toml or pass --index"
                .to_string(),
        );
    }
    if tipple_config::is_remote_source(source) {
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

pub async fn configured_index(index: Option<&str>) -> Result<MarketplaceIndex, String> {
    let source = match index {
        Some(index) => index.to_string(),
        None => tipple_config::load()
            .map_err(|err| format!("{err}"))?
            .marketplace
            .index
            .clone()
            .unwrap_or_default(),
    };
    load_index_from(&source).await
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
}
