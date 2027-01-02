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

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("loop")
            .join("tests")
            .join("fixtures")
            .join("replay")
            .join("session.json")
    }

    #[tokio::test]
    async fn missing_fixture_exits_with_status_one_and_a_prefixed_error() {
        let output = replay_command(
            ReplayArgs {
                fixture: PathBuf::from("does-not-exist.json"),
                prompt: None,
                json: false,
            },
            None,
        )
        .await;
        assert_eq!(output.code, 1);
        assert!(output.stdout.is_empty());
        assert!(output.stderr.starts_with("tipple: "), "{}", output.stderr);
        assert!(
            output.stderr.contains("failed to read fixture"),
            "{}",
            output.stderr
        );
    }

    #[tokio::test]
    async fn text_and_json_flags_both_exit_zero_on_a_valid_fixture() {
        let text = replay_command(
            ReplayArgs {
                fixture: fixture(),
                prompt: None,
                json: false,
            },
            None,
        )
        .await;
        assert_eq!(text.code, 0, "{}", text.stderr);
        assert!(text.stderr.is_empty());
        assert!(text.stdout.ends_with('\n'));
        assert!(!text.stdout.ends_with("\n\n"));

        let json = replay_command(
            ReplayArgs {
                fixture: fixture(),
                prompt: Some("override prompt".to_string()),
                json: true,
            },
            None,
        )
        .await;
        assert_eq!(json.code, 0, "{}", json.stderr);
        assert!(json.stderr.is_empty());
        assert!(json.stdout.ends_with('\n'));
        let parsed: serde_json::Value =
            serde_json::from_str(&json.stdout).expect("replay JSON document");
        assert!(parsed
            .get("text")
            .and_then(|value| value.as_str())
            .is_some());
    }
}
