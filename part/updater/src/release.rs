use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

use crate::version::Version;
use crate::{UpdateChannel, UpdateError};

pub const REPO: &str = "tipplelabs/tippleagent";
pub const USER_AGENT: &str = "tipple-updater";
pub const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/tipplelabs/tippleagent/releases/latest";
pub const RELEASES_URL: &str =
    "https://api.github.com/repos/tipplelabs/tippleagent/releases?per_page=30";

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
    #[serde(default)]
    pub html_url: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub draft: bool,
}

impl UpdateChannel {
    pub fn accepts(&self, release: &Release) -> bool {
        if release.draft {
            return false;
        }
        let tag = release.tag_name.to_ascii_lowercase();
        let suffix = tag.split_once('-').map(|(_, suffix)| suffix.to_string());
        let prerelease = release.prerelease || suffix.is_some();
        match self {
            Self::Stable => !prerelease,
            Self::Beta => prerelease && !tag.contains("nightly") && !tag.contains("alpha"),
            Self::Nightly => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCandidate {
    pub version: Version,
    pub tag: String,
    pub asset: ReleaseAsset,
    pub checksum_asset: ReleaseAsset,
}

pub fn host_platform() -> (String, String) {
    let os = match std::env::consts::OS {
        "macos" => "macos",
        "windows" => "windows",
        other => other,
    };
    let arch = std::env::consts::ARCH;
    (os.to_string(), arch.to_string())
}

fn os_matches(name: &str, os: &str) -> bool {
    match os {
        "macos" => name.contains("macos") || name.contains("darwin") || name.contains("apple"),
        "windows" => name.contains("windows") || name.contains("win64") || name.contains("msvc"),
        "linux" => name.contains("linux"),
        other => name.contains(other),
    }
}

fn arch_matches(name: &str, arch: &str) -> bool {
    if name.contains("universal") {
        return true;
    }
    match arch {
        "x86_64" => name.contains("x86_64") || name.contains("amd64") || name.contains("-x64"),
        "aarch64" => name.contains("aarch64") || name.contains("arm64"),
        other => name.contains(other),
    }
}

fn asset_matches_platform(name: &str, os: &str, arch: &str) -> bool {
    os_matches(name, os) && arch_matches(name, arch)
}

fn names_any_platform(name: &str) -> bool {
    ["linux", "macos", "darwin", "windows"]
        .iter()
        .any(|platform| name.contains(platform))
}

fn is_checksum_name(name: &str) -> bool {
    name.contains("checksum")
        || name.contains("sha256")
        || name.contains("sums")
        || name.ends_with(".txt")
        || name.ends_with(".json")
        || name.ends_with(".sig")
}

fn is_installer_name(name: &str) -> bool {
    let base = name.strip_suffix(".sha256").unwrap_or(name);
    base.ends_with(".deb")
        || base.ends_with(".rpm")
        || base.ends_with(".msi")
        || base.ends_with(".pkg")
        || base.ends_with(".dmg")
        || base.ends_with("-setup.exe")
}

fn is_unsupported_archive(name: &str) -> bool {
    let base = name.strip_suffix(".sha256").unwrap_or(name);
    base.ends_with(".tar.xz")
        || base.ends_with(".tar.bz2")
        || base.ends_with(".tar.zst")
        || base.ends_with(".xz")
        || base.ends_with(".bz2")
        || base.ends_with(".7z")
}

pub fn select_binary_asset(assets: &[ReleaseAsset]) -> Option<&ReleaseAsset> {
    let (os, arch) = host_platform();
    select_binary_asset_for(assets, &os, &arch)
}

fn libc_matches(name: &str, musl: bool) -> bool {
    if musl {
        name.contains("musl")
    } else {
        !name.contains("musl")
    }
}

pub fn select_binary_asset_for<'a>(
    assets: &'a [ReleaseAsset],
    os: &str,
    arch: &str,
) -> Option<&'a ReleaseAsset> {
    select_binary_asset_for_env(assets, os, arch, cfg!(target_env = "musl"))
}

pub fn select_binary_asset_for_env<'a>(
    assets: &'a [ReleaseAsset],
    os: &str,
    arch: &str,
    musl: bool,
) -> Option<&'a ReleaseAsset> {
    pick_binary_asset(assets, os, arch, Some(musl))
        .or_else(|| pick_binary_asset(assets, os, arch, None))
}

