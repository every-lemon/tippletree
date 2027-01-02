use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tipple_config::LongSessionConfig;
use tipple_provider::{Message, Role, StopReason};
use tipple_session::Session;

use crate::agent::{AgentLoop, EventSink, LoopOutcome};
use crate::cancel::Cancellation;
use crate::event::AgentEvent;

pub const GOAL_MARKER: &str = "GOAL_MET";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LongSessionState {
    pub session_id: String,
    pub goal: String,
    pub prompt: String,
    pub config: LongSessionConfig,
    pub started_at_ms: u64,
    pub min_end_at_ms: u64,
    pub max_end_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    pub status: String,
    pub stop_reason: Option<String>,
    pub ticks: usize,
    pub idle_ticks: usize,
    pub error_ticks: usize,
    pub check_ins: usize,
    pub total_cost_usd: f64,
    pub last_output: Option<String>,
    pub report_path: Option<String>,
}

#[derive(Debug, Clone)]
pub struct LongSessionOptions {
    pub session_id: String,
    pub goal: String,
    pub prompt: String,
    pub config: LongSessionConfig,
    pub state_dir: Option<PathBuf>,
    pub session: Option<Arc<Session>>,
}

#[derive(Debug, Clone)]
pub struct LongSessionOutcome {
    pub state: LongSessionState,
    pub history: Vec<Message>,
    pub report_path: PathBuf,
    pub last_outcome: Option<LoopOutcome>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn long_state_dir(state_dir: Option<&Path>) -> PathBuf {
    state_dir
        .map(Path::to_path_buf)
        .unwrap_or_else(|| tipple_config::paths().state_dir)
        .join("long")
}

pub fn state_path(session_id: &str, state_dir: Option<&Path>) -> PathBuf {
    long_state_dir(state_dir).join(format!("{session_id}.json"))
}

pub fn log_path(session_id: &str, state_dir: Option<&Path>) -> PathBuf {
    long_state_dir(state_dir).join(format!("{session_id}.log.jsonl"))
}

pub fn report_path(session_id: &str, state_dir: Option<&Path>) -> PathBuf {
    long_state_dir(state_dir).join(format!("{session_id}-report.md"))
}

pub fn load_state(session_id: &str, state_dir: Option<&Path>) -> Option<LongSessionState> {
    let path = state_path(session_id, state_dir);
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn next_start_ms(spec: &str, now_ms: u64) -> u64 {
    let spec = spec.trim().to_ascii_lowercase();
    if spec.is_empty() || spec == "now" {
        return now_ms;
    }
    if let Some(rest) = spec.strip_prefix("in ") {
        let rest = rest.trim();
        for (suffix, multiplier) in [("s", 1_000u64), ("m", 60_000), ("h", 3_600_000)] {
            if let Some(value) = rest.strip_suffix(suffix) {
                if let Ok(value) = value.trim().parse::<u64>() {
                    return now_ms.saturating_add(value.saturating_mul(multiplier));
                }
            }
        }
    }
    if let Some((hour, minute)) = spec.split_once(':') {
        if let (Ok(hour), Ok(minute)) = (hour.parse::<u64>(), minute.parse::<u64>()) {
            if hour < 24 && minute < 60 {
                let day = now_ms % 86_400_000;
                let target = (hour * 3600 + minute * 60) * 1000;
                if target > day {
                    return now_ms - day + target;
                }
                return now_ms - day + 86_400_000 + target;
            }
        }
    }
    if let Ok(value) = spec.parse::<u64>() {
        if value >= 100_000_000_000 {
            return value;
        }
        if value > 1_000_000_000 {
            return value.saturating_mul(1000);
        }
    }
    now_ms
}

pub async fn run_long_session(
    agent: AgentLoop,
    mut history: Vec<Message>,
    options: LongSessionOptions,
    sink: EventSink,
    cancel: Cancellation,
) -> LongSessionOutcome {
    let state_dir = options.state_dir.clone();
    let existing = load_state(&options.session_id, state_dir.as_deref());
    let now = now_ms();
    let mut config = options.config.clone();
    if config.max_duration_secs < config.min_duration_secs {
        config.max_duration_secs = config.min_duration_secs;
    }
    let mut state = match existing {
        Some(mut state) => {
            state.config = config.clone();
            state.goal = options.goal.clone();
            state.status = "running".to_string();
            state
        }
        None => {
            let start = next_start_ms(&config.start_at, now);
            let min_end = start + config.min_duration_secs * 1000;
            let max_end = start + config.max_duration_secs.max(1) * 1000;
            LongSessionState {
                session_id: options.session_id.clone(),
                goal: options.goal.clone(),
                prompt: options.prompt.clone(),
                config: config.clone(),
                started_at_ms: start,
                min_end_at_ms: min_end,
                max_end_at_ms: max_end.max(min_end),
                finished_at_ms: None,
                status: "running".to_string(),
                stop_reason: None,
                ticks: 0,
                idle_ticks: 0,
                error_ticks: 0,
                check_ins: 0,
                total_cost_usd: 0.0,
                last_output: None,
                report_path: None,
            }
        }
    };
    if let Some(session) = &options.session {
        if let Ok(session_state) = session.state() {
            if let Some(cost) = session_state.cost_usd {
                if state.total_cost_usd <= 0.0 {
                    state.total_cost_usd = cost;
                }
            }
        }
    }
    let _ = fs::create_dir_all(long_state_dir(state_dir.as_deref()));
    let log_file = log_path(&options.session_id, state_dir.as_deref());
    let report_file = report_path(&options.session_id, state_dir.as_deref());
    let mut last_check_in_ms = now;
    let mut last_text: Option<String> = None;
    let mut last_outcome: Option<LoopOutcome> = None;
    let mut stop_reason = "max_duration".to_string();

    if now < state.started_at_ms {
        emit_update(&sink, "waiting", &state, None);
        append_log_line(
            &log_file,
            json!({
                "ts": now,
                "event": "waiting",
                "start_at_ms": state.started_at_ms
            }),
        );
        let wait_ms = state.started_at_ms.saturating_sub(now).max(1);
        if sleep_or_cancel(wait_ms, &cancel).await {
            stop_reason = "cancelled".to_string();
        }
    }

    if stop_reason != "cancelled" {
        loop {
            if cancel.is_cancelled() {
                stop_reason = "cancelled".to_string();
                break;
            }
            let now = now_ms();
            if now >= state.max_end_at_ms {
                stop_reason = "max_duration".to_string();
                break;
            }
            if state.ticks >= 1000 {
                stop_reason = "max_ticks".to_string();
                break;
            }
            state.ticks += 1;
            let tick = state.ticks;
            let prompt = if tick == 1 && history.is_empty() && !options.prompt.trim().is_empty() {
                options.prompt.clone()
            } else {
                continuation_prompt(&state, tick)
            };
            history.push(Message::user(prompt));
            let remaining_ms = state.max_end_at_ms.saturating_sub(now).max(1);
            let run_fut = agent.run(history.clone(), &sink, &cancel);
            tokio::pin!(run_fut);
            let mut timed_out = false;
            let outcome = tokio::select! {
                outcome = &mut run_fut => outcome,
                _ = tokio::time::sleep(Duration::from_millis(remaining_ms)) => {
                    cancel.cancel();
                    timed_out = true;
                    run_fut.await
                }
            };
            history = outcome.messages.clone();
            let total_cost = outcome.cost_usd.unwrap_or(state.total_cost_usd);
            let tick_cost = (total_cost - state.total_cost_usd).max(0.0);
            state.total_cost_usd = total_cost;
            let text = last_assistant_text(&history);
            let goal_met = text
                .as_deref()
                .map(|text| text.to_ascii_uppercase().contains(GOAL_MARKER))
                .unwrap_or(false);
            let error_tick = matches!(
                outcome.stop_reason,
                StopReason::Unknown | StopReason::Cancelled | StopReason::PauseTurn
            ) || outcome.permission_required.is_some();
            if error_tick {
                state.error_ticks += 1;
            } else {
                state.error_ticks = 0;
            }
            let same_text = text.is_some() && text == last_text;
            if same_text {
                state.idle_ticks += 1;
            } else {
                state.idle_ticks = 0;
                last_text = text.clone();
            }
            state.last_output = text.clone();
            last_outcome = Some(outcome);
            let now = now_ms();
            let elapsed = now.saturating_sub(state.started_at_ms);
            append_log_line(
                &log_file,
                json!({
                    "ts": now,
                    "event": "tick",
                    "tick": tick,
                    "elapsed_ms": elapsed,
                    "tick_cost_usd": tick_cost,
                    "total_cost_usd": state.total_cost_usd,
                    "idle_ticks": state.idle_ticks,
                    "error_ticks": state.error_ticks,
                    "goal_met": goal_met,
                    "output": text.as_deref().map(|text| text.chars().take(500).collect::<String>())
                }),
            );
            if now.saturating_sub(last_check_in_ms)
                >= state.config.check_in_every_secs.saturating_mul(1000)
            {
                state.check_ins += 1;
                last_check_in_ms = now;
                append_log_line(
                    &log_file,
                    json!({
                        "ts": now,
                        "event": "check_in",
                        "tick": tick,
                        "elapsed_ms": elapsed,
                        "total_cost_usd": state.total_cost_usd
                    }),
                );
            }
            emit_update(&sink, "running", &state, None);
            let _ = persist_state(&state, &state_dir);

            if timed_out {
                stop_reason = "max_duration".to_string();
                break;
            }
            if state
                .config
                .total_budget_usd
                .is_some_and(|cap| state.total_cost_usd >= cap)
                || state
                    .config
                    .turn_budget_usd
                    .is_some_and(|cap| tick_cost >= cap)
            {
                stop_reason = "budget".to_string();
                break;
            }
            if state.config.max_error_ticks > 0 && state.error_ticks >= state.config.max_error_ticks
            {
                stop_reason = "error_loop".to_string();
                break;
            }
            if state.config.max_idle_ticks > 0 && state.idle_ticks >= state.config.max_idle_ticks {
                stop_reason = "no_progress".to_string();
                break;
            }
            if goal_met && now >= state.min_end_at_ms {
                stop_reason = "goal_met".to_string();
                break;
            }
            let now = now_ms();
            if now >= state.max_end_at_ms {
                stop_reason = "max_duration".to_string();
                break;
            }
            let sleep_ms = state
                .config
                .tick_secs
                .saturating_mul(1000)
                .min(state.max_end_at_ms.saturating_sub(now));
            if sleep_ms > 0 && sleep_or_cancel(sleep_ms, &cancel).await {
                stop_reason = "cancelled".to_string();
                break;
            }
            if now_ms() >= state.max_end_at_ms {
                stop_reason = "max_duration".to_string();
                break;
            }
        }
    }

    let finished = now_ms();
    state.finished_at_ms = Some(finished);
    state.status = "finished".to_string();
    state.stop_reason = Some(stop_reason.clone());
    state.report_path = Some(report_file.display().to_string());
    let report = render_report(&state);
    let _ = fs::write(&report_file, &report);
    append_log_line(
        &log_file,
        json!({
            "ts": finished,
            "event": "finished",
            "stop_reason": stop_reason,
            "ticks": state.ticks,
            "total_cost_usd": state.total_cost_usd,
            "report": report_file.display().to_string()
        }),
    );
    let _ = persist_state(&state, &state_dir);
    if let Some(session) = &options.session {
        let _ = session.append_event(&tipple_session::SessionEvent::custom(
            "long_session",
            json!({
                "status": state.status,
                "stop_reason": state.stop_reason,
                "goal": state.goal,
                "ticks": state.ticks,
                "total_cost_usd": state.total_cost_usd,
                "started_at_ms": state.started_at_ms,
                "max_end_at_ms": state.max_end_at_ms,
                "report_path": state.report_path
            }),
        ));
    }
    emit_update(&sink, "finished", &state, Some(&report_file));
    LongSessionOutcome {
        state,
        history,
        report_path: report_file,
        last_outcome,
    }
}

fn continuation_prompt(state: &LongSessionState, tick: usize) -> String {
    let elapsed = now_ms().saturating_sub(state.started_at_ms) / 1000;
    let remaining = state.max_end_at_ms.saturating_sub(now_ms()) / 1000;
    if state.goal.trim().is_empty() {
        format!(
            "Long session tick {tick} (elapsed {elapsed}s, {remaining}s remaining). Continue working on the task. Report progress briefly, and end your reply with {GOAL_MARKER} when the task is complete."
        )
    } else {
        format!(
            "Long session tick {tick} (elapsed {elapsed}s, {remaining}s remaining). Continue working toward the goal: {}\nReport progress briefly, and end your reply with {GOAL_MARKER} when the goal is complete.",
            state.goal
        )
    }
}

fn emit_update(sink: &EventSink, status: &str, state: &LongSessionState, report: Option<&Path>) {
    let _ = sink.send(AgentEvent::LongSessionUpdate {
        status: status.to_string(),
        tick: state.ticks,
        started_at_ms: state.started_at_ms,
        min_end_at_ms: state.min_end_at_ms,
        max_end_at_ms: state.max_end_at_ms,
        total_cost_usd: Some(state.total_cost_usd),
        report_path: report.map(|path| path.display().to_string()),
    });
}

fn last_assistant_text(messages: &[Message]) -> Option<String> {
    messages
        .iter()
        .rev()
        .find(|message| message.role == Role::Assistant)
        .map(Message::text)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn append_log_line(path: &Path, value: serde_json::Value) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{value}");
    }
}

fn persist_state(state: &LongSessionState, state_dir: &Option<PathBuf>) -> Result<(), String> {
    let path = state_path(&state.session_id, state_dir.as_deref());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let text = serde_json::to_string_pretty(state).map_err(|err| err.to_string())?;
    fs::write(path, text).map_err(|err| err.to_string())
}

fn render_report(state: &LongSessionState) -> String {
    let duration_secs = state
        .finished_at_ms
        .unwrap_or_else(now_ms)
        .saturating_sub(state.started_at_ms)
        / 1000;
    let mut out = String::new();
    out.push_str("# Long Session Report\n\n");
    out.push_str(&format!("- Session: {}\n", state.session_id));
    out.push_str(&format!(
        "- Goal: {}\n",
        if state.goal.trim().is_empty() {
            "(not set)"
        } else {
            state.goal.trim()
        }
    ));
    out.push_str(&format!("- Status: {}\n", state.status));
    out.push_str(&format!(
        "- Stop reason: {}\n",
        state.stop_reason.as_deref().unwrap_or("unknown")
    ));
    out.push_str(&format!("- Duration: {duration_secs}s\n"));
    out.push_str(&format!("- Ticks: {}\n", state.ticks));
    out.push_str(&format!("- Check-ins: {}\n", state.check_ins));
    out.push_str(&format!("- Total cost: ${:.4}\n", state.total_cost_usd));
    out.push_str(&format!("- Started: {} ms\n", state.started_at_ms));
    out.push_str(&format!(
        "- Finished: {} ms\n",
        state.finished_at_ms.unwrap_or(0)
    ));
    out.push_str("\n## Last output\n\n");
    let output = state.last_output.as_deref().unwrap_or("(no output)");
    out.push_str(output);
    out.push('\n');
    out
}

async fn sleep_or_cancel(ms: u64, cancel: &Cancellation) -> bool {
    if ms == 0 {
        return cancel.is_cancelled();
    }
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_millis(ms)) => false,
        _ = cancel.cancelled() => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_start_at_formats() {
        let now = 1_700_000_000_000u64;
        assert_eq!(next_start_ms("now", now), now);
        assert_eq!(next_start_ms("in 30s", now), now + 30_000);
        assert_eq!(next_start_ms("in 2m", now), now + 120_000);
        let target = next_start_ms("23:59", now);
        assert!(target > now);
        assert_eq!(next_start_ms("1700000000", now), 1_700_000_000_000);
        assert_eq!(next_start_ms("1700000000000", now), 1_700_000_000_000);
    }

    #[test]
    fn start_at_ignores_non_ascii_and_overflowing_durations() {
        let now = 1_700_000_000_000u64;
        assert_eq!(next_start_ms("in 5\u{b5}", now), now);
        assert_eq!(next_start_ms("in 5 sec", now), now);
        assert_eq!(next_start_ms("in 99999999999999999999999s", now), now);
        assert_eq!(next_start_ms("in 18446744073709551615h", now), u64::MAX);
        assert_eq!(next_start_ms("18446744073709551615", now), u64::MAX);
    }
}
