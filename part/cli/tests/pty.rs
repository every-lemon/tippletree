#![cfg(unix)]

use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{FromRawFd, RawFd};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "tipple-pty-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("config/tippletree")).unwrap();
        std::fs::create_dir_all(root.join("state")).unwrap();
        std::fs::create_dir_all(root.join("work")).unwrap();
        Self { root }
    }

    fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }

    fn state_dir(&self) -> PathBuf {
        self.root.join("state")
    }

    fn work_dir(&self) -> PathBuf {
        self.root.join("work")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

struct Pty {
    master: File,
    slave: File,
}

fn open_pty() -> Option<Pty> {
    let mut master: RawFd = -1;
    let mut slave: RawFd = -1;
    let size = libc::winsize {
        ws_row: 40,
        ws_col: 120,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let result = unsafe {
        libc::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            std::ptr::null(),
            &size,
        )
    };
    if result != 0 {
        return None;
    }
    Some(Pty {
        master: unsafe { File::from_raw_fd(master) },
        slave: unsafe { File::from_raw_fd(slave) },
    })
}

fn captured_text(captured: &Arc<Mutex<Vec<u8>>>) -> String {
    String::from_utf8_lossy(&captured.lock().unwrap()).into_owned()
}

fn wait_for(captured: &Arc<Mutex<Vec<u8>>>, needle: &str, timeout_ms: u64) -> bool {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        if captured_text(captured).contains(needle) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    captured_text(captured).contains(needle)
}

fn wait_for_exit(child: &mut Child, timeout_ms: u64) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(40)),
            Err(_) => return None,
        }
    }
    None
}

fn quit_tui(
    child: &mut Child,
    writer: &mut File,
    attempts: usize,
    per_attempt_ms: u64,
) -> Option<std::process::ExitStatus> {
    for attempt in 0..attempts {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(150));
        }
        let _ = writer.write_all(b"\x1b");
        let _ = writer.flush();
        std::thread::sleep(Duration::from_millis(150));
        let _ = writer.write_all(b"q");
        let _ = writer.flush();
        if let Some(status) = wait_for_exit(child, per_attempt_ms) {
            return Some(status);
        }
    }
    None
}

fn tail(text: &str, chars: usize) -> String {
    let collected: Vec<char> = text.chars().collect();
    let start = collected.len().saturating_sub(chars);
    collected[start..].iter().collect()
}

#[test]
fn tui_in_pty_streams_demo_reply_and_restores_terminal() {
    let Some(pty) = open_pty() else {
        eprintln!("skipping pty test: openpty is unavailable");
        return;
    };
    let workspace = Workspace::new("demo");
    std::fs::write(
        workspace.config_dir().join("tippletree/config.toml"),
        "[general]\ncheck_for_updates = false\n\n[tools]\ndefault = \"allow\"\n",
    )
    .unwrap();
    let binary = env!("CARGO_BIN_EXE_tipple");
    let slave_out = pty.slave.try_clone().expect("clone pty slave");
    let slave_err = pty.slave.try_clone().expect("clone pty slave");
    let mut child = Command::new(binary)
        .arg("--demo")
        .current_dir(workspace.work_dir())
        .env("XDG_CONFIG_HOME", workspace.config_dir())
        .env("XDG_STATE_HOME", workspace.state_dir())
        .env("HOME", &workspace.root)
        .env("TERM", "xterm-256color")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .stdin(Stdio::from(pty.slave))
        .stdout(Stdio::from(slave_out))
        .stderr(Stdio::from(slave_err))
        .spawn()
        .expect("spawn tui on pty");
    let Pty { master, .. } = pty;
    let mut writer = master.try_clone().expect("clone pty master");
    let mut reader = master;
    let captured = Arc::new(Mutex::new(Vec::<u8>::new()));
    let reader_capture = captured.clone();
    let reader_thread = std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => reader_capture
                    .lock()
                    .unwrap()
                    .extend_from_slice(&buffer[..read]),
            }
        }
    });
    let mut send = |text: &str| {
        let _ = writer.write_all(text.as_bytes());
        let _ = writer.flush();
    };

    assert!(
        wait_for(&captured, "TippleTree", 10_000),
        "startup never rendered; output tail: {}",
        tail(&captured_text(&captured), 500)
    );
    std::thread::sleep(Duration::from_millis(1200));
    send("hello pty");
    std::thread::sleep(Duration::from_millis(120));
    send("\r");
    assert!(
        wait_for(&captured, "complete", 20_000),
        "demo reply never streamed; output tail: {}",
        tail(&captured_text(&captured), 700)
    );
    std::thread::sleep(Duration::from_millis(400));
    send("/help");
    std::thread::sleep(Duration::from_millis(120));
    send("\r");
    assert!(
        wait_for(&captured, "Help", 5_000),
        "help overlay never rendered; output tail: {}",
        tail(&captured_text(&captured), 500)
    );
    send("\x1b");
    std::thread::sleep(Duration::from_millis(300));
    drop(send);
    let status = quit_tui(&mut child, &mut writer, 8, 5_000);
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    drop(writer);
    let _ = reader_thread.join();
    let output = captured_text(&captured);
    let status = status.unwrap_or_else(|| {
        panic!(
            "tui did not exit after q; output tail: {}",
            tail(&output, 500)
        )
    });
    assert_eq!(
        status.code(),
        Some(0),
        "tui exited non-zero; output tail: {}",
        tail(&output, 500)
    );
    assert!(
        output.contains("\x1b[?1049l"),
        "terminal did not leave the alternate screen; output tail: {}",
        tail(&output, 500)
    );
    assert!(
        !output.contains("panicked"),
        "tui panicked in pty: {}",
        tail(&output, 500)
    );
    assert!(
        workspace.work_dir().join("tipple-demo.md").is_file(),
        "demo tool call did not write its file in the pty session"
    );
}

