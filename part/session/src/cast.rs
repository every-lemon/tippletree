use serde_json::{json, Value};
use tipple_provider::{Content, Message, Role, TokenUsage};

const CAST_WIDTH: usize = 100;
const CAST_HEIGHT: usize = 32;
const MIN_EVENT_GAP_SECS: f64 = 0.04;
const MAX_TOOL_LINES: usize = 24;
const MAX_TOOL_CHARS: usize = 1600;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const GREEN: &str = "\x1b[38;5;29m";
const CYAN: &str = "\x1b[38;5;37m";
const MUTED: &str = "\x1b[38;5;245m";
const AMBER: &str = "\x1b[38;5;179m";
const RED: &str = "\x1b[38;5;167m";

struct ReplayEvent {
    ts: u64,
    text: String,
}

pub fn render_cast(contents: &str, session_id: &str) -> String {
    let mut created_at = 0u64;
    let mut title: Option<String> = None;
    let mut model = String::new();
    let mut cwd = String::new();
    let mut events: Vec<ReplayEvent> = Vec::new();
    let mut message_count = 0usize;
    let mut usage = TokenUsage::default();
    let mut cost_usd: Option<f64> = None;
    for line in contents.lines().filter(|line| !line.trim().is_empty()) {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str) {
            Some("meta") => {
                created_at = value.get("created_at").and_then(Value::as_u64).unwrap_or(0);
                model = value
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                cwd = value
                    .get("cwd")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                title = value
                    .get("title")
                    .and_then(Value::as_str)
                    .map(str::to_string);
            }
            Some("message") => {
                let ts = value
                    .get("ts")
                    .and_then(Value::as_u64)
                    .unwrap_or(created_at);
                let Some(message) = value
                    .get("message")
                    .cloned()
                    .and_then(|raw| serde_json::from_value::<Message>(raw).ok())
                else {
                    continue;
                };
                message_count += 1;
                for block in &message.content {
                    if let Some(text) = render_block(message.role, block) {
                        events.push(ReplayEvent { ts, text });
                    }
                }
            }
            Some("usage") => {
                let ts = value
                    .get("ts")
                    .and_then(Value::as_u64)
                    .unwrap_or(created_at);
                if let Some(record) = value
                    .get("usage")
                    .cloned()
                    .and_then(|raw| serde_json::from_value::<TokenUsage>(raw).ok())
                {
                    usage = record;
                }
                if let Some(cost) = value.get("cost_usd").and_then(Value::as_f64) {
                    cost_usd = Some(cost);
                }
                events.push(ReplayEvent {
                    ts,
                    text: format!(
                        "{MUTED}  {} tokens in · {} out{}\r\n{RESET}",
                        usage.input_tokens,
                        usage.output_tokens,
                        cost_usd
                            .map(|cost| format!(" · ${cost:.4}"))
                            .unwrap_or_default()
                    ),
                });
            }
            Some("custom") => {
                if value.get("name").and_then(Value::as_str) == Some("title") {
                    if let Some(value) = value
                        .get("data")
                        .and_then(|data| data.get("title"))
                        .and_then(Value::as_str)
                    {
                        let trimmed = value.trim();
                        if !trimmed.is_empty() {
                            title = Some(trimmed.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if created_at == 0 {
        created_at = events.first().map(|event| event.ts).unwrap_or(0);
    }
    let title = title
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "Tipple session".to_string());
    let mut out = String::new();
    let header = json!({
        "version": 2,
        "width": CAST_WIDTH,
        "height": CAST_HEIGHT,
        "timestamp": created_at / 1000,
        "title": title,
        "env": {
            "TERM": "xterm-256color",
            "TIPPLETREE_SESSION": session_id,
        }
    });
    out.push_str(&header.to_string());
    out.push('\n');
    let mut timeline: Vec<(f64, String)> = Vec::new();
    let mut intro = format!("{BOLD}{GREEN} Tipple session replay{RESET}\r\n{MUTED} {title}\r\n");
    if !model.is_empty() || !cwd.is_empty() {
        intro.push_str(&format!(" {model} · {cwd}\r\n"));
    }
    intro.push_str(&format!(" session {session_id}{RESET}\r\n\r\n"));
    timeline.push((0.0, intro));
    let mut previous = 0.0f64;
    for event in &events {
        let mut time = (event.ts.saturating_sub(created_at) as f64) / 1000.0;
        if time <= previous {
            time = previous + MIN_EVENT_GAP_SECS;
        }
        timeline.push((time, event.text.clone()));
        previous = time;
    }
    let summary = format!(
        "{MUTED}── replay complete · {} · {} tokens in / {} out{}\r\n{RESET}",
        message_label(message_count),
        usage.input_tokens,
        usage.output_tokens,
        cost_usd
            .map(|cost| format!(" · ${cost:.4}"))
            .unwrap_or_default()
    );
    timeline.push((previous + MIN_EVENT_GAP_SECS, summary));
    for (time, text) in timeline {
        out.push_str(&format!(
            "[{:.6}, \"o\", {}]\n",
            time,
            serde_json::to_string(&text).unwrap_or_else(|_| "\"\"".to_string())
        ));
    }
    out
}

fn message_label(count: usize) -> String {
    if count == 1 {
        "1 message".to_string()
    } else {
        format!("{count} messages")
    }
}

fn render_block(role: Role, block: &Content) -> Option<String> {
    match block {
        Content::Text { text } => {
            let body = sanitize(text);
            if body.trim().is_empty() {
                return None;
            }
            let label = match role {
                Role::User => format!("{BOLD}{GREEN}❯ you{RESET}"),
                Role::Assistant => format!("{BOLD}{CYAN}● assistant{RESET}"),
                Role::System => format!("{BOLD}{MUTED}◆ system{RESET}"),
                Role::Tool => format!("{BOLD}{MUTED}↳ tool{RESET}"),
            };
            Some(format!("{label}\r\n{body}\r\n\r\n"))
        }
        Content::Thinking { thinking, .. } => {
            let body = sanitize(thinking);
            if body.trim().is_empty() {
                return None;
            }
            Some(format!(
                "{MUTED}◦ thinking{RESET}\r\n{MUTED}{body}{RESET}\r\n\r\n"
            ))
        }
        Content::ToolUse { name, input, .. } => {
            let preview = serde_json::to_string(input).unwrap_or_else(|_| "{}".to_string());
            let preview = truncate_chars(&preview.replace(['\r', '\n'], " "), 160);
            Some(format!(
                "{AMBER}⚙ {name}{RESET} {MUTED}{preview}{RESET}\r\n"
            ))
        }
        Content::ToolResult {
            content, is_error, ..
        } => {
            let body = sanitize(content);
            let trimmed = truncate_chars(body.trim_end(), MAX_TOOL_CHARS);
            let truncated_lines: Vec<&str> = trimmed.lines().take(MAX_TOOL_LINES).collect();
            let mut rendered = truncated_lines.join("\r\n");
            if trimmed.lines().count() > MAX_TOOL_LINES {
                rendered.push_str("\r\n…");
            }
            let header = if *is_error {
                format!("{BOLD}{RED}↳ error{RESET}")
            } else {
                format!("{MUTED}↳ result{RESET}")
            };
            let indent: String = rendered
                .split("\r\n")
                .map(|line| format!("  {line}"))
                .collect::<Vec<_>>()
                .join("\r\n");
            Some(format!("{header}\r\n{MUTED}{indent}{RESET}\r\n\r\n"))
        }
        Content::Image(image) => Some(format!("{MUTED}▣ image {}{RESET}\r\n", image.media_type)),
    }
}

fn sanitize(text: &str) -> String {
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let cleaned: String = normalized
        .chars()
        .map(|character| match character {
            '\n' | '\t' => character,
            '\x1b' => ' ',
            other if other.is_control() => ' ',
            other => other,
        })
        .collect();
    cleaned.replace('\n', "\r\n")
}

fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_contents() -> String {
        [
            r#"{"type":"meta","id":"abc","created_at":1000,"cwd":"/work","model":"mock-model","parent_id":null,"title":null}"#,
            r#"{"type":"message","ts":1100,"message":{"role":"user","content":[{"type":"text","text":"fix the test"}]}}"#,
            r#"{"type":"message","ts":1600,"message":{"role":"assistant","content":[{"type":"text","text":"Checking the suite."},{"type":"tool_use","id":"c1","name":"shell","input":{"command":"cargo test"}}]}}"#,
            r#"{"type":"message","ts":2600,"message":{"role":"tool","content":[{"type":"tool_result","tool_use_id":"c1","content":"test result: ok","is_error":false}]}}"#,
            r#"{"type":"usage","ts":2700,"usage":{"input_tokens":10,"output_tokens":5,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"cost_usd":0.0001}"#,
        ]
        .join("\n")
    }

    fn parse_cast(cast: &str) -> (Value, Vec<(f64, String, String)>) {
        let mut lines = cast.lines();
        let header: Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        let mut events = Vec::new();
        for line in lines {
            let event: Value = serde_json::from_str(line).unwrap();
            events.push((
                event[0].as_f64().unwrap(),
                event[1].as_str().unwrap().to_string(),
                event[2].as_str().unwrap().to_string(),
            ));
        }
        (header, events)
    }

    #[test]
    fn renders_a_valid_asciinema_v2_cast() {
        let cast = render_cast(&sample_contents(), "abc");
        let (header, events) = parse_cast(&cast);
        assert_eq!(header["version"], 2);
        assert_eq!(header["width"], CAST_WIDTH);
        assert_eq!(header["height"], CAST_HEIGHT);
        assert_eq!(header["timestamp"], 1);
        assert_eq!(header["title"], "Tipple session");
        assert_eq!(header["env"]["TIPPLETREE_SESSION"], "abc");
        assert!(events.len() >= 5);
        let mut previous = -1.0;
        for (time, kind, _) in &events {
            assert_eq!(kind, "o");
            assert!(*time >= previous, "timestamps must be monotonic");
            previous = *time;
        }
        let all: String = events.iter().map(|(_, _, data)| data.as_str()).collect();
        assert!(all.contains("fix the test"));
        assert!(all.contains("Checking the suite."));
        assert!(all.contains("cargo test"));
        assert!(all.contains("test result: ok"));
        assert!(all.contains("replay complete"));
        assert!(all.contains("10 tokens in / 5 out"));
    }

    #[test]
    fn replay_fixture_is_byte_identical_across_runs_and_thread_counts() {
        let contents = sample_contents();
        let baseline = render_cast(&contents, "abc");
        for threads in [1usize, 2, 4] {
            let handles: Vec<_> = (0..threads)
                .map(|_| {
                    let contents = contents.clone();
                    let expected = baseline.clone();
                    std::thread::spawn(move || {
                        for _ in 0..8 {
                            assert_eq!(render_cast(&contents, "abc"), expected);
                        }
                    })
                })
                .collect();
            for handle in handles {
                handle.join().unwrap();
            }
        }
    }

    #[test]
    fn summary_event_follows_the_last_event_by_one_minimum_gap() {
        let cast = render_cast(&sample_contents(), "abc");
        let (_, events) = parse_cast(&cast);
        let last = events[events.len() - 1].0;
        let previous = events[events.len() - 2].0;
        assert!(
            (last - previous - MIN_EVENT_GAP_SECS).abs() < 1e-9,
            "summary at {last} should be one gap after {previous}"
        );
    }

    #[test]
    fn summary_counts_transcript_messages_not_rendered_blocks() {
        let contents = [
            r#"{"type":"meta","id":"abc","created_at":1000,"cwd":"/work","model":"mock","parent_id":null,"title":"Counting"}"#,
            r#"{"type":"message","ts":1200,"message":{"role":"user","content":[{"type":"text","text":"run the tests"}]}}"#,
            r#"{"type":"usage","ts":1300,"usage":{"input_tokens":10,"output_tokens":5,"cache_creation_input_tokens":0,"cache_read_input_tokens":0},"cost_usd":0.001}"#,
            r#"{"type":"message","ts":1400,"message":{"role":"assistant","content":[{"type":"text","text":"Checking the suite."},{"type":"tool_use","id":"c1","name":"shell","input":{"command":"cargo test"}}]}}"#,
        ]
        .join("\n");
        let cast = render_cast(&contents, "abc");
        let (_, events) = parse_cast(&cast);
        let summary = events[events.len() - 1].2.clone();
        assert!(
            summary.contains("2 messages"),
            "two message records, not four rendered blocks: {summary}"
        );
    }

    #[test]
    fn empty_session_still_renders_header_and_summary() {
        let contents = r#"{"type":"meta","id":"empty","created_at":5000,"cwd":"/work","model":"mock","parent_id":null,"title":"Empty run"}"#;
        let cast = render_cast(contents, "empty");
        let (header, events) = parse_cast(&cast);
        assert_eq!(header["title"], "Empty run");
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].0, 0.0);
        assert!(events[1].2.contains("0 messages"));
    }

    #[test]
    fn title_events_and_long_tool_output_are_handled() {
        let long_output = "line\n".repeat(80);
        let contents = [
            r#"{"type":"meta","id":"abc","created_at":1000,"cwd":"/work","model":"mock","parent_id":null,"title":null}"#,
            r#"{"type":"custom","ts":1050,"name":"title","data":{"title":"Renamed run"}}"#,
            format!(
                r#"{{"type":"message","ts":1200,"message":{{"role":"tool","content":[{{"type":"tool_result","tool_use_id":"c1","content":{:?},"is_error":true}}]}}}}"#,
                long_output
            )
            .as_str(),
        ]
        .join("\n");
        let cast = render_cast(&contents, "abc");
        let (header, events) = parse_cast(&cast);
        assert_eq!(header["title"], "Renamed run");
        let all: String = events.iter().map(|(_, _, data)| data.as_str()).collect();
        assert!(all.contains("↳ error"));
        assert!(all.contains('…'));
        let rendered_lines = all.matches("\r\n").count();
        assert!(rendered_lines < 60);
    }
}
