use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use tipple_session::ledger::{day_index, day_string_from_index};
use tipple_session::{UsageLedger, UsageRecord};

use crate::usage::{bar, cost_text, micros};

pub const DEFAULT_STATS_DAYS: usize = 30;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatsTotals {
    pub cost_micros: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub requests: u64,
    pub sessions: u64,
}

impl StatsTotals {
    pub fn tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatsGroup {
    pub name: String,
    pub totals: StatsTotals,
    pub share_bp: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatsDay {
    pub day: String,
    pub totals: StatsTotals,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatsView {
    pub days: usize,
    pub total: StatsTotals,
    pub peak_day: Option<StatsDay>,
    pub by_day: Vec<StatsDay>,
    pub by_model: Vec<StatsGroup>,
    pub by_provider: Vec<StatsGroup>,
}

#[derive(Debug, Clone, Default)]
struct Accumulator {
    cost_usd: f64,
    input_tokens: u64,
    output_tokens: u64,
    cache_creation_input_tokens: u64,
    cache_read_input_tokens: u64,
    requests: u64,
    sessions: BTreeSet<String>,
}

impl Accumulator {
    fn add(&mut self, record: &UsageRecord) {
        self.cost_usd += record.cost_usd;
        self.input_tokens += record.input_tokens as u64;
        self.output_tokens += record.output_tokens as u64;
        self.cache_creation_input_tokens += record.cache_creation_input_tokens as u64;
        self.cache_read_input_tokens += record.cache_read_input_tokens as u64;
        self.requests += 1;
        if let Some(session) = &record.session {
            if !session.is_empty() {
                self.sessions.insert(session.clone());
            }
        }
    }

    fn totals(&self) -> StatsTotals {
        StatsTotals {
            cost_micros: micros(self.cost_usd),
            input_tokens: self.input_tokens,
            output_tokens: self.output_tokens,
            cache_creation_input_tokens: self.cache_creation_input_tokens,
            cache_read_input_tokens: self.cache_read_input_tokens,
            requests: self.requests,
            sessions: self.sessions.len() as u64,
        }
    }
}

fn groups(map: &BTreeMap<String, Accumulator>, total_cost_micros: u64) -> Vec<StatsGroup> {
    let mut rows: Vec<StatsGroup> = map
        .iter()
        .map(|(name, accumulator)| {
            let totals = accumulator.totals();
            let share_bp = if total_cost_micros == 0 {
                0
            } else {
                ((totals.cost_micros as u128 * 10_000) / total_cost_micros as u128) as u64
            };
            StatsGroup {
                name: name.clone(),
                totals,
                share_bp,
            }
        })
        .collect();
    rows.sort_by(|left, right| {
        right
            .totals
            .cost_micros
            .cmp(&left.totals.cost_micros)
            .then_with(|| right.totals.requests.cmp(&left.totals.requests))
            .then_with(|| left.name.cmp(&right.name))
    });
    rows
}

pub fn build_view(records: &[UsageRecord], days: usize, now_ms: u64) -> StatsView {
    let days = days.max(1);
    let today = day_index(now_ms);
    let first = today - (days as i64 - 1);
    let mut total = Accumulator::default();
    let mut by_day: BTreeMap<String, Accumulator> = BTreeMap::new();
    let mut by_model: BTreeMap<String, Accumulator> = BTreeMap::new();
    let mut by_provider: BTreeMap<String, Accumulator> = BTreeMap::new();
    for record in records {
        let index = day_index(record.timestamp);
        if index < first || index > today {
            continue;
        }
        total.add(record);
        by_day
            .entry(day_string_from_index(index))
            .or_default()
            .add(record);
        by_model
            .entry(record.model.clone())
            .or_default()
            .add(record);
        by_provider
            .entry(record.provider.clone())
            .or_default()
            .add(record);
    }
    let total_view = total.totals();
    let mut all_days = Vec::new();
    for index in first..=today {
        let day = day_string_from_index(index);
        let totals = by_day
            .get(&day)
            .map(Accumulator::totals)
            .unwrap_or_default();
        all_days.push(StatsDay { day, totals });
    }
    let peak_day = all_days
        .iter()
        .filter(|day| day.totals.cost_micros > 0)
        .max_by(|left, right| {
            left.totals
                .cost_micros
                .cmp(&right.totals.cost_micros)
                .then_with(|| right.day.cmp(&left.day))
        })
        .cloned();
    let by_model = groups(&by_model, total_view.cost_micros);
    let by_provider = groups(&by_provider, total_view.cost_micros);
    StatsView {
        days,
        total: total_view,
        peak_day,
        by_day: all_days,
        by_model,
        by_provider,
    }
}

pub fn load_from(ledger: &UsageLedger, days: usize, now_ms: u64) -> Result<StatsView, String> {
    let records = ledger.entries().map_err(|err| err.to_string())?;
    Ok(build_view(&records, days, now_ms))
}

pub fn load_default(days: usize) -> Result<StatsView, String> {
    load_from(
        &UsageLedger::default_state(),
        days,
        tipple_session::ledger::now_millis(),
    )
}

pub fn avg_cost_per_request(totals: &StatsTotals) -> f64 {
    if totals.requests == 0 {
        0.0
    } else {
        totals.cost_micros as f64 / 1_000_000.0 / totals.requests as f64
    }
}

pub fn avg_tokens_per_request(totals: &StatsTotals) -> u64 {
    if totals.requests == 0 {
        0
    } else {
        totals.tokens() / totals.requests
    }
}

pub fn avg_cost_per_day(totals: &StatsTotals, days: usize) -> f64 {
    let days = days.max(1);
    totals.cost_micros as f64 / 1_000_000.0 / days as f64
}

pub fn format_count(value: u64) -> String {
    let text = value.to_string();
    let mut out = String::new();
    for (index, ch) in text.chars().enumerate() {
        if index > 0 && (text.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn format_stats(view: &StatsView) -> String {
    let mut lines = Vec::new();
    let total = &view.total;
    lines.push(format!("Cost analytics (last {} days)", view.days));
    lines.push(String::new());
    lines.push(format!(
        "Spend      {}  {} requests  {} sessions",
        cost_text(total.cost_micros),
        total.requests,
        total.sessions
    ));
    lines.push(format!(
        "Tokens     {} total  ({} in / {} out, {} cache read, {} cache write)",
        format_count(total.tokens()),
        format_count(total.input_tokens),
        format_count(total.output_tokens),
        format_count(total.cache_read_input_tokens),
        format_count(total.cache_creation_input_tokens)
    ));
    lines.push(format!(
        "Averages   ${:.4} per request  {} tokens per request  ${:.4} per day",
        avg_cost_per_request(total),
        format_count(avg_tokens_per_request(total)),
        avg_cost_per_day(total, view.days)
    ));
    if let Some(peak) = &view.peak_day {
        lines.push(format!(
            "Peak day   {}  {}",
            peak.day,
            cost_text(peak.totals.cost_micros)
        ));
    }
    lines.push(String::new());
    lines.push("Spend over time".to_string());
    if view.by_day.iter().all(|day| day.totals.requests == 0) {
        lines.push("  (no usage in this period)".to_string());
    } else {
        let max_day = view
            .by_day
            .iter()
            .map(|day| day.totals.cost_micros)
            .max()
            .unwrap_or(0);
        for day in &view.by_day {
            lines.push(format!(
                "  {}  {}  {}  {} tok  {} req",
                day.day,
                bar(day.totals.cost_micros, max_day, 10),
                cost_text(day.totals.cost_micros),
                format_count(day.totals.tokens()),
                day.totals.requests
            ));
        }
    }
    lines.push(String::new());
    lines.push("Models".to_string());
    push_groups(&mut lines, &view.by_model);
    lines.push(String::new());
    lines.push("Providers".to_string());
    push_groups(&mut lines, &view.by_provider);
    lines.join("\n")
}

fn push_groups(lines: &mut Vec<String>, groups: &[StatsGroup]) {
    if groups.is_empty() {
        lines.push("  (none)".to_string());
        return;
    }
    let max = groups
        .iter()
        .map(|group| group.totals.cost_micros)
        .max()
        .unwrap_or(0);
    for group in groups {
        lines.push(format!(
            "  {:<20} {}  {}  {:>5.1}%  {} req  {} tok",
            group.name,
            bar(group.totals.cost_micros, max, 10),
            cost_text(group.totals.cost_micros),
            group.share_bp as f64 / 100.0,
            group.totals.requests,
            format_count(group.totals.tokens())
        ));
    }
}

fn totals_json(totals: &StatsTotals) -> Value {
    json!({
        "cost_usd": totals.cost_micros as f64 / 1_000_000.0,
        "cost_micros": totals.cost_micros,
        "input_tokens": totals.input_tokens,
        "output_tokens": totals.output_tokens,
        "tokens": totals.tokens(),
        "cache_creation_input_tokens": totals.cache_creation_input_tokens,
        "cache_read_input_tokens": totals.cache_read_input_tokens,
        "requests": totals.requests,
        "sessions": totals.sessions,
    })
}

pub fn stats_json(view: &StatsView) -> Value {
    let total = &view.total;
    let by_day: Vec<Value> = view
        .by_day
        .iter()
        .map(|day| {
            let mut value = totals_json(&day.totals);
            if let Some(object) = value.as_object_mut() {
                object.insert("day".to_string(), json!(day.day));
            }
            value
        })
        .collect();
    let by_model: Vec<Value> = view
        .by_model
        .iter()
        .map(|group| {
            let mut value = totals_json(&group.totals);
            if let Some(object) = value.as_object_mut() {
                object.insert("model".to_string(), json!(group.name));
                object.insert(
                    "share_percent".to_string(),
                    json!(group.share_bp as f64 / 100.0),
                );
            }
            value
        })
        .collect();
    let by_provider: Vec<Value> = view
        .by_provider
        .iter()
        .map(|group| {
            let mut value = totals_json(&group.totals);
            if let Some(object) = value.as_object_mut() {
                object.insert("provider".to_string(), json!(group.name));
                object.insert(
                    "share_percent".to_string(),
                    json!(group.share_bp as f64 / 100.0),
                );
            }
            value
        })
        .collect();
    json!({
        "days": view.days,
        "total": totals_json(total),
        "average": {
            "cost_per_request_usd": avg_cost_per_request(total),
            "tokens_per_request": avg_tokens_per_request(total),
            "cost_per_day_usd": avg_cost_per_day(total, view.days),
        },
        "peak_day": view.peak_day.as_ref().map(|day| json!({
            "day": day.day,
            "cost_usd": day.totals.cost_micros as f64 / 1_000_000.0,
        })),
        "by_day": by_day,
        "by_model": by_model,
        "by_provider": by_provider,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(
        day_offset: u64,
        session: &str,
        provider: &str,
        model: &str,
        cost: f64,
    ) -> UsageRecord {
        let day_ms = 86_400_000u64;
        let now = day_ms * 20_000;
        UsageRecord {
            timestamp: now - day_offset * day_ms,
            session: Some(session.to_string()),
            turn: 0,
            request: 0,
            provider: provider.to_string(),
            model: model.to_string(),
            input_tokens: 100,
            output_tokens: 50,
            cache_creation_input_tokens: 10,
            cache_read_input_tokens: 20,
            cost_usd: cost,
        }
    }

    #[test]
    fn builds_window_totals_series_and_groups() {
        let now = 86_400_000u64 * 20_000;
        let records = vec![
            record(0, "s1", "anthropic", "claude", 1.0),
            record(0, "s2", "anthropic", "claude", 0.5),
            record(1, "s1", "openai", "gpt", 0.25),
            record(10, "s9", "openai", "gpt", 9.0),
        ];
        let view = build_view(&records, 3, now);
        assert_eq!(view.days, 3);
        assert_eq!(view.by_day.len(), 3);
        assert_eq!(view.total.requests, 3);
        assert_eq!(view.total.sessions, 2);
        assert_eq!(view.total.cost_micros, 1_750_000);
        assert_eq!(view.total.tokens(), 450);
        assert_eq!(view.by_model[0].name, "claude");
        assert_eq!(view.by_model[0].share_bp, 8_571);
        assert_eq!(view.by_provider[0].name, "anthropic");
        assert_eq!(
            view.peak_day.as_ref().map(|day| day.day.clone()),
            Some(day_string_from_index(day_index(now)))
        );
    }

    #[test]
    fn empty_ledger_renders_placeholder_and_zero_averages() {
        let now = 86_400_000u64 * 20_000;
        let view = build_view(&[], 7, now);
        assert_eq!(view.by_day.len(), 7);
        assert!(view.peak_day.is_none());
        assert_eq!(avg_cost_per_request(&view.total), 0.0);
        assert_eq!(avg_tokens_per_request(&view.total), 0);
        let text = format_stats(&view);
        assert!(text.contains("Cost analytics (last 7 days)"));
        assert!(text.contains("(no usage in this period)"));
        assert!(text.contains("(none)"));
    }

    #[test]
    fn formats_counts_and_reports() {
        assert_eq!(format_count(0), "0");
        assert_eq!(format_count(1234), "1,234");
        assert_eq!(format_count(1234567), "1,234,567");
        let now = 86_400_000u64 * 20_000;
        let records = vec![record(0, "s1", "anthropic", "claude", 1.0)];
        let view = build_view(&records, 1, now);
        let text = format_stats(&view);
        assert!(text.contains("Spend      $1.0000  1 requests  1 sessions"));
        assert!(text.contains("claude"));
        assert!(text.contains("anthropic"));
        assert!(text.contains("Peak day"));
        let value = stats_json(&view);
        assert_eq!(value["total"]["requests"], 1);
        assert_eq!(value["by_day"].as_array().map(|items| items.len()), Some(1));
        assert_eq!(value["by_model"][0]["model"], "claude");
        assert_eq!(value["by_provider"][0]["provider"], "anthropic");
    }
}
