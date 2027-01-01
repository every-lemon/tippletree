use std::path::PathBuf;

use tipple_loop::replay::{replay_fixture, SessionFixture};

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
    if args.json {
        return Output::ok(format!(
            "{}\n",
            serde_json::to_string_pretty(&outcome.to_json()).unwrap_or_default()
        ));
    }
    Output::ok(format!(
        "{}{}",
        outcome.text,
        if outcome.text.ends_with('\n') {
            ""
        } else {
            "\n"
        }
    ))
}