fn pick_binary_asset<'a>(
    assets: &'a [ReleaseAsset],
    os: &str,
    arch: &str,
    musl: Option<bool>,
) -> Option<&'a ReleaseAsset> {
    let mut archive_fallback = None;
    for asset in assets {
        let name = asset.name.to_ascii_lowercase();
        if is_checksum_name(&name) {
            continue;
        }
        if is_installer_name(&name) {
            continue;
        }
        if is_unsupported_archive(&name) {
            continue;
        }
        if !asset_matches_platform(&name, os, arch) {
            continue;
        }
        if let Some(musl) = musl {
            if !libc_matches(&name, musl) {
                continue;
            }
        }
        let is_archive =
            name.ends_with(".tar.gz") || name.ends_with(".tgz") || name.ends_with(".zip");
        if is_archive {
            if archive_fallback.is_none() {
                archive_fallback = Some(asset);
            }
        } else {
            return Some(asset);
        }
    }
    archive_fallback
}

pub fn select_checksum_asset(assets: &[ReleaseAsset]) -> Option<&ReleaseAsset> {
    let (os, arch) = host_platform();
    select_checksum_asset_for(assets, &os, &arch)
}

pub fn select_checksum_asset_for<'a>(
    assets: &'a [ReleaseAsset],
    os: &str,
    arch: &str,
) -> Option<&'a ReleaseAsset> {
    select_checksum_asset_for_env(assets, os, arch, cfg!(target_env = "musl"))
}

pub fn select_checksum_asset_for_env<'a>(
    assets: &'a [ReleaseAsset],
    os: &str,
    arch: &str,
    musl: bool,
) -> Option<&'a ReleaseAsset> {
    pick_checksum_asset(assets, os, arch, Some(musl))
        .or_else(|| pick_checksum_asset(assets, os, arch, None))
}

fn pick_checksum_asset<'a>(
    assets: &'a [ReleaseAsset],
    os: &str,
    arch: &str,
    musl: Option<bool>,
) -> Option<&'a ReleaseAsset> {
    let mut fallback = None;
    for asset in assets {
        let name = asset.name.to_ascii_lowercase();
        let is_checksum = is_checksum_name(&name) || name.ends_with(".sha256");
        if !is_checksum {
            continue;
        }
        if is_installer_name(&name) {
            continue;
        }
        if is_unsupported_archive(&name) {
            continue;
        }
        if let Some(musl) = musl {
            if !libc_matches(&name, musl) {
                continue;
            }
        }
        if asset_matches_platform(&name, os, arch) {
            return Some(asset);
        }
        if fallback.is_none() && !names_any_platform(&name) {
            fallback = Some(asset);
        }
    }
    fallback
}

pub fn parse_checksum_file(text: &str, asset_name: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hex) = parts.next() else {
            continue;
        };
        let Some(file) = parts.next() else {
            continue;
        };
        let file = file.trim_start_matches('*');
        let file_name = file.rsplit('/').next().unwrap_or(file);
        if hex.len() == 64
            && hex.chars().all(|ch| ch.is_ascii_hexdigit())
            && file_name == asset_name
        {
            return Some(hex.to_ascii_lowercase());
        }
    }
    None
}

pub fn evaluate_release(
    release: &Release,
    current_version: &str,
) -> Result<Option<UpdateCandidate>, UpdateError> {
    let current = Version::parse(current_version)
        .ok_or_else(|| UpdateError::InvalidVersion(current_version.to_string()))?;
    let latest = Version::parse(&release.tag_name)
        .ok_or_else(|| UpdateError::InvalidVersion(release.tag_name.clone()))?;
    if !latest.is_newer_than(&current) {
        return Ok(None);
    }
    let (os, arch) = host_platform();
    let asset = select_binary_asset_for(&release.assets, &os, &arch).ok_or_else(|| {
        UpdateError::MissingAsset(format!(
            "no {os} {arch} asset in release {}",
            release.tag_name
        ))
    })?;
    let checksum_asset =
        select_checksum_asset_for(&release.assets, &os, &arch).ok_or_else(|| {
            UpdateError::MissingAsset(format!("no checksum asset in release {}", release.tag_name))
        })?;
    Ok(Some(UpdateCandidate {
        version: latest,
        tag: release.tag_name.clone(),
        asset: asset.clone(),
        checksum_asset: checksum_asset.clone(),
    }))
}

