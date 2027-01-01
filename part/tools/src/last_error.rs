use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

pub const LAST_ERROR_FILE: &str = "last-error.json";
const MAX_OUTPUT_CHARS: usize = 4000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastError {
    pub command: String,
    pub exit_code: i32,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub timestamp_ms: u64,
}

impl LastError {
    pub fn new(
        command: impl Into<String>,
        exit_code: i32,
        output: impl Into<String>,
        cwd: impl Into<String>,
    ) -> Self {
        Self {
            command: command.into(),
            exit_code,
            output: truncate_output(&output.into()),
            cwd: cwd.into(),
            timestamp_ms: now_ms(),
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn truncate_output(text: &str) -> String {
    let trimmed = text.trim();
    let count = trimmed.chars().count();
    if count <= MAX_OUTPUT_CHARS {
        return trimmed.to_string();
    }
    let tail: String = trimmed
        .chars()
        .skip(count.saturating_sub(MAX_OUTPUT_CHARS))
        .collect();
    format!("…{tail}")
}

pub fn last_error_path(state_dir: &Path) -> PathBuf {
    state_dir.join(LAST_ERROR_FILE)
}

pub fn record_last_error(state_dir: &Path, error: &LastError) -> Result<PathBuf, String> {
    fs::create_dir_all(state_dir).map_err(|err| format!("cannot create state dir: {err}"))?;
    let path = last_error_path(state_dir);
    let text = serde_json::to_string_pretty(error)
        .map_err(|err| format!("cannot encode last error: {err}"))?;
    fs::write(&path, text).map_err(|err| format!("cannot write {}: {err}", path.display()))?;
    Ok(path)
}

pub fn load_last_error(state_dir: &Path) -> Result<LastError, String> {
    let path = last_error_path(state_dir);
    let text = fs::read_to_string(&path)
        .map_err(|err| format!("no recorded shell error at {}: {err}", path.display()))?;
    serde_json::from_str(&text).map_err(|err| format!("cannot parse {}: {err}", path.display()))
}

pub fn shell_hook(shell: &str) -> Result<&'static str, String> {
    match shell.trim().to_ascii_lowercase().as_str() {
        "bash" => Ok("__tipple_fix_last_prompt() {
  local status=$?
  if [ \"$status\" -ne 0 ] && [ -n \"$__tipple_last_command\" ]; then
    tipple record-last --exit-code \"$status\" -- \"$__tipple_last_command\" >/dev/null 2>&1
  fi
  __tipple_last_command=$(HISTTIMEFORMAT= builtin history 1 | sed 's/^ *[0-9][0-9]* *//')
}
PROMPT_COMMAND=\"__tipple_fix_last_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}\"
"),
        "zsh" => Ok("__tipple_last_command=\"\"
__tipple_preexec() { __tipple_last_command=\"$1\"; }
__tipple_precmd() {
  local status=$?
  if [ \"$status\" -ne 0 ] && [ -n \"$__tipple_last_command\" ]; then
    tipple record-last --exit-code \"$status\" -- \"$__tipple_last_command\" >/dev/null 2>&1
  fi
}
autoload -Uz add-zsh-hook
add-zsh-hook preexec __tipple_preexec
add-zsh-hook precmd __tipple_precmd
"),
        "fish" => Ok("function fish_prompt
    set -l status $status
    if test $status -ne 0; and set -q __tipple_last_command
        tipple record-last --exit-code $status -- $__tipple_last_command >/dev/null 2>&1
    end
    set -g __tipple_last_command (commandline)
    # keep your existing prompt: echo -n (prompt) or call your prompt function
end
"),
        other => Err(format!(
            "unsupported shell `{other}` (supported: bash, zsh, fish)"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_loads_last_error() {
        let dir = std::env::temp_dir().join(format!(
            "tipple-last-error-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let error = LastError::new("cargo biuld", 101, "error: no such subcommand", "/tmp/repo");
        let path = record_last_error(&dir, &error).unwrap();
        assert!(path.exists());
        let loaded = load_last_error(&dir).unwrap();
        assert_eq!(loaded.command, "cargo biuld");
        assert_eq!(loaded.exit_code, 101);
        assert_eq!(loaded.output, "error: no such subcommand");
        assert_eq!(loaded.cwd, "/tmp/repo");
        assert!(loaded.timestamp_ms > 0);
        let _ = fs::remove_dir_all(&dir);
        assert!(load_last_error(&dir).is_err());
    }

    #[test]
    fn truncates_long_output_to_tail() {
        let long = "x".repeat(5000);
        let error = LastError::new("cmd", 1, long, "/tmp");
        assert!(error.output.starts_with('…'));
        assert_eq!(error.output.chars().count(), MAX_OUTPUT_CHARS + 1);
    }

    #[test]
    fn shell_hooks_mention_record_last() {
        for shell in ["bash", "zsh", "fish"] {
            let snippet = shell_hook(shell).unwrap();
            assert!(snippet.contains("record-last"), "{shell}: {snippet}");
        }
        assert!(shell_hook("tcsh").is_err());
    }
}
