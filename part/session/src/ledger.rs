use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::SessionError;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub timestamp: u64,
    pub session: Option<String>,
    #[serde(default)]
    pub turn: u32,
    #[serde(default)]
    pub request: u32,
    pub provider: String,
    pub model: String,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cache_creation_input_tokens: u32,
    pub cache_read_input_tokens: u32,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageTotals {
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub requests: u64,
}

impl UsageTotals {
    fn add(&mut self, record: &UsageRecord) {
        self.cost_usd += record.cost_usd;
        self.input_tokens += record.input_tokens as u64;
        self.output_tokens += record.output_tokens as u64;
        self.cache_creation_input_tokens += record.cache_creation_input_tokens as u64;
        self.cache_read_input_tokens += record.cache_read_input_tokens as u64;
        self.requests += 1;
    }

    pub fn cache_tokens(&self) -> u64 {
        self.cache_creation_input_tokens + self.cache_read_input_tokens
    }

    pub fn prompt_tokens(&self) -> u64 {
        self.input_tokens + self.cache_tokens()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TurnUsage {
    pub turn: u32,
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionUsage {
    pub session: String,
    pub total: UsageTotals,
    pub turns: Vec<TurnUsage>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DailyUsage {
    pub day: String,
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub requests: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageSummary {
    pub total: UsageTotals,
    pub by_day: BTreeMap<String, UsageTotals>,
    pub by_model: BTreeMap<String, UsageTotals>,
    pub by_provider: BTreeMap<String, UsageTotals>,
    pub last_days: Vec<DailyUsage>,
}

#[derive(Debug, Clone)]
pub struct UsageLedger {
    path: PathBuf,
}

impl UsageLedger {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn default_state() -> Self {
        let paths = tipple_config::paths();
        Self::new(paths.state_dir.join("usage").join("ledger.jsonl"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record(&self, record: &UsageRecord) -> Result<(), SessionError> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|err| SessionError::Io(err.to_string()))?;
        }
        let mut line =
            serde_json::to_string(record).map_err(|err| SessionError::Parse(err.to_string()))?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|err| SessionError::Io(err.to_string()))?;
        file.write_all(line.as_bytes())
            .map_err(|err| SessionError::Io(err.to_string()))?;
        file.sync_data()
            .map_err(|err| SessionError::Io(err.to_string()))?;
        Ok(())
    }

    pub fn entries(&self) -> Result<Vec<UsageRecord>, SessionError> {
        let contents = match fs::read_to_string(&self.path) {
            Ok(contents) => contents,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(SessionError::Io(err.to_string())),
        };
        let mut records = Vec::new();
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(record) = serde_json::from_str::<UsageRecord>(trimmed) {
                records.push(record);
            }
        }
        Ok(records)
    }

    pub fn summary(&self, last_days: usize, now_ms: u64) -> Result<UsageSummary, SessionError> {
        let records = self.entries()?;
        let mut summary = UsageSummary::default();
        for record in &records {
            summary.total.add(record);
            let day = day_string(record.timestamp);
            summary.by_day.entry(day).or_default().add(record);
            summary
                .by_model
                .entry(record.model.clone())
                .or_default()
                .add(record);
            summary
                .by_provider
                .entry(record.provider.clone())
                .or_default()
                .add(record);
        }
        let today = day_index(now_ms);
        let days = last_days.max(1);
        for offset in (0..days).rev() {
            let index = today.saturating_sub(offset as i64);
            let day = day_string_from_index(index);
            let totals = summary.by_day.get(&day).cloned().unwrap_or_default();
            summary.last_days.push(DailyUsage {
                day,
                cost_usd: totals.cost_usd,
                input_tokens: totals.input_tokens,
                output_tokens: totals.output_tokens,
                cache_creation_input_tokens: totals.cache_creation_input_tokens,
                cache_read_input_tokens: totals.cache_read_input_tokens,
                requests: totals.requests,
            });
        }
        Ok(summary)
    }

    pub fn today_cost(&self, now_ms: u64) -> Result<f64, SessionError> {
        let today = day_string(now_ms);
        Ok(self
            .summary(1, now_ms)?
            .by_day
            .get(&today)
            .map(|totals| totals.cost_usd)
            .unwrap_or(0.0))
    }

    pub fn latest_session(&self) -> Result<Option<String>, SessionError> {
        Ok(self
            .entries()?
            .into_iter()
            .filter_map(|record| record.session)
            .next_back())
    }

    pub fn session_usage(&self, session: &str) -> Result<Option<SessionUsage>, SessionError> {
        let records = self.entries()?;
        Ok(session_usage_from_records(&records, session))
    }

    pub fn latest_session_usage(&self) -> Result<Option<SessionUsage>, SessionError> {
        let records = self.entries()?;
        let latest = match records
            .iter()
            .filter_map(|record| record.session.as_deref())
            .next_back()
        {
            Some(session) => session.to_string(),
            None => return Ok(None),
        };
        Ok(session_usage_from_records(&records, &latest))
    }
}

pub fn session_usage_from_records(records: &[UsageRecord], session: &str) -> Option<SessionUsage> {
    let mut usage = SessionUsage {
        session: session.to_string(),
        ..Default::default()
    };
    let mut turns: BTreeMap<u32, UsageTotals> = BTreeMap::new();
    let mut seen = false;
    for record in records {
        if record.session.as_deref() != Some(session) {
            continue;
        }
        seen = true;
        usage.total.add(record);
        if record.turn > 0 {
            let totals = turns.entry(record.turn).or_default();
            totals.add(record);
        }
    }
    if !seen {
        return None;
    }
    usage.turns = turns
        .into_iter()
        .map(|(turn, totals)| TurnUsage { turn, totals })
        .collect();
    Some(usage)
}

pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn day_index(ms: u64) -> i64 {
    (ms / 86_400_000) as i64
}

pub fn day_string(ms: u64) -> String {
    day_string_from_index(day_index(ms))
}

pub fn day_string_from_index(days: i64) -> String {
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    (
        year + if month <= 2 { 1 } else { 0 },
        month as u32,
        day as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_path(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir =
            std::env::temp_dir().join(format!("tipple-ledger-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);

        dir.join("ledger.jsonl")
    }

    fn record(ts: u64, provider: &str, model: &str, cost: f64) -> UsageRecord {
        UsageRecord {
            timestamp: ts,
            session: Some("s1".to_string()),
            turn: 0,
            request: 0,
            provider: provider.to_string(),
            model: model.to_string(),
            input_tokens: 100,
            output_tokens: 50,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
            cost_usd: cost,
        }
    }

    #[test]
    fn persists_and_aggregates_records() {
        let path = temp_path("agg");
        let ledger = UsageLedger::new(&path);
        let day1 = 1_700_000_000_000u64;
        let day2 = day1 + 86_400_000;
        ledger
            .record(&record(day1, "anthropic", "model-a", 0.25))
            .unwrap();
        ledger
            .record(&record(day1, "anthropic", "model-b", 0.50))
            .unwrap();
        ledger
            .record(&record(day2, "openai", "model-a", 1.00))
            .unwrap();
        let reopened = UsageLedger::new(&path);
        assert_eq!(reopened.entries().unwrap().len(), 3);
        let now = day2 + 10_000;
        let summary = reopened.summary(3, now).unwrap();
        assert_eq!(summary.total.requests, 3);
        assert!((summary.total.cost_usd - 1.75).abs() < 1e-9);
        assert_eq!(summary.by_model.get("model-a").unwrap().requests, 2);
        assert!((summary.by_model.get("model-a").unwrap().cost_usd - 1.25).abs() < 1e-9);
        assert_eq!(summary.by_provider.get("anthropic").unwrap().requests, 2);
        assert_eq!(summary.by_provider.get("openai").unwrap().requests, 1);
        assert_eq!(summary.last_days.len(), 3);
        assert!((summary.last_days[2].cost_usd - 1.0).abs() < 1e-9);
        assert!((summary.last_days[1].cost_usd - 0.75).abs() < 1e-9);
        assert!((reopened.today_cost(now).unwrap() - 1.0).abs() < 1e-9);
    }

    #[test]
    fn missing_ledger_reads_empty_and_costs_zero() {
        let path = temp_path("missing");
        let ledger = UsageLedger::new(&path);
        assert_eq!(ledger.path(), path.as_path());
        assert!(ledger.entries().unwrap().is_empty());
        assert_eq!(ledger.today_cost(1_700_000_000_000).unwrap(), 0.0);
        let summary = ledger.summary(2, 1_700_000_000_000).unwrap();
        assert_eq!(summary.total.requests, 0);
        assert_eq!(summary.last_days.len(), 2);
        assert_eq!(summary.last_days[0].requests, 0);
        assert_eq!(summary.last_days[1].requests, 0);
    }

    #[test]
    fn record_creates_nested_parent_directories() {
        let root = std::env::temp_dir().join(format!(
            "tipple-ledger-nested-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&root);
        let path = root.join("state").join("usage").join("ledger.jsonl");
        let ledger = UsageLedger::new(&path);
        ledger
            .record(&record(1_700_000_000_000, "anthropic", "model-a", 0.5))
            .unwrap();
        assert!(path.is_file());
        let entries = ledger.entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].provider, "anthropic");
        assert_eq!(entries[0].session.as_deref(), Some("s1"));
        assert_eq!(entries[0].input_tokens, 100);
        assert_eq!(entries[0].output_tokens, 50);
    }

    #[test]
    fn malformed_and_blank_lines_are_skipped() {
        let path = temp_path("malformed");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let good =
            serde_json::to_string(&record(1_700_000_000_000, "openai", "model-a", 0.2)).unwrap();
        let contents = format!("\n  \nnot json at all\n{good}\n{{\"incomplete\": true}}\n");
        fs::write(&path, contents).unwrap();
        let ledger = UsageLedger::new(&path);
        let entries = ledger.entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].model, "model-a");
        assert_eq!(
            ledger.summary(1, 1_700_000_000_000).unwrap().total.requests,
            1
        );
    }

    #[test]
    fn summary_window_fills_gaps_and_uses_at_least_one_day() {
        let path = temp_path("window");
        let ledger = UsageLedger::new(&path);
        let now = 1_700_000_000_000u64;
        ledger
            .record(&record(now - 3 * 86_400_000, "anthropic", "model-a", 0.1))
            .unwrap();
        ledger
            .record(&record(now + 3 * 86_400_000, "anthropic", "model-a", 0.4))
            .unwrap();
        let default_window = ledger.summary(0, now).unwrap();
        assert_eq!(default_window.last_days.len(), 1);
        assert_eq!(default_window.last_days[0].day, day_string(now));
        assert_eq!(default_window.total.requests, 2);
        let window = ledger.summary(5, now).unwrap();
        assert_eq!(window.last_days.len(), 5);
        assert!(window
            .last_days
            .windows(2)
            .all(|pair| pair[0].day < pair[1].day));
        assert_eq!(window.last_days[4].day, day_string(now));
        assert_eq!(window.last_days[4].requests, 0);
        let today = window
            .last_days
            .iter()
            .find(|day| day.day == day_string(now))
            .unwrap();
        assert_eq!(today.cost_usd, 0.0);
        let past = window
            .last_days
            .iter()
            .find(|day| day.day == day_string(now - 3 * 86_400_000))
            .unwrap();
        assert_eq!(past.requests, 1);
        assert!((past.cost_usd - 0.1).abs() < 1e-9);
    }

    #[test]
    fn day_helpers_convert_epochs_and_leap_days() {
        assert_eq!(day_index(0), 0);
        assert_eq!(day_index(86_399_999), 0);
        assert_eq!(day_index(86_400_000), 1);
        assert_eq!(day_string(0), "1970-01-01");
        assert_eq!(day_string(1_700_000_000_000), "2023-11-14");
        assert_eq!(day_string(1_709_164_800_000), "2024-02-29");
        assert_eq!(day_string(1_709_251_200_000), "2024-03-01");
        assert_eq!(day_string_from_index(19_723), "2024-01-01");
        assert!(now_millis() > 1_600_000_000_000);
    }

    #[test]
    fn totals_accumulate_every_token_field() {
        let path = temp_path("tokens");
        let ledger = UsageLedger::new(&path);
        let mut first = record(1_700_000_000_000, "anthropic", "model-a", 0.3);
        first.cache_creation_input_tokens = 40;
        first.cache_read_input_tokens = 60;
        let mut second = record(1_700_000_000_000, "anthropic", "model-a", 0.7);
        second.cache_creation_input_tokens = 10;
        second.cache_read_input_tokens = 20;
        ledger.record(&first).unwrap();
        ledger.record(&second).unwrap();
        let summary = ledger.summary(1, 1_700_000_000_000).unwrap();
        assert_eq!(summary.total.requests, 2);
        assert_eq!(summary.total.input_tokens, 200);
        assert_eq!(summary.total.output_tokens, 100);
        assert_eq!(summary.total.cache_creation_input_tokens, 50);
        assert_eq!(summary.total.cache_read_input_tokens, 80);
        assert!((summary.total.cost_usd - 1.0).abs() < 1e-9);
        let day = &summary.last_days[0];
        assert_eq!(day.requests, 2);
        assert_eq!(day.input_tokens, 200);
        assert_eq!(day.cache_creation_input_tokens, 50);
        assert_eq!(day.cache_read_input_tokens, 80);
        let model = summary.by_model.get("model-a").unwrap();
        assert_eq!(model.cache_read_input_tokens, 80);
        let provider = summary.by_provider.get("anthropic").unwrap();
        assert_eq!(provider.cache_creation_input_tokens, 50);
        assert_eq!(summary.by_day.get(&day.day).unwrap().requests, 2);
    }

    #[test]
    fn session_usage_groups_requests_by_turn() {
        let path = temp_path("session-turns");
        let ledger = UsageLedger::new(&path);
        let mut first = record(1_700_000_000_000, "anthropic", "model-a", 0.25);
        first.turn = 1;
        first.request = 1;
        first.cache_creation_input_tokens = 30;
        first.cache_read_input_tokens = 20;
        let mut second = record(1_700_000_001_000, "anthropic", "model-a", 0.5);
        second.turn = 2;
        second.request = 2;
        let mut third = record(1_700_000_002_000, "openai", "model-b", 0.75);
        third.turn = 2;
        third.request = 3;
        third.session = Some("s2".to_string());
        for record in [&first, &second, &third] {
            ledger.record(record).unwrap();
        }
        let usage = ledger.session_usage("s1").unwrap().unwrap();
        assert_eq!(usage.session, "s1");
        assert_eq!(usage.total.requests, 2);
        assert!((usage.total.cost_usd - 0.75).abs() < 1e-9);
        assert_eq!(usage.total.prompt_tokens(), 250);
        assert_eq!(usage.total.cache_tokens(), 50);
        assert_eq!(usage.turns.len(), 2);
        assert_eq!(usage.turns[0].turn, 1);
        assert_eq!(usage.turns[0].totals.requests, 1);
        assert!((usage.turns[0].totals.cost_usd - 0.25).abs() < 1e-9);
        assert_eq!(usage.turns[0].totals.cache_read_input_tokens, 20);
        assert_eq!(usage.turns[1].turn, 2);
        assert_eq!(usage.turns[1].totals.requests, 1);
        assert_eq!(usage.turns[1].totals.output_tokens, 50);
        assert!(ledger.session_usage("missing").unwrap().is_none());
        assert_eq!(ledger.latest_session().unwrap().as_deref(), Some("s2"));
        let latest = ledger.latest_session_usage().unwrap().unwrap();
        assert_eq!(latest.session, "s2");
        assert_eq!(latest.total.requests, 1);
    }

    #[test]
    fn records_without_turn_stay_out_of_turn_rows() {
        let path = temp_path("legacy");
        let ledger = UsageLedger::new(&path);
        ledger
            .record(&record(1_700_000_000_000, "anthropic", "model-a", 0.1))
            .unwrap();
        let usage = ledger.session_usage("s1").unwrap().unwrap();
        assert_eq!(usage.total.requests, 1);
        assert!(usage.turns.is_empty());
        assert!(UsageLedger::new(temp_path("legacy-empty"))
            .latest_session_usage()
            .unwrap()
            .is_none());
    }
}
