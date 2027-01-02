use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crate::logging::{resolve_log_file, LogLevel};
use crate::{load_config, LogsArgs, Output};

pub const TAIL_BYTES: u64 = 512 * 1024;
pub const FOLLOW_POLL: Duration = Duration::from_millis(125);

pub fn line_level(line: &str) -> Option<LogLevel> {
    line.split_whitespace()
        .take(3)
        .find_map(|token| match token {
            "OFF" => Some(LogLevel::Off),
            "ERROR" => Some(LogLevel::Error),
            "WARN" => Some(LogLevel::Warn),
            "INFO" => Some(LogLevel::Info),
            "DEBUG" => Some(LogLevel::Debug),
            _ => None,
        })
}

pub fn filter_lines(text: &str, min: LogLevel, limit: usize) -> Vec<String> {
    let mut kept: Vec<String> = text
        .lines()
        .filter(|line| match line_level(line) {
            Some(level) => level <= min,
            None => true,
        })
        .map(str::to_string)
        .collect();
    if kept.len() > limit {
        kept.drain(..kept.len() - limit);
    }
    kept
}

pub fn tail_text(path: &Path, max_bytes: u64) -> io::Result<String> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(max_bytes);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if start > 0 {
        match text.find('\n') {
            Some(index) => text = text[index + 1..].to_string(),
            None => text.clear(),
        }
    }
    Ok(text)
}

pub struct Follower {
    path: PathBuf,
    offset: u64,
    pending: String,
}

impl Follower {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            offset: 0,
            pending: String::new(),
        }
    }

    pub fn seek_to_end(&mut self) -> io::Result<()> {
        self.offset = std::fs::metadata(&self.path).map(|meta| meta.len())?;
        self.pending.clear();
        Ok(())
    }

    pub fn poll(&mut self) -> io::Result<Vec<String>> {
        let len = std::fs::metadata(&self.path).map(|meta| meta.len())?;
        if len < self.offset {
            self.offset = 0;
            self.pending.clear();
        }
        if len == self.offset {
            return Ok(Vec::new());
        }
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(self.offset))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf)?;
        self.offset += buf.len() as u64;
        self.pending.push_str(&String::from_utf8_lossy(&buf));
        let mut lines = Vec::new();
        while let Some(index) = self.pending.find('\n') {
            let line = self.pending[..index].trim_end_matches('\r').to_string();
            self.pending.drain(..=index);
            lines.push(line);
        }
        Ok(lines)
    }
}

fn resolve_path(args: &LogsArgs) -> PathBuf {
    if let Some(file) = &args.file {
        let path = PathBuf::from(file);
        if path.is_absolute() {
            return path;
        }
        return std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path);
    }
    let config = match load_config() {
        Ok(config) => config,
        Err(_) => return crate::logging::default_log_file(&tipple_config::paths().state_dir),
    };
    resolve_log_file(&config, &tipple_config::paths().state_dir)
}

fn resolve_min_level(raw: Option<&str>) -> Result<LogLevel, Output> {
    match raw {
        None => Ok(LogLevel::Debug),
        Some(value) => match LogLevel::parse(value) {
            Some(level) if level != LogLevel::Off => Ok(level),
            _ => Err(Output::usage(format!(
                "tipple: unknown log level `{value}` (use error, warn, info, or debug)"
            ))),
        },
    }
}