#[async_trait::async_trait]
pub trait ReleaseClient {
    async fn latest_release(&self) -> Result<Release, UpdateError>;

    async fn latest_release_for(
        &self,
        channel: UpdateChannel,
    ) -> Result<Option<Release>, UpdateError> {
        let release = self.latest_release().await?;
        if channel.accepts(&release) {
            Ok(Some(release))
        } else {
            Ok(None)
        }
    }

    async fn download(&self, url: &str) -> Result<Vec<u8>, UpdateError>;
}

fn github_host(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    matches!(
        host.as_str(),
        "github.com" | "api.github.com" | "codeload.github.com"
    ) || host.ends_with(".githubusercontent.com")
}

fn redirect_allowed(url: &reqwest::Url) -> bool {
    url.scheme() == "https" && url.host_str().is_some_and(github_host)
}

fn accepts_token(url: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(url) else {
        return false;
    };
    if url.scheme() != "https" {
        return false;
    }
    matches!(
        url.host_str()
            .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
            .as_deref(),
        Some("github.com" | "api.github.com")
    )
}

const MAX_DOWNLOAD_BYTES: usize = 128 * 1024 * 1024;
fn describe_request_error(err: &reqwest::Error) -> String {
    let mut message = err.to_string();
    let mut source = std::error::Error::source(err);
    while let Some(cause) = source {
        let text = cause.to_string();
        if !message.contains(&text) {
            message.push_str(&format!(": {text}"));
        }
        source = cause.source();
    }
    message
}

const DOWNLOAD_TIMEOUT_SECS: u64 = 120;

pub struct GitHubClient {
    client: reqwest::Client,
    token: Option<String>,
}

impl Default for GitHubClient {
    fn default() -> Self {
        Self::new()
    }
}

impl GitHubClient {
    pub fn new() -> Self {
        let token = std::env::var("GITHUB_TOKEN")
            .ok()
            .filter(|value| !value.trim().is_empty());
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(DOWNLOAD_TIMEOUT_SECS))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                let url = attempt.url().clone();
                if attempt.previous().len() >= 5 {
                    return attempt.error("too many redirects".to_string());
                }
                if !redirect_allowed(&url) {
                    return attempt.error(format!("refusing redirect to {url}"));
                }
                attempt.follow()
            }))
            .build()
            .unwrap_or_default();
        Self { client, token }
    }

    fn request(&self, url: &str) -> reqwest::RequestBuilder {
        let mut builder = self
            .client
            .get(url)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/vnd.github+json");
        if let Some(token) = &self.token {
            if accepts_token(url) {
                builder = builder.header("Authorization", format!("Bearer {token}"));
            }
        }
        builder
    }
}

