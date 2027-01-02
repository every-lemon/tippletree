use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tar::Archive;

use crate::apply::FileSystem;
use crate::UpdateError;

pub const STAGED_BINARY: &str = "tipple.staged";
pub const CHECKSUMS_FILE: &str = "checksums.txt";
pub const MANIFEST_FILE: &str = "manifest.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagingPaths {
    pub dir: PathBuf,
    pub binary: PathBuf,
    pub checksums: PathBuf,
    pub manifest: PathBuf,
}

pub fn staging_paths(dir: &Path) -> StagingPaths {
    StagingPaths {
        dir: dir.to_path_buf(),
        binary: dir.join(STAGED_BINARY),
        checksums: dir.join(CHECKSUMS_FILE),
        manifest: dir.join(MANIFEST_FILE),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StagingManifest {
    pub version: String,
    pub tag: String,
    pub asset_name: String,
    pub sha256: String,
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn verify_sha256(bytes: &[u8], expected_hex: &str) -> Result<String, UpdateError> {
    let actual = sha256_hex(bytes);
    let expected = expected_hex.trim().to_ascii_lowercase();
    if actual != expected {
        return Err(UpdateError::ChecksumMismatch { expected, actual });
    }
    Ok(actual)
}

pub fn stage(
    fs: &dyn FileSystem,
    dir: &Path,
    manifest: &StagingManifest,
    binary_bytes: &[u8],
    checksums_text: &str,
) -> Result<StagingPaths, UpdateError> {
    cleanup_staging(fs, dir);
    let paths = staging_paths(dir);
    fs.create_dir_all(&paths.dir)?;
    fs.write(&paths.checksums, checksums_text.as_bytes())?;
    fs.write(&paths.binary, binary_bytes)?;
    fs.set_executable(&paths.binary)?;
    let manifest_json = serde_json::to_string_pretty(manifest)
        .map_err(|err| UpdateError::Parse(err.to_string()))?;
    fs.write(&paths.manifest, manifest_json.as_bytes())?;
    Ok(paths)
}

pub fn read_manifest(fs: &dyn FileSystem, dir: &Path) -> Result<StagingManifest, UpdateError> {
    let paths = staging_paths(dir);
    let bytes = fs.read(&paths.manifest)?;
    serde_json::from_slice(&bytes).map_err(|err| UpdateError::Parse(err.to_string()))
}

pub fn is_archive(asset_name: &str) -> bool {
    let lower = asset_name.to_ascii_lowercase();
    lower.ends_with(".tar.gz") || lower.ends_with(".tgz") || lower.ends_with(".zip")
}

fn is_binary_name(name: &str) -> bool {
    name == "tipple" || name == "tipple.exe"
}

const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;

pub fn extract_binary(asset_name: &str, bytes: &[u8]) -> Result<Vec<u8>, UpdateError> {
    let lower = asset_name.to_ascii_lowercase();
    if lower.ends_with(".zip") {
        return extract_zip_binary(asset_name, bytes);
    }
    if !lower.ends_with(".tar.gz") && !lower.ends_with(".tgz") {
        if lower.ends_with(".tar.xz")
            || lower.ends_with(".tar.bz2")
            || lower.ends_with(".tar.zst")
            || lower.ends_with(".xz")
            || lower.ends_with(".bz2")
            || lower.ends_with(".7z")
        {
            return Err(UpdateError::Parse(format!(
                "archive {asset_name} is not a format the updater can unpack"
            )));
        }
        return Ok(bytes.to_vec());
    }
    let decoder = GzDecoder::new(bytes);
    let mut archive = Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|err| UpdateError::Parse(format!("bad archive: {err}")))?;
    for entry in entries {
        let mut entry =
            entry.map_err(|err| UpdateError::Parse(format!("bad archive entry: {err}")))?;
        let path = entry
            .path()
            .map_err(|err| UpdateError::Parse(format!("bad archive path: {err}")))?
            .to_path_buf();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if is_binary_name(name) {
            if !entry.header().entry_type().is_file() {
                continue;
            }
            if entry.size() > MAX_ARCHIVE_BYTES {
                return Err(UpdateError::Parse(format!(
                    "archive entry exceeds the {MAX_ARCHIVE_BYTES} byte limit"
                )));
            }
            let mut content = Vec::new();
            entry
                .read_to_end(&mut content)
                .map_err(|err| UpdateError::Parse(format!("read archive entry: {err}")))?;
            return Ok(content);
        }
    }
    Err(UpdateError::MissingAsset(format!(
        "archive {asset_name} does not contain a tipple binary"
    )))
}

fn extract_zip_binary(asset_name: &str, bytes: &[u8]) -> Result<Vec<u8>, UpdateError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|err| UpdateError::Parse(format!("bad zip archive: {err}")))?;
    for index in 0..archive.len() {
        let mut file = archive
            .by_index(index)
            .map_err(|err| UpdateError::Parse(format!("bad zip entry: {err}")))?;
        if file.is_dir() {
            continue;
        }
        let name = file
            .enclosed_name()
            .and_then(|path| path.file_name().map(|name| name.to_owned()))
            .and_then(|name| name.into_string().ok())
            .unwrap_or_default();
        if !is_binary_name(&name) {
            continue;
        }
        if file
            .unix_mode()
            .map(|mode| mode & 0o170000 == 0o120000)
            .unwrap_or(false)
        {
            continue;
        }
        if file.size() > MAX_ARCHIVE_BYTES {
            return Err(UpdateError::Parse(format!(
                "archive entry exceeds the {MAX_ARCHIVE_BYTES} byte limit"
            )));
        }
        let mut content = Vec::new();
        file.read_to_end(&mut content)
            .map_err(|err| UpdateError::Parse(format!("read zip entry: {err}")))?;
        return Ok(content);
    }
    Err(UpdateError::MissingAsset(format!(
        "archive {asset_name} does not contain a tipple binary"
    )))
}