pub fn logs_command(args: LogsArgs) -> Output {
    let path = resolve_path(&args);
    let min = match resolve_min_level(args.level.as_deref()) {
        Ok(level) => level,
        Err(output) => return output,
    };
    let text = match tail_text(&path, TAIL_BYTES) {
        Ok(text) => text,
        Err(err) => return Output::error(format!("tipple: cannot read {}: {err}", path.display())),
    };
    let lines = filter_lines(&text, min, args.lines);
    if !args.follow {
        let mut out = String::new();
        for line in lines {
            out.push_str(&line);
            out.push('\n');
        }
        return Output::ok(out);
    }
    let mut stdout = io::stdout();
    for line in &lines {
        let _ = writeln!(stdout, "{line}");
    }
    let _ = stdout.flush();
    let mut follower = Follower::new(path);
    if let Err(err) = follower.seek_to_end() {
        return Output::error(format!("tipple: cannot follow log: {err}"));
    }
    loop {
        thread::sleep(FOLLOW_POLL);
        match follower.poll() {
            Ok(lines) => {
                for line in lines {
                    if filter_lines(&line, min, 1).is_empty() {
                        continue;
                    }
                    let _ = writeln!(stdout, "{line}");
                }
                let _ = stdout.flush();
            }
            Err(err) => return Output::error(format!("tipple: cannot follow log: {err}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("tipple-logs-{name}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample() -> String {
        let mut text = String::new();
        text.push_str("2027-01-02T10:00:00.000Z INFO  cli: starting up\n");
        text.push_str("2027-01-02T10:00:01.000Z DEBUG core: caching enabled\n");
        text.push_str("2027-01-02T10:00:02.000Z WARN  provider: slow response\n");
        text.push_str("2027-01-02T10:00:03.000Z ERROR cli: request failed\n");
        text
    }

    #[test]
    fn level_filter_keeps_selected_severity_and_above() {
        let text = sample();
        assert_eq!(filter_lines(&text, LogLevel::Debug, 10).len(), 4);
        assert_eq!(filter_lines(&text, LogLevel::Info, 10).len(), 3);
        let warn = filter_lines(&text, LogLevel::Warn, 10);
        assert_eq!(warn.len(), 2);
        assert!(warn[0].contains("WARN"));
        assert!(warn[1].contains("ERROR"));
        let error = filter_lines(&text, LogLevel::Error, 10);
        assert_eq!(error.len(), 1);
        assert!(error[0].contains("ERROR"));
    }

    #[test]
    fn filter_keeps_the_last_matching_lines() {
        let text = sample();
        let lines = filter_lines(&text, LogLevel::Debug, 2);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("WARN"));
        assert!(lines[1].contains("ERROR"));
    }

    #[test]
    fn tail_reads_the_end_of_the_file_and_drops_partial_first_line() {
        let dir = temp_dir("tail");
        let path = dir.join("tippletree.log");
        fs::write(&path, sample()).unwrap();
        let text = tail_text(&path, TAIL_BYTES).unwrap();
        assert_eq!(text.lines().count(), 4);
        let partial = tail_text(&path, 120).unwrap();
        assert!(partial.lines().count() >= 1);
        assert!(partial.lines().count() < 4);
        assert!(partial.starts_with("20"));
        assert!(partial.ends_with('\n'));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn follower_emits_only_complete_new_lines() {
        let dir = temp_dir("follow");
        let path = dir.join("tippletree.log");
        fs::write(&path, sample()).unwrap();
        let mut follower = Follower::new(path.clone());
        follower.seek_to_end().unwrap();
        assert!(follower.poll().unwrap().is_empty());
        let mut handle = fs::OpenOptions::new().append(true).open(&path).unwrap();
        handle
            .write_all(b"2027-01-02T10:00:04.000Z INFO  cli: appended\n2027-01-02T10:00:05.")
            .unwrap();
        let lines = follower.poll().unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("appended"));
        handle.write_all(b"000Z ERROR cli: second\n").unwrap();
        let lines = follower.poll().unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("second"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn follower_restarts_from_zero_when_the_file_is_truncated() {
        let dir = temp_dir("truncate");
        let path = dir.join("tippletree.log");
        fs::write(&path, sample()).unwrap();
        let mut follower = Follower::new(path.clone());
        follower.seek_to_end().unwrap();
        fs::write(&path, "2027-01-03T09:00:00.000Z INFO  cli: rotated\n").unwrap();
        let lines = follower.poll().unwrap();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("rotated"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_level_and_missing_file_are_usage_and_runtime_errors() {
        let dir = temp_dir("errors");
        let missing = dir.join("nope.log");
        let args = LogsArgs {
            lines: 10,
            level: None,
            file: Some(missing),
            follow: false,
        };
        let output = logs_command(args);
        assert_eq!(output.code, 1);
        assert!(output.stderr.contains("cannot read"));
        let args = LogsArgs {
            lines: 10,
            level: Some("loud".to_string()),
            file: None,
            follow: false,
        };
        assert_eq!(logs_command(args).code, 2);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_prints_the_tail_of_an_explicit_file() {
        let dir = temp_dir("print");
        let path = dir.join("tippletree.log");
        fs::write(&path, sample()).unwrap();
        let output = logs_command(LogsArgs {
            lines: 3,
            level: Some("warn".to_string()),
            file: Some(path),
            follow: false,
        });
        assert_eq!(output.code, 0);
        let lines: Vec<&str> = output.stdout.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("WARN"));
        assert!(lines[1].contains("ERROR"));
        let _ = fs::remove_dir_all(&dir);
    }
}
