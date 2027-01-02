use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::sleep;
use std::time::Duration;

const TOKEN: &str = "hub-test-token";
const WORKSPACE: &str = "team";

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-sync-hub-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    for dir in ["config", "state", "work"] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    root
}

fn config_dir(root: &Path) -> PathBuf {
    root.join("config").join("tippletree")
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    run_tipple_in(root, &root.join("work"), args)
}

fn run_tipple_in(root: &Path, work: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(work)
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_SYNC_TOKEN")
        .env_remove("TIPPLETREE_SECRETS_FILE")
        .output()
        .unwrap()
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

struct Hub {
    child: Child,
    url: String,
}

impl Drop for Hub {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_hub(root: &Path) -> Hub {
    let port = free_port();
    let child = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args([
            "sync",
            "serve",
            "--port",
            &port.to_string(),
            "--token",
            TOKEN,
        ])
        .arg("--storage")
        .arg(root.join("hub"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    Hub {
        child,
        url: format!("http://127.0.0.1:{port}"),
    }
}

fn connect(machine: &Path, hub: &Hub) {
    let output = run_tipple(
        machine,
        &["sync", "connect", &hub.url, TOKEN, "--workspace", WORKSPACE],
    );
    assert!(
        output.status.success(),
        "connect failed: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    for _ in 0..60 {
        if run_tipple(machine, &["sync", "records"]).status.success() {
            return;
        }
        sleep(Duration::from_millis(100));
    }
    panic!("hub did not become reachable at {}", hub.url);
}

fn write_memory(machine: &Path, text: &str) {
    let dir = config_dir(machine);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("memory.md"), text).unwrap();
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn hub_download_keeps_an_edited_local_file_and_saves_the_remote_copy() {
    let hub_root = temp_root("hub");
    let hub = start_hub(&hub_root);
    let alice = temp_root("alice");
    let bob = temp_root("bob");

    connect(&alice, &hub);
    write_memory(&alice, "local v1\n");
    let upload = run_tipple(&alice, &["sync", "upload"]);
    assert!(upload.status.success(), "{}", stdout(&upload));
    assert!(
        stdout(&upload).contains("settings/memory.md"),
        "{}",
        stdout(&upload)
    );

    connect(&bob, &hub);
    write_memory(&bob, "remote v2\n");
    let upload = run_tipple(&bob, &["sync", "upload"]);
    assert!(upload.status.success(), "{}", stdout(&upload));

    write_memory(&alice, "local edit v3\n");
    let download = run_tipple(&alice, &["sync", "download"]);
    assert!(download.status.success(), "{}", stdout(&download));
    let text = stdout(&download);
    assert!(text.contains("conflicts: 1"), "{text}");
    assert!(text.contains("conflict settings/memory.md"), "{text}");
    assert!(text.contains("pulled: 0"), "{text}");

    let dir = config_dir(&alice);
    assert_eq!(
        fs::read_to_string(dir.join("memory.md")).unwrap(),
        "local edit v3\n"
    );
    assert_eq!(
        fs::read_to_string(dir.join("memory.md.sync-conflict")).unwrap(),
        "remote v2\n"
    );
}

#[test]
fn hub_download_skips_records_without_a_local_target() {
    let hub_root = temp_root("hub-project-note");
    let hub = start_hub(&hub_root);
    let alice = temp_root("alice-project-note");

    connect(&alice, &hub);
    let project = alice.join("proj-alpha");
    fs::create_dir_all(project.join(".tippletree")).unwrap();
    fs::write(
        project.join(".tippletree").join("memory.md"),
        "- alpha note\n",
    )
    .unwrap();
    let upload = run_tipple_in(&alice, &project, &["sync", "upload"]);
    assert!(upload.status.success(), "{}", stdout(&upload));
    assert!(
        stdout(&upload).contains("projects/proj-alpha/memory.md"),
        "{}",
        stdout(&upload)
    );

    let bob = temp_root("bob-project-note");
    connect(&bob, &hub);
    let download = run_tipple(&bob, &["sync", "download"]);
    assert!(download.status.success(), "{}", stdout(&download));
    let text = stdout(&download);
    assert!(!text.contains("projects/proj-alpha/memory.md"), "{text}");
}

#[test]
fn hub_status_skips_records_without_a_local_target() {
    let hub_root = temp_root("hub-status-note");
    let hub = start_hub(&hub_root);
    let alice = temp_root("alice-status-note");

    connect(&alice, &hub);
    let project = alice.join("proj-beta");
    fs::create_dir_all(project.join(".tippletree")).unwrap();
    fs::write(
        project.join(".tippletree").join("memory.md"),
        "- beta note\n",
    )
    .unwrap();
    let upload = run_tipple_in(&alice, &project, &["sync", "upload"]);
    assert!(upload.status.success(), "{}", stdout(&upload));
    assert!(
        stdout(&upload).contains("projects/proj-beta/memory.md"),
        "{}",
        stdout(&upload)
    );

    let bob = temp_root("bob-status-note");
    connect(&bob, &hub);
    let status = run_tipple(&bob, &["sync", "status"]);
    assert!(status.status.success(), "{}", stdout(&status));
    let text = stdout(&status);
    assert!(text.contains("pending download: 0"), "{text}");
    assert!(!text.contains("projects/proj-beta/memory.md"), "{text}");
}

#[test]
fn hub_download_replaces_an_untouched_local_file_with_the_newer_record() {
    let hub_root = temp_root("hub-clean");
    let hub = start_hub(&hub_root);
    let alice = temp_root("alice-clean");
    let bob = temp_root("bob-clean");

    connect(&alice, &hub);
    write_memory(&alice, "local v1\n");
    assert!(run_tipple(&alice, &["sync", "upload"]).status.success());

    connect(&bob, &hub);
    write_memory(&bob, "remote v2\n");
    assert!(run_tipple(&bob, &["sync", "upload"]).status.success());

    let download = run_tipple(&alice, &["sync", "download"]);
    assert!(download.status.success(), "{}", stdout(&download));
    let text = stdout(&download);
    assert!(text.contains("pulled: 1"), "{text}");
    assert!(text.contains("conflicts: 0"), "{text}");
    let dir = config_dir(&alice);
    assert_eq!(
        fs::read_to_string(dir.join("memory.md")).unwrap(),
        "remote v2\n"
    );
    assert!(!dir.join("memory.md.sync-conflict").exists());
}