#[async_trait::async_trait]
impl ReleaseClient for GitHubClient {
    async fn latest_release(&self) -> Result<Release, UpdateError> {
        let response = self
            .request(LATEST_RELEASE_URL)
            .send()
            .await
            .map_err(|err| UpdateError::Network(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(UpdateError::Http {
                status: status.as_u16(),
                message: body.chars().take(200).collect(),
            });
        }
        response
            .json::<Release>()
            .await
            .map_err(|err| UpdateError::Parse(err.to_string()))
    }

    async fn latest_release_for(
        &self,
        channel: UpdateChannel,
    ) -> Result<Option<Release>, UpdateError> {
        if channel == UpdateChannel::Stable {
            return self.latest_release().await.map(Some);
        }
        let response = self
            .request(RELEASES_URL)
            .send()
            .await
            .map_err(|err| UpdateError::Network(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(UpdateError::Http {
                status: status.as_u16(),
                message: body.chars().take(200).collect(),
            });
        }
        let releases = response
            .json::<Vec<Release>>()
            .await
            .map_err(|err| UpdateError::Parse(err.to_string()))?;
        let mut best: Option<(Version, Release)> = None;
        for release in releases {
            if !channel.accepts(&release) {
                continue;
            }
            let Some(version) = Version::parse(&release.tag_name) else {
                continue;
            };
            if best
                .as_ref()
                .map(|(current, _)| version > *current)
                .unwrap_or(true)
            {
                best = Some((version, release));
            }
        }
        Ok(best.map(|(_, release)| release))
    }

    async fn download(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        let mut response = self
            .request(url)
            .header("Accept", "application/octet-stream")
            .send()
            .await
            .map_err(|err| UpdateError::Network(describe_request_error(&err)))?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Err(UpdateError::MissingAsset(format!(
                "download not found: {url}"
            )));
        }
        if !status.is_success() {
            return Err(UpdateError::Http {
                status: status.as_u16(),
                message: "download failed".to_string(),
            });
        }
        read_capped(&mut response, MAX_DOWNLOAD_BYTES).await
    }
}

async fn read_capped(
    response: &mut reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, UpdateError> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|err| UpdateError::Network(err.to_string()))?
    {
        if bytes.len() + chunk.len() > max_bytes {
            return Err(UpdateError::Network(format!(
                "download exceeds the {max_bytes} byte limit"
            )));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

pub struct LocalReleaseClient {
    dir: PathBuf,
}

impl LocalReleaseClient {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }
}

#[async_trait::async_trait]
impl ReleaseClient for LocalReleaseClient {
    async fn latest_release(&self) -> Result<Release, UpdateError> {
        let path = self.dir.join("release.json");
        let text = fs::read_to_string(&path)
            .map_err(|err| UpdateError::Io(format!("{}: {err}", path.display())))?;
        serde_json::from_str(&text).map_err(|err| UpdateError::Parse(err.to_string()))
    }

    async fn download(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        let path = if let Some(rest) = url.strip_prefix("file://") {
            PathBuf::from(rest)
        } else {
            self.dir.join(url.rsplit('/').next().unwrap_or(url))
        };
        fs::read(&path).map_err(|err| UpdateError::Network(format!("{}: {err}", path.display())))
    }
}

#[cfg(test)]
fn asset(name: &str) -> ReleaseAsset {
    ReleaseAsset {
        name: name.to_string(),
        browser_download_url: format!("https://example.test/{name}"),
    }
}

#[cfg(test)]
fn sample_release(tag: &str) -> Release {
    Release {
        tag_name: tag.to_string(),
        assets: vec![
            asset("tipple-linux-x86_64.tar.gz"),
            asset("tipple-linux-x86_64.tar.gz.sha256"),
            asset("tipple-darwin-arm64.tar.gz"),
        ],
        html_url: "https://example.test/release".to_string(),
        body: String::new(),
        prerelease: tag.contains('-'),
        draft: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_filter_release_tags() {
        assert!(UpdateChannel::Stable.accepts(&sample_release("v0.0.2")));
        assert!(!UpdateChannel::Stable.accepts(&sample_release("v0.0.2-beta.1")));
        assert!(UpdateChannel::Beta.accepts(&sample_release("v0.0.2-beta.1")));
        assert!(!UpdateChannel::Beta.accepts(&sample_release("v0.0.2-nightly.1")));
        assert!(UpdateChannel::Nightly.accepts(&sample_release("v0.0.2-nightly.1")));
        let mut draft = sample_release("v0.0.2");
        draft.draft = true;
        assert!(!UpdateChannel::Nightly.accepts(&draft));
        assert_eq!(UpdateChannel::parse("Stable"), Some(UpdateChannel::Stable));
        assert_eq!(UpdateChannel::parse("nightly").unwrap().as_str(), "nightly");
        assert!(UpdateChannel::parse("hourly").is_none());
    }

    #[test]
    fn prefers_raw_binary_over_archive() {
        let release = Release {
            tag_name: "v0.0.2".to_string(),
            assets: vec![
                asset("tipple-linux-x86_64.tar.gz"),
                asset("tipple-linux-x86_64"),
                asset("tipple-linux-x86_64.sha256"),
            ],
            html_url: String::new(),
            body: String::new(),
            prerelease: false,
            draft: false,
        };
        assert_eq!(
            select_binary_asset(&release.assets).unwrap().name,
            "tipple-linux-x86_64"
        );
    }

    #[test]
    fn skips_archives_the_updater_cannot_unpack() {
        let assets = vec![
            asset("tipple-linux-x86_64.tar.xz"),
            asset("tipple-linux-x86_64.tar.xz.sha256"),
            asset("tipple-linux-x86_64.tar.gz"),
            asset("tipple-linux-x86_64.tar.gz.sha256"),
        ];
        assert_eq!(
            select_binary_asset_for(&assets, "linux", "x86_64")
                .unwrap()
                .name,
            "tipple-linux-x86_64.tar.gz"
        );
        assert_eq!(
            select_checksum_asset_for(&assets, "linux", "x86_64")
                .unwrap()
                .name,
            "tipple-linux-x86_64.tar.gz.sha256"
        );
    }

    #[test]
    fn ignores_installer_packages_when_picking_the_binary() {
        let assets = vec![
            asset("tipple-windows-x86_64-setup.exe"),
            asset("tipple-windows-x86_64-setup.exe.sha256"),
            asset("tipple-windows-x86_64.zip"),
            asset("tipple-windows-x86_64.zip.sha256"),
        ];
        assert_eq!(
            select_binary_asset_for(&assets, "windows", "x86_64")
                .unwrap()
                .name,
            "tipple-windows-x86_64.zip"
        );
        assert_eq!(
            select_checksum_asset_for(&assets, "windows", "x86_64")
                .unwrap()
                .name,
            "tipple-windows-x86_64.zip.sha256"
        );
        let linux = vec![
            asset("tipple_0.0.1_amd64.deb"),
            asset("tipple-0.0.1.x86_64.rpm"),
            asset("tipple-linux-x86_64.tar.gz"),
            asset("tipple-linux-x86_64.tar.gz.sha256"),
        ];
        assert_eq!(
            select_binary_asset_for(&linux, "linux", "x86_64")
                .unwrap()
                .name,
            "tipple-linux-x86_64.tar.gz"
        );
    }

    #[test]
    fn selects_linux_x86_64_binary_and_checksum_assets() {
        let release = sample_release("v0.0.2");
        let binary = select_binary_asset(&release.assets).unwrap();
        assert_eq!(binary.name, "tipple-linux-x86_64.tar.gz");
        let checksum = select_checksum_asset(&release.assets).unwrap();
        assert_eq!(checksum.name, "tipple-linux-x86_64.tar.gz.sha256");
    }

    #[test]
    fn universal_archive_covers_every_architecture() {
        let assets = vec![
            asset("tipple-macos-universal.tar.gz"),
            asset("tipple-macos-universal.tar.gz.sha256"),
        ];
        assert_eq!(
            select_binary_asset_for(&assets, "macos", "aarch64")
                .unwrap()
                .name,
            "tipple-macos-universal.tar.gz"
        );
        assert_eq!(
            select_binary_asset_for(&assets, "macos", "x86_64")
                .unwrap()
                .name,
            "tipple-macos-universal.tar.gz"
        );
        assert_eq!(
            select_checksum_asset_for(&assets, "macos", "x86_64")
                .unwrap()
                .name,
            "tipple-macos-universal.tar.gz.sha256"
        );
    }

    #[test]
    fn selects_the_linux_archive_matching_the_libc() {
        let assets = vec![
            asset("tipple-linux-x86_64-musl.tar.gz"),
            asset("tipple-linux-x86_64-musl.tar.gz.sha256"),
            asset("tipple-linux-x86_64.tar.gz"),
            asset("tipple-linux-x86_64.tar.gz.sha256"),
        ];
        assert_eq!(
            select_binary_asset_for_env(&assets, "linux", "x86_64", false)
                .unwrap()
                .name,
            "tipple-linux-x86_64.tar.gz"
        );
        assert_eq!(
            select_checksum_asset_for_env(&assets, "linux", "x86_64", false)
                .unwrap()
                .name,
            "tipple-linux-x86_64.tar.gz.sha256"
        );
        assert_eq!(
            select_binary_asset_for_env(&assets, "linux", "x86_64", true)
                .unwrap()
                .name,
            "tipple-linux-x86_64-musl.tar.gz"
        );
        assert_eq!(
            select_checksum_asset_for_env(&assets, "linux", "x86_64", true)
                .unwrap()
                .name,
            "tipple-linux-x86_64-musl.tar.gz.sha256"
        );
    }

    #[test]
    fn selects_assets_for_each_published_platform() {
        let assets = vec![
            asset("tipple-linux-x86_64.tar.gz"),
            asset("tipple-linux-x86_64.tar.gz.sha256"),
            asset("tipple-linux-aarch64.tar.gz"),
            asset("tipple-linux-aarch64.tar.gz.sha256"),
            asset("tipple-macos-aarch64.tar.gz"),
            asset("tipple-macos-aarch64.tar.gz.sha256"),
            asset("tipple-macos-x86_64.tar.gz"),
            asset("tipple-macos-x86_64.tar.gz.sha256"),
            asset("tipple-windows-x86_64.zip"),
            asset("tipple-windows-x86_64.zip.sha256"),
        ];
        assert_eq!(
            select_binary_asset_for(&assets, "macos", "aarch64")
                .unwrap()
                .name,
            "tipple-macos-aarch64.tar.gz"
        );
        assert_eq!(
            select_checksum_asset_for(&assets, "macos", "aarch64")
                .unwrap()
                .name,
            "tipple-macos-aarch64.tar.gz.sha256"
        );
        assert_eq!(
            select_binary_asset_for(&assets, "macos", "x86_64")
                .unwrap()
                .name,
            "tipple-macos-x86_64.tar.gz"
        );
        assert_eq!(
            select_binary_asset_for(&assets, "windows", "x86_64")
                .unwrap()
                .name,
            "tipple-windows-x86_64.zip"
        );
        assert_eq!(
            select_binary_asset_for(&assets, "linux", "aarch64")
                .unwrap()
                .name,
            "tipple-linux-aarch64.tar.gz"
        );
        assert_eq!(
            select_binary_asset_for(&assets, "linux", "x86_64")
                .unwrap()
                .name,
            "tipple-linux-x86_64.tar.gz"
        );
        assert!(select_binary_asset_for(&assets, "freebsd", "x86_64").is_none());
        assert!(select_binary_asset_for(&assets, "linux", "riscv64").is_none());
        let (os, arch) = host_platform();
        assert!(select_binary_asset(&assets).is_some(), "{os}/{arch}");
    }

    #[test]
    fn checksum_fallback_accepts_platform_neutral_files() {
        let assets = vec![asset("tipple-linux-x86_64.tar.gz"), asset("SHA256SUMS")];
        assert_eq!(
            select_checksum_asset_for(&assets, "windows", "x86_64")
                .unwrap()
                .name,
            "SHA256SUMS"
        );
    }

    #[test]
    fn evaluate_release_detects_newer_version() {
        let release = sample_release("v0.0.2");
        let candidate = evaluate_release(&release, "0.0.1").unwrap().unwrap();
        assert_eq!(candidate.version, Version::parse("0.0.2").unwrap());
        assert_eq!(candidate.tag, "v0.0.2");
    }

    #[test]
    fn evaluate_release_reports_up_to_date() {
        let release = sample_release("v0.0.1");
        assert!(evaluate_release(&release, "0.0.1").unwrap().is_none());
        let older = sample_release("v0.0.0");
        assert!(evaluate_release(&older, "0.0.1").unwrap().is_none());
    }

    #[test]
    fn evaluate_release_requires_assets() {
        let mut release = sample_release("v0.0.2");
        release.assets.retain(|item| item.name.contains("sha256"));
        let err = evaluate_release(&release, "0.0.1").unwrap_err();
        assert!(matches!(err, UpdateError::MissingAsset(_)));
    }

    #[test]
    fn parses_checksum_files_with_and_without_star() {
        let hex = "a".repeat(64);
        let text = format!("{hex}  tipple-linux-x86_64.tar.gz\nbbbb {}", "other");
        assert_eq!(
            parse_checksum_file(&text, "tipple-linux-x86_64.tar.gz").as_deref(),
            Some(hex.as_str())
        );
        let starred = format!("{hex} *dir/tipple-linux-x86_64.tar.gz");
        assert_eq!(
            parse_checksum_file(&starred, "tipple-linux-x86_64.tar.gz").as_deref(),
            Some(hex.as_str())
        );
        assert!(parse_checksum_file("garbage", "tipple-linux-x86_64.tar.gz").is_none());
        assert!(parse_checksum_file(&text, "missing.tar.gz").is_none());
    }
    #[tokio::test]
    async fn download_not_found_is_reported_as_missing_asset() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket
                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                .await;
        });
        let url = format!("http://{addr}/asset.tar.gz");
        let client = GitHubClient::new();
        let err = client.download(&url).await.unwrap_err();
        match err {
            UpdateError::MissingAsset(message) => assert!(message.contains(&url), "{message}"),
            other => panic!("unexpected error: {other}"),
        }
        server.abort();
    }

