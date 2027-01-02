use std::io::IsTerminal;

use crate::{NotifyArgs, Output};

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|ch| {
            if ch == ';' || ch.is_control() {
                ' '
            } else {
                ch
            }
        })
        .collect()
}

pub fn osc_notify_sequence(title: &str, body: &str) -> String {
    format!("\x1b]777;notify;{};{}\x07", sanitize(title), sanitize(body))
}

pub fn format_notification(title: &str, body: &str, interactive: bool, bell: bool) -> String {
    if interactive {
        let mut out = String::new();
        if bell {
            out.push('\x07');
        }
        out.push_str(&osc_notify_sequence(title, body));
        out
    } else {
        format!("{title}: {body}\n")
    }
}

pub fn notify_command(args: NotifyArgs) -> Output {
    let title = args
        .title
        .clone()
        .filter(|title| !title.trim().is_empty())
        .unwrap_or_else(|| "TippleTree".to_string());
    let body = args.message.join(" ");
    let body = body.trim().to_string();
    let body = if body.is_empty() {
        "TippleTree".to_string()
    } else {
        body
    };
    let interactive = std::io::stdout().is_terminal();
    let stdout = format_notification(&title, &body, interactive, !args.no_bell);
    match run_notify_command(&title, &body) {
        Ok(()) => Output {
            stdout,
            stderr: String::new(),
            code: 0,
        },
        Err(message) => Output {
            stdout,
            stderr: format!("tipple notify: {message}\n"),
            code: 1,
        },
    }
}

pub fn run_notify_command(title: &str, body: &str) -> Result<(), String> {
    let Ok(command) = std::env::var("TIPPLETREE_NOTIFY_COMMAND") else {
        return Ok(());
    };
    let command = command.trim().to_string();
    if command.is_empty() {
        return Ok(());
    }
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(&command)
        .env("TIPPLETREE_NOTIFY_TITLE", title)
        .env("TIPPLETREE_NOTIFY_BODY", body)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|err| format!("cannot run notify command `{command}`: {err}"))?;
    if status.success() {
        return Ok(());
    }
    match status.code() {
        Some(code) => Err(format!("notify command `{command}` exited with {code}")),
        None => Err(format!("notify command `{command}` was killed by a signal")),
    }
}

pub fn push_notification(title: &str, body: &str, bell: bool) -> String {
    let _ = run_notify_command(title, body);
    format_notification(title, body, std::io::stdout().is_terminal(), bell)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interactive_notification_uses_osc_777_and_bell() {
        let text = format_notification("TippleTree", "done; now", true, true);
        assert_eq!(text, "\x07\x1b]777;notify;TippleTree;done  now\x07");
    }

    #[test]
    fn interactive_notification_without_bell() {
        let text = format_notification("Title", "Body", true, false);
        assert_eq!(text, "\x1b]777;notify;Title;Body\x07");
    }

    #[test]
    fn non_interactive_notification_prints_plain_text() {
        assert_eq!(
            format_notification("TippleTree", "all done", false, true),
            "TippleTree: all done\n"
        );
    }

    #[test]
    fn notify_args_parse_title_message_and_no_bell() {
        use clap::Parser;
        let cli = crate::Cli::try_parse_from([
            "tipple",
            "notify",
            "--title",
            "Build",
            "--no-bell",
            "tests",
            "passed",
        ])
        .unwrap();
        match cli.command {
            Some(crate::Command::Notify(args)) => {
                assert_eq!(args.title.as_deref(), Some("Build"));
                assert!(args.no_bell);
                assert_eq!(args.message, vec!["tests", "passed"]);
            }
            other => panic!("unexpected command: {other:?}"),
        }
    }
}
