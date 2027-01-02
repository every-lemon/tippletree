use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use flate2::read::GzDecoder;
use tipple_config::{find_entry, find_manifest, MarketplaceEntry, MANIFEST_FILE};

use crate::Output;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarketplaceInstallOutcome {
    pub name: String,
    pub version: String,
    pub source: String,
    pub sha256: String,
    pub installed_dir: PathBuf,
}

struct StagingDir {
    path: PathBuf,
}

impl StagingDir {
    fn new() -> Result<Self, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path =
            std::env::temp_dir().join(format!("tipple-marketplace-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&path)
            .map_err(|err| format!("cannot create {}: {err}", path.display()))?;
        Ok(Self { path })
    }
}

impl Drop for StagingDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

enum Artifact {
    Directory(PathBuf),
    Archive {
        bytes: Vec<u8>,
        gzipped: bool,
        label: String,
    },
}

fn archive_is_gzipped(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || lower.ends_with(".gz")
}

async fn resolve_artifact(entry: &MarketplaceEntry) -> Result<Artifact, String> {
    let source = entry.source.trim();
    if tipple_config::is_remote_source(source) {
        if tipple_config::is_plain_http_source(source) {
            return Err(format!(
                "marketplace artifact {source} for `{}` is served over plain http; use an https:// URL (http is only allowed for localhost)",
                entry.name
            ));
        }
        let bytes = tipple_tools::fetch_bytes(source, 30).await?;
        return Ok(Artifact::Archive {
            gzipped: archive_is_gzipped(source),
            label: source.to_string(),
            bytes,
        });
    }
    let path = tipple_config::local_index_path(source).unwrap_or_else(|| PathBuf::from(source));
    if path.is_dir() {
        return Ok(Artifact::Directory(path));
    }
    let bytes = fs::read(&path)
        .map_err(|err| format!("cannot read marketplace source {}: {err}", path.display()))?;
    let label = path.display().to_string();
    Ok(Artifact::Archive {
        gzipped: archive_is_gzipped(&label),
        label,
        bytes,
    })
}

pub fn verify_artifact(bytes: &[u8], expected_sha256: &str, label: &str) -> Result<String, String> {
    let actual = tipple_updater::sha256_hex(bytes);
    let expected = expected_sha256.trim().to_ascii_lowercase();
    if !expected.is_empty() && actual != expected {
        return Err(format!(
            "sha256 mismatch for {label}: index expects {expected}, artifact is {actual}"
        ));
    }
    Ok(actual)
}

fn clean_archive_path(path: &Path) -> Option<PathBuf> {
    let mut cleaned = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => cleaned.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    if cleaned.as_os_str().is_empty() {
        return None;
    }
    Some(cleaned)
}

fn is_current_dir_path(path: &Path) -> bool {
    let mut saw_cur_dir = false;
    for component in path.components() {
        match component {
            Component::CurDir => saw_cur_dir = true,
            _ => return false,
        }
    }
    saw_cur_dir
}

const MAX_UNPACKED_BYTES: u64 = 256 * 1024 * 1024;

pub fn unpack_archive(bytes: &[u8], dest: &Path, gzipped: bool) -> Result<(), String> {
    fs::create_dir_all(dest).map_err(|err| format!("cannot create {}: {err}", dest.display()))?;
    let reader: Box<dyn Read + '_> = if gzipped {
        Box::new(GzDecoder::new(bytes))
    } else {
        Box::new(bytes)
    };
    let mut archive = tar::Archive::new(reader);
    let entries = archive
        .entries()
        .map_err(|err| format!("cannot read marketplace archive: {err}"))?;
    let mut total: u64 = 0;
    for entry in entries {
        let mut entry = entry.map_err(|err| format!("cannot read marketplace archive: {err}"))?;
        let raw_path = entry
            .path()
            .map_err(|err| format!("cannot read marketplace archive path: {err}"))?
            .to_path_buf();
        let Some(path) = clean_archive_path(&raw_path) else {
            if is_current_dir_path(&raw_path) {
                continue;
            }
            return Err(format!(
                "marketplace archive contains an unsafe path `{}`",
                raw_path.display()
            ));
        };
        let target = dest.join(&path);
        let entry_type = entry.header().entry_type();
        if entry_type.is_dir() {
            fs::create_dir_all(&target)
                .map_err(|err| format!("cannot create {}: {err}", target.display()))?;
            continue;
        }
        if !entry_type.is_file() {
            return Err(format!(
                "marketplace archive contains unsupported entry type `{:?}` at `{}`",
                entry_type,
                path.display()
            ));
        }
        total = total.saturating_add(entry.size());
        if total > MAX_UNPACKED_BYTES {
            return Err(format!(
                "marketplace archive exceeds the {MAX_UNPACKED_BYTES} byte limit"
            ));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
        entry
            .unpack(&target)
            .map_err(|err| format!("cannot unpack {}: {err}", target.display()))?;
    }
    Ok(())
}

pub fn locate_plugin_root(dir: &Path) -> Result<PathBuf, String> {
    if dir.join(MANIFEST_FILE).is_file() {
        return Ok(dir.to_path_buf());
    }
    let entries =
        fs::read_dir(dir).map_err(|err| format!("cannot read {}: {err}", dir.display()))?;
    let mut found: Option<PathBuf> = None;
    for entry in entries {
        let entry = entry.map_err(|err| format!("cannot read {}: {err}", dir.display()))?;
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if path.join(MANIFEST_FILE).is_file() {
            if found.is_some() {
                return Err(format!(
                    "marketplace archive has more than one plugin directory in {}",
                    dir.display()
                ));
            }
            found = Some(path);
        }
    }
    match found {
        Some(root) => Ok(root),
        None => Err(format!(
            "marketplace archive has no {MANIFEST_FILE} at its root or in a top-level directory"
        )),
    }
}

pub async fn install_entry(
    config_dir: &Path,
    entry: &MarketplaceEntry,
    force: bool,
) -> Result<MarketplaceInstallOutcome, String> {
    let kind = entry.kind.trim().to_ascii_lowercase();
    if kind != "plugin" {
        return Err(format!(
            "marketplace entry `{}` is a {kind}; only plugins can be installed with `tipple plugins install`",
            entry.name
        ));
    }
    let artifact = resolve_artifact(entry).await?;
    let staging = StagingDir::new()?;
    let (root, commit) = match artifact {
        Artifact::Directory(dir) => {
            if !entry.sha256.trim().is_empty() {
                return Err(format!(
                    "marketplace entry `{}` pins a sha256 but its source is a local directory",
                    entry.name
                ));
            }
            (dir, "local".to_string())
        }
        Artifact::Archive {
            bytes,
            gzipped,
            label,
        } => {
            if entry.sha256.trim().is_empty() {
                return Err(format!(
                    "marketplace entry `{}` has no sha256; refusing to install unverified artifact {label}",
                    entry.name
                ));
            }
            let actual = verify_artifact(&bytes, &entry.sha256, &label)?;
            let unpacked = staging.path.join("unpacked");
            unpack_archive(&bytes, &unpacked, gzipped)?;
            let root = locate_plugin_root(&unpacked)?;
            (root, actual)
        }
    };
    let manifest = find_manifest(&root)?;
    if !manifest.name.eq_ignore_ascii_case(entry.name.trim()) {
        return Err(format!(
            "marketplace artifact names plugin `{}` but the index entry is `{}`",
            manifest.name, entry.name
        ));
    }
    if manifest.version.trim() != entry.version.trim() {
        return Err(format!(
            "marketplace artifact for `{}` is version {} but the index lists {}",
            entry.name, manifest.version, entry.version
        ));
    }
    let outcome = tipple_config::install_plugin_tree(
        config_dir,
        &root,
        &manifest,
        &entry.source,
        &commit,
        None,
        force,
    )?;
    Ok(MarketplaceInstallOutcome {
        name: outcome.name,
        version: outcome.version,
        source: outcome.source,
        sha256: commit,
        installed_dir: outcome.installed_dir,
    })
}

pub fn format_install_outcome(outcome: &MarketplaceInstallOutcome) -> String {
    let origin = if outcome.sha256 == "local" {
        "local source".to_string()
    } else {
        format!("sha256 {}", short_hash(&outcome.sha256))
    };
    format!(
        "installed plugin {} v{} at {} ({origin})\n",
        outcome.name,
        outcome.version,
        outcome.installed_dir.display()
    )
}

fn short_hash(hash: &str) -> String {
    hash.chars().take(12).collect()
}

pub async fn marketplace_install(
    name: &str,
    index: Option<&str>,
    force: bool,
    json: bool,
) -> Output {
    let entry = match crate::marketplace_commands::configured_index_verified(index, None).await {
        Ok(index) => match find_entry(&index, name) {
            Some(entry) => entry.clone(),
            None => {
                return Output::error(format!(
                    "tipple plugins: no marketplace entry named `{}`; run `tipple plugins search` to list entries",
                    name.trim()
                ))
            }
        },
        Err(err) => return Output::error(format!("tipple plugins: {err}")),
    };
    let config_dir = tipple_config::paths().config_dir;
    match install_entry(&config_dir, &entry, force).await {
        Ok(outcome) => {
            if json {
                let body = serde_json::json!({
                    "name": outcome.name,
                    "version": outcome.version,
                    "source": outcome.source,
                    "sha256": outcome.sha256,
                    "installed_dir": outcome.installed_dir.display().to_string(),
                });
                return Output::ok(format!("{body}\n"));
            }
            Output::ok(format_install_outcome(&outcome))
        }
        Err(err) => Output::error(format!("tipple plugins: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use tipple_config::InstallRegistry;

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "tipple-marketplace-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn manifest_text(name: &str, version: &str) -> String {
        format!("name = \"{name}\"\nversion = \"{version}\"\ndescription = \"demo plugin\"\n")
    }

    fn archive_bytes(name: &str, version: &str, prefix: &str) -> Vec<u8> {
        let manifest = manifest_text(name, version);
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(manifest.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(
                &mut header,
                format!("{prefix}/{MANIFEST_FILE}"),
                manifest.as_bytes(),
            )
            .unwrap();
        let tar_bytes = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut encoder, &tar_bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn unpack_archive_rejects_non_regular_entries() {
        let root = temp_root("symlink");
        let dest = root.join("out");
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("target").unwrap();
        builder
            .append_data(&mut header, "plugin/link", std::io::empty())
            .unwrap();
        let archive = builder.into_inner().unwrap();
        let err = unpack_archive(&archive, &dest, false).unwrap_err();
        assert!(err.contains("unsupported entry type"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unpack_archive_rejects_an_oversized_entry() {
        let root = temp_root("oversized");
        let dest = root.join("out");
        let mut header = tar::Header::new_gnu();
        header.set_size(MAX_UNPACKED_BYTES + 1);
        header.set_mode(0o644);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_path("plugin/plugin.toml").unwrap();
        header.set_cksum();
        let mut tar_bytes = header.as_bytes().to_vec();
        tar_bytes.extend_from_slice(&[0u8; 1024]);
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut encoder, &tar_bytes).unwrap();
        let archive = encoder.finish().unwrap();
        let err = unpack_archive(&archive, &dest, true).unwrap_err();
        assert!(err.contains("exceeds"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    fn write_archive(root: &Path, name: &str, version: &str, prefix: &str) -> (PathBuf, String) {
        let bytes = archive_bytes(name, version, prefix);
        let path = root.join(format!("{name}-{version}.tar.gz"));
        fs::write(&path, &bytes).unwrap();
        let hash = tipple_updater::sha256_hex(&bytes);
        (path, hash)
    }

    fn sample_entry(name: &str, version: &str, source: &str, sha256: &str) -> MarketplaceEntry {
        MarketplaceEntry {
            name: name.to_string(),
            version: version.to_string(),
            kind: "plugin".to_string(),
            description: "Review diffs".to_string(),
            author: "every-lemon".to_string(),
            source: source.to_string(),
            sha256: sha256.to_string(),
            tags: vec!["rust".to_string()],
            signature: None,
        }
    }

    #[tokio::test]
    async fn installs_a_verified_archive_into_the_plugin_root() {
        let root = temp_root("verified");
        let config_dir = root.join("config");
        let (archive, hash) = write_archive(&root, "rust-review", "1.0.0", "rust-review-1.0.0");
        let entry = sample_entry(
            "rust-review",
            "1.0.0",
            &archive.display().to_string(),
            &hash,
        );
        let outcome = install_entry(&config_dir, &entry, false).await.unwrap();
        assert_eq!(outcome.name, "rust-review");
        assert_eq!(outcome.version, "1.0.0");
        assert_eq!(outcome.sha256, hash);
        assert_eq!(
            outcome.installed_dir,
            config_dir.join("plugins").join("rust-review")
        );
        assert!(outcome.installed_dir.join(MANIFEST_FILE).is_file());
        let registry = InstallRegistry::load(&config_dir);
        let record = registry.plugins.get("rust-review").unwrap();
        assert_eq!(record.version, "1.0.0");
        assert_eq!(record.source, archive.display().to_string());
        assert_eq!(record.commit, hash);
        assert!(record.enabled);
        let text = format_install_outcome(&outcome);
        assert!(
            text.starts_with("installed plugin rust-review v1.0.0 at "),
            "{text}"
        );
        assert!(text.contains("sha256 "), "{text}");
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_archives_with_a_wrong_hash_and_installs_nothing() {
        let root = temp_root("mismatch");
        let config_dir = root.join("config");
        let (archive, _hash) = write_archive(&root, "rust-review", "1.0.0", "rust-review-1.0.0");
        let entry = sample_entry(
            "rust-review",
            "1.0.0",
            &archive.display().to_string(),
            &"c".repeat(64),
        );
        let error = install_entry(&config_dir, &entry, false).await.unwrap_err();
        assert!(error.contains("sha256 mismatch for"), "{error}");
        assert!(!config_dir.join("plugins").exists());
        assert!(InstallRegistry::load(&config_dir).plugins.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn refuses_unverified_archives() {
        let root = temp_root("unverified");
        let config_dir = root.join("config");
        let (archive, _hash) = write_archive(&root, "rust-review", "1.0.0", "rust-review-1.0.0");
        let entry = sample_entry("rust-review", "1.0.0", &archive.display().to_string(), "");
        let error = install_entry(&config_dir, &entry, false).await.unwrap_err();
        assert!(error.contains("has no sha256"), "{error}");
        assert!(!config_dir.join("plugins").exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn rejects_name_version_and_kind_mismatches() {
        let root = temp_root("mismatch-meta");
        let config_dir = root.join("config");
        let (archive, hash) = write_archive(&root, "rust-review", "1.0.0", "rust-review-1.0.0");
        let source = archive.display().to_string();
        let wrong_version = sample_entry("rust-review", "2.0.0", &source, &hash);
        let error = install_entry(&config_dir, &wrong_version, false)
            .await
            .unwrap_err();
        assert!(
            error.contains("is version 1.0.0 but the index lists 2.0.0"),
            "{error}"
        );
        let wrong_name = sample_entry("other-plugin", "1.0.0", &source, &hash);
        let error = install_entry(&config_dir, &wrong_name, false)
            .await
            .unwrap_err();
        assert!(
            error.contains("marketplace artifact names plugin `rust-review`"),
            "{error}"
        );
        let mut wrong_kind = sample_entry("rust-review", "1.0.0", &source, &hash);
        wrong_kind.kind = "skill".to_string();
        let error = install_entry(&config_dir, &wrong_kind, false)
            .await
            .unwrap_err();
        assert!(error.contains("only plugins can be installed"), "{error}");
        assert!(InstallRegistry::load(&config_dir).plugins.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn installs_from_a_local_directory_source() {
        let root = temp_root("local-dir");
        let config_dir = root.join("config");
        let plugin_dir = root.join("dev-plugin");
        fs::create_dir_all(&plugin_dir).unwrap();
        fs::write(
            plugin_dir.join(MANIFEST_FILE),
            manifest_text("dev-plugin", "0.1.0"),
        )
        .unwrap();
        let entry = sample_entry("dev-plugin", "0.1.0", &plugin_dir.display().to_string(), "");
        let outcome = install_entry(&config_dir, &entry, false).await.unwrap();
        assert_eq!(outcome.sha256, "local");
        assert!(format_install_outcome(&outcome).contains("(local source)"));
        assert!(config_dir
            .join("plugins")
            .join("dev-plugin")
            .join(MANIFEST_FILE)
            .is_file());
        let pinned = sample_entry(
            "dev-plugin",
            "0.1.0",
            &plugin_dir.display().to_string(),
            &"d".repeat(64),
        );
        let error = install_entry(&config_dir, &pinned, true).await.unwrap_err();
        assert!(error.contains("pins a sha256"), "{error}");
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn updates_installed_plugins_from_the_index() {
        use tipple_config::MarketplaceIndex;
        let root = temp_root("update");
        let config_dir = root.join("config");
        let (archive, hash) = write_archive(&root, "rust-review", "1.0.0", "rust-review-1.0.0");
        let first = sample_entry(
            "rust-review",
            "1.0.0",
            &archive.display().to_string(),
            &hash,
        );
        install_entry(&config_dir, &first, false).await.unwrap();

        let index_with = |entry: MarketplaceEntry| MarketplaceIndex {
            version: 1,
            updated: "2027-01-02".to_string(),
            plugins: vec![entry],
            signature: None,
        };

        let same = update_plugin(&config_dir, &index_with(first.clone()), "rust-review").await;
        assert_eq!(same.status, UpdateStatus::UpToDate);
        assert!(
            format_update_outcomes(&[same]).contains("plugin rust-review is up to date (1.0.0)")
        );

        let older = sample_entry(
            "rust-review",
            "0.9.0",
            &archive.display().to_string(),
            &hash,
        );
        let ahead = update_plugin(&config_dir, &index_with(older), "rust-review").await;
        assert_eq!(ahead.status, UpdateStatus::Ahead);
        assert!(format_update_outcomes(&[ahead]).contains("is newer than the index"));

        let missing = update_plugin(
            &config_dir,
            &MarketplaceIndex {
                version: 1,
                updated: String::new(),
                plugins: vec![sample_entry("other", "1.0.0", "x", &hash)],
                signature: None,
            },
            "rust-review",
        )
        .await;
        assert_eq!(missing.status, UpdateStatus::NotInIndex);

        let (archive2, hash2) = write_archive(&root, "rust-review", "1.2.0", "rust-review-1.2.0");
        let newer = sample_entry(
            "rust-review",
            "1.2.0",
            &archive2.display().to_string(),
            &hash2,
        );
        let updated = update_plugin(&config_dir, &index_with(newer.clone()), "rust-review").await;
        assert_eq!(updated.status, UpdateStatus::Updated);
        assert_eq!(updated.installed, "1.0.0");
        assert_eq!(updated.available, "1.2.0");
        assert!(format_update_outcomes(&[updated])
            .contains("updated plugin rust-review 1.0.0 -> 1.2.0"));
        let registry = InstallRegistry::load(&config_dir);
        assert_eq!(
            registry.plugins.get("rust-review").unwrap().version,
            "1.2.0"
        );
        let manifest =
            tipple_config::PluginManifest::load(&config_dir.join("plugins").join("rust-review"))
                .unwrap();
        assert_eq!(manifest.version, "1.2.0");

        let (archive3, _hash3) = write_archive(&root, "rust-review", "2.0.0", "rust-review-2.0.0");
        let broken = sample_entry(
            "rust-review",
            "2.0.0",
            &archive3.display().to_string(),
            &"f".repeat(64),
        );
        let failed = update_plugin(&config_dir, &index_with(broken), "rust-review").await;
        assert!(failed.is_failure(), "{failed:?}");
        assert!(format_update_outcomes(&[failed]).contains("failed: rust-review"));
        let registry = InstallRegistry::load(&config_dir);
        assert_eq!(
            registry.plugins.get("rust-review").unwrap().version,
            "1.2.0"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unpack_archive_accepts_dot_slash_entry_paths() {
        let root = temp_root("dotslash");
        let dest = root.join("out");
        let manifest = manifest_text("dotted", "1.0.0");
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        {
            let name = b"./dotted/.tipple-plugin.toml";
            let gnu = header.as_gnu_mut().unwrap();
            gnu.name[..name.len()].copy_from_slice(name);
        }
        header.set_size(manifest.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append(&header, manifest.as_bytes()).unwrap();
        let archive = builder.into_inner().unwrap();

        unpack_archive(&archive, &dest, false).unwrap();
        assert_eq!(
            fs::read_to_string(dest.join("dotted").join(MANIFEST_FILE)).unwrap(),
            manifest
        );
        assert_eq!(locate_plugin_root(&dest).unwrap(), dest.join("dotted"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_unsafe_archive_paths_and_finds_the_plugin_root() {
        assert_eq!(
            clean_archive_path(Path::new("rust-review/.tipple-plugin.toml")),
            Some(PathBuf::from("rust-review/.tipple-plugin.toml"))
        );
        assert_eq!(
            clean_archive_path(Path::new("./rust-review/.tipple-plugin.toml")),
            Some(PathBuf::from("rust-review/.tipple-plugin.toml"))
        );
        assert!(clean_archive_path(Path::new("../escape.txt")).is_none());
        assert!(clean_archive_path(Path::new("rust-review/../escape.txt")).is_none());
        assert!(clean_archive_path(Path::new("/etc/passwd")).is_none());
        assert!(clean_archive_path(Path::new("./")).is_none());
        assert!(clean_archive_path(Path::new("")).is_none());
        assert!(is_current_dir_path(Path::new("./")));
        assert!(is_current_dir_path(Path::new(".")));
        assert!(!is_current_dir_path(Path::new("./pkg")));
        assert!(!is_current_dir_path(Path::new("../")));

        let root = temp_root("locate");
        let nested = root.join("nested");
        assert!(locate_plugin_root(&nested).is_err());
        fs::create_dir_all(root.join("rust-review-1.0.0")).unwrap();
        fs::write(root.join("rust-review-1.0.0").join(MANIFEST_FILE), "x").unwrap();
        fs::write(root.join(MANIFEST_FILE), "y").unwrap();
        assert_eq!(locate_plugin_root(&root).unwrap(), root);
        fs::remove_file(root.join(MANIFEST_FILE)).unwrap();
        assert_eq!(
            locate_plugin_root(&root).unwrap(),
            root.join("rust-review-1.0.0")
        );
        fs::create_dir_all(root.join("second")).unwrap();
        fs::write(root.join("second").join(MANIFEST_FILE), "z").unwrap();
        assert!(locate_plugin_root(&root)
            .unwrap_err()
            .contains("more than one plugin directory"));
        let _ = fs::remove_dir_all(&root);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    Updated,
    UpToDate,
    Ahead,
    NotInIndex,
    Failed(String),
}

impl UpdateStatus {
    pub fn label(&self) -> &'static str {
        match self {
            UpdateStatus::Updated => "updated",
            UpdateStatus::UpToDate => "up to date",
            UpdateStatus::Ahead => "ahead of index",
            UpdateStatus::NotInIndex => "not in index",
            UpdateStatus::Failed(_) => "failed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateOutcome {
    pub name: String,
    pub status: UpdateStatus,
    pub installed: String,
    pub available: String,
}

impl UpdateOutcome {
    pub fn is_failure(&self) -> bool {
        matches!(self.status, UpdateStatus::Failed(_))
    }
}

pub async fn update_plugin(
    config_dir: &Path,
    index: &tipple_config::MarketplaceIndex,
    name: &str,
) -> UpdateOutcome {
    let registry = match tipple_config::InstallRegistry::load_checked(config_dir) {
        Ok(registry) => registry,
        Err(err) => {
            return UpdateOutcome {
                name: name.to_string(),
                status: UpdateStatus::Failed(err),
                installed: String::new(),
                available: String::new(),
            }
        }
    };
    let installed = registry
        .plugins
        .get(name)
        .map(|record| record.version.clone())
        .unwrap_or_default();
    let Some(entry) = find_entry(index, name) else {
        return UpdateOutcome {
            name: name.to_string(),
            status: UpdateStatus::NotInIndex,
            installed,
            available: String::new(),
        };
    };
    let available = entry.version.clone();
    if installed.trim().is_empty() {
        return match install_entry(config_dir, entry, true).await {
            Ok(_) => UpdateOutcome {
                name: name.to_string(),
                status: UpdateStatus::Updated,
                installed: String::new(),
                available,
            },
            Err(err) => UpdateOutcome {
                name: name.to_string(),
                status: UpdateStatus::Failed(err),
                installed,
                available,
            },
        };
    }
    if !tipple_config::is_newer_version(&entry.version, &installed) {
        let status = if tipple_config::is_newer_version(&installed, &entry.version) {
            UpdateStatus::Ahead
        } else {
            UpdateStatus::UpToDate
        };
        return UpdateOutcome {
            name: name.to_string(),
            status,
            installed,
            available,
        };
    }
    match install_entry(config_dir, entry, true).await {
        Ok(_) => UpdateOutcome {
            name: name.to_string(),
            status: UpdateStatus::Updated,
            installed,
            available,
        },
        Err(err) => UpdateOutcome {
            name: name.to_string(),
            status: UpdateStatus::Failed(err),
            installed,
            available,
        },
    }
}

fn invalid_entry_outcome(
    index: &tipple_config::LenientIndex,
    registry: &tipple_config::InstallRegistry,
    name: &str,
) -> Option<UpdateOutcome> {
    if tipple_config::find_entry(&index.valid, name).is_some() {
        return None;
    }
    let (_, reason) = index
        .invalid
        .iter()
        .find(|(entry, _)| entry.eq_ignore_ascii_case(name))?;
    Some(UpdateOutcome {
        name: name.to_string(),
        status: UpdateStatus::Failed(reason.clone()),
        installed: registry
            .plugins
            .get(name)
            .map(|record| record.version.clone())
            .unwrap_or_default(),
        available: String::new(),
    })
}

pub fn format_update_outcomes(outcomes: &[UpdateOutcome]) -> String {
    if outcomes.is_empty() {
        return "no installed plugins to update\n".to_string();
    }
    let mut out = String::new();
    for outcome in outcomes {
        match &outcome.status {
            UpdateStatus::Updated => {
                if outcome.installed.trim().is_empty() {
                    out.push_str(&format!(
                        "installed plugin {} v{}\n",
                        outcome.name, outcome.available
                    ));
                } else {
                    out.push_str(&format!(
                        "updated plugin {} {} -> {}\n",
                        outcome.name, outcome.installed, outcome.available
                    ));
                }
            }
            UpdateStatus::UpToDate => {
                out.push_str(&format!(
                    "plugin {} is up to date ({})\n",
                    outcome.name, outcome.installed
                ));
            }
            UpdateStatus::Ahead => {
                out.push_str(&format!(
                    "plugin {} {} is newer than the index ({})\n",
                    outcome.name, outcome.installed, outcome.available
                ));
            }
            UpdateStatus::NotInIndex => {
                out.push_str(&format!(
                    "plugin {} is not in the marketplace index\n",
                    outcome.name
                ));
            }
            UpdateStatus::Failed(err) => {
                out.push_str(&format!("failed: {}: {err}\n", outcome.name));
            }
        }
    }
    out
}

pub async fn marketplace_update(name: Option<&str>, index: Option<&str>, json: bool) -> Output {
    let index =
        match crate::marketplace_commands::configured_index_verified_lenient(index, None).await {
            Ok(index) => index,
            Err(err) => return Output::error(format!("tipple plugins: {err}")),
        };
    let config_dir = tipple_config::paths().config_dir;
    let registry = match tipple_config::InstallRegistry::load_checked(&config_dir) {
        Ok(registry) => registry,
        Err(err) => return Output::error(format!("tipple plugins: {err}")),
    };
    let names: Vec<String> = match name {
        Some(name) => {
            let name = name.trim();
            let Some(installed) = registry
                .plugins
                .keys()
                .find(|key| key.eq_ignore_ascii_case(name))
            else {
                return Output::error(format!(
                    "tipple plugins: no plugin named `{name}` is installed"
                ));
            };
            vec![installed.clone()]
        }
        None => registry.plugins.keys().cloned().collect(),
    };
    let mut outcomes = Vec::new();
    for plugin in &names {
        if let Some(failed) = invalid_entry_outcome(&index, &registry, plugin) {
            outcomes.push(failed);
            continue;
        }
        outcomes.push(update_plugin(&config_dir, &index.valid, plugin).await);
    }
    if json {
        let items: Vec<serde_json::Value> = outcomes
            .iter()
            .map(|outcome| {
                serde_json::json!({
                    "name": outcome.name,
                    "status": outcome.status.label(),
                    "installed": outcome.installed,
                    "available": outcome.available,
                    "error": match &outcome.status {
                        UpdateStatus::Failed(err) => Some(err.clone()),
                        _ => None,
                    },
                })
            })
            .collect();
        let body = serde_json::to_string_pretty(&items).unwrap_or_else(|_| "[]".to_string());
        let payload = format!("{body}\n");
        if outcomes.iter().any(|outcome| outcome.is_failure()) {
            return Output {
                stdout: payload,
                stderr: String::new(),
                code: 1,
            };
        }
        return Output::ok(payload);
    }
    let text = format_update_outcomes(&outcomes);
    if outcomes.iter().any(|outcome| outcome.is_failure()) {
        return Output {
            stdout: String::new(),
            stderr: format!("tipple plugins: {text}"),
            code: 1,
        };
    }
    Output::ok(text)
}
