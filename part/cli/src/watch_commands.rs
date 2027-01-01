use std::fs;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::{Output, WatchArgs};

const FAILURE_EXCERPT_LINES: usize = 40;
const FAILURE_EXCERPT_CHARS: usize = 6000;

struct CommandOutcome {
    success: bool,
    code: Option<i32>,
    output: String,
    timed_out: bool,
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0)
}

fn run_shell(cwd: &Path, command: &str, timeout_secs: u64) -> CommandOutcome {
    let log_path = std::env::temp_dir().join(format!(
        "tipple-watch-{}-{}.log",
        std::process::id(),
        now_ms()
    ));
    let file = match fs::File::create(&log_path) {
        Ok(file) => file,
        Err(err) => {
            return CommandOutcome {
                success: false,
                code: None,
                output: format!("could not create watch log: {err}"),
                timed_out: false,
            }
        }
    };
    let stderr_file = match file.try_clone() {
        Ok(file) => file,
        Err(err) => {
            return CommandOutcome {
                success: false,
                code: None,
                output: format!("could not open watch log: {err}"),
                timed_out: false,
            }
        }
    };
    let mut child = match Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::from(stderr_file))
        .process_group(0)
        .spawn()
    {
        Ok(child) => child,
        Err(err) => {
            let _ = fs::remove_file(&log_path);
            return CommandOutcome {
                success: false,
                code: None,
                output: format!("could not start command: {err}"),
                timed_out: false,
            };
        }
    };
    let started = Instant::now();
    let mut timed_out = false;
    let mut code = None;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                code = status.code();
                break;
            }
            Ok(None) => {
                if started.elapsed() > Duration::from_secs(timeout_secs.max(1)) {
                    tipple_sandbox::kill_process_group(child.id());
                    let _ = child.kill();
                    let _ = child.wait();
                    timed_out = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&log_path);
                return CommandOutcome {
                    success: false,
                    code: None,
                    output: format!("could not wait for command: {err}"),
                    timed_out: false,
                };
            }
        }
    }
    let output = fs::read_to_string(&log_path).unwrap_or_default();
    let _ = fs::remove_file(&log_path);
    CommandOutcome {
        success: !timed_out && code == Some(0),
        code,
        output,
        timed_out,
    }
}

fn failure_excerpt(output: &str) -> String {
    let lines: Vec<&str> = output.lines().collect();
    let start = lines.len().saturating_sub(FAILURE_EXCERPT_LINES);
    let mut excerpt = lines[start..].join("\n");
    if excerpt.chars().count() > FAILURE_EXCERPT_CHARS {
        let skip = excerpt.chars().count() - FAILURE_EXCERPT_CHARS;
        excerpt = excerpt.chars().skip(skip).collect();
    }
    excerpt
}

fn run_fix_command(cwd: &Path, fix: &str, timeout_secs: u64) -> Result<String, String> {
    let outcome = run_shell(cwd, fix, timeout_secs);
    if outcome.success {
        return Ok(format!("fix command `{fix}` succeeded"));
    }
    let detail = outcome
        .output
        .lines()
        .rev()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("no output")
        .trim()
        .to_string();
    Err(format!("fix command `{fix}` failed: {detail}"))
}

fn run_agent_fix(
    cwd: &Path,
    command: &str,
    excerpt: &str,
    attempt: usize,
    total: usize,
) -> Result<String, String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("could not locate the tipple binary: {err}"))?;
    let prompt = format!(
        "A command is failing in this repository. Fix the code so the command passes, then briefly summarize what you changed.\n\nCommand: {command}\nAttempt: {attempt} of {total}\n\nFailure output (tail):\n{excerpt}"
    );
    let output = Command::new(exe)
        .arg("run")
        .arg("--cwd")
        .arg(cwd)
        .arg(&prompt)
        .output()
        .map_err(|err| format!("could not start tipple run: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    if output.status.success() {
        let summary = stdout
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("agent finished without a summary")
            .trim()
            .to_string();
        Ok(format!("agent fix run finished: {summary}"))
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .rev()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("non-zero exit")
            .trim()
            .to_string();
        Err(format!("agent fix run failed: {detail}"))
    }
}

pub fn watch_command(args: WatchArgs) -> Output {
    let command = args.command.join(" ");
    if command.trim().is_empty() {
        return Output::error("tipple watch: provide a command to run".to_string());
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let max_attempts = args.max_attempts.max(1);
    let timeout_secs = args.timeout_secs.max(1);
    let mut transcript = String::new();
    let mut previous_excerpt: Option<String> = None;

    for attempt in 1..=max_attempts {
        transcript.push_str(&format!(
            "watch: attempt {attempt}/{max_attempts}: {command}\n"
        ));
        let outcome = run_shell(&cwd, &command, timeout_secs);
        if outcome.success {
            transcript.push_str(&format!("watch: green after {attempt} attempt(s)\n"));
            return Output::ok(transcript);
        }
        let excerpt = failure_excerpt(&outcome.output);
        if outcome.timed_out {
            transcript.push_str(&format!("watch: timed out after {timeout_secs}s\n"));
        } else {
            transcript.push_str(&format!(
                "watch: failed (exit {})\n",
                outcome
                    .code
                    .map(|code| code.to_string())
                    .unwrap_or_else(|| "signal".to_string())
            ));
        }
        if let Some(previous) = &previous_excerpt {
            if !excerpt.trim().is_empty() && previous == &excerpt {
                transcript
                    .push_str("watch: failure output unchanged after the last fix; stopping\n");
                return Output {
                    stdout: transcript,
                    stderr: String::new(),
                    code: 1,
                };
            }
        }
        previous_excerpt = Some(excerpt.clone());
        if attempt == max_attempts {
            break;
        }
        let fix_result = if let Some(fix) = args.fix.as_deref() {
            run_fix_command(&cwd, fix, timeout_secs)
        } else if args.no_agent {
            Err("no fix configured (pass --fix <command> or drop --no-agent)".to_string())
        } else {
            run_agent_fix(&cwd, &command, &excerpt, attempt, max_attempts)
        };
        match fix_result {
            Ok(message) => transcript.push_str(&format!("watch: fix: {message}\n")),
            Err(message) => {
                transcript.push_str(&format!("watch: fix: {message}\n"));
                if args.fix.is_some() || args.no_agent {
                    return Output {
                        stdout: transcript,
                        stderr: String::new(),
                        code: 1,
                    };
                }
            }
        }
    }
    transcript.push_str(&format!(
        "watch: still failing after {max_attempts} attempt(s)\n"
    ));
    Output {
        stdout: transcript,
        stderr: String::new(),
        code: 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process_alive(pid: u32) -> bool {
        let status = format!("/proc/{pid}/status");
        match fs::read_to_string(&status) {
            Ok(text) => !text.contains("State:\tZ"),
            Err(_) => false,
        }
    }

    #[test]
    fn timed_out_watch_command_kills_background_children() {
        let dir = std::env::temp_dir().join(format!("tipple-watch-pg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let outcome = run_shell(&dir, "sleep 120 & echo $! > child.pid; sleep 120", 1);
        assert!(outcome.timed_out, "{}", outcome.output);
        let pid: u32 = fs::read_to_string(dir.join("child.pid"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut alive = process_alive(pid);
        for _ in 0..40 {
            if !alive {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            alive = process_alive(pid);
        }
        assert!(!alive, "background child {pid} survived the watch timeout");
        let _ = fs::remove_dir_all(&dir);
    }
}
