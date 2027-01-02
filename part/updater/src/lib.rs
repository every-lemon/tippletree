pub mod apply;
pub mod release;
pub mod staging;
pub mod version;

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

pub use apply::{
    apply_main, format_apply_args, parse_apply_args, recover_interrupted_update,
    recover_on_startup, restore_installed_backup, verify_main, ApplyRequest, FileSystem, RealFs,
    APPLY_FLAG, RECOVERY_GUARD_ENV, VERIFY_FLAG,
};
pub use release::{
    evaluate_release, host_platform, parse_checksum_file, select_binary_asset,
    select_binary_asset_for, select_checksum_asset, select_checksum_asset_for, GitHubClient,
    LocalReleaseClient, Release, ReleaseAsset, ReleaseClient, UpdateCandidate, LATEST_RELEASE_URL,
    REPO,
};
pub use staging::{
    cleanup_staging, extract_binary, is_archive, sha256_hex, stage, staging_paths, verify_sha256,
    StagingManifest,
};
pub use version::Version;

pub const DEFAULT_CHANNEL: &str = "stable";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateChannel {
    Stable,
    Beta,
    Nightly,
}

impl UpdateChannel {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "stable" | "" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            "nightly" => Some(Self::Nightly),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
            Self::Nightly => "nightly",
        }
    }
}

impl fmt::Display for UpdateChannel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

pub fn current_version() -> &'static str {
    tipple_core::VERSION
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    Network(String),
    Http { status: u16, message: String },
    Parse(String),
    MissingAsset(String),
    ChecksumMismatch { expected: String, actual: String },
    InvalidVersion(String),
    Io(String),
    Verify(String),
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(message) => write!(f, "network error: {message}"),
            Self::Http { status, message } => write!(f, "http {status}: {message}"),
            Self::Parse(message) => write!(f, "parse error: {message}"),
            Self::MissingAsset(message) => write!(f, "missing release asset: {message}"),
            Self::ChecksumMismatch { expected, actual } => {
                write!(f, "checksum mismatch: expected {expected}, got {actual}")
            }
            Self::InvalidVersion(version) => write!(f, "invalid version: {version}"),
            Self::Io(message) => write!(f, "io error: {message}"),
            Self::Verify(message) => write!(f, "verification failed: {message}"),
        }
    }
}

impl std::error::Error for UpdateError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyRequest {
    pub target: PathBuf,
    pub backup: PathBuf,
    pub staging_dir: PathBuf,
}

pub fn format_verify_args(request: &VerifyRequest) -> Vec<String> {
    vec![
        VERIFY_FLAG.to_string(),
        "--target".to_string(),
        request.target.display().to_string(),
        "--backup".to_string(),
        request.backup.display().to_string(),
        "--staging".to_string(),
        request.staging_dir.display().to_string(),
    ]
}

