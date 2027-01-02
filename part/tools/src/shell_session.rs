use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout};

use tipple_sandbox::{kill_process_group, Sandbox};

static SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellResult {
    pub output: String,
    pub exit_code: i32,
    pub cwd: PathBuf,
    pub timed_out: bool,
}

pub struct ShellSession {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    cwd: PathBuf,
    call_counter: u64,
}

impl ShellSession {
    pub async fn start(cwd: &Path, sandbox: Option<&Sandbox>) -> Result<Self, String> {
        let mut builder = tokio::process::Command::new("bash");
        builder
            .arg("--noprofile")
            .arg("--norc")
            .arg("-s")
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        tipple_sandbox::isolate_process_group(&mut builder);
        if let Some(sandbox) = sandbox {
            builder.env_clear();
            for (key, value) in sandbox.scrubbed_env() {
                builder.env(key, value);
            }
            let limits = *sandbox.limits();
            tipple_sandbox::apply_start_limits(&mut builder, &limits);
        }
        let mut child = builder
            .spawn()
            .map_err(|err| format!("cannot start persistent shell: {err}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "persistent shell stdin unavailable".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "persistent shell stdout unavailable".to_string())?;
        let mut session = Self {
            child,
            stdin,
            reader: BufReader::new(stdout),
            cwd: cwd.to_path_buf(),
            call_counter: SESSION_COUNTER.fetch_add(1, Ordering::SeqCst),
        };
        session
            .write_script("exec 2>&1\nshopt -s expand_aliases 2>/dev/null || true\n")
            .await?;
        Ok(session)
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    async fn write_script(&mut self, script: &str) -> Result<(), String> {
        self.stdin
            .write_all(script.as_bytes())
            .await
            .map_err(|err| err.to_string())?;
        self.stdin.flush().await.map_err(|err| err.to_string())
    }

    pub async fn run(
        &mut self,
        command: &str,
        cwd_override: Option<&Path>,
        timeout_ms: u64,
    ) -> Result<ShellResult, String> {
        self.call_counter = self.call_counter.wrapping_add(1);
        let token = format!(
            "__TIPPLETREE_SHELL_DONE_{}_{}__",
            std::process::id(),
            self.call_counter
        );
        let mut script = String::new();
        if let Some(cwd) = cwd_override {
            script.push_str(&format!("if cd -- {}; then\n", shell_quote(cwd)));
            script.push_str(command);
            if !command.ends_with('\n') {
                script.push('\n');
            }
            script.push_str("__tipple_status=$?\nelse\n__tipple_status=2\nfi\n");
        } else {
            script.push_str(command);
            if !command.ends_with('\n') {
                script.push('\n');
            }
            script.push_str("__tipple_status=$?\n");
        }
        script.push_str(&format!(
            "printf '{token} %s %s\\n' \"$__tipple_status\" \"$PWD\"\n"
        ));
        self.write_script(&script).await?;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
        let mut output = String::new();
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                if let Some(pid) = self.pid() {
                    kill_process_group(pid);
                }
                return Ok(ShellResult {
                    output,
                    exit_code: -1,
                    cwd: self.cwd.clone(),
                    timed_out: true,
                });
            }
            let mut line = String::new();
            let read = match tokio::time::timeout(remaining, self.reader.read_line(&mut line)).await
            {
                Ok(Ok(read)) => read,
                Ok(Err(err)) => return Err(format!("persistent shell read failed: {err}")),
                Err(_) => {
                    if let Some(pid) = self.pid() {
                        kill_process_group(pid);
                    }
                    return Ok(ShellResult {
                        output,
                        exit_code: -1,
                        cwd: self.cwd.clone(),
                        timed_out: true,
                    });
                }
            };
            if read == 0 {
                return Err("persistent shell exited".to_string());
            }
            let marker = format!("{token} ");
            if let Some(position) = line.find(&marker) {
                let before = &line[..position];
                if !before.is_empty() {
                    output.push_str(before);
                }
                let rest = &line[position + marker.len()..];
                let rest = rest.trim_end_matches(['\n', '\r']);
                let (status, pwd) = rest.split_once(' ').unwrap_or((rest, ""));
                let exit_code = status.trim().parse::<i32>().unwrap_or(1);
                if !pwd.is_empty() {
                    self.cwd = PathBuf::from(pwd);
                }
                return Ok(ShellResult {
                    output,
                    exit_code,
                    cwd: self.cwd.clone(),
                    timed_out: false,
                });
            }
            output.push_str(&line);
        }
    }

    pub async fn shutdown(mut self) {
        let _ = self.stdin.write_all(b"exit\n").await;
        let _ = self.stdin.flush().await;
        let _ = self.child.kill().await;
    }
}

fn shell_quote(path: &Path) -> String {
    let text = path.to_string_lossy();
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn keeps_cwd_env_and_history_between_commands() {
        let dir = std::env::temp_dir().join(format!("tipple-shell-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let mut session = ShellSession::start(&dir, None).await.unwrap();
        let first = session
            .run("export DEMO_VALUE=hello; cd sub; echo first", None, 5_000)
            .await
            .unwrap();
        assert!(!first.timed_out);
        assert_eq!(first.exit_code, 0);
        assert_eq!(first.output.trim(), "first");
        assert_eq!(first.cwd, dir.join("sub"));
        let second = session
            .run("echo $DEMO_VALUE; pwd", None, 5_000)
            .await
            .unwrap();
        assert_eq!(
            second.output.trim(),
            format!("hello\n{}", dir.join("sub").display())
        );
        assert_eq!(second.exit_code, 0);
        let failing = session.run("false", None, 5_000).await.unwrap();
        assert_eq!(failing.exit_code, 1);
        let override_cwd = session.run("pwd", Some(&dir), 5_000).await.unwrap();
        assert_eq!(override_cwd.output.trim(), dir.display().to_string());
        let multiline = session
            .run("if true; then\n  echo multi\nfi", None, 5_000)
            .await
            .unwrap();
        assert_eq!(multiline.output.trim(), "multi");
        session.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn missing_cwd_override_fails_without_running_command() {
        let dir = std::env::temp_dir().join(format!("tipple-shell-cwd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut session = ShellSession::start(&dir, None).await.unwrap();
        let missing = dir.join("missing");
        let result = session
            .run("echo should-not-run", Some(&missing), 5_000)
            .await
            .unwrap();
        assert_eq!(result.exit_code, 2);
        assert!(
            !result.output.contains("should-not-run"),
            "{}",
            result.output
        );
        assert_eq!(result.cwd, dir);
        let after = session.run("pwd", None, 5_000).await.unwrap();
        assert_eq!(after.exit_code, 0);
        assert_eq!(after.output.trim(), dir.display().to_string());
        session.shutdown().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn timeout_kills_session() {
        let dir = std::env::temp_dir().join(format!("tipple-shell-timeout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut session = ShellSession::start(&dir, None).await.unwrap();
        let result = session.run("sleep 5", None, 200).await.unwrap();
        assert!(result.timed_out);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
