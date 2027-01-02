use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn next_id() -> String {
    let counter = ID_COUNTER.fetch_add(1, Ordering::SeqCst);
    format!("{:x}{:04x}", now_millis(), counter & 0xffff)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorklogEntry {
    pub id: String,
    pub session_id: Option<String>,
    pub task: String,
    pub started_at: u64,
    pub ended_at: u64,
    pub duration_ms: u64,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveTimer {
    pub session_id: Option<String>,
    pub task: String,
    pub started_at: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorklogTotal {
    pub key: String,
    pub total_ms: u64,
    pub entries: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorklogSummary {
    pub total_ms: u64,
    pub entries: usize,
    pub sessions: Vec<WorklogTotal>,
    pub tasks: Vec<WorklogTotal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct WorklogFilter {
    pub session_id: Option<String>,
    pub task: Option<String>,
    pub since: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct WorklogStore {
    root: PathBuf,
}

impl WorklogStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn default_store() -> Self {
        Self::new(tipple_config::paths().state_dir.join("worklog"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn entries_path(&self) -> PathBuf {
        self.root.join("entries.jsonl")
    }

    pub fn active_path(&self) -> PathBuf {
        self.root.join("active.json")
    }

    pub fn active(&self) -> Result<Option<ActiveTimer>, String> {
        let path = self.active_path();
        match fs::read_to_string(&path) {
            Ok(contents) => serde_json::from_str(&contents)
                .map(Some)
                .map_err(|err| format!("invalid active timer {}: {err}", path.display())),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("cannot read {}: {err}", path.display())),
        }
    }

    pub fn start(&self, task: &str, session_id: Option<&str>) -> Result<ActiveTimer, String> {
        self.start_at(task, session_id, now_millis())
    }

    pub fn start_at(
        &self,
        task: &str,
        session_id: Option<&str>,
        now: u64,
    ) -> Result<ActiveTimer, String> {
        let task = task.trim();
        if task.is_empty() {
            return Err("task must not be empty".to_string());
        }
        if let Some(active) = self.active()? {
            return Err(format!(
                "a timer is already running for `{}` (started {}); run `tipple worklog stop` first",
                active.task,
                format_timestamp(active.started_at)
            ));
        }
        fs::create_dir_all(&self.root)
            .map_err(|err| format!("cannot create {}: {err}", self.root.display()))?;
        let timer = ActiveTimer {
            session_id: session_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            task: task.to_string(),
            started_at: now,
        };
        let payload = serde_json::to_string_pretty(&timer)
            .map_err(|err| format!("cannot encode timer: {err}"))?;
        fs::write(self.active_path(), payload)
            .map_err(|err| format!("cannot write {}: {err}", self.active_path().display()))?;
        Ok(timer)
    }

    pub fn stop(&self) -> Result<WorklogEntry, String> {
        self.stop_at(now_millis())
    }

    pub fn stop_at(&self, now: u64) -> Result<WorklogEntry, String> {
        let active = self
            .active()?
            .ok_or_else(|| "no timer is running".to_string())?;
        let entry = self.record(
            &active.task,
            active.session_id.as_deref(),
            active.started_at,
            now.max(active.started_at),
            None,
        )?;
        let path = self.active_path();
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("cannot remove {}: {err}", path.display())),
        }
        Ok(entry)
    }

    pub fn add(
        &self,
        task: &str,
        session_id: Option<&str>,
        duration_ms: u64,
        note: Option<&str>,
    ) -> Result<WorklogEntry, String> {
        let now = now_millis();
        let started_at = now.saturating_sub(duration_ms);
        self.record(task, session_id, started_at, now, note)
    }

    fn record(
        &self,
        task: &str,
        session_id: Option<&str>,
        started_at: u64,
        ended_at: u64,
        note: Option<&str>,
    ) -> Result<WorklogEntry, String> {
        let task = task.trim();
        if task.is_empty() {
            return Err("task must not be empty".to_string());
        }
        let entry = WorklogEntry {
            id: next_id(),
            session_id: session_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            task: task.to_string(),
            started_at,
            ended_at,
            duration_ms: ended_at.saturating_sub(started_at),
            note: note
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
        };
        fs::create_dir_all(&self.root)
            .map_err(|err| format!("cannot create {}: {err}", self.root.display()))?;
        let mut line =
            serde_json::to_string(&entry).map_err(|err| format!("cannot encode entry: {err}"))?;
        line.push('\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.entries_path())
            .map_err(|err| format!("cannot open {}: {err}", self.entries_path().display()))?;
        file.write_all(line.as_bytes())
            .map_err(|err| format!("cannot write {}: {err}", self.entries_path().display()))?;
        Ok(entry)
    }

    pub fn entries(&self) -> Result<Vec<WorklogEntry>, String> {
        Ok(self.entries_with_skipped()?.0)
    }

    pub fn entries_with_skipped(&self) -> Result<(Vec<WorklogEntry>, usize), String> {
        let path = self.entries_path();
        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok((Vec::new(), 0)),
            Err(err) => return Err(format!("cannot read {}: {err}", path.display())),
        };
        let mut entries = Vec::new();
        let mut skipped = 0usize;
        for line in contents.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<WorklogEntry>(line) {
                Ok(entry) => entries.push(entry),
                Err(_) => skipped += 1,
            }
        }
        Ok((entries, skipped))
    }

    pub fn filter(&self, filter: &WorklogFilter) -> Result<Vec<WorklogEntry>, String> {
        Ok(self.filter_with_skipped(filter)?.0)
    }

    pub fn filter_with_skipped(
        &self,
        filter: &WorklogFilter,
    ) -> Result<(Vec<WorklogEntry>, usize), String> {
        let (entries, skipped) = self.entries_with_skipped()?;
        let task = filter
            .task
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase);
        let session = filter
            .session_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let entries: Vec<WorklogEntry> = entries
            .into_iter()
            .filter(|entry| {
                if let Some(session) = &session {
                    if entry.session_id.as_deref() != Some(session.as_str()) {
                        return false;
                    }
                }
                if let Some(task) = &task {
                    if !entry.task.to_ascii_lowercase().contains(task) {
                        return false;
                    }
                }
                if let Some(since) = filter.since {
                    if entry.ended_at < since {
                        return false;
                    }
                }
                true
            })
            .collect();
        Ok((entries, skipped))
    }

    pub fn summary(&self, entries: &[WorklogEntry]) -> WorklogSummary {
        fn totals<F: Fn(&WorklogEntry) -> String>(
            entries: &[WorklogEntry],
            key: F,
        ) -> Vec<WorklogTotal> {
            let mut map: std::collections::BTreeMap<String, (u64, usize)> =
                std::collections::BTreeMap::new();
            for entry in entries {
                let slot = map.entry(key(entry)).or_insert((0, 0));
                slot.0 += entry.duration_ms;
                slot.1 += 1;
            }
            let mut totals: Vec<WorklogTotal> = map
                .into_iter()
                .map(|(key, (total_ms, entries))| WorklogTotal {
                    key,
                    total_ms,
                    entries,
                })
                .collect();
            totals.sort_by(|a, b| b.total_ms.cmp(&a.total_ms).then_with(|| a.key.cmp(&b.key)));
            totals
        }
        WorklogSummary {
            total_ms: entries.iter().map(|entry| entry.duration_ms).sum(),
            entries: entries.len(),
            sessions: totals(entries, |entry| {
                entry
                    .session_id
                    .clone()
                    .unwrap_or_else(|| "unassigned".to_string())
            }),
            tasks: totals(entries, |entry| entry.task.clone()),
        }
    }
}

pub fn format_duration(ms: u64) -> String {
    let total_seconds = ms / 1000;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{seconds}s")
    }
}

pub fn format_timestamp(ms: u64) -> String {
    let seconds = ms / 1000;
    let days = (seconds / 86_400) as i64;
    let remainder = seconds % 86_400;
    let hours = remainder / 3600;
    let minutes = (remainder % 3600) / 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02} {hours:02}:{minutes:02} UTC")
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let y = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let mp = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    (year, month as u32, day as u32)
}

pub fn format_entry_line(entry: &WorklogEntry) -> String {
    let session = entry.session_id.as_deref().unwrap_or("unassigned");
    let note = entry
        .note
        .as_deref()
        .map(|note| format!("  ({note})"))
        .unwrap_or_default();
    format!(
        "{}  {:>8}  {}  session={}{}",
        format_timestamp(entry.started_at),
        format_duration(entry.duration_ms),
        entry.task,
        session,
        note
    )
}

pub fn format_entries(entries: &[WorklogEntry]) -> String {
    if entries.is_empty() {
        return "no worklog entries\n".to_string();
    }
    let mut out = String::new();
    for entry in entries {
        out.push_str(&format_entry_line(entry));
        out.push('\n');
    }
    out
}

pub fn format_summary(summary: &WorklogSummary) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "total: {} across {} entr{}\n",
        format_duration(summary.total_ms),
        summary.entries,
        if summary.entries == 1 { "y" } else { "ies" }
    ));
    if !summary.tasks.is_empty() {
        out.push_str("\nby task:\n");
        for total in &summary.tasks {
            out.push_str(&format!(
                "  {:>8}  {}  ({} entr{})\n",
                format_duration(total.total_ms),
                total.key,
                total.entries,
                if total.entries == 1 { "y" } else { "ies" }
            ));
        }
    }
    if !summary.sessions.is_empty() {
        out.push_str("\nby session:\n");
        for total in &summary.sessions {
            out.push_str(&format!(
                "  {:>8}  {}  ({} entr{})\n",
                format_duration(total.total_ms),
                total.key,
                total.entries,
                if total.entries == 1 { "y" } else { "ies" }
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = ID_COUNTER.fetch_add(1, Ordering::SeqCst);
            let path = std::env::temp_dir().join(format!(
                "tipple-worklog-{label}-{}-{id}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[test]
    fn start_stop_records_duration_and_clears_timer() {
        let dir = TempDir::new("timer");
        let store = WorklogStore::new(&dir.path);
        let timer = store.start_at("fix parser", Some("sess-1"), 1_000).unwrap();
        assert_eq!(timer.task, "fix parser");
        assert!(store.start_at("other", None, 2_000).is_err());
        let entry = store.stop_at(61_000).unwrap();
        assert_eq!(entry.duration_ms, 60_000);
        assert_eq!(entry.session_id.as_deref(), Some("sess-1"));
        assert!(store.active().unwrap().is_none());
        assert!(store.stop().is_err());
        let entries = store.entries().unwrap();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn corrupt_entry_lines_are_counted_as_skipped() {
        let dir = TempDir::new("corrupt");
        let store = WorklogStore::new(&dir.path);
        store
            .record("fix parser", Some("sess-1"), 1_000, 61_000, None)
            .unwrap();
        let mut contents = fs::read_to_string(store.entries_path()).unwrap();
        contents.push_str("{not a worklog entry\n");
        contents.push_str("\n");
        fs::write(store.entries_path(), contents).unwrap();

        assert_eq!(store.entries().unwrap().len(), 1);
        let (entries, skipped) = store.entries_with_skipped().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(skipped, 1);
        let (filtered, skipped) = store
            .filter_with_skipped(&WorklogFilter::default())
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(skipped, 1);
    }

    #[test]
    fn entries_filter_by_session_task_and_since() {
        let dir = TempDir::new("filter");
        let store = WorklogStore::new(&dir.path);
        store
            .record("fix parser", Some("sess-1"), 1_000, 61_000, None)
            .unwrap();
        store
            .record("write docs", Some("sess-2"), 2_000, 302_000, Some("guide"))
            .unwrap();
        store
            .record("review pr", None, 3_000, 33_000, None)
            .unwrap();
        let by_session = store
            .filter(&WorklogFilter {
                session_id: Some("sess-1".to_string()),
                ..WorklogFilter::default()
            })
            .unwrap();
        assert_eq!(by_session.len(), 1);
        assert_eq!(by_session[0].task, "fix parser");
        let by_task = store
            .filter(&WorklogFilter {
                task: Some("docs".to_string()),
                ..WorklogFilter::default()
            })
            .unwrap();
        assert_eq!(by_task.len(), 1);
        assert_eq!(by_task[0].note.as_deref(), Some("guide"));
        let recent = store
            .filter(&WorklogFilter {
                since: Some(50_000),
                ..WorklogFilter::default()
            })
            .unwrap();
        assert_eq!(recent.len(), 2);
    }

    #[test]
    fn summary_totals_by_task_and_session() {
        let dir = TempDir::new("summary");
        let store = WorklogStore::new(&dir.path);
        store
            .record("fix parser", Some("sess-1"), 0, 60_000, None)
            .unwrap();
        store
            .record("fix parser", Some("sess-1"), 0, 120_000, None)
            .unwrap();
        store
            .record("write docs", Some("sess-2"), 0, 30_000, None)
            .unwrap();
        let entries = store.entries().unwrap();
        let summary = store.summary(&entries);
        assert_eq!(summary.total_ms, 210_000);
        assert_eq!(summary.entries, 3);
        assert_eq!(summary.tasks[0].key, "fix parser");
        assert_eq!(summary.tasks[0].total_ms, 180_000);
        assert_eq!(summary.sessions[0].key, "sess-1");
        assert_eq!(summary.sessions[0].total_ms, 180_000);
        assert_eq!(format_duration(210_000), "3m");
        assert_eq!(format_duration(3_900_000), "1h 5m");
        let rendered = format_summary(&summary);
        assert!(rendered.contains("by task:"));
        assert!(rendered.contains("fix parser"));
        assert!(rendered.contains("sess-2"));
    }

    #[test]
    fn timestamps_format_epochs() {
        assert_eq!(format_timestamp(0), "1970-01-01 00:00 UTC");
        assert_eq!(format_timestamp(1_700_000_000_000), "2023-11-14 22:13 UTC");
    }

    #[test]
    fn task_validation_and_empty_store_handling() {
        let dir = TempDir::new("empty");
        let store = WorklogStore::new(&dir.path);
        assert!(store.active().unwrap().is_none());
        assert!(store.entries().unwrap().is_empty());
        assert!(store
            .start_at("   ", None, 1_000)
            .unwrap_err()
            .contains("empty"));
        assert!(store.add("", None, 1_000, None).is_err());
        assert!(store.stop_at(1_000).unwrap_err().contains("no timer"));
        assert_eq!(format_entries(&[]), "no worklog entries\n");
        assert_eq!(format_duration(0), "0s");
        assert_eq!(format_duration(45_000), "45s");
        assert_eq!(format_duration(3_600_000), "1h 0m");
        let summary = store.summary(&[]);
        assert_eq!(format_summary(&summary), "total: 0s across 0 entries\n");
        assert_eq!(store.root(), dir.path.as_path());
    }

    #[test]
    fn entry_lines_show_session_and_note() {
        let dir = TempDir::new("lines");
        let store = WorklogStore::new(&dir.path);
        let entry = store
            .record(
                "fix parser",
                Some(" sess-1 "),
                0,
                120_000,
                Some(" details "),
            )
            .unwrap();
        assert_eq!(entry.session_id.as_deref(), Some("sess-1"));
        assert_eq!(entry.note.as_deref(), Some("details"));
        let line = format_entry_line(&entry);
        assert!(line.contains("1970-01-01 00:00 UTC"));
        assert!(line.contains("2m"));
        assert!(line.contains("fix parser"));
        assert!(line.contains("session=sess-1"));
        assert!(line.contains("(details)"));
        let rendered = format_entries(&store.entries().unwrap());
        assert_eq!(rendered.lines().count(), 1);
        assert!(rendered.ends_with('\n'));
        let plain = store.record("review", None, 0, 1_000, None).unwrap();
        let plain_line = format_entry_line(&plain);
        assert!(plain_line.contains("session=unassigned"));
        assert!(!plain_line.contains('('));
    }

    #[test]
    fn stop_at_never_produces_negative_durations() {
        let dir = TempDir::new("clamp");
        let store = WorklogStore::new(&dir.path);
        store.start_at("clock skew", None, 5_000).unwrap();
        let entry = store.stop_at(1_000).unwrap();
        assert_eq!(entry.duration_ms, 0);
        assert_eq!(entry.started_at, 5_000);
        assert_eq!(entry.ended_at, 5_000);
        assert!(store.active().unwrap().is_none());
    }

    #[test]
    fn corrupt_active_timer_errors_and_entries_skip_malformed_lines() {
        let dir = TempDir::new("corrupt");
        let store = WorklogStore::new(&dir.path);
        fs::write(store.active_path(), "not json").unwrap();
        let error = store.active().unwrap_err();
        assert!(error.contains("invalid active timer"));
        assert!(store.start_at("new task", None, 1_000).is_err());
        let good = store.record("valid task", None, 0, 1_000, None).unwrap();
        let good_line = serde_json::to_string(&good).unwrap();
        fs::write(
            store.entries_path(),
            format!("{good_line}\n\nnot json\n{{\"truncated\":\n"),
        )
        .unwrap();
        let entries = store.entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, good.id);
        assert_eq!(entries[0].task, "valid task");
    }
}
