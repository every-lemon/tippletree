use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::write::GzEncoder;
use flate2::Compression;
use tipple_config::{find_manifest, PluginManifest};

use crate::Output;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginValidation {
    pub name: String,
    pub version: String,
    pub description: String,
    pub root: PathBuf,
    pub hooks: usize,
    pub tools: usize,
    pub skills: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedPlugin {
    pub name: String,
    pub version: String,
    pub description: String,
    pub archive: PathBuf,
    pub size: u64,
    pub sha256: String,
}

pub fn validate_plugin_dir(dir: &Path) -> Result<PluginValidation, String> {
    let root = fs::canonicalize(dir)
        .map_err(|err| format!("cannot read plugin directory {}: {err}", dir.display()))?;
    if !root.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    let manifest = find_manifest(&root)?;
    validate_plugin_tree(&root, &manifest)?;
    let skills = match manifest.skills_dir(&root) {
        Some(path) => Some(path?),
        None => None,
    };
    Ok(PluginValidation {
        name: manifest.name.clone(),
        version: manifest.version.clone(),
        description: manifest.description.clone(),
        root,
        hooks: manifest.hooks.len(),
        tools: manifest.tools.len(),
        skills,
    })
}

fn validate_plugin_tree(root: &Path, manifest: &PluginManifest) -> Result<(), String> {
    for hook in &manifest.hooks {
        let script = tipple_config::plugins::resolve_within(root, "hook command", &hook.command)?;
        if !script.is_file() {
            return Err(format!(
                "hook `{}` points at `{}` which does not exist in the plugin",
                hook.event, hook.command
            ));
        }
    }
    for tool in &manifest.tools {
        let wasm = tipple_config::plugins::resolve_within(root, "tool wasm", &tool.wasm)?;
        if !wasm.is_file() {
            return Err(format!(
                "tool `{}` points at `{}` which does not exist in the plugin",
                tool.name, tool.wasm
            ));
        }
    }
    Ok(())
}

pub fn validate_plugin(dir: &Path, json: bool) -> Output {
    match validate_plugin_dir(dir) {
        Ok(validation) => {
            if json {
                let skills = validation
                    .skills
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default();
                let body = serde_json::json!({
                    "valid": true,
                    "name": validation.name,
                    "version": validation.version,
                    "description": validation.description,
                    "hooks": validation.hooks,
                    "tools": validation.tools,
                    "skills": skills,
                });
                return Output::ok(format!("{body}\n"));
            }
            let skills = validation
                .skills
                .as_ref()
                .map(|path| format!(", skills at {}", path.display()))
                .unwrap_or_default();
            Output::ok(format!(
                "plugin {} v{} is valid: {} hooks, {} tools{skills}\n",
                validation.name, validation.version, validation.hooks, validation.tools
            ))
        }
        Err(err) => Output::error(format!("tipple plugins: {err}")),
    }
}

fn append_tree(builder: &mut tar::Builder<Vec<u8>>, root: &Path, dir: &Path) -> Result<(), String> {
    let mut entries = fs::read_dir(dir)
        .map_err(|err| format!("cannot read {}: {err}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| format!("cannot read {}: {err}", dir.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let name = entry.file_name();
        if name == ".git" || name == "target" {
            continue;
        }
        let path = entry.path();
        let relative = path
            .strip_prefix(root)
            .map_err(|err| format!("cannot pack {}: {err}", path.display()))?;
        let metadata = fs::symlink_metadata(&path)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        if metadata.is_dir() {
            append_tree(builder, root, &path)?;
            continue;
        }
        if !metadata.is_file() {
            continue;
        }
        builder
            .append_path_with_name(&path, relative)
            .map_err(|err| format!("cannot pack {}: {err}", path.display()))?;
    }
    Ok(())
}

pub fn default_archive_name(name: &str, version: &str) -> String {
    format!("{name}-{version}.tar.gz")
}

pub fn pack_plugin_dir(dir: &Path, out: Option<&Path>) -> Result<PackedPlugin, String> {
    let validation = validate_plugin_dir(dir)?;
    let mut builder = tar::Builder::new(Vec::new());
    append_tree(&mut builder, &validation.root, &validation.root)?;
    let tar_bytes = builder
        .into_inner()
        .map_err(|err| format!("cannot build archive: {err}"))?;
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&tar_bytes)
        .map_err(|err| format!("cannot compress archive: {err}"))?;
    let bytes = encoder
        .finish()
        .map_err(|err| format!("cannot compress archive: {err}"))?;
    let archive = match out {
        Some(path) => path.to_path_buf(),
        None => PathBuf::from(default_archive_name(&validation.name, &validation.version)),
    };
    if let Some(parent) = archive.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
    }
    fs::write(&archive, &bytes)
        .map_err(|err| format!("cannot write {}: {err}", archive.display()))?;
    let sha256 = tipple_updater::sha256_hex(&bytes);
    Ok(PackedPlugin {
        name: validation.name,
        version: validation.version,
        description: validation.description,
        archive,
        size: bytes.len() as u64,
        sha256,
    })
}

pub fn index_entry(packed: &PackedPlugin) -> serde_json::Value {
    serde_json::json!({
        "name": packed.name,
        "kind": "plugin",
        "version": packed.version,
        "description": packed.description,
        "author": "",
        "source": packed.archive.display().to_string(),
        "sha256": packed.sha256,
        "tags": [],
    })
}

