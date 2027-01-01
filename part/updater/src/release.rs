use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

use crate::version::Version;
use crate::UpdateError;

pub const REPO: &str = "every-lemon/tippletree";
pub const USER_AGENT: &str = "tipple-updater";
pub const LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/every-lemon/tippletree/releases/latest";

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
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCandidate {
    pub version: Version,
    pub tag: String,
    pub asset: ReleaseAsset,
    pub checksum_asset: ReleaseAsset,
}

pub fn select_binary_asset(assets: &[ReleaseAsset]) -> Option<&ReleaseAsset> {
    let mut archive_fallback = None;
    for asset in assets {
        let name = asset.name.to_ascii_lowercase();
        let is_checksum = name.contains("checksum")
            || name.contains("sha256")
            || name.contains("sums")
            || name.ends_with(".txt")
            || name.ends_with(".json")
            || name.ends_with(".sig");
        if is_checksum {
            continue;
        }
        let is_linux = name.contains("linux");
        let is_x86_64 = name.contains("x86_64") || name.contains("amd64");
        if !(is_linux && is_x86_64) {
            continue;
        }
        let is_archive = name.ends_with(".tar.gz")
            || name.ends_with(".tgz")
            || name.ends_with(".zip")
            || name.ends_with(".tar.xz");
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
    let mut fallback = None;
    for asset in assets {
        let name = asset.name.to_ascii_lowercase();
        let is_checksum = name.contains("checksum")
            || name.contains("sha256")
            || name.contains("sums")
            || name.ends_with(".sha256");
        if name.contains("linux") && name.contains("x86_64") && is_checksum {
            return Some(asset);
        }
        if is_checksum && fallback.is_none() && !name.contains("windows") && !name.contains("macos")
        {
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
        if hex.len() == 64 && hex.chars().all(|ch| ch.is_ascii_hexdigit()) && file_name == asset_name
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
    let asset = select_binary_asset(&release.assets).ok_or_else(|| {
        UpdateError::MissingAsset(format!(
            "no Linux x86_64 asset in release {}",
            release.tag_name
        ))
    })?;
    let checksum_asset = select_checksum_asset(&release.assets).ok_or_else(|| {
        UpdateError::MissingAsset(format!(
            "no checksum asset in release {}",
            release.tag_name
        ))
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
    async fn download(&self, url: &str) -> Result<Vec<u8>, UpdateError>;
}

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
        Self {
            client: reqwest::Client::new(),
            token,
        }
    }

    fn request(&self, url: &str) -> reqwest::RequestBuilder {
        let mut builder = self
            .client
            .get(url)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/vnd.github+json");
        if let Some(token) = &self.token {
            builder = builder.header("Authorization", format!("Bearer {token}"));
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

    async fn download(&self, url: &str) -> Result<Vec<u8>, UpdateError> {
        let response = self
            .request(url)
            .header("Accept", "application/octet-stream")
            .send()
            .await
            .map_err(|err| UpdateError::Network(err.to_string()))?;
        let status = response.status();
        if !status.is_success() {
            return Err(UpdateError::Http {
                status: status.as_u16(),
                message: "download failed".to_string(),
            });
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|err| UpdateError::Network(err.to_string()))?;
        Ok(bytes.to_vec())
    }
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
        fs::read(&path)
            .map_err(|err| UpdateError::Network(format!("{}: {err}", path.display())))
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        };
        assert_eq!(
            select_binary_asset(&release.assets).unwrap().name,
            "tipple-linux-x86_64"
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
}
