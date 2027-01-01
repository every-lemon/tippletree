use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const TELEMETRY_DIR: &str = "telemetry";
pub const TELEMETRY_FILE: &str = "events.jsonl";
pub const MAX_TELEMETRY_EVENTS: usize = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryEvent {
    pub ts: u64,
    pub kind: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelemetrySummary {
    pub total: usize,
    pub kinds: Vec<(String, usize)>,
    pub names: Vec<(String, usize)>,
    pub first_ts: Option<u64>,
    pub last_ts: Option<u64>,
}

impl TelemetrySummary {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "total": self.total,
            "kinds": self
                .kinds
                .iter()
                .map(|(name, count)| serde_json::json!({"name": name, "count": count}))
                .collect::<Vec<_>>(),
            "names": self
                .names
                .iter()
                .map(|(name, count)| serde_json::json!({"name": name, "count": count}))
                .collect::<Vec<_>>(),
            "first_ts": self.first_ts,
            "last_ts": self.last_ts,
        })
    }
}

#[derive(Debug, Clone)]
pub struct Telemetry {
    path: PathBuf,
    enabled: bool,
}

impl Telemetry {
    pub fn new(path: impl Into<PathBuf>, enabled: bool) -> Self {
        Self {
            path: path.into(),
            enabled,
        }
    }

    pub fn from_env() -> Self {
        let config = crate::load().unwrap_or_default();
        let path = crate::paths()
            .state_dir
            .join(TELEMETRY_DIR)
            .join(TELEMETRY_FILE);
        Self::new(path, config.telemetry.enabled)
    }

    pub fn with_path(path: impl Into<PathBuf>) -> Self {
        Self::new(path, true)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn record(&self, kind: &str, name: &str, fields: Option<serde_json::Value>) {
        if !self.enabled {
            return;
        }
        let event = TelemetryEvent {
            ts: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_secs())
                .unwrap_or(0),
            kind: kind.trim().to_string(),
            name: name.trim().to_string(),
            fields,
        };
        let Ok(line) = serde_json::to_string(&event) else {
            return;
        };
        if let Some(parent) = self.path.parent() {
            if fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        let existing = fs::metadata(&self.path).map(|meta| meta.len()).unwrap_or(0);
        if existing > 0 && existing >= (MAX_TELEMETRY_EVENTS as u64 * 200) {
            if let Ok(content) = fs::read_to_string(&self.path) {
                let lines: Vec<&str> = content.lines().collect();
                let keep = lines.len().saturating_sub(MAX_TELEMETRY_EVENTS / 2);
                let trimmed = lines[keep..].join("\n");
                let _ = fs::write(&self.path, format!("{trimmed}\n"));
            }
        }
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(file, "{line}");
        }
    }

    pub fn events(&self) -> Vec<TelemetryEvent> {
        let Ok(content) = fs::read_to_string(&self.path) else {
            return Vec::new();
        };
        content
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| serde_json::from_str::<TelemetryEvent>(line).ok())
            .collect()
    }

    pub fn summary(&self) -> TelemetrySummary {
        let events = self.events();
        let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
        let mut names: BTreeMap<String, usize> = BTreeMap::new();
        let mut first_ts: Option<u64> = None;
        let mut last_ts: Option<u64> = None;
        for event in &events {
            *kinds.entry(event.kind.clone()).or_insert(0) += 1;
            *names
                .entry(format!("{}:{}", event.kind, event.name))
                .or_insert(0) += 1;
            first_ts = Some(first_ts.map_or(event.ts, |current| current.min(event.ts)));
            last_ts = Some(last_ts.map_or(event.ts, |current| current.max(event.ts)));
        }
        let mut kinds: Vec<(String, usize)> = kinds.into_iter().collect();
        kinds.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
        let mut names: Vec<(String, usize)> = names.into_iter().collect();
        names.sort_by(|left, right| right.1.cmp(&left.1).then(left.0.cmp(&right.0)));
        TelemetrySummary {
            total: events.len(),
            kinds,
            names,
            first_ts,
            last_ts,
        }
    }

    pub fn clear(&self) -> std::io::Result<()> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(label: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("tipple-telemetry-{label}-{}", std::process::id()))
            .join("events.jsonl")
    }

    #[test]
    fn records_events_and_summarizes() {
        let path = temp_path("summary");
        let _ = fs::remove_file(&path);
        let telemetry = Telemetry::with_path(&path);
        telemetry.record("command", "run", None);
        telemetry.record(
            "command",
            "env.run",
            Some(serde_json::json!({"recipe": "test"})),
        );
        telemetry.record("tool", "shell", None);
        let summary = telemetry.summary();
        assert_eq!(summary.total, 3);
        assert_eq!(summary.kinds[0], ("command".to_string(), 2));
        assert_eq!(
            summary
                .names
                .iter()
                .find(|(name, _)| name == "command:env.run")
                .map(|(_, count)| *count),
            Some(1)
        );
        assert!(summary.first_ts.is_some());
        let json = summary.to_json();
        assert_eq!(json["total"], 3);
        telemetry.clear().unwrap();
        assert!(telemetry.events().is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn disabled_telemetry_drops_events() {
        let path = temp_path("disabled");
        let _ = fs::remove_file(&path);
        let telemetry = Telemetry::new(&path, false);
        telemetry.record("command", "run", None);
        assert!(telemetry.events().is_empty());
        assert!(!path.exists());
    }
}
