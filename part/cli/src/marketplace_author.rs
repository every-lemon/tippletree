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
    pub hook_count: usize,
    pub tool_count: usize,
    pub skills_dir: Option<PathBuf>,
    pub warnings: Vec<String>,
}

pub fn validate_plugin_dir(dir: &Path) -> Result<PluginValidation, Vec<String>> {
    if !dir.is_dir() {
        return Err(vec![format!("{} is not a directory", dir.display())]);
    }
    let manifest = match find_manifest(dir) {
        Ok(manifest) => manifest,
        Err(err) => return Err(vec![err]),
    };
    let mut errors = Vec::new();
    for hook in &manifest.hooks {
        match tipple_config::safe_relative_path("hook command", &hook.command) {
            Ok(relative) => {
                let path = dir.join(&relative);
                if !path.is_file() {
                    errors.push(format!(
                        "hook `{}` command `{}` does not exist",
                        hook.event, hook.command
                    ));
                }
            }
            Err(err) => errors.push(err),
        }
    }
    for tool in &manifest.tools {
        match tipple_config::safe_relative_path("wasm", &tool.wasm) {
            Ok(relative) => {
                let path = dir.join(&relative);
                if !path.is_file() {
                    errors.push(format!(
                        "tool `{}` wasm module `{}` does not exist",
                        tool.name, tool.wasm
                    ));
                }
            }
            Err(err) => errors.push(err),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut warnings = Vec::new();
    if manifest.description.trim().is_empty() {
        warnings.push(
            "manifest has no description; the marketplace index entry will read empty".to_string(),
        );
    }
    if manifest.skills.is_none() && manifest.hooks.is_empty() && manifest.tools.is_empty() {
        warnings.push("plugin contributes no skills, hooks, or tools".to_string());
    }
    let skills_dir = match manifest.skills_dir(dir) {
        Some(Ok(path)) => Some(path),
        Some(Err(err)) => return Err(vec![err]),
        None => None,
    };
    Ok(PluginValidation {
        name: manifest.name,
        version: manifest.version,
        description: manifest.description,
        hook_count: manifest.hooks.len(),
        tool_count: manifest.tools.len(),
        skills_dir,
        warnings,
    })
}

pub fn format_validation(validation: &PluginValidation) -> String {
    let mut out = format!(
        "plugin {} v{} is valid ({} hooks, {} tools{})\n",
        validation.name,
        validation.version,
        validation.hook_count,
        validation.tool_count,
        validation
            .skills_dir
            .as_ref()
            .map(|dir| format!(", skills at {}", dir.display()))
            .unwrap_or_default()
    );
    for warning in &validation.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    out
}

fn collect_files(root: &Path, prefix: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries =
        fs::read_dir(root).map_err(|err| format!("cannot read {}: {err}", root.display()))?;
    let mut names: Vec<PathBuf> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| format!("cannot read {}: {err}", root.display()))?;
        names.push(entry.path());
    }
    names.sort();
    for path in names {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        if name == ".git" || name == "target" || name == ".DS_Store" {
            continue;
        }
        let meta = fs::symlink_metadata(&path)
            .map_err(|err| format!("cannot inspect {}: {err}", path.display()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let relative = prefix.join(&name);
        if meta.is_dir() {
            collect_files(&path, &relative, out)?;
        } else if meta.is_file() {
            out.push(relative);
        }
    }
    Ok(())
}

pub fn pack_plugin_dir(dir: &Path, dest: &Path) -> Result<(PluginValidation, String), Vec<String>> {
    let validation = validate_plugin_dir(dir)?;
    let prefix = format!("{}-{}", validation.name, validation.version);
    let mut files = Vec::new();
    if let Err(err) = collect_files(dir, Path::new(&prefix), &mut files) {
        return Err(vec![err]);
    }
    let mut builder = tar::Builder::new(Vec::new());
    for relative in &files {
        let source = dir.join(relative.strip_prefix(&prefix).unwrap_or(relative));
        let bytes = match fs::read(&source) {
            Ok(bytes) => bytes,
            Err(err) => return Err(vec![format!("cannot read {}: {err}", source.display())]),
        };
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(0);
        header.set_cksum();
        if let Err(err) = builder.append_data(&mut header, relative, bytes.as_slice()) {
            return Err(vec![format!("cannot add {}: {err}", relative.display())]);
        }
    }
    let tar_bytes = match builder.into_inner() {
        Ok(bytes) => bytes,
        Err(err) => return Err(vec![format!("cannot finish archive: {err}")]),
    };
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    if let Err(err) = encoder.write_all(&tar_bytes) {
        return Err(vec![format!("cannot compress archive: {err}")]);
    }
    let compressed = match encoder.finish() {
        Ok(bytes) => bytes,
        Err(err) => return Err(vec![format!("cannot compress archive: {err}")]),
    };
    let hash = tipple_updater::sha256_hex(&compressed);
    if let Some(parent) = dest.parent() {
        if let Err(err) = fs::create_dir_all(parent) {
            return Err(vec![format!("cannot create {}: {err}", parent.display())]);
        }
    }
    if let Err(err) = fs::write(dest, &compressed) {
        return Err(vec![format!("cannot write {}: {err}", dest.display())]);
    }
    Ok((validation, hash))
}

pub fn format_pack(validation: &PluginValidation, archive: &Path, hash: &str) -> String {
    let entry = serde_json::json!({
        "name": validation.name,
        "kind": "plugin",
        "version": validation.version,
        "description": validation.description,
        "source": format!("https://example.test/{}", archive.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default()),
        "sha256": hash,
        "tags": [],
    });
    let mut out = format!(
        "wrote {} ({})\nsha256 {}\nindex entry:\n{}\n",
        archive.display(),
        archive
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default(),
        hash,
        serde_json::to_string_pretty(&entry).unwrap_or_default()
    );
    for warning in &validation.warnings {
        out.push_str(&format!("warning: {warning}\n"));
    }
    out
}

pub fn plugins_validate(dir: &str, json: bool) -> Output {
    let path = PathBuf::from(dir);
    match validate_plugin_dir(&path) {
        Ok(validation) => {
            if json {
                let body = serde_json::json!({
                    "name": validation.name,
                    "version": validation.version,
                    "description": validation.description,
                    "hooks": validation.hook_count,
                    "tools": validation.tool_count,
                    "skills_dir": validation.skills_dir.as_ref().map(|dir| dir.display().to_string()),
                    "warnings": validation.warnings,
                });
                return Output::ok(format!("{body}\n"));
            }
            Output::ok(format_validation(&validation))
        }
        Err(errors) => Output::error(format!(
            "tipple plugins: {}",
            errors
                .iter()
                .map(|err| format!("{err}\n"))
                .collect::<String>()
        )),
    }
}

pub fn plugins_pack(dir: &str, output: Option<&str>, json: bool) -> Output {
    let path = PathBuf::from(dir);
    let manifest: PluginManifest = match find_manifest(&path) {
        Ok(manifest) => manifest,
        Err(err) => return Output::error(format!("tipple plugins: {err}\n")),
    };
    let dest = match output {
        Some(output) => PathBuf::from(output),
        None => PathBuf::from(format!("{}-{}.tar.gz", manifest.name, manifest.version)),
    };
    match pack_plugin_dir(&path, &dest) {
        Ok((validation, hash)) => {
            if json {
                let body = serde_json::json!({
                    "name": validation.name,
                    "version": validation.version,
                    "archive": dest.display().to_string(),
                    "sha256": hash,
                });
                return Output::ok(format!("{body}\n"));
            }
            Output::ok(format_pack(&validation, &dest, &hash))
        }
        Err(errors) => Output::error(format!(
            "tipple plugins: {}",
            errors
                .iter()
                .map(|err| format!("{err}\n"))
                .collect::<String>()
        )),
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
        let path = std::env::temp_dir().join(format!(
            "tipple-author-test-{label}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn plugin_dir(root: &Path, name: &str, manifest: &str) -> PathBuf {
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(".tipple-plugin.toml"), manifest).unwrap();
        dir
    }

    #[test]
    fn validates_a_plugin_directory_with_skills_and_hooks() {
        let root = temp_root("valid");
        let dir = plugin_dir(
            &root,
            "rust-review",
            "name = \"rust-review\"\nversion = \"1.0.0\"\ndescription = \"Review Rust diffs\"\nskills = \"skills\"\n\n[[hooks]]\nevent = \"pre_tool_use\"\ncommand = \"hooks/check.sh\"\n",
        );
        fs::create_dir_all(dir.join("skills")).unwrap();
        fs::write(dir.join("skills").join("SKILL.md"), "# skill\n").unwrap();
        fs::create_dir_all(dir.join("hooks")).unwrap();
        fs::write(dir.join("hooks").join("check.sh"), "#!/bin/sh\necho ok\n").unwrap();
        let validation = validate_plugin_dir(&dir).unwrap();
        assert_eq!(validation.name, "rust-review");
        assert_eq!(validation.version, "1.0.0");
        assert_eq!(validation.hook_count, 1);
        assert_eq!(validation.skills_dir, Some(dir.join("skills")));
        assert!(validation.warnings.is_empty(), "{:?}", validation.warnings);
        let text = format_validation(&validation);
        assert!(
            text.starts_with("plugin rust-review v1.0.0 is valid (1 hooks, 0 tools"),
            "{text}"
        );
        assert!(text.contains("skills at"), "{text}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn reports_missing_hooks_scripts_and_missing_directories() {
        let root = temp_root("invalid");
        let dir = plugin_dir(
            &root,
            "broken",
            "name = \"broken\"\nversion = \"1.0.0\"\ndescription = \"\"\n\n[[hooks]]\nevent = \"pre_tool_use\"\ncommand = \"hooks/missing.sh\"\n",
        );
        let errors = validate_plugin_dir(&dir).unwrap_err();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("hook `pre_tool_use` command `hooks/missing.sh` does not exist"),
            "{errors:?}"
        );
        let missing = validate_plugin_dir(&root.join("nope")).unwrap_err();
        assert!(missing[0].contains("is not a directory"));
        let bad = plugin_dir(
            &root,
            "badmanifest",
            "name = \"bad manifest\"\nversion = \"\"\n",
        );
        let errors = validate_plugin_dir(&bad).unwrap_err();
        assert!(errors[0].contains("plugin"), "{errors:?}");
        let quiet = plugin_dir(&root, "quiet", "name = \"quiet\"\nversion = \"0.1.0\"\n");
        let validation = validate_plugin_dir(&quiet).unwrap();
        assert_eq!(validation.warnings.len(), 2, "{:?}", validation.warnings);
        assert!(format_validation(&validation).contains("warning:"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn packs_a_plugin_into_a_reproducible_archive() {
        let root = temp_root("pack");
        let dir = plugin_dir(
            &root,
            "packer",
            "name = \"packer\"\nversion = \"0.2.0\"\ndescription = \"Pack me\"\nskills = \"skills\"\n",
        );
        fs::create_dir_all(dir.join("skills")).unwrap();
        fs::write(dir.join("skills").join("SKILL.md"), "# skill\n").unwrap();
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let first = root.join("packer-0.2.0.tar.gz");
        let (validation, hash) = pack_plugin_dir(&dir, &first).unwrap();
        assert_eq!(validation.name, "packer");
        assert_eq!(validation.version, "0.2.0");
        assert_eq!(hash, tipple_updater::sha256_hex(&fs::read(&first).unwrap()));
        let text = format_pack(&validation, &first, &hash);
        assert!(text.contains("sha256 "), "{text}");
        assert!(text.contains("\"name\": \"packer\""), "{text}");
        assert!(text.contains("\"version\": \"0.2.0\""), "{text}");
        let second = root.join("again.tar.gz");
        let (_, hash_again) = pack_plugin_dir(&dir, &second).unwrap();
        assert_eq!(hash, hash_again, "packing twice should be reproducible");
        let unpacked = root.join("unpacked");
        fs::create_dir_all(&unpacked).unwrap();
        super::super::marketplace_install::unpack_archive(
            &fs::read(&first).unwrap(),
            &unpacked,
            true,
        )
        .unwrap();
        assert!(unpacked
            .join("packer-0.2.0")
            .join(".tipple-plugin.toml")
            .is_file());
        assert!(unpacked
            .join("packer-0.2.0")
            .join("skills")
            .join("SKILL.md")
            .is_file());
        assert!(!unpacked.join("packer-0.2.0").join(".git").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
