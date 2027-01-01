use std::path::Path;

use serde::Serialize;
use tipple_config::{
    find_entry, load_index_file, parse_index, search_index, MarketplaceEntry, MarketplaceIndex,
    PluginSummary,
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

fn index_is_newer(candidate: &str, installed: &str) -> bool {
    match (
        tipple_updater::Version::parse(candidate),
        tipple_updater::Version::parse(installed),
    ) {
        (Some(candidate), Some(installed)) => candidate.is_newer_than(&installed),
        _ => candidate.trim() != installed.trim(),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginUpdateOutcome {
    pub name: String,
    pub from: String,
    pub to: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

fn format_update_outcomes(outcomes: &[PluginUpdateOutcome]) -> String {
    if outcomes.is_empty() {
        return "no installed plugins to update\n".to_string();
    }
    let mut out = String::new();
    for outcome in outcomes {
        let detail = outcome
            .detail
            .as_deref()
            .map(|detail| format!(" ({detail})"))
            .unwrap_or_default();
        out.push_str(&format!(
            "{}: {} v{} -> v{}{}\n",
            outcome.status, outcome.name, outcome.from, outcome.to, detail
        ));
    }
    out
}

pub async fn marketplace_update(name: Option<&str>, index: Option<&str>, json: bool) -> Output {
    let config_dir = tipple_config::paths().config_dir;
    update_plugins(&config_dir, name, index, json).await
}

pub async fn update_plugins(
    config_dir: &Path,
    name: Option<&str>,
    index: Option<&str>,
    json: bool,
) -> Output {
    let installed = tipple_config::list_plugins(config_dir);
    let selected: Vec<&PluginSummary> = match name.map(str::trim).filter(|value| !value.is_empty())
    {
        Some(wanted) => installed
            .iter()
            .filter(|plugin| plugin.name.eq_ignore_ascii_case(wanted))
            .collect(),
        None => installed.iter().collect(),
    };
    if selected.is_empty() {
        return match name.map(str::trim).filter(|value| !value.is_empty()) {
            Some(wanted) => Output::error(format!(
                "tipple plugins: no installed plugin named `{wanted}`; run `tipple plugins list` to see installed plugins"
            )),
            None => Output::ok("no installed plugins to update\n".to_string()),
        };
    }
    let index = match configured_index(index).await {
        Ok(index) => index,
        Err(err) => return Output::error(format!("tipple plugins: {err}")),
    };
    let mut outcomes = Vec::new();
    for plugin in selected {
        let entry = match find_entry(&index, &plugin.name) {
            Some(entry) => entry.clone(),
            None => {
                outcomes.push(PluginUpdateOutcome {
                    name: plugin.name.clone(),
                    from: plugin.version.clone(),
                    to: plugin.version.clone(),
                    status: "skipped".to_string(),
                    detail: Some("not in the marketplace index".to_string()),
                });
                continue;
            }
        };
        if !index_is_newer(&entry.version, &plugin.version) {
            outcomes.push(PluginUpdateOutcome {
                name: plugin.name.clone(),
                from: plugin.version.clone(),
                to: plugin.version.clone(),
                status: "up to date".to_string(),
                detail: None,
            });
            continue;
        }
        match crate::marketplace_install::install_entry(config_dir, &entry, true).await {
            Ok(outcome) => outcomes.push(PluginUpdateOutcome {
                name: outcome.name,
                from: plugin.version.clone(),
                to: outcome.version,
                status: "updated".to_string(),
                detail: Some(outcome.installed_dir.display().to_string()),
            }),
            Err(err) => outcomes.push(PluginUpdateOutcome {
                name: plugin.name.clone(),
                from: plugin.version.clone(),
                to: plugin.version.clone(),
                status: "failed".to_string(),
                detail: Some(err),
            }),
        }
    }
    let failed = outcomes.iter().any(|outcome| outcome.status == "failed");
    if json {
        let body = serde_json::to_string_pretty(&outcomes).unwrap_or_else(|_| "[]".to_string());
        if failed {
            return Output {
                stdout: String::new(),
                stderr: format!("tipple plugins: {body}\n"),
                code: 1,
            };
        }
        return Output::ok(format!("{body}\n"));
    }
    let text = format_update_outcomes(&outcomes);
    if failed {
        Output {
            stdout: String::new(),
            stderr: format!("tipple plugins:\n{text}"),
            code: 1,
        }
    } else {
        Output::ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use tipple_config::{find_manifest, MarketplaceEntry, MANIFEST_FILE};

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

    fn temp_root(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "tipple-market-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn plugin_dir(root: &Path, name: &str, version: &str) -> PathBuf {
        let dir = root.join(format!("{name}-{version}"));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(MANIFEST_FILE),
            format!("name = \"{name}\"\nversion = \"{version}\"\ndescription = \"demo plugin\"\n"),
        )
        .unwrap();
        dir
    }

    fn write_index(root: &Path, label: &str, entries: &[(&str, &str, &str)]) -> PathBuf {
        let plugins: Vec<serde_json::Value> = entries
            .iter()
            .map(|(name, version, source)| {
                serde_json::json!({
                    "name": name,
                    "kind": "plugin",
                    "version": version,
                    "description": "demo plugin",
                    "author": "every-lemon",
                    "source": source,
                    "sha256": "",
                    "tags": [],
                })
            })
            .collect();
        let path = root.join(format!("{label}.json"));
        let body = serde_json::json!({"version": 1, "plugins": plugins});
        fs::write(&path, serde_json::to_string_pretty(&body).unwrap()).unwrap();
        path
    }

    async fn install_local(config_dir: &Path, index: &Path, name: &str) {
        let parsed = parse_index(&fs::read_to_string(index).unwrap(), "test").unwrap();
        let entry = find_entry(&parsed, name).unwrap().clone();
        crate::marketplace_install::install_entry(config_dir, &entry, false)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn updates_an_installed_plugin_when_the_index_is_newer() {
        let root = temp_root("update-newer");
        let config_dir = root.join("config");
        let older = plugin_dir(&root, "rust-review", "1.0.0");
        let newer = plugin_dir(&root, "rust-review", "1.1.0");
        let first = write_index(
            &root,
            "index-old",
            &[("rust-review", "1.0.0", &older.display().to_string())],
        );
        install_local(&config_dir, &first, "rust-review").await;
        let manifest = find_manifest(&config_dir.join("plugins").join("rust-review")).unwrap();
        assert_eq!(manifest.version, "1.0.0");

        let second = write_index(
            &root,
            "index-new",
            &[("rust-review", "1.1.0", &newer.display().to_string())],
        );
        let output = update_plugins(
            &config_dir,
            None,
            Some(&second.display().to_string()),
            false,
        )
        .await;
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(
            output
                .stdout
                .contains("updated: rust-review v1.0.0 -> v1.1.0"),
            "{}",
            output.stdout
        );
        let manifest = find_manifest(&config_dir.join("plugins").join("rust-review")).unwrap();
        assert_eq!(manifest.version, "1.1.0");

        let again = update_plugins(
            &config_dir,
            None,
            Some(&second.display().to_string()),
            false,
        )
        .await;
        assert_eq!(again.code, 0, "{}", again.stderr);
        assert!(
            again
                .stdout
                .contains("up to date: rust-review v1.1.0 -> v1.1.0"),
            "{}",
            again.stdout
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn update_reports_unknown_names_and_missing_indices() {
        let root = temp_root("update-errors");
        let config_dir = root.join("config");
        let dir = plugin_dir(&root, "rust-review", "1.0.0");
        let index = write_index(
            &root,
            "index",
            &[("rust-review", "1.0.0", &dir.display().to_string())],
        );
        install_local(&config_dir, &index, "rust-review").await;

        let missing_name = update_plugins(
            &config_dir,
            Some("nope"),
            Some(&index.display().to_string()),
            false,
        )
        .await;
        assert_eq!(missing_name.code, 1);
        assert!(
            missing_name
                .stderr
                .contains("no installed plugin named `nope`"),
            "{}",
            missing_name.stderr
        );

        let missing_index = update_plugins(&config_dir, None, Some(""), false).await;
        assert_eq!(missing_index.code, 1);
        assert!(
            missing_index
                .stderr
                .contains("no marketplace index configured"),
            "{}",
            missing_index.stderr
        );

        let nothing = update_plugins(&root.join("empty-config"), None, Some(""), false).await;
        assert_eq!(nothing.code, 0);
        assert!(nothing.stdout.contains("no installed plugins to update"));
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn update_skips_plugins_missing_from_the_index_and_reports_json() {
        let root = temp_root("update-skip");
        let config_dir = root.join("config");
        let installed = plugin_dir(&root, "rust-review", "1.0.0");
        let other = plugin_dir(&root, "commit-style", "0.2.0");
        let index = write_index(
            &root,
            "index",
            &[("rust-review", "1.0.0", &installed.display().to_string())],
        );
        install_local(&config_dir, &index, "rust-review").await;

        let only_other = write_index(
            &root,
            "index-other",
            &[("commit-style", "0.2.0", &other.display().to_string())],
        );
        let output = update_plugins(
            &config_dir,
            None,
            Some(&only_other.display().to_string()),
            false,
        )
        .await;
        assert_eq!(output.code, 0, "{}", output.stderr);
        assert!(
            output
                .stdout
                .contains("skipped: rust-review v1.0.0 -> v1.0.0 (not in the marketplace index)"),
            "{}",
            output.stdout
        );

        let json = update_plugins(
            &config_dir,
            None,
            Some(&only_other.display().to_string()),
            true,
        )
        .await;
        assert_eq!(json.code, 0, "{}", json.stderr);
        let parsed: serde_json::Value = serde_json::from_str(&json.stdout).unwrap();
        assert_eq!(parsed[0]["name"], serde_json::json!("rust-review"));
        assert_eq!(parsed[0]["status"], serde_json::json!("skipped"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn compares_versions_numerically_and_falls_back_to_text() {
        assert!(index_is_newer("1.10.0", "1.9.0"));
        assert!(index_is_newer("2.0.0", "1.9.9"));
        assert!(!index_is_newer("1.0.0", "1.0.0"));
        assert!(!index_is_newer("1.0.0", "1.0.1"));
        assert!(index_is_newer("nightly", "stable"));
        assert!(!index_is_newer("stable", "stable"));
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