pub fn cleanup_staging(fs: &dyn FileSystem, dir: &Path) {
    let _ = fs.remove_dir_all(dir);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apply::RealFs;

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex(b"").len(), 64);
    }

    #[test]
    fn verify_detects_mismatch() {
        let hash = sha256_hex(b"payload");
        assert_eq!(verify_sha256(b"payload", &hash).unwrap(), hash);
        let err = verify_sha256(b"tampered", &hash).unwrap_err();
        assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
    }

    #[test]
    fn extract_binary_from_tar_gz() {
        let archive = test_archive(&[("tipple", b"binary-payload"), ("LICENSE", b"mit")]);
        let extracted = extract_binary("tipple-linux-x86_64.tar.gz", &archive).unwrap();
        assert_eq!(extracted, b"binary-payload");
        let passthrough = extract_binary("tipple-linux-x86_64", b"raw").unwrap();
        assert_eq!(passthrough, b"raw");
    }

    #[test]
    fn extract_binary_errors_when_entry_missing() {
        let archive = test_archive(&[("README.md", b"docs")]);
        let err = extract_binary("tipple-linux-x86_64.tar.gz", &archive).unwrap_err();
        assert!(matches!(err, UpdateError::MissingAsset(_)));
        assert!(!is_archive("tipple-linux-x86_64"));
        assert!(is_archive("tipple-linux-x86_64.TAR.GZ"));
        assert!(is_archive("tipple-windows-x86_64.zip"));
    }

    #[test]
    fn extract_binary_rejects_archives_it_cannot_unpack() {
        let err = extract_binary("tipple-linux-x86_64.tar.xz", b"xz-bytes").unwrap_err();
        assert!(matches!(err, UpdateError::Parse(_)), "{err}");
    }

    #[test]
    fn extract_binary_from_windows_zip() {
        let archive = test_zip(&[
            ("LICENSE", b"mit"),
            ("tipple.exe", b"windows-payload"),
            ("README.md", b"docs"),
        ]);
        let extracted = extract_binary("tipple-windows-x86_64.zip", &archive).unwrap();
        assert_eq!(extracted, b"windows-payload");
        let missing = test_zip(&[("README.md", b"docs")]);
        let err = extract_binary("tipple-windows-x86_64.zip", &missing).unwrap_err();
        assert!(matches!(err, UpdateError::MissingAsset(_)));
        let corrupt = extract_binary("tipple-windows-x86_64.zip", b"not a zip").unwrap_err();
        assert!(matches!(corrupt, UpdateError::Parse(_)));
    }

    fn test_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use std::io::Write;
        use zip::write::SimpleFileOptions;
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn extract_binary_skips_entries_that_are_not_regular_files() {
        let only_link = test_symlink_archive(None);
        let err = extract_binary("tipple-linux-x86_64.tar.gz", &only_link).unwrap_err();
        assert!(matches!(err, UpdateError::MissingAsset(_)), "{err}");
        let link_then_file = test_symlink_archive(Some(b"binary-payload"));
        let extracted = extract_binary("tipple-linux-x86_64.tar.gz", &link_then_file).unwrap();
        assert_eq!(extracted, b"binary-payload");
    }

    #[test]
    fn extract_binary_rejects_an_oversized_entry() {
        let archive = oversized_archive();
        let err = extract_binary("tipple-linux-x86_64.tar.gz", &archive).unwrap_err();
        assert!(err.to_string().contains("exceeds"), "{err}");
    }

    fn test_symlink_archive(file: Option<&[u8]>) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        let mut builder = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_path("tipple").unwrap();
        header.set_link_name("elsewhere").unwrap();
        header.set_cksum();
        builder.append(&header, std::io::empty()).unwrap();
        if let Some(content) = file {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, "tipple", content).unwrap();
        }
        let tar_bytes = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut encoder, &tar_bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn test_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        let mut builder = tar::Builder::new(Vec::new());
        for (name, content) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, *name, *content).unwrap();
        }
        let tar_bytes = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut encoder, &tar_bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn extract_binary_skips_non_file_entries() {
        let symlink_only = symlink_archive(&[]);
        let err = extract_binary("tipple-linux-x86_64.tar.gz", &symlink_only).unwrap_err();
        assert!(matches!(err, UpdateError::MissingAsset(_)));
        let with_binary = symlink_archive(&[("tipple", b"binary-payload")]);
        let extracted = extract_binary("tipple-linux-x86_64.tar.gz", &with_binary).unwrap();
        assert_eq!(extracted, b"binary-payload");
    }

    fn symlink_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        let mut builder = tar::Builder::new(Vec::new());
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        link.set_mode(0o777);
        link.set_link_name("/bin/sh").unwrap();
        link.set_cksum();
        builder
            .append_data(&mut link, "tipple", std::io::empty())
            .unwrap();
        for (name, content) in entries {
            let mut header = tar::Header::new_gnu();
            header.set_size(content.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder.append_data(&mut header, *name, *content).unwrap();
        }
        let tar_bytes = builder.into_inner().unwrap();
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut encoder, &tar_bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn oversized_archive() -> Vec<u8> {
        use flate2::write::GzEncoder;
        use flate2::Compression;
        let mut header = tar::Header::new_gnu();
        header.set_size(MAX_ARCHIVE_BYTES + 1);
        header.set_mode(0o755);
        header.set_entry_type(tar::EntryType::Regular);
        header.set_path("tipple").unwrap();
        header.set_cksum();
        let mut tar_bytes = header.as_bytes().to_vec();
        tar_bytes.extend_from_slice(&[0u8; 1024]);
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        std::io::Write::write_all(&mut encoder, &tar_bytes).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn staging_lays_out_files_and_manifest() {
        let dir = std::env::temp_dir().join(format!("tipple-staging-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fs = RealFs;
        let manifest = StagingManifest {
            version: "0.0.2".to_string(),
            tag: "v0.0.2".to_string(),
            asset_name: "tipple-linux-x86_64.tar.gz".to_string(),
            sha256: sha256_hex(b"binary-bytes"),
        };
        let paths = stage(&fs, &dir, &manifest, b"binary-bytes", "checksums").unwrap();
        assert!(paths.dir.is_dir());
        assert_eq!(std::fs::read(&paths.binary).unwrap(), b"binary-bytes");
        assert_eq!(
            std::fs::read_to_string(&paths.checksums).unwrap(),
            "checksums"
        );
        let loaded = read_manifest(&fs, &dir).unwrap();
        assert_eq!(loaded, manifest);
        cleanup_staging(&fs, &dir);
        assert!(!paths.dir.exists());
    }

    #[test]
    fn stage_clears_an_abandoned_staging_directory() {
        let dir = std::env::temp_dir().join(format!("tipple-staging-stale-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tipple.staged"), b"stale-binary").unwrap();
        std::fs::write(dir.join("manifest.json"), b"{\"stale\":true}").unwrap();
        std::fs::write(dir.join("stray.txt"), b"junk").unwrap();
        let fs = RealFs;
        let manifest = StagingManifest {
            version: "0.0.3".to_string(),
            tag: "v0.0.3".to_string(),
            asset_name: "tipple-linux-x86_64.tar.gz".to_string(),
            sha256: sha256_hex(b"fresh-binary"),
        };
        let paths = stage(&fs, &dir, &manifest, b"fresh-binary", "checksums").unwrap();
        assert_eq!(std::fs::read(&paths.binary).unwrap(), b"fresh-binary");
        assert_eq!(read_manifest(&fs, &dir).unwrap(), manifest);
        assert!(!dir.join("stray.txt").exists());
        cleanup_staging(&fs, &dir);
    }
}