pub fn backup_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "tipple".to_string());
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    parent.join(format!("{name}.backup"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrepareOutcome {
    UpToDate { current: String },
    Available(UpdateCandidate),
    Staged(ApplyRequest),
}

pub async fn prepare_update<C: ReleaseClient + ?Sized + Sync>(
    client: &C,
    current_version: &str,
    check_only: bool,
    installed: &Path,
    staging_dir: &Path,
    out: &mut dyn Write,
) -> Result<PrepareOutcome, UpdateError> {
    prepare_update_for_channel(
        client,
        current_version,
        UpdateChannel::Stable,
        check_only,
        installed,
        staging_dir,
        out,
    )
    .await
}

pub async fn prepare_update_for_channel<C: ReleaseClient + ?Sized + Sync>(
    client: &C,
    current_version: &str,
    channel: UpdateChannel,
    check_only: bool,
    installed: &Path,
    staging_dir: &Path,
    out: &mut dyn Write,
) -> Result<PrepareOutcome, UpdateError> {
    let _ = writeln!(out, "checking GitHub releases for {REPO} ({channel})");
    let _ = out.flush();
    let release = client
        .latest_release_for(channel)
        .await?
        .filter(|release| channel.accepts(release))
        .ok_or_else(|| UpdateError::MissingAsset(format!("no {channel} release published")))?;
    let candidate = match evaluate_release(&release, current_version)? {
        Some(candidate) => candidate,
        None => {
            let _ = writeln!(out, "tippletree {} is up to date", current_version);
            return Ok(PrepareOutcome::UpToDate {
                current: current_version.to_string(),
            });
        }
    };
    let _ = writeln!(
        out,
        "update available: {} (current {})",
        candidate.tag, current_version
    );
    if check_only {
        let _ = writeln!(
            out,
            "asset: {} ({})",
            candidate.asset.name, candidate.asset.browser_download_url
        );
        let _ = writeln!(out, "run `tipple update` to download and install");
        return Ok(PrepareOutcome::Available(candidate));
    }
    let _ = writeln!(out, "downloading {}", candidate.checksum_asset.name);
    let checksums_text = client
        .download(&candidate.checksum_asset.browser_download_url)
        .await?;
    let checksums_text = String::from_utf8_lossy(&checksums_text).into_owned();
    let expected =
        parse_checksum_file(&checksums_text, &candidate.asset.name).ok_or_else(|| {
            UpdateError::MissingAsset(format!(
                "no checksum entry for {} in {}",
                candidate.asset.name, candidate.checksum_asset.name
            ))
        })?;
    let _ = writeln!(out, "downloading {}", candidate.asset.name);
    let downloaded = client
        .download(&candidate.asset.browser_download_url)
        .await?;
    let _ = writeln!(out, "verifying sha256");
    verify_sha256(&downloaded, &expected)?;
    let binary = extract_binary(&candidate.asset.name, &downloaded)?;
    let staged_sha256 = sha256_hex(&binary);
    let manifest = StagingManifest {
        version: candidate.version.to_string(),
        tag: candidate.tag.clone(),
        asset_name: candidate.asset.name.clone(),
        sha256: staged_sha256,
    };
    let fs = RealFs;
    let paths = stage(&fs, staging_dir, &manifest, &binary, &checksums_text)?;
    let _ = writeln!(out, "staged at {}", paths.binary.display());
    Ok(PrepareOutcome::Staged(ApplyRequest {
        target: installed.to_path_buf(),
        staged: paths.binary,
        backup: backup_path(installed),
        staging_dir: staging_dir.to_path_buf(),
    }))
}

pub fn run_apply(request: &ApplyRequest) -> Result<std::process::ExitStatus, UpdateError> {
    std::process::Command::new(&request.target)
        .args(format_apply_args(request))
        .status()
        .map_err(|err| UpdateError::Io(format!("failed to launch updater: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    type FakeDownloads = Mutex<Vec<(String, Result<Vec<u8>, UpdateError>)>>;

    struct FakeClient {
        release: Release,
        downloads: FakeDownloads,
    }

    impl FakeClient {
        fn new(release: Release, checksums: String, binary: Vec<u8>) -> Self {
            let checksum_url = release.assets[1].browser_download_url.clone();
            let binary_url = release.assets[0].browser_download_url.clone();
            Self {
                release,
                downloads: Mutex::new(vec![
                    (checksum_url, Ok(checksums.into_bytes())),
                    (binary_url, Ok(binary)),
                ]),
            }
        }
    }

    #[async_trait::async_trait]
    impl ReleaseClient for FakeClient {
        async fn latest_release(&self) -> Result<Release, UpdateError> {
            Ok(self.release.clone())
        }

        async fn download(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
            let downloads = self.downloads.lock().unwrap();
            let Some((_, result)) = downloads.iter().find(|(candidate, _)| candidate == url) else {
                return Err(UpdateError::Network(format!("unexpected download {url}")));
            };
            result.clone()
        }
    }

    fn release_fixture(tag: &str) -> Release {
        Release {
            tag_name: tag.to_string(),
            assets: vec![
                ReleaseAsset {
                    name: "tipple-linux-x86_64.tar.gz".to_string(),
                    browser_download_url: "https://example.test/binary".to_string(),
                },
                ReleaseAsset {
                    name: "tipple-linux-x86_64.tar.gz.sha256".to_string(),
                    browser_download_url: "https://example.test/checksum".to_string(),
                },
            ],
            html_url: "https://example.test/release".to_string(),
            body: String::new(),
            prerelease: tag.contains('-'),
            draft: false,
        }
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tipple-updater-{label}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn beta_channel_selects_beta_release() {
        let hash = sha256_hex(b"new-binary");
        let client = FakeClient::new(
            release_fixture("v0.0.2-beta.1"),
            format!("{hash}  tipple-linux-x86_64.tar.gz\n"),
            b"new-binary".to_vec(),
        );
        let mut out: Vec<u8> = Vec::new();
        let dir = temp_dir("beta-channel");
        let stable = block_on(prepare_update_for_channel(
            &client,
            "0.0.1",
            UpdateChannel::Stable,
            true,
            Path::new("/bin/tipple"),
            &dir,
            &mut out,
        ));
        assert!(stable.is_err());
        let beta = block_on(prepare_update_for_channel(
            &client,
            "0.0.1",
            UpdateChannel::Beta,
            true,
            Path::new("/bin/tipple"),
            &dir,
            &mut out,
        ))
        .unwrap();
        assert!(matches!(beta, PrepareOutcome::Available(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    struct UnfilteredClient {
        release: Release,
    }

    #[async_trait::async_trait]
    impl ReleaseClient for UnfilteredClient {
        async fn latest_release(&self) -> Result<Release, UpdateError> {
            Ok(self.release.clone())
        }

        async fn latest_release_for(
            &self,
            _channel: UpdateChannel,
        ) -> Result<Option<Release>, UpdateError> {
            Ok(Some(self.release.clone()))
        }

        async fn download(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
            Err(UpdateError::Network(format!("unexpected download {url}")))
        }
    }

    #[test]
    fn stable_channel_rejects_a_prerelease_the_client_returns() {
        let client = UnfilteredClient {
            release: release_fixture("v0.9.0-rc.1"),
        };
        let mut out: Vec<u8> = Vec::new();
        let dir = temp_dir("stable-guard");
        let error = block_on(prepare_update_for_channel(
            &client,
            "0.0.1",
            UpdateChannel::Stable,
            true,
            Path::new("/bin/tipple"),
            &dir,
            &mut out,
        ))
        .unwrap_err();
        assert!(
            error.to_string().contains("no stable release published"),
            "{error}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prepare_reports_up_to_date() {
        let client = FakeClient::new(release_fixture("v0.0.1"), String::new(), b"binary".to_vec());
        let mut out: Vec<u8> = Vec::new();
        let dir = temp_dir("uptodate");
        let outcome = block_on(prepare_update(
            &client,
            "0.0.1",
            false,
            Path::new("/bin/tipple"),
            &dir,
            &mut out,
        ))
        .unwrap();
        assert!(matches!(outcome, PrepareOutcome::UpToDate { .. }));
        assert!(String::from_utf8(out).unwrap().contains("up to date"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_only_does_not_download_or_stage() {
        let hash = sha256_hex(b"new-binary");
        let client = FakeClient::new(
            release_fixture("v0.0.2"),
            format!("{hash}  tipple-linux-x86_64.tar.gz\n"),
            b"new-binary".to_vec(),
        );
        let mut out: Vec<u8> = Vec::new();
        let dir = temp_dir("checkonly");
        let outcome = block_on(prepare_update(
            &client,
            "0.0.1",
            true,
            Path::new("/bin/tipple"),
            &dir,
            &mut out,
        ))
        .unwrap();
        assert!(matches!(outcome, PrepareOutcome::Available(_)));
        assert!(!staging_paths(&dir).binary.exists());
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("update available: v0.0.2 (current 0.0.1)"));
        assert!(text.contains("asset: tipple-linux-x86_64.tar.gz"));
        assert!(text.contains("run `tipple update` to download and install"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn archive_with(entries: &[(&str, &[u8])]) -> Vec<u8> {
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
    fn staged_update_verifies_checksum_and_extracts_archive() {
        let archive = archive_with(&[("tipple", b"new-binary"), ("LICENSE", b"mit")]);
        let hash = sha256_hex(&archive);
        let client = FakeClient::new(
            release_fixture("v0.0.2"),
            format!("{hash}  tipple-linux-x86_64.tar.gz\n"),
            archive.clone(),
        );
        let mut out: Vec<u8> = Vec::new();
        let dir = temp_dir("staged");
        let outcome = block_on(prepare_update(
            &client,
            "0.0.1",
            false,
            Path::new("/bin/tipple"),
            &dir,
            &mut out,
        ))
        .unwrap();
        let PrepareOutcome::Staged(request) = outcome else {
            panic!("expected staged update");
        };
        assert_eq!(request.target, PathBuf::from("/bin/tipple"));
        assert_eq!(request.backup, PathBuf::from("/bin/tipple.backup"));
        assert_eq!(request.staged, dir.join(staging::STAGED_BINARY));
        assert_eq!(std::fs::read(&request.staged).unwrap(), b"new-binary");
        let manifest = staging::read_manifest(&RealFs, &dir).unwrap();
        assert_eq!(manifest.version, "0.0.2");
        assert_eq!(manifest.sha256, sha256_hex(b"new-binary"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checksum_mismatch_aborts_before_staging() {
        let client = FakeClient::new(
            release_fixture("v0.0.2"),
            format!("{}  tipple-linux-x86_64.tar.gz\n", "0".repeat(64)),
            b"new-binary".to_vec(),
        );
        let mut out: Vec<u8> = Vec::new();
        let dir = temp_dir("mismatch");
        let err = block_on(prepare_update(
            &client,
            "0.0.1",
            false,
            Path::new("/bin/tipple"),
            &dir,
            &mut out,
        ))
        .unwrap_err();
        assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
        assert!(!staging_paths(&dir).binary.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_release_fixture_stages_and_rejects_tampering() {
        let dir = temp_dir("local-fixture");
        let binary = b"#!/bin/sh\necho fixture\n";
        let binary_path = dir.join("tipple-linux-x86_64");
        let checksums_path = dir.join("SHA256SUMS");
        std::fs::write(&binary_path, binary).unwrap();
        std::fs::write(
            &checksums_path,
            format!("{}  tipple-linux-x86_64\n", sha256_hex(binary)),
        )
        .unwrap();
        let release = serde_json::json!({
            "tag_name": "v0.0.2",
            "assets": [
                {"name": "tipple-linux-x86_64", "browser_download_url": format!("file://{}", binary_path.display())},
                {"name": "SHA256SUMS", "browser_download_url": format!("file://{}", checksums_path.display())}
            ]
        });
        std::fs::write(
            dir.join("release.json"),
            serde_json::to_string_pretty(&release).unwrap(),
        )
        .unwrap();
        let client = LocalReleaseClient::new(&dir);
        let staging_dir = dir.join("update");
        let mut out: Vec<u8> = Vec::new();
        let outcome = block_on(prepare_update(
            &client,
            "0.0.1",
            false,
            Path::new("/bin/tipple"),
            &staging_dir,
            &mut out,
        ))
        .unwrap();
        let PrepareOutcome::Staged(request) = outcome else {
            panic!("expected staged fixture update");
        };
        assert_eq!(std::fs::read(&request.staged).unwrap(), binary);
        let manifest = staging::read_manifest(&RealFs, &staging_dir).unwrap();
        assert_eq!(manifest.sha256, sha256_hex(binary));
        assert_eq!(manifest.asset_name, "tipple-linux-x86_64");
        assert!(String::from_utf8(out)
            .unwrap()
            .contains("update available: v0.0.2"));

        std::fs::write(&binary_path, b"tampered").unwrap();
        let mut out: Vec<u8> = Vec::new();
        let err = block_on(prepare_update(
            &client,
            "0.0.1",
            false,
            Path::new("/bin/tipple"),
            &dir.join("update-tampered"),
            &mut out,
        ))
        .unwrap_err();
        assert!(matches!(err, UpdateError::ChecksumMismatch { .. }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn backup_path_sits_beside_the_binary() {
        assert_eq!(
            backup_path(Path::new("/opt/bin/tipple")),
            PathBuf::from("/opt/bin/tipple.backup")
        );
    }
}
