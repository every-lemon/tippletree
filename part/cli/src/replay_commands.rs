use std::path::PathBuf;

use tipple_loop::replay::{replay_fixture, SessionFixture};
use tipple_loop::AgentEvent;

use crate::{Output, ReplayArgs};

pub async fn replay_command(args: ReplayArgs, cwd: Option<PathBuf>) -> Output {
    let fixture = match SessionFixture::load(&args.fixture) {
        Ok(fixture) => fixture,
        Err(err) => return Output::error(format!("tipple: {err}")),
    };
    let cwd = cwd.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let outcome = match replay_fixture(&fixture, &cwd, args.prompt.as_deref()).await {
        Ok(outcome) => outcome,
        Err(err) => return Output::error(format!("tipple: replay failed: {err}")),
    };
    let failed = outcome.failed();
    let errors: Vec<&str> = if failed {
        outcome
            .events
            .iter()
            .filter_map(|event| match event {
                AgentEvent::Error { message } => Some(message.as_str()),
                _ => None,
            })
            .collect()
    } else {
        Vec::new()
    };
    let code = if failed { 1 } else { 0 };
    let stderr = if failed {
        format!(
            "tipple: replay stopped with an error: {}\n",
            if errors.is_empty() {
                "the agent loop reported no message".to_string()
            } else {
                errors.join("; ")
            }
        )
    } else {
        String::new()
    };
    if args.json {
        return Output {
            stdout: format!(
                "{}\n",
                serde_json::to_string_pretty(&outcome.to_json()).unwrap_or_default()
            ),
            stderr,
            code,
        };
    }
    Output {
        stdout: format!(
            "{}{}",
            outcome.text,
            if outcome.text.ends_with('\n') {
                ""
            } else {
                "\n"
            }
        ),
        stderr,
        code,
    }
}
