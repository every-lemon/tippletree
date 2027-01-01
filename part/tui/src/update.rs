use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tipple_updater::{GitHubClient, ReleaseClient, UpdateChannel, Version};

pub const CHECK_INTERVAL_MS: u64 = 86_400_000;
pub const CACHE_FILE: &str = "update-check.json";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCache {
    pub checked_at: u64,
    pub latest: Option<String>,
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn cache_path(state_dir: &Path) -> PathBuf {
    state_dir.join(CACHE_FILE)
}

pub fn parse_cache(contents: &str) -> Option<UpdateCache> {
    let value: serde_json::Value = serde_json::from_str(contents).ok()?;
    let checked_at = value.get("checked_at")?.as_u64()?;
    let latest = value
        .get("latest")
        .and_then(serde_json::Value::as_str)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    Some(UpdateCache { checked_at, latest })
}

pub fn render_cache(cache: &UpdateCache) -> String {
    serde_json::json!({
        "checked_at": cache.checked_at,
        "latest": cache.latest,
    })
    .to_string()
}

pub fn load_cache(state_dir: &Path) -> Option<UpdateCache> {
    let contents = std::fs::read_to_string(cache_path(state_dir)).ok()?;
    parse_cache(&contents)
}

pub fn save_cache(state_dir: &Path, cache: &UpdateCache) -> std::io::Result<()> {
    std::fs::create_dir_all(state_dir)?;
    std::fs::write(cache_path(state_dir), render_cache(cache))
}

pub fn is_fresh(cache: &UpdateCache, now: u64) -> bool {
    now.saturating_sub(cache.checked_at) < CHECK_INTERVAL_MS
}

pub fn notice_for(cache: &UpdateCache, current: &str) -> Option<String> {
    let latest = cache.latest.as_deref()?;
    let latest_version = Version::parse(latest)?;
    let current_version = Version::parse(current)?;
    if !latest_version.is_newer_than(&current_version) {
        return None;
    }
    Some(format!(
        "update available: v{latest_version} — run tipple update"
    ))
}

pub fn check_for_update(current: &str, channel: UpdateChannel) -> Result<UpdateCache, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let client = GitHubClient::new();
    let release = runtime
        .block_on(client.latest_release_for(channel))
        .map_err(|err| err.to_string())?;
    let Some(release) = release else {
        return Ok(UpdateCache {
            checked_at: now_millis(),
            latest: None,
        });
    };
    let tag = release.tag_name.trim().to_string();
    let latest = Version::parse(&tag)
        .map(|version| version.to_string())
        .filter(|version| Version::parse(version).is_some());
    let cache = UpdateCache {
        checked_at: now_millis(),
        latest,
    };
    let _ = current;
    Ok(cache)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_round_trips_through_json() {
        let cache = UpdateCache {
            checked_at: 1_700_000_000_000,
            latest: Some("0.0.2".to_string()),
        };
        let parsed = parse_cache(&render_cache(&cache)).unwrap();
        assert_eq!(parsed, cache);
        let empty = parse_cache(&render_cache(&UpdateCache {
            checked_at: 42,
            latest: None,
        }))
        .unwrap();
        assert_eq!(empty.latest, None);
        assert!(parse_cache("not json").is_none());
    }

    #[test]
    fn freshness_window_is_one_day() {
        let cache = UpdateCache {
            checked_at: 1_000,
            latest: None,
        };
        assert!(is_fresh(&cache, 1_000 + CHECK_INTERVAL_MS - 1));
        assert!(!is_fresh(&cache, 1_000 + CHECK_INTERVAL_MS));
        assert!(is_fresh(&cache, 500));
    }

    #[test]
    fn notice_only_appears_for_newer_versions() {
        let newer = UpdateCache {
            checked_at: 1,
            latest: Some("v0.0.2".to_string()),
        };
        assert_eq!(
            notice_for(&newer, "0.0.1").as_deref(),
            Some("update available: v0.0.2 — run tipple update")
        );
        let same = UpdateCache {
            checked_at: 1,
            latest: Some("0.0.1".to_string()),
        };
        assert!(notice_for(&same, "0.0.1").is_none());
        let older = UpdateCache {
            checked_at: 1,
            latest: Some("0.0.0".to_string()),
        };
        assert!(notice_for(&older, "0.0.1").is_none());
        let none = UpdateCache {
            checked_at: 1,
            latest: None,
        };
        assert!(notice_for(&none, "0.0.1").is_none());
    }

    #[test]
    fn cache_file_round_trip_in_temp_state_dir() {
        let dir = std::env::temp_dir().join(format!("tipple-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = UpdateCache {
            checked_at: 7,
            latest: Some("1.2.3".to_string()),
        };
        save_cache(&dir, &cache).unwrap();
        assert_eq!(load_cache(&dir), Some(cache));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
