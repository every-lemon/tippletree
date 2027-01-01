use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use tipple_session::ledger::day_string_from_index;

const DAY: u64 = 86_400_000;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-dashboard-data-{label}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::create_dir_all(root.join("state").join("tippletree").join("usage")).unwrap();
    fs::create_dir_all(root.join("state").join("tippletree").join("sessions")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    fs::create_dir_all(root.join("other")).unwrap();
    root
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn run_tipple(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_OFFLINE")
        .output()
        .unwrap()
}

struct Turn {
    ts: u64,
    input: u32,
    output: u32,
    cache_read: u32,
    cost: f64,
}

fn write_session_file(root: &Path, id: &str, cwd: &str, title: &str, turns: &[Turn]) {
    let mut lines = vec![format!(
        r#"{{"type":"meta","id":"{id}","created_at":{},"cwd":"{cwd}","model":"claude","title":"{title}"}}"#,
        turns[0].ts
    )];
    lines.push(format!(
        r#"{{"type":"message","ts":{},"message":{{"role":"user","content":[{{"type":"text","text":"first"}}]}}}}"#,
        turns[0].ts
    ));
    lines.push(format!(
        r#"{{"type":"message","ts":{},"message":{{"role":"assistant","content":[{{"type":"text","text":"second"}}]}}}}"#,
        turns[0].ts + 1
    ));
    let mut total_input = 0u32;
    let mut total_output = 0u32;
    let mut total_cache_read = 0u32;
    let mut total_cost = 0.0f64;
    for turn in turns {
        total_input += turn.input;
        total_output += turn.output;
        total_cache_read += turn.cache_read;
        total_cost += turn.cost;
        lines.push(format!(
            r#"{{"type":"usage","ts":{},"usage":{{"input_tokens":{total_input},"output_tokens":{total_output},"cache_creation_input_tokens":0,"cache_read_input_tokens":{total_cache_read}}},"cost_usd":{total_cost}}}"#,
            turn.ts
        ));
    }
    let path = root
        .join("state")
        .join("tippletree")
        .join("sessions")
        .join(format!("{id}.jsonl"));
    fs::write(path, lines.join("\n") + "\n").unwrap();
}

fn write_ledger(root: &Path, id: &str, turns: &[Turn]) {
    let path = root
        .join("state")
        .join("tippletree")
        .join("usage")
        .join("ledger.jsonl");
    let mut body = match fs::read_to_string(&path) {
        Ok(existing) => existing,
        Err(_) => String::new(),
    };
    for turn in turns {
        let line = serde_json::json!({
            "timestamp": turn.ts,
            "session": id,
            "provider": "anthropic",
            "model": "claude",
            "input_tokens": turn.input,
            "output_tokens": turn.output,
            "cache_creation_input_tokens": 0,
            "cache_read_input_tokens": turn.cache_read,
            "cost_usd": turn.cost,
        });
        body.push_str(&format!("{line}\n"));
    }
    fs::write(path, body).unwrap();
}

fn session_usage_from_file(path: &Path) -> (u64, f64, u64) {
    let mut tokens = 0u64;
    let mut cost = 0.0f64;
    let mut messages = 0u64;
    for line in fs::read_to_string(path).unwrap().lines() {
        let value: serde_json::Value = serde_json::from_str(line).unwrap();
        match value["type"].as_str() {
            Some("message") => messages += 1,
            Some("usage") => {
                tokens = value["usage"]["input_tokens"].as_u64().unwrap()
                    + value["usage"]["output_tokens"].as_u64().unwrap();
                cost = value["cost_usd"].as_f64().unwrap_or(0.0);
            }
            _ => {}
        }
    }
    (tokens, cost, messages)
}

#[test]
fn dashboard_and_stats_match_raw_sessions_and_ledger() {
    let root = temp_root("numbers");
    let work = root.join("work");
    let other = root.join("other");
    let work_arg = work.to_string_lossy().into_owned();
    let other_arg = other.to_string_lossy().into_owned();

    let now = now_ms();
    let today = now / DAY;
    let recent = now - 60_000;
    let yesterday = (today - 1) * DAY + 3_600_000;
    let three_days_ago = (today - 3) * DAY + 1_000;
    let oldest_in_window = (today - 29) * DAY + 1_000;
    let outside_window = (today - 30) * DAY + DAY - 1_000;
    let future = (today + 1) * DAY + 1_000;

    let s1_turns = vec![
        Turn {
            ts: three_days_ago,
            input: 100,
            output: 50,
            cache_read: 20,
            cost: 0.001,
        },
        Turn {
            ts: oldest_in_window,
            input: 40,
            output: 10,
            cache_read: 0,
            cost: 0.0004,
        },
        Turn {
            ts: recent,
            input: 60,
            output: 20,
            cache_read: 5,
            cost: 0.0006,
        },
    ];
    let s2_turns = vec![Turn {
        ts: yesterday,
        input: 30,
        output: 15,
        cache_read: 0,
        cost: 0.0005,
    }];
    let s3_turns = vec![Turn {
        ts: recent - 5_000,
        input: 200,
        output: 100,
        cache_read: 10,
        cost: 0.002,
    }];
    let gone_turns = vec![Turn {
        ts: outside_window,
        input: 900,
        output: 300,
        cache_read: 0,
        cost: 0.9,
    }];
    let future_turns = vec![Turn {
        ts: future,
        input: 700,
        output: 100,
        cache_read: 0,
        cost: 0.7,
    }];

    write_session_file(&root, "s1", &work_arg, "Fix parser", &s1_turns);
    write_session_file(&root, "s2", &work_arg, "Refactor health", &s2_turns);
    write_session_file(&root, "s3", &other_arg, "Other repo", &s3_turns);
    write_ledger(&root, "s1", &s1_turns);
    write_ledger(&root, "s2", &s2_turns);
    write_ledger(&root, "s3", &s3_turns);
    write_ledger(&root, "s1", &gone_turns);
    write_ledger(&root, "s1", &future_turns);

    let sessions_dir = root.join("state").join("tippletree").join("sessions");
    let (s1_tokens, s1_cost, s1_messages) = session_usage_from_file(&sessions_dir.join("s1.jsonl"));
    let (s2_tokens, s2_cost, s2_messages) = session_usage_from_file(&sessions_dir.join("s2.jsonl"));
    let (s3_tokens, s3_cost, s3_messages) = session_usage_from_file(&sessions_dir.join("s3.jsonl"));
    assert_eq!(s1_tokens, 200);
    assert_eq!(s1_messages, 2);

    let dashboard = run_tipple(
        &root,
        &[
            "dashboard",
            &work_arg,
            &other_arg,
            "--json",
            "--days",
            "30",
            "--no-issues",
        ],
    );
    let stderr = String::from_utf8_lossy(&dashboard.stderr).into_owned();
    assert!(dashboard.status.success(), "stderr: {stderr}");
    let payload: serde_json::Value =
        serde_json::from_slice(&dashboard.stdout).expect("dashboard json");
    let workspaces = payload["workspaces"].as_array().expect("workspaces");
    assert_eq!(workspaces.len(), 2);

    let work_activity = &workspaces[0]["activity"];
    assert_eq!(work_activity["sessions"], 2);
    assert_eq!(work_activity["messages"], s1_messages + s2_messages);
    assert_eq!(work_activity["tokens"], s1_tokens + s2_tokens);
    assert_eq!(work_activity["requests"], 4);
    let work_cost = work_activity["cost_usd"].as_f64().unwrap();
    assert!(
        (work_cost - (s1_cost + s2_cost)).abs() < 1e-9,
        "work cost {work_cost} vs {}",
        s1_cost + s2_cost
    );
    assert_eq!(work_activity["last_active_ms"], recent);

    let other_activity = &workspaces[1]["activity"];
    assert_eq!(other_activity["sessions"], 1);
    assert_eq!(other_activity["messages"], s3_messages);
    assert_eq!(other_activity["tokens"], s3_tokens);
    assert_eq!(other_activity["requests"], 1);
    let other_cost = other_activity["cost_usd"].as_f64().unwrap();
    assert!((other_cost - s3_cost).abs() < 1e-9);

    let work_sessions = workspaces[0]["workspace_sessions"]
        .as_array()
        .expect("workspace sessions");
    assert_eq!(work_sessions.len(), 2);
    assert_eq!(work_sessions[0]["id"], "s1");
    assert_eq!(work_sessions[1]["id"], "s2");
    assert_eq!(work_sessions[0]["tokens"], s1_tokens);
    assert_eq!(work_sessions[0]["messages"], s1_messages);
    assert_eq!(work_sessions[0]["requests"], 3);
    let row_cost = work_sessions[0]["cost_usd"].as_f64().unwrap();
    assert!((row_cost - s1_cost).abs() < 1e-9);

    let top_sessions = payload["sessions"].as_array().expect("sessions");
    assert_eq!(top_sessions.len(), 3);
    assert_eq!(top_sessions[0]["id"], "s1");
    assert_eq!(top_sessions[1]["id"], "s3");
    assert_eq!(top_sessions[2]["id"], "s2");
    assert_eq!(top_sessions[0]["tokens"], s1_tokens);

    let stats = run_tipple(&root, &["stats", "--days", "30", "--json"]);
    let stderr = String::from_utf8_lossy(&stats.stderr).into_owned();
    assert!(stats.status.success(), "stderr: {stderr}");
    let stats_json: serde_json::Value = serde_json::from_slice(&stats.stdout).expect("stats json");

    let mut expected_cost = 0.0f64;
    let mut expected_tokens = 0u64;
    let mut expected_requests = 0u64;
    let mut expected_days: BTreeMap<String, (f64, u64)> = BTreeMap::new();
    for turn in s1_turns
        .iter()
        .chain(s2_turns.iter())
        .chain(s3_turns.iter())
        .chain(gone_turns.iter())
        .chain(future_turns.iter())
    {
        let index = (turn.ts / DAY) as i64;
        if index < today as i64 - 29 || index > today as i64 {
            continue;
        }
        expected_cost += turn.cost;
        expected_tokens += turn.input as u64 + turn.output as u64;
        expected_requests += 1;
        let entry = expected_days
            .entry(day_string_from_index(index))
            .or_insert((0.0, 0));
        entry.0 += turn.cost;
        entry.1 += turn.input as u64 + turn.output as u64;
    }

    assert_eq!(stats_json["total"]["requests"], expected_requests);
    assert_eq!(stats_json["total"]["sessions"], 3);
    assert_eq!(stats_json["total"]["tokens"], expected_tokens);
    let total_cost = stats_json["total"]["cost_usd"].as_f64().unwrap();
    assert!((total_cost - expected_cost).abs() < 1e-9);

    let by_day = stats_json["by_day"].as_array().expect("by day");
    assert_eq!(by_day.len(), 30);
    let mut by_day_cost = 0.0f64;
    for day in by_day {
        let name = day["day"].as_str().unwrap();
        by_day_cost += day["cost_usd"].as_f64().unwrap();
        if let Some((cost, tokens)) = expected_days.get(name) {
            let value = day["cost_usd"].as_f64().unwrap();
            assert!((value - cost).abs() < 1e-9, "day {name}: {value} vs {cost}");
            assert_eq!(day["tokens"], *tokens, "tokens for {name}");
        } else {
            assert_eq!(day["cost_micros"], 0, "empty day {name}");
        }
    }
    assert!((by_day_cost - expected_cost).abs() < 1e-9);

    let models = stats_json["by_model"].as_array().expect("models");
    assert_eq!(models.len(), 1);
    assert_eq!(models[0]["model"], "claude");
    assert_eq!(models[0]["requests"], expected_requests);
    let share = models[0]["share_percent"].as_f64().unwrap();
    assert!((share - 100.0).abs() < 0.01, "share: {share}");
    let providers = stats_json["by_provider"].as_array().expect("providers");
    assert_eq!(providers.len(), 1);
    assert_eq!(providers[0]["provider"], "anthropic");

    let peak = stats_json["peak_day"]["day"].as_str().expect("peak day");
    let peak_cost = expected_days
        .get(peak)
        .map(|(cost, _)| *cost)
        .unwrap_or(0.0);
    let max = expected_days
        .values()
        .map(|(cost, _)| *cost)
        .fold(0.0f64, f64::max);
    assert!(
        (peak_cost - max).abs() < 1e-9,
        "peak day {peak}: {peak_cost} vs {max}"
    );

    assert_eq!(payload["window_days"], 30);
    assert_eq!(stats_json["days"], 30);
}
