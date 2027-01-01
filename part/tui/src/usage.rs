use std::collections::BTreeMap;

use tipple_session::{SessionUsage, TurnUsage, UsageLedger, UsageSummary, UsageTotals};

pub const DEFAULT_DAYS: usize = 7;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageTotalsView {
    pub cost_micros: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub requests: u64,
}

impl UsageTotalsView {
    pub fn from_totals(totals: &UsageTotals) -> Self {
        Self {
            cost_micros: micros(totals.cost_usd),
            input_tokens: totals.input_tokens,
            output_tokens: totals.output_tokens,
            requests: totals.requests,
        }
    }

    pub fn tokens(&self) -> u64 {
        self.input_tokens + self.output_tokens
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageDayView {
    pub day: String,
    pub totals: UsageTotalsView,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnUsageView {
    pub turn: u32,
    pub totals: UsageTotalsView,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionUsageView {
    pub session: String,
    pub total: UsageTotalsView,
    pub turns: Vec<TurnUsageView>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageView {
    pub total: UsageTotalsView,
    pub today: UsageTotalsView,
    pub last_days: Vec<UsageDayView>,
    pub by_model: Vec<(String, UsageTotalsView)>,
    pub by_provider: Vec<(String, UsageTotalsView)>,
    pub session: Option<SessionUsageView>,
}

pub fn micros(cost_usd: f64) -> u64 {
    if cost_usd <= 0.0 {
        0
    } else {
        (cost_usd * 1_000_000.0).round() as u64
    }
}

pub fn cost_text(cost_micros: u64) -> String {
    format!("${:.4}", cost_micros as f64 / 1_000_000.0)
}

pub fn bar(cost_micros: u64, max_micros: u64, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let filled = if max_micros == 0 || cost_micros == 0 {
        0
    } else {
        let scaled =
            (cost_micros as u128 * width as u128 + (max_micros as u128 / 2)) / max_micros as u128;
        (scaled as usize).clamp(1, width)
    };
    let mut out = String::new();
    for _ in 0..filled {
        out.push('█');
    }
    for _ in filled..width {
        out.push('░');
    }
    out
}

fn sorted_groups(groups: &BTreeMap<String, UsageTotals>) -> Vec<(String, UsageTotalsView)> {
    let mut rows: Vec<(String, UsageTotalsView)> = groups
        .iter()
        .map(|(name, totals)| (name.clone(), UsageTotalsView::from_totals(totals)))
        .collect();
    rows.sort_by(|a, b| {
        b.1.cost_micros
            .cmp(&a.1.cost_micros)
            .then_with(|| b.1.requests.cmp(&a.1.requests))
            .then_with(|| a.0.cmp(&b.0))
    });
    rows
}

pub fn from_summary(summary: &UsageSummary) -> UsageView {
    let today = summary
        .last_days
        .last()
        .map(|day| UsageTotalsView {
            cost_micros: micros(day.cost_usd),
            input_tokens: day.input_tokens,
            output_tokens: day.output_tokens,
            requests: day.requests,
        })
        .unwrap_or_default();
    let last_days = summary
        .last_days
        .iter()
        .map(|day| UsageDayView {
            day: day.day.clone(),
            totals: UsageTotalsView {
                cost_micros: micros(day.cost_usd),
                input_tokens: day.input_tokens,
                output_tokens: day.output_tokens,
                requests: day.requests,
            },
        })
        .collect();
    UsageView {
        total: UsageTotalsView::from_totals(&summary.total),
        today,
        last_days,
        by_model: sorted_groups(&summary.by_model),
        by_provider: sorted_groups(&summary.by_provider),
        session: None,
    }
}

pub fn from_session_usage(usage: &SessionUsage) -> SessionUsageView {
    SessionUsageView {
        session: usage.session.clone(),
        total: UsageTotalsView::from_totals(&usage.total),
        turns: usage
            .turns
            .iter()
            .map(|turn| TurnUsageView {
                turn: turn.turn,
                totals: UsageTotalsView::from_totals(&turn.totals),
            })
            .collect(),
    }
}

pub fn from_summary_with_session(
    summary: &UsageSummary,
    session: Option<&SessionUsage>,
) -> UsageView {
    let mut view = from_summary(summary);
    view.session = session.map(from_session_usage);
    view
}

pub fn load_view(ledger: &UsageLedger, days: usize, now_ms: u64) -> Result<UsageView, String> {
    load_view_for_session(ledger, days, now_ms, None)
}

pub fn load_view_for_session(
    ledger: &UsageLedger,
    days: usize,
    now_ms: u64,
    session_id: Option<&str>,
) -> Result<UsageView, String> {
    let summary = ledger
        .summary(days, now_ms)
        .map_err(|err| err.to_string())?;
    let session = match session_id {
        Some(id) if !id.is_empty() => ledger.session_usage(id).map_err(|err| err.to_string())?,
        _ => ledger
            .latest_session_usage()
            .map_err(|err| err.to_string())?,
    };
    Ok(from_summary_with_session(&summary, session.as_ref()))
}

pub fn load_default(days: usize) -> Result<UsageView, String> {
    load_default_for_session(days, None)
}

pub fn load_default_for_session(
    days: usize,
    session_id: Option<&str>,
) -> Result<UsageView, String> {
    load_view_for_session(
        &UsageLedger::default_state(),
        days,
        tipple_session::ledger::now_millis(),
        session_id,
    )
}

fn session_lines(view: &UsageView, bar_width: usize) -> Vec<String> {
    let session = match &view.session {
        Some(session) => session,
        None => return vec!["Session    (none)".to_string()],
    };
    let mut lines = vec![format!(
        "Session {}  {}  {} requests  {} tokens",
        session.session,
        cost_text(session.total.cost_micros),
        session.total.requests,
        session.total.tokens()
    )];
    if session.turns.is_empty() {
        lines.push("  (no per-turn rows)".to_string());
        return lines;
    }
    let max_turn = session
        .turns
        .iter()
        .map(|turn| turn.totals.cost_micros)
        .max()
        .unwrap_or(0);
    for turn in &session.turns {
        lines.push(format!(
            "  turn {:<3} {}  {}  {} tok  {} req",
            turn.turn,
            bar(turn.totals.cost_micros, max_turn, bar_width),
            cost_text(turn.totals.cost_micros),
            turn.totals.tokens(),
            turn.totals.requests
        ));
    }
    lines
}

pub fn summary_lines(view: &UsageView, days: usize, bar_width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(format!("Usage (last {days} days)"));
    lines.push(String::new());
    lines.push(format!(
        "Today      {}  {} requests  {} tokens",
        cost_text(view.today.cost_micros),
        view.today.requests,
        view.today.tokens()
    ));
    lines.push(String::new());
    lines.extend(session_lines(view, bar_width));
    lines.push(String::new());
    lines.push("Last days".to_string());
    let max_day = view
        .last_days
        .iter()
        .map(|day| day.totals.cost_micros)
        .max()
        .unwrap_or(0);
    for day in &view.last_days {
        lines.push(format!(
            "  {}  {}  {}  {} req",
            day.day,
            bar(day.totals.cost_micros, max_day, bar_width),
            cost_text(day.totals.cost_micros),
            day.totals.requests
        ));
    }
    lines.push(String::new());
    lines.push("By model".to_string());
    push_groups(&mut lines, &view.by_model, bar_width);
    lines.push(String::new());
    lines.push("By provider".to_string());
    push_groups(&mut lines, &view.by_provider, bar_width);
    lines.push(String::new());
    lines.push(format!(
        "Total      {}  {} requests  {} tokens",
        cost_text(view.total.cost_micros),
        view.total.requests,
        view.total.tokens()
    ));
    lines
}

fn push_groups(lines: &mut Vec<String>, groups: &[(String, UsageTotalsView)], bar_width: usize) {
    if groups.is_empty() {
        lines.push("  (none)".to_string());
        return;
    }
    let max = groups
        .iter()
        .map(|(_, totals)| totals.cost_micros)
        .max()
        .unwrap_or(0);
    for (name, totals) in groups {
        lines.push(format!(
            "  {name:<20} {}  {}  {} req",
            bar(totals.cost_micros, max, bar_width),
            cost_text(totals.cost_micros),
            totals.requests
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn totals(cost: f64, input: u64, output: u64, requests: u64) -> UsageTotals {
        UsageTotals {
            cost_usd: cost,
            input_tokens: input,
            output_tokens: output,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
            requests,
        }
    }

    fn sample_summary() -> UsageSummary {
        let mut by_day = BTreeMap::new();
        by_day.insert("2027-01-01".to_string(), totals(1.5, 100, 50, 2));
        by_day.insert("2026-12-31".to_string(), totals(0.25, 40, 10, 1));
        let mut by_model = BTreeMap::new();
        by_model.insert("model-a".to_string(), totals(1.25, 80, 30, 2));
        by_model.insert("model-b".to_string(), totals(0.5, 60, 30, 1));
        let mut by_provider = BTreeMap::new();
        by_provider.insert("anthropic".to_string(), totals(1.5, 100, 50, 2));
        by_provider.insert("openai".to_string(), totals(0.25, 40, 10, 1));
        UsageSummary {
            total: totals(1.75, 140, 60, 3),
            by_day,
            by_model,
            by_provider,
            last_days: vec![
                tipple_session::DailyUsage {
                    day: "2026-12-31".to_string(),
                    cost_usd: 0.25,
                    input_tokens: 40,
                    output_tokens: 10,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    requests: 1,
                },
                tipple_session::DailyUsage {
                    day: "2027-01-01".to_string(),
                    cost_usd: 1.5,
                    input_tokens: 100,
                    output_tokens: 50,
                    cache_creation_input_tokens: 0,
                    cache_read_input_tokens: 0,
                    requests: 2,
                },
            ],
        }
    }

    #[test]
    fn view_uses_micros_and_sorts_groups_by_cost() {
        let view = from_summary(&sample_summary());
        assert_eq!(view.total.cost_micros, 1_750_000);
        assert_eq!(view.total.requests, 3);
        assert_eq!(view.today.cost_micros, 1_500_000);
        assert_eq!(view.today.tokens(), 150);
        assert_eq!(view.last_days.len(), 2);
        assert_eq!(view.by_model[0].0, "model-a");
        assert_eq!(view.by_model[0].1.cost_micros, 1_250_000);
        assert_eq!(view.by_model[1].0, "model-b");
        assert_eq!(view.by_provider[0].0, "anthropic");
        assert_eq!(view.by_provider[1].0, "openai");
    }

    #[test]
    fn bar_scales_with_max_and_never_hides_small_costs() {
        assert_eq!(bar(0, 100, 10), "░░░░░░░░░░");
        assert_eq!(bar(100, 100, 10), "██████████");
        assert_eq!(bar(50, 100, 10), "█████░░░░░");
        assert_eq!(bar(1, 1_000_000, 10), "█░░░░░░░░░");
        assert_eq!(bar(100, 100, 0), "");
        assert_eq!(bar(10, 0, 4), "░░░░");
    }

    #[test]
    fn summary_lines_report_today_days_models_and_providers() {
        let view = from_summary(&sample_summary());
        let text = summary_lines(&view, 7, 8).join("\n");
        assert!(text.contains("Usage (last 7 days)"));
        assert!(text.contains("Today      $1.5000  2 requests  150 tokens"));
        assert!(text.contains("2027-01-01"));
        assert!(text.contains("$1.5000"));
        assert!(text.contains("model-a"));
        assert!(text.contains("anthropic"));
        assert!(text.contains("Total      $1.7500  3 requests  200 tokens"));
    }

    #[test]
    fn empty_groups_render_a_placeholder() {
        let view = UsageView::default();
        let text = summary_lines(&view, 7, 8).join("\n");
        assert!(text.contains("(none)"));
        assert!(text.contains("Today      $0.0000  0 requests  0 tokens"));
        assert!(text.contains("Session    (none)"));
    }

    #[test]
    fn session_lines_report_running_cost_and_per_turn_rows() {
        let usage = SessionUsage {
            session: "s1".to_string(),
            total: totals(0.9, 300, 90, 3),
            turns: vec![
                TurnUsage {
                    turn: 1,
                    totals: totals(0.3, 100, 30, 1),
                },
                TurnUsage {
                    turn: 2,
                    totals: totals(0.6, 200, 60, 2),
                },
            ],
        };
        let mut view = from_summary(&sample_summary());
        view.session = Some(from_session_usage(&usage));
        let text = summary_lines(&view, 7, 8).join("\n");
        assert!(text.contains("Session s1  $0.9000  3 requests  390 tokens"));
        assert!(text.contains("turn 1"));
        assert!(text.contains("turn 2"));
        assert!(text.contains("$0.3000"));
        assert!(text.contains("$0.6000"));
        assert!(text.contains("2 req"));
    }

    #[test]
    fn session_without_turn_rows_renders_a_placeholder() {
        let usage = SessionUsage {
            session: "s2".to_string(),
            total: totals(0.1, 10, 5, 1),
            turns: Vec::new(),
        };
        let mut view = from_summary(&sample_summary());
        view.session = Some(from_session_usage(&usage));
        let text = summary_lines(&view, 7, 8).join("\n");
        assert!(text.contains("Session s2"));
        assert!(text.contains("(no per-turn rows)"));
    }

    #[test]
    fn load_view_for_session_reads_turn_rows_from_the_ledger() {
        let dir = std::env::temp_dir().join(format!("tipple-usage-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let ledger = UsageLedger::new(dir.join("ledger.jsonl"));
        let record = |session: &str, turn: u32, cost: f64| tipple_session::UsageRecord {
            timestamp: 1_700_000_000_000,
            session: Some(session.to_string()),
            turn,
            request: turn,
            provider: "anthropic".to_string(),
            model: "model-a".to_string(),
            input_tokens: 100,
            output_tokens: 20,
            cache_creation_input_tokens: 0,
            cache_read_input_tokens: 0,
            cost_usd: cost,
        };
        ledger.record(&record("s1", 1, 0.25)).unwrap();
        ledger.record(&record("s1", 2, 0.50)).unwrap();
        ledger.record(&record("s2", 1, 0.10)).unwrap();
        let now = 1_700_000_000_000;
        let explicit = load_view_for_session(&ledger, 7, now, Some("s1")).unwrap();
        let session = explicit.session.as_ref().unwrap();
        assert_eq!(session.session, "s1");
        assert_eq!(session.turns.len(), 2);
        assert_eq!(session.turns[1].turn, 2);
        assert_eq!(session.turns[1].totals.cost_micros, 500_000);
        let latest = load_view(&ledger, 7, now).unwrap();
        assert_eq!(latest.session.unwrap().session, "s2");
    }
}
