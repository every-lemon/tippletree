use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::{Output, WatchArgs};

const FAILURE_EXCERPT_LINES: usize = 40;
const FAILURE_EXCERPT_CHARS: usize = 6000;

pub(crate) struct CommandOutcome {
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
    let mut command_builder = Command::new("sh");
    command_builder
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::from(file))
        .stderr(Stdio::from(stderr_file));
    tipple_sandbox::isolate_std_process_group(&mut command_builder);
    let mut child = match command_builder.spawn() {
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
    let output = read_output_tail(&log_path);
    let _ = fs::remove_file(&log_path);
    CommandOutcome {
        success: !timed_out && code == Some(0),
        code,
        output,
        timed_out,
    }
}

const OUTPUT_TAIL_BYTES: u64 = 256 * 1024;

fn read_output_tail(path: &Path) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(metadata) = fs::metadata(path) else {
        return String::new();
    };
    if metadata.len() <= OUTPUT_TAIL_BYTES {
        return fs::read(path)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
    }
    let Ok(mut file) = fs::File::open(path) else {
        return String::new();
    };
    if file
        .seek(SeekFrom::Start(metadata.len() - OUTPUT_TAIL_BYTES))
        .is_err()
    {
        return String::new();
    }
    let mut buffer = Vec::with_capacity(OUTPUT_TAIL_BYTES as usize);
    if file.read_to_end(&mut buffer).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&buffer).into_owned()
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
        let output = failure_excerpt(&outcome.output);
        if output.trim().is_empty() {
            return Ok(format!("fix command `{fix}` succeeded"));
        }
        return Ok(format!("fix command `{fix}` succeeded\n{output}"));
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
        return Output::usage("tipple watch: provide a command to run".to_string());
    }
    if args.rerun {
        return rerun_watch_command(&args, &command);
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
            if args.notify {
                transcript.push_str(&crate::notify::push_notification(
                    "Tipple watch",
                    &format!("green after {attempt} attempt(s): {command}"),
                    true,
                ));
            }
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
        if !excerpt.trim().is_empty() {
            transcript.push_str(&excerpt);
            if !excerpt.ends_with('\n') {
                transcript.push('\n');
            }
        }
        if let Some(previous) = &previous_excerpt {
            if !excerpt.trim().is_empty() && previous == &excerpt {
                transcript
                    .push_str("watch: failure output unchanged after the last fix; stopping\n");
                if args.notify {
                    transcript.push_str(&crate::notify::push_notification(
                        "Tipple watch",
                        &format!("still failing after {attempt} attempt(s): {command}"),
                        true,
                    ));
                }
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
                    if args.notify {
                        transcript.push_str(&crate::notify::push_notification(
                            "Tipple watch",
                            &format!("fix failed after {attempt} attempt(s): {command}"),
                            true,
                        ));
                    }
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
    if args.notify {
        transcript.push_str(&crate::notify::push_notification(
            "Tipple watch",
            &format!("still failing after {max_attempts} attempt(s): {command}"),
            true,
        ));
    }
    Output {
        stdout: transcript,
        stderr: String::new(),
        code: 1,
    }
}

const WATCH_SKIP_DIRS: [&str; 7] = [
    "target",
    ".git",
    "node_modules",
    ".tippletree",
    "dist",
    "build",
    ".next",
];

pub(crate) struct RerunOptions {
    pub command: String,
    pub root: std::path::PathBuf,
    pub debounce_ms: u64,
    pub poll_ms: u64,
    pub max_runs: usize,
    pub clear: bool,
    pub notify: bool,
}

const HASH_MAX_BYTES: u64 = 64 * 1024;

fn content_hash(path: &Path, len: u64) -> u64 {
    if len > HASH_MAX_BYTES {
        return 0;
    }
    let Ok(bytes) = fs::read(path) else {
        return 0;
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn collect_tree(
    root: &Path,
    dir: &Path,
    entries: &mut std::collections::BTreeMap<String, (u64, u64, u64)>,
    depth: usize,
) {
    if depth > 16 {
        return;
    }
    let Ok(children) = fs::read_dir(dir) else {
        return;
    };
    for entry in children.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if file_type.is_dir() {
            if WATCH_SKIP_DIRS.contains(&name.as_str()) {
                continue;
            }
            collect_tree(root, &path, entries, depth + 1);
        } else if file_type.is_file() {
            let meta = entry.metadata().ok();
            let modified = meta
                .as_ref()
                .and_then(|meta| meta.modified().ok())
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map(|duration| duration.as_nanos() as u64)
                .unwrap_or(0);
            let len = meta.map(|meta| meta.len()).unwrap_or(0);
            let hash = content_hash(&path, len);
            let relative = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .to_string();
            entries.insert(relative, (modified, len, hash));
        }
    }
}

pub fn snapshot_tree(root: &Path) -> std::collections::BTreeMap<String, (u64, u64, u64)> {
    let mut entries = std::collections::BTreeMap::new();
    collect_tree(root, root, &mut entries, 0);
    entries
}

fn changed_paths(
    before: &std::collections::BTreeMap<String, (u64, u64, u64)>,
    after: &std::collections::BTreeMap<String, (u64, u64, u64)>,
) -> Vec<String> {
    let mut changed: Vec<String> = after
        .iter()
        .filter(|(path, signature)| before.get(*path) != Some(signature))
        .map(|(path, _)| path.clone())
        .collect();
    for path in before.keys() {
        if !after.contains_key(path) {
            changed.push(path.clone());
        }
    }
    changed.sort();
    changed.dedup();
    changed.truncate(5);
    changed
}

pub(crate) fn rerun_watch(
    options: &RerunOptions,
    run: &mut dyn FnMut(&str) -> CommandOutcome,
    emit: &mut dyn FnMut(&str),
) -> Result<(usize, bool), String> {
    let poll = Duration::from_millis(options.poll_ms.max(10));
    let debounce = Duration::from_millis(options.debounce_ms.max(1));
    let mut snapshot = snapshot_tree(&options.root);
    let mut runs = 0usize;
    let mut last_green = true;
    loop {
        std::thread::sleep(poll);
        let current = snapshot_tree(&options.root);
        if current == snapshot {
            continue;
        }
        let first = changed_paths(&snapshot, &current);
        let mut stable = current;
        let window = debounce.saturating_mul(10).max(Duration::from_millis(200));
        let coalescing = Instant::now();
        loop {
            std::thread::sleep(debounce);
            let again = snapshot_tree(&options.root);
            if again == stable || coalescing.elapsed() >= window {
                stable = again;
                break;
            }
            stable = again;
        }
        snapshot = stable;
        runs += 1;
        if options.clear {
            emit("\x1b[2J\x1b[H");
        }
        emit(&format!(
            "watch: change in {} · run {runs}: {}",
            first.join(", "),
            options.command
        ));
        let started = Instant::now();
        let outcome = run(&options.command);
        let elapsed = started.elapsed().as_millis();
        last_green = outcome.success;
        let status = if outcome.timed_out {
            "timed out".to_string()
        } else if outcome.success {
            "pass".to_string()
        } else {
            match outcome.code {
                Some(code) => format!("fail (exit {code})"),
                None => "fail (signal)".to_string(),
            }
        };
        emit(&format!("watch: run {runs} {status} in {elapsed}ms"));
        if options.notify {
            emit(&crate::notify::push_notification(
                "Tipple watch",
                &format!("run {runs} {status} in {elapsed}ms: {}", options.command),
                true,
            ));
        }
        let tail = failure_excerpt(&outcome.output);
        if !tail.trim().is_empty() {
            emit(&tail);
        }
        snapshot = snapshot_tree(&options.root);
        if options.max_runs > 0 && runs >= options.max_runs {
            return Ok((runs, last_green));
        }
    }
}

fn rerun_watch_command(args: &WatchArgs, command: &str) -> Output {
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let options = RerunOptions {
        command: command.to_string(),
        root: cwd.clone(),
        debounce_ms: args.debounce_ms,
        poll_ms: args.poll_ms,
        max_runs: args.max_runs,
        clear: args.clear,
        notify: args.notify,
    };
    let mut lines: Vec<String> = Vec::new();
    let mut run = |command: &str| run_shell(&cwd, command, args.timeout_secs.max(1));
    let mut emit = |line: &str| lines.push(line.to_string());
    match rerun_watch(&options, &mut run, &mut emit) {
        Ok((runs, green)) => {
            let mut text = lines.join("\n");
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            if args.max_runs > 0 {
                text.push_str(&format!("watch: stopped after {runs} run(s)\n"));
            }
            Output {
                stdout: text,
                stderr: String::new(),
                code: if green { 0 } else { 1 },
            }
        }
        Err(err) => Output::error(format!("tipple watch: {err}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-watch-{name}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn rerun_without_a_command_reports_usage() {
        let args = WatchArgs {
            command: Vec::new(),
            max_attempts: 1,
            timeout_secs: 1,
            fix: None,
            no_agent: true,
            rerun: true,
            debounce_ms: 10,
            poll_ms: 10,
            max_runs: 0,
            clear: false,
            notify: false,
        };
        let output = watch_command(args);
        assert_eq!(output.code, 2);
        assert!(
            output.stderr.contains("provide a command"),
            "{}",
            output.stderr
        );
    }

    #[test]
    fn output_tail_is_bounded_for_large_logs() {
        let root = temp_root("tail");
        let path = root.join("big.log");
        let filler = "x".repeat(1023);
        let mut body = String::new();
        for index in 0..2048 {
            body.push_str(&format!("{index:04} {filler}\n"));
        }
        fs::write(&path, body).unwrap();
        let tail = read_output_tail(&path);
        assert!(tail.len() <= OUTPUT_TAIL_BYTES as usize);
        assert!(tail.contains("2047"), "tail lost the final line");
        assert!(!tail.contains("0000 "), "tail read the whole log");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn output_tail_keeps_text_with_invalid_utf8() {
        let root = temp_root("utf8");
        let path = root.join("binary.log");
        let mut bytes = b"failure: \xff\xfe raw bytes\n".to_vec();
        bytes.extend_from_slice(b"last line\n");
        fs::write(&path, bytes).unwrap();
        let tail = read_output_tail(&path);
        assert!(tail.contains("failure:"), "output was dropped: {tail:?}");
        assert!(tail.contains("last line"), "output was dropped: {tail:?}");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn snapshot_skips_symlinked_directories() {
        let root = temp_root("symlink");
        let outside = temp_root("symlink-outside");
        fs::write(outside.join("secret.txt"), "outside").unwrap();
        fs::write(root.join("a.txt"), "one").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, root.join("linked")).unwrap();
        let snapshot = snapshot_tree(&root);
        assert!(snapshot.contains_key("a.txt"));
        assert!(
            !snapshot.keys().any(|path| path.starts_with("linked")),
            "{snapshot:?}"
        );
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn snapshot_detects_same_size_same_mtime_edits() {
        let root = temp_root("same-meta");
        let file = root.join("a.txt");
        fs::write(&file, "aaaa").unwrap();
        let stamp = fs::metadata(&file).unwrap().modified().unwrap();
        let before = snapshot_tree(&root);
        fs::write(&file, "bbbb").unwrap();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(stamp)
            .unwrap();
        let after = snapshot_tree(&root);
        assert_eq!(after.get("a.txt").map(|entry| entry.1), Some(4));
        assert_ne!(before, after, "content change must be detected");
        assert_eq!(changed_paths(&before, &after), vec!["a.txt".to_string()]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn snapshot_skips_build_and_state_directories() {
        let root = temp_root("snapshot");
        fs::write(root.join("a.txt"), "one").unwrap();
        fs::create_dir_all(root.join("target")).unwrap();
        fs::write(root.join("target/out.bin"), "binary").unwrap();
        fs::create_dir_all(root.join("node_modules")).unwrap();
        fs::write(root.join("node_modules/dep.js"), "js").unwrap();
        let snapshot = snapshot_tree(&root);
        assert!(snapshot.contains_key("a.txt"));
        assert!(!snapshot
            .keys()
            .any(|path| path.starts_with("target") || path.starts_with("node_modules")));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rerun_watch_runs_on_change_and_reports_pass() {
        let root = temp_root("rerun");
        fs::write(root.join("a.txt"), "one").unwrap();
        let writer_root = root.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            fs::write(writer_root.join("a.txt"), "two").unwrap();
        });
        let mut calls = 0usize;
        let mut run = |_command: &str| {
            calls += 1;
            CommandOutcome {
                success: true,
                code: Some(0),
                output: "ok\n".to_string(),
                timed_out: false,
            }
        };
        let mut lines: Vec<String> = Vec::new();
        let options = RerunOptions {
            command: "cargo test".to_string(),
            root: root.clone(),
            debounce_ms: 10,
            poll_ms: 10,
            max_runs: 1,
            clear: false,
            notify: false,
        };
        let (runs, green) =
            rerun_watch(&options, &mut run, &mut |line| lines.push(line.to_string()))
                .expect("rerun watch");
        writer.join().unwrap();
        assert_eq!(runs, 1);
        assert!(green);
        assert_eq!(calls, 1);
        assert!(
            lines.iter().any(|line| line.contains("change in a.txt")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|line| line.contains("run 1 pass")),
            "{lines:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rerun_watch_ignores_files_written_by_the_command_itself() {
        let root = temp_root("self-output");
        fs::write(root.join("a.txt"), "one").unwrap();
        let first_writer_root = root.clone();
        let first_writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            fs::write(first_writer_root.join("a.txt"), "two").unwrap();
        });
        let second_writer_root = root.clone();
        let second_writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            fs::write(second_writer_root.join("b.txt"), "external").unwrap();
        });
        let run_root = root.clone();
        let mut calls = 0usize;
        let mut run = |_command: &str| {
            calls += 1;
            fs::write(run_root.join("build-output.txt"), format!("run {calls}")).unwrap();
            CommandOutcome {
                success: true,
                code: Some(0),
                output: String::new(),
                timed_out: false,
            }
        };
        let mut lines: Vec<String> = Vec::new();
        let options = RerunOptions {
            command: "cargo test".to_string(),
            root: root.clone(),
            debounce_ms: 10,
            poll_ms: 10,
            max_runs: 2,
            clear: false,
            notify: false,
        };
        let (runs, _green) =
            rerun_watch(&options, &mut run, &mut |line| lines.push(line.to_string()))
                .expect("rerun watch");
        first_writer.join().unwrap();
        second_writer.join().unwrap();
        assert_eq!(runs, 2);
        assert_eq!(calls, 2);
        let changes: Vec<&String> = lines
            .iter()
            .filter(|line| line.contains("watch: change in "))
            .collect();
        assert_eq!(changes.len(), 2, "{lines:?}");
        assert!(changes[0].contains("a.txt"), "{lines:?}");
        assert!(changes[1].contains("b.txt"), "{lines:?}");
        assert!(
            !changes[1].contains("build-output.txt"),
            "the command's own output retriggered a run: {lines:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rerun_watch_runs_after_the_debounce_window_while_files_keep_changing() {
        let root = temp_root("debounce-window");
        fs::write(root.join("a.txt"), "0").unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writer_stop = stop.clone();
        let writer_root = root.clone();
        let writer = std::thread::spawn(move || {
            let mut index = 1usize;
            while !writer_stop.load(std::sync::atomic::Ordering::SeqCst) {
                fs::write(writer_root.join("noisy.log"), format!("write {index}")).unwrap();
                index += 1;
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        let (sender, receiver) = std::sync::mpsc::channel();
        let watch_root = root.clone();
        let watcher = std::thread::spawn(move || {
            let mut run = |_command: &str| CommandOutcome {
                success: true,
                code: Some(0),
                output: String::new(),
                timed_out: false,
            };
            let options = RerunOptions {
                command: "cargo test".to_string(),
                root: watch_root,
                debounce_ms: 25,
                poll_ms: 10,
                max_runs: 1,
                clear: false,
                notify: false,
            };
            let result = rerun_watch(&options, &mut run, &mut |_line| {});
            let _ = sender.send(result);
        });
        let result = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("the watch never ran while the tree kept changing");
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        watcher.join().unwrap();
        writer.join().unwrap();
        let (runs, green) = result.expect("rerun watch");
        assert_eq!(runs, 1);
        assert!(green);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rerun_watch_clear_emits_the_ansi_clear_sequence() {
        let root = temp_root("clear");
        fs::write(root.join("a.txt"), "one").unwrap();
        let writer_root = root.clone();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            fs::write(writer_root.join("a.txt"), "two").unwrap();
        });
        let mut run = |_command: &str| CommandOutcome {
            success: true,
            code: Some(0),
            output: String::new(),
            timed_out: false,
        };
        let mut lines: Vec<String> = Vec::new();
        let options = RerunOptions {
            command: "true".to_string(),
            root: root.clone(),
            debounce_ms: 10,
            poll_ms: 10,
            max_runs: 1,
            clear: true,
            notify: false,
        };
        let (_runs, green) =
            rerun_watch(&options, &mut run, &mut |line| lines.push(line.to_string()))
                .expect("rerun watch");
        assert!(green);
        writer.join().unwrap();
        assert!(
            lines
                .iter()
                .any(|line| line.starts_with('\u{1b}') && line.contains("[2J")),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|line| line.contains("\\x1b")),
            "{lines:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rerun_watch_debounces_a_burst_into_one_run() {
        let root = temp_root("debounce");
        fs::write(root.join("a.txt"), "one").unwrap();
        let writer_root = root.clone();
        let writer = std::thread::spawn(move || {
            for index in 0..4 {
                std::thread::sleep(Duration::from_millis(15));
                fs::write(writer_root.join("a.txt"), format!("write {index}")).unwrap();
            }
        });
        let mut calls = 0usize;
        let mut run = |_command: &str| {
            calls += 1;
            CommandOutcome {
                success: false,
                code: Some(1),
                output: "boom\n".to_string(),
                timed_out: false,
            }
        };
        let mut lines: Vec<String> = Vec::new();
        let options = RerunOptions {
            command: "cargo test".to_string(),
            root: root.clone(),
            debounce_ms: 80,
            poll_ms: 10,
            max_runs: 1,
            clear: false,
            notify: false,
        };
        let (runs, green) =
            rerun_watch(&options, &mut run, &mut |line| lines.push(line.to_string()))
                .expect("rerun watch");
        writer.join().unwrap();
        assert_eq!(runs, 1);
        assert!(!green);
        assert_eq!(calls, 1);
        assert!(
            lines.iter().any(|line| line.contains("fail (exit 1)")),
            "{lines:?}"
        );
        let _ = fs::remove_dir_all(&root);
    }
}