    #[tokio::test]
    async fn download_refuses_redirects_to_private_or_plain_http_hosts() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket
                .write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/asset\r\nContent-Length: 0\r\n\r\n",
                )
                .await;
        });
        let url = format!("http://{addr}/asset");
        let client = GitHubClient::new();
        let err = client.download(&url).await.unwrap_err();
        match err {
            UpdateError::Network(message) => {
                assert!(message.contains("refusing redirect"), "{message}")
            }
            other => panic!("unexpected error: {other}"),
        }
        server.abort();
    }

    #[test]
    fn redirects_are_limited_to_github_hosts() {
        let github = reqwest::Url::parse(
            "https://github.com/tipplelabs/tippleagent/releases/download/v1/tipple-linux-x86_64.tar.gz",
        )
        .unwrap();
        let assets =
            reqwest::Url::parse("https://release-assets.githubusercontent.com/asset?sig=1")
                .unwrap();
        let other = reqwest::Url::parse("https://example.test/asset.tar.gz").unwrap();
        let plain = reqwest::Url::parse("http://github.com/asset.tar.gz").unwrap();
        assert!(redirect_allowed(&github));
        assert!(redirect_allowed(&assets));
        assert!(!redirect_allowed(&other));
        assert!(!redirect_allowed(&plain));
    }

    #[test]
    fn github_token_is_only_sent_to_github_hosts() {
        assert!(accepts_token(
            "https://api.github.com/repos/tipplelabs/tippleagent/releases/latest"
        ));
        assert!(accepts_token(
            "https://github.com/tipplelabs/tippleagent/releases/download/v1/a"
        ));
        assert!(!accepts_token(
            "https://release-assets.githubusercontent.com/asset"
        ));
        assert!(!accepts_token("https://example.test/asset"));
        assert!(!accepts_token("http://github.com/asset"));
    }

    #[tokio::test]
    async fn download_does_not_send_the_github_token_to_other_hosts() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 2048];
            let read = socket.read(&mut buf).await.unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..read]).to_ascii_lowercase();
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\ndata")
                .await;
            request
        });
        let client = GitHubClient {
            client: reqwest::Client::new(),
            token: Some("secret-token".to_string()),
        };
        let url = format!("http://{addr}/asset");
        let _ = client.download(&url).await;
        let request = server.await.unwrap();
        assert!(!request.contains("authorization"), "{request}");
    }

    #[tokio::test]
    async fn download_stops_at_the_size_cap() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            use tokio::io::AsyncWriteExt;
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\n\r\n")
                .await;
            let _ = socket.write_all(&vec![b'a'; 4096]).await;
        });
        let client = reqwest::Client::new();
        let mut response = client
            .get(format!("http://{addr}/asset"))
            .send()
            .await
            .unwrap();
        let err = read_capped(&mut response, 1024).await.unwrap_err();
        assert!(err.to_string().contains("exceeds"), "{err}");
        server.abort();
    }
}