#[test]
fn tui_explain_command_sends_fenced_prompt() {
    let Some(pty) = open_pty() else {
        eprintln!("skipping pty test: openpty is unavailable");
        return;
    };
    let workspace = Workspace::new("explain");
    std::fs::write(
        workspace.config_dir().join("tippletree/config.toml"),
        "[general]\ncheck_for_updates = false\n\n[tools]\ndefault = \"allow\"\n",
    )
    .unwrap();
    let binary = env!("CARGO_BIN_EXE_tipple");
    let slave_out = pty.slave.try_clone().expect("clone pty slave");
    let slave_err = pty.slave.try_clone().expect("clone pty slave");
    let mut child = Command::new(binary)
        .arg("--demo")
        .current_dir(workspace.work_dir())
        .env("XDG_CONFIG_HOME", workspace.config_dir())
        .env("XDG_STATE_HOME", workspace.state_dir())
        .env("HOME", &workspace.root)
        .env("TERM", "xterm-256color")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .stdin(Stdio::from(pty.slave))
        .stdout(Stdio::from(slave_out))
        .stderr(Stdio::from(slave_err))
        .spawn()
        .expect("spawn tui on pty");
    let Pty { master, .. } = pty;
    let mut writer = master.try_clone().expect("clone pty master");
    let mut reader = master;
    let captured = Arc::new(Mutex::new(Vec::<u8>::new()));
    let reader_capture = captured.clone();
    let reader_thread = std::thread::spawn(move || {
        let mut buffer = [0u8; 4096];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(read) => reader_capture
                    .lock()
                    .unwrap()
                    .extend_from_slice(&buffer[..read]),
            }
        }
    });
    let mut send = |text: &str| {
        let _ = writer.write_all(text.as_bytes());
        let _ = writer.flush();
    };
    assert!(
        wait_for(&captured, "TippleTree", 10_000),
        "startup never rendered; output tail: {}",
        tail(&captured_text(&captured), 500)
    );
    std::thread::sleep(Duration::from_millis(1200));
    send("/explain git status");
    std::thread::sleep(Duration::from_millis(150));
    send("\r");
    assert!(
        wait_for(&captured, "Explain this", 20_000),
        "explain prompt never rendered; output tail: {}",
        tail(&captured_text(&captured), 700)
    );
    std::thread::sleep(Duration::from_millis(300));
    send("\x1b");
    std::thread::sleep(Duration::from_millis(300));
    drop(send);
    let status = quit_tui(&mut child, &mut writer, 8, 5_000);
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    drop(writer);
    let _ = reader_thread.join();
    let output = captured_text(&captured);
    assert!(
        !output.contains("panicked"),
        "tui panicked in pty: {}",
        tail(&output, 500)
    );
}