pub fn pack_plugin(dir: &Path, out: Option<&Path>, json: bool) -> Output {
    match pack_plugin_dir(dir, out) {
        Ok(packed) => {
            let entry = index_entry(&packed);
            if json {
                let body = serde_json::json!({
                    "name": packed.name,
                    "version": packed.version,
                    "archive": packed.archive.display().to_string(),
                    "size": packed.size,
                    "sha256": packed.sha256,
                    "entry": entry,
                });
                return Output::ok(format!("{body}\n"));
            }
            Output::ok(format!(
                "packed {} v{} to {} ({} bytes)\nsha256: {}\nindex entry:\n{}\n",
                packed.name,
                packed.version,
                packed.archive.display(),
                packed.size,
                packed.sha256,
                serde_json::to_string_pretty(&entry).unwrap_or_default()
            ))
        }
        Err(err) => Output::error(format!("tipple plugins: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "tipple-pack-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn write_plugin(dir: &Path, manifest: &str, files: &[(&str, &str)]) {
        fs::create_dir_all(dir).unwrap();
        fs::write(dir.join(tipple_config::MANIFEST_FILE), manifest).unwrap();
        for (name, content) in files {
            let path = dir.join(name);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&path, content).unwrap();
        }
    }

    const SAMPLE_MANIFEST: &str = "name = \"demo\"\nversion = \"1.0.0\"\ndescription = \"demo plugin\"\nskills = \"skills\"\n\n[[hooks]]\nevent = \"pre_tool_use\"\ncommand = \"hooks/check.sh\"\n";

    #[test]
    fn validates_a_plugin_directory() {
        let root = temp_root("validate");
        let dir = root.join("demo");
        write_plugin(
            &dir,
            SAMPLE_MANIFEST,
            &[
                ("hooks/check.sh", "#!/bin/sh\n"),
                ("skills/review/SKILL.md", "# review\n"),
            ],
        );
        let validation = validate_plugin_dir(&dir).unwrap();
        assert_eq!(validation.name, "demo");
        assert_eq!(validation.version, "1.0.0");
        assert_eq!(validation.hooks, 1);
        assert_eq!(validation.tools, 0);
        assert!(validation.skills.unwrap().is_dir());
        let json = validate_plugin(&dir, true);
        assert_eq!(json.code, 0);
        assert!(json.stdout.contains("\"valid\":true"), "{}", json.stdout);
        let text = validate_plugin(&dir, false);
        assert!(
            text.stdout.contains("plugin demo v1.0.0 is valid"),
            "{}",
            text.stdout
        );
        let missing_script = root.join("broken");
        write_plugin(
            &missing_script,
            "name = \"broken\"\nversion = \"1.0.0\"\n\n[[hooks]]\nevent = \"agent_stop\"\ncommand = \"hooks/missing.sh\"\n",
            &[],
        );
        let err = validate_plugin_dir(&missing_script).unwrap_err();
        assert!(err.contains("does not exist in the plugin"), "{err}");
        let missing_manifest = root.join("empty");
        fs::create_dir_all(&missing_manifest).unwrap();
        let err = validate_plugin_dir(&missing_manifest).unwrap_err();
        assert!(err.contains(".tipple-plugin.toml"), "{err}");
        let failed = validate_plugin(&missing_script, false);
        assert_eq!(failed.code, 1);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn packs_a_plugin_and_reports_its_sha256() {
        let root = temp_root("pack");
        let dir = root.join("demo");
        write_plugin(
            &dir,
            SAMPLE_MANIFEST,
            &[
                ("hooks/check.sh", "#!/bin/sh\n"),
                ("skills/review/SKILL.md", "# review\n"),
                (".git/HEAD", "ref: refs/heads/main\n"),
            ],
        );
        let out = root.join("out").join("demo-1.0.0.tar.gz");
        let packed = pack_plugin_dir(&dir, Some(&out)).unwrap();
        assert_eq!(packed.archive, out);
        assert_eq!(packed.name, "demo");
        assert_eq!(packed.version, "1.0.0");
        let bytes = fs::read(&out).unwrap();
        assert_eq!(packed.sha256, tipple_updater::sha256_hex(&bytes));
        assert_eq!(packed.size, bytes.len() as u64);
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(&bytes[..]));
        let mut names: Vec<String> = archive
            .entries()
            .unwrap()
            .map(|entry| entry.unwrap().path().unwrap().to_string_lossy().to_string())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                ".tipple-plugin.toml".to_string(),
                "hooks/check.sh".to_string(),
                "skills/review/SKILL.md".to_string(),
            ]
        );
        let entry = index_entry(&packed);
        assert_eq!(entry["kind"], "plugin");
        assert_eq!(entry["name"], "demo");
        assert_eq!(entry["sha256"], packed.sha256);
        let json = pack_plugin(&dir, Some(&out), true);
        assert_eq!(json.code, 0);
        assert!(json.stdout.contains("\"entry\":"), "{}", json.stdout);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn names_the_default_archive_after_the_plugin_and_version() {
        assert_eq!(default_archive_name("demo", "1.0.0"), "demo-1.0.0.tar.gz");
        let root = temp_root("default-name");
        let dir = root.join("demo");
        write_plugin(&dir, SAMPLE_MANIFEST, &[("hooks/check.sh", "#!/bin/sh\n")]);
        let packed = pack_plugin(&dir, None, false);
        assert_eq!(packed.code, 0, "{}", packed.stderr);
        assert!(
            packed.stdout.contains("demo-1.0.0.tar.gz"),
            "{}",
            packed.stdout
        );
        let _ = fs::remove_file("demo-1.0.0.tar.gz");
        let _ = fs::remove_dir_all(&root);
    }
}
