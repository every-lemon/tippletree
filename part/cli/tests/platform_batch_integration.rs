use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-batch-integration-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    root
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_SECRETS_FILE")
        .env_remove("TIPPLETREE_KEYCHAIN_PROGRAM")
        .output()
        .unwrap()
}

fn command_available(root: &Path, args: &[&str]) -> bool {
    let mut all = args.to_vec();
    all.push("--help");
    run_tipple(root, &all).status.success()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write_config(root: &Path, text: &str) {
    let path = root.join("config").join("tippletree").join("config.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn sha256_file(path: &Path) -> String {
    let output = Command::new("sha256sum")
        .arg(path)
        .output()
        .expect("sha256sum");
    let text = String::from_utf8_lossy(&output.stdout);
    text.split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

fn pack_plugin(source_dir: &Path, archive: &Path) {
    let status = Command::new("tar")
        .args(["-czf"])
        .arg(archive)
        .args(["-C"])
        .arg(source_dir.parent().unwrap())
        .arg(source_dir.file_name().unwrap())
        .status()
        .expect("tar");
    assert!(
        status.success(),
        "tar failed creating {}",
        archive.display()
    );
}

#[test]
fn plugin_marketplace_install_list_remove_and_bad_hash() {
    let root = temp_root("marketplace");
    if !command_available(&root, &["plugins", "install"]) {
        eprintln!("skipping plugin marketplace test: `tipple plugins install` is not on main yet");
        return;
    }

    let packages = root.join("packages");
    let plugin_src = packages.join("rust-review");
    fs::create_dir_all(&plugin_src).unwrap();
    fs::write(
        plugin_src.join(".tipple-plugin.toml"),
        "name = \"rust-review\"\nversion = \"1.0.0\"\ndescription = \"Review Rust diffs\"\n",
    )
    .unwrap();
    let archive = root.join("rust-review-1.0.0.tar.gz");
    fs::create_dir_all(&packages).unwrap();
    pack_plugin(&plugin_src, &archive);
    let digest = sha256_file(&archive);
    assert_eq!(digest.len(), 64);

    let bad_archive = root.join("bad-plugin-1.0.0.tar.gz");
    let bad_src = packages.join("bad-plugin");
    fs::create_dir_all(&bad_src).unwrap();
    fs::write(
        bad_src.join(".tipple-plugin.toml"),
        "name = \"bad-plugin\"\nversion = \"1.0.0\"\ndescription = \"Bad hash\"\n",
    )
    .unwrap();
    pack_plugin(&bad_src, &bad_archive);

    let index = root.join("index.json");
    let index_body = serde_json::json!({
        "version": 1,
        "plugins": [
            {
                "name": "rust-review",
                "kind": "plugin",
                "version": "1.0.0",
                "description": "Review Rust diffs",
                "author": "every-lemon",
                "source": format!("file://{}", archive.display()),
                "sha256": digest,
                "tags": ["rust", "review"]
            },
            {
                "name": "bad-plugin",
                "kind": "plugin",
                "version": "1.0.0",
                "description": "Bad hash",
                "author": "every-lemon",
                "source": format!("file://{}", bad_archive.display()),
                "sha256": "0".repeat(64),
                "tags": ["test"]
            }
        ]
    });
    fs::write(&index, serde_json::to_string_pretty(&index_body).unwrap()).unwrap();
    write_config(
        &root,
        &format!("[marketplace]\nindex = \"{}\"\n", index.display()),
    );

    let search = run_tipple(&root, &["plugins", "search", "rust-review", "--json"]);
    assert!(search.status.success(), "{}", stderr(&search));
    let found = stdout(&search);
    assert!(found.contains("rust-review"), "{found}");

    let install = run_tipple(&root, &["plugins", "install", "rust-review"]);
    assert!(install.status.success(), "{}", stderr(&install));
    let plugin_dir = root
        .join("config")
        .join("tippletree")
        .join("plugins")
        .join("rust-review");
    assert!(plugin_dir.is_dir(), "plugin was not installed");

    let list = run_tipple(&root, &["plugins", "list"]);
    assert!(list.status.success(), "{}", stderr(&list));
    assert!(stdout(&list).contains("rust-review"), "{}", stdout(&list));

    let bad = run_tipple(&root, &["plugins", "install", "bad-plugin"]);
    assert!(!bad.status.success(), "bad-hash plugin install succeeded");
    let bad_message = format!("{}{}", stdout(&bad), stderr(&bad)).to_lowercase();
    assert!(
        bad_message.contains("sha256") || bad_message.contains("hash"),
        "{bad_message}"
    );
    assert!(
        !root
            .join("config")
            .join("tippletree")
            .join("plugins")
            .join("bad-plugin")
            .exists(),
        "bad-hash plugin was installed"
    );

    let remove = run_tipple(&root, &["plugins", "remove", "rust-review"]);
    assert!(remove.status.success(), "{}", stderr(&remove));
    assert!(!plugin_dir.exists(), "plugin was not removed");

    let _ = fs::remove_dir_all(&root);
}

struct ServerGuard(Child);

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

fn http_get(port: u16, path: &str) -> Option<String> {
    let address = format!("127.0.0.1:{port}");
    let mut stream =
        TcpStream::connect_timeout(&address.parse().ok()?, Duration::from_millis(500)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(2000)))
        .ok()?;
    let request =
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    Some(response)
}

#[test]
fn dashboard_serve_answers_and_rejects_wrong_token() {
    let root = temp_root("dashboard");
    let help = run_tipple(&root, &["dashboard", "--help"]);
    let help_text = format!("{}{}", stdout(&help), stderr(&help));
    let has_serve = help_text
        .lines()
        .any(|line| line.trim_start().starts_with("serve "));
    if !has_serve {
        eprintln!("skipping dashboard serve test: `tipple dashboard serve` is not on main yet");
        return;
    }
    let port = free_port();
    let child = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args([
            "dashboard",
            "serve",
            "--port",
            &port.to_string(),
            "--token",
            "secret-token",
            "--no-issues",
        ])
        .current_dir(root.join("work"))
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("TIPPLETREE_SECRETS_FILE")
        .env_remove("TIPPLETREE_KEYCHAIN_PROGRAM")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn dashboard server");
    let _guard = ServerGuard(child);

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut ready = false;
    while Instant::now() < deadline {
        if let Some(response) = http_get(port, "/healthz") {
            ready = true;
            assert!(
                response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200"),
                "{response}"
            );
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        ready,
        "dashboard server did not become ready on 127.0.0.1:{port}"
    );

    let denied = http_get(port, "/api/dashboard?token=wrong").unwrap_or_default();
    assert!(
        denied.starts_with("HTTP/1.1 401")
            || denied.starts_with("HTTP/1.1 403")
            || denied.starts_with("HTTP/1.0 401")
            || denied.starts_with("HTTP/1.0 403"),
        "{denied}"
    );

    let allowed = http_get(port, "/api/dashboard?token=secret-token").unwrap_or_default();
    assert!(
        allowed.starts_with("HTTP/1.1 200") || allowed.starts_with("HTTP/1.0 200"),
        "{allowed}"
    );
    let body = allowed.split("\r\n\r\n").nth(1).unwrap_or_default();
    let parsed: serde_json::Value = serde_json::from_str(body).unwrap_or_else(|_| {
        panic!("dashboard API did not return JSON: {allowed}");
    });
    assert!(parsed.is_object(), "{parsed}");

    let _ = fs::remove_dir_all(&root);
}

fn http_request(
    port: u16,
    method: &str,
    path: &str,
    token: Option<&str>,
    body: Option<&str>,
) -> Option<String> {
    let address = format!("127.0.0.1:{port}");
    let mut stream =
        TcpStream::connect_timeout(&address.parse().ok()?, Duration::from_millis(500)).ok()?;
    stream
        .set_read_timeout(Some(Duration::from_millis(2000)))
        .ok()?;
    let payload = body.unwrap_or_default();
    let mut request =
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if body.is_some() {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    request.push_str("\r\n");
    request.push_str(payload);
    stream.write_all(request.as_bytes()).ok()?;
    let mut response = String::new();
    stream.read_to_string(&mut response).ok()?;
    Some(response)
}

fn start_sync_hub(root: &Path) -> (u16, ServerGuard) {
    let port = free_port();
    let storage = root.join("hub-storage");
    let child = Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args([
            "sync",
            "serve",
            "--port",
            &port.to_string(),
            "--token",
            "hub-secret",
            "--storage",
        ])
        .arg(&storage)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn sync hub");
    let guard = ServerGuard(child);
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut ready = false;
    while Instant::now() < deadline {
        if let Some(response) = http_request(port, "GET", "/v1/health", Some("hub-secret"), None) {
            if response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200") {
                ready = true;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(ready, "sync hub did not become ready on 127.0.0.1:{port}");
    (port, guard)
}

#[test]
fn sync_hub_two_clients_round_trip_with_conflict() {
    let hub_root = temp_root("sync-hub");
    if !command_available(&hub_root, &["sync", "serve"]) {
        eprintln!("skipping sync hub test: `tipple sync serve` is not on main yet");
        return;
    }
    let (port, _hub_guard) = start_sync_hub(&hub_root);
    let url = format!("http://127.0.0.1:{port}");

    let a = temp_root("sync-a");
    let b = temp_root("sync-b");
    for root in [&a, &b] {
        let connect = run_tipple(root, &["sync", "connect", &url, "hub-secret"]);
        assert!(connect.status.success(), "{}", stderr(&connect));
    }
    let memory_a = a.join("config").join("tippletree").join("memory.md");
    let memory_b = b.join("config").join("tippletree").join("memory.md");
    fs::write(&memory_a, "shared fact from A\n").unwrap();

    let upload_a = run_tipple(&a, &["sync", "upload"]);
    assert!(upload_a.status.success(), "{}", stderr(&upload_a));
    assert!(
        stdout(&upload_a).contains("uploaded settings/memory.md"),
        "{}",
        stdout(&upload_a)
    );

    let download_b = run_tipple(&b, &["sync", "download"]);
    assert!(download_b.status.success(), "{}", stderr(&download_b));
    assert!(
        stdout(&download_b).contains("pulled settings/memory.md"),
        "{}",
        stdout(&download_b)
    );
    assert_eq!(
        fs::read_to_string(&memory_b).unwrap(),
        "shared fact from A\n"
    );

    fs::write(&memory_a, "edit from A\n").unwrap();
    let upload_a = run_tipple(&a, &["sync", "upload"]);
    assert!(upload_a.status.success(), "{}", stderr(&upload_a));

    fs::write(&memory_b, "edit from B\n").unwrap();
    let download_b = run_tipple(&b, &["sync", "download"]);
    assert!(download_b.status.success(), "{}", stderr(&download_b));
    let conflict_output = stdout(&download_b);
    assert!(
        conflict_output.contains("conflicts: 1"),
        "{conflict_output}"
    );
    assert_eq!(fs::read_to_string(&memory_b).unwrap(), "edit from B\n");
    let conflict_file = b
        .join("config")
        .join("tippletree")
        .join("memory.md.sync-conflict");
    assert!(
        conflict_file.is_file(),
        "conflict copy was not saved at {}",
        conflict_file.display()
    );
    assert_eq!(fs::read_to_string(&conflict_file).unwrap(), "edit from A\n");

    let denied = http_request(
        port,
        "GET",
        "/v1/records?workspace=default",
        Some("wrong"),
        None,
    )
    .unwrap_or_default();
    assert!(
        denied.starts_with("HTTP/1.1 401") || denied.starts_with("HTTP/1.0 401"),
        "{denied}"
    );

    let _ = fs::remove_dir_all(&hub_root);
    let _ = fs::remove_dir_all(&a);
    let _ = fs::remove_dir_all(&b);
}

#[test]
fn sync_hub_push_pull_and_status_use_hub_backend() {
    let hub_root = temp_root("sync-hub-push");
    if !command_available(&hub_root, &["sync", "serve"]) {
        eprintln!("skipping sync hub push/pull test: `tipple sync serve` is not on main yet");
        return;
    }
    let (port, _hub_guard) = start_sync_hub(&hub_root);
    let url = format!("http://127.0.0.1:{port}");
    let a = temp_root("sync-push-a");
    let b = temp_root("sync-push-b");
    let c = temp_root("sync-push-c");
    for root in [&a, &b, &c] {
        let connect = run_tipple(root, &["sync", "connect", &url, "hub-secret"]);
        assert!(connect.status.success(), "{}", stderr(&connect));
    }
    let memory_a = a.join("config").join("tippletree").join("memory.md");
    let memory_b = b.join("config").join("tippletree").join("memory.md");
    let memory_c = c.join("config").join("tippletree").join("memory.md");
    fs::write(&memory_a, "hub push fact\n").unwrap();

    let status_a = run_tipple(&a, &["sync", "--json", "status"]);
    assert!(status_a.status.success(), "{}", stderr(&status_a));
    let parsed_a: serde_json::Value =
        serde_json::from_str(&stdout(&status_a)).expect("sync status JSON");
    assert_eq!(parsed_a["backend"], "hub");
    assert_eq!(parsed_a["workspace"], "default");
    assert!(
        parsed_a["pending_upload"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "settings/memory.md"),
        "{parsed_a}"
    );

    let push = run_tipple(&a, &["sync", "push"]);
    assert!(push.status.success(), "{}", stderr(&push));
    assert!(
        stdout(&push).contains("uploaded settings/memory.md"),
        "{}",
        stdout(&push)
    );

    let status_b = run_tipple(&b, &["sync", "--json", "status"]);
    assert!(status_b.status.success(), "{}", stderr(&status_b));
    let parsed_b: serde_json::Value =
        serde_json::from_str(&stdout(&status_b)).expect("sync status JSON");
    assert_eq!(parsed_b["backend"], "hub");
    assert!(
        parsed_b["pending_download"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "settings/memory.md"),
        "{parsed_b}"
    );

    let pull = run_tipple(&b, &["sync", "pull"]);
    assert!(pull.status.success(), "{}", stderr(&pull));
    assert!(
        stdout(&pull).contains("pulled settings/memory.md"),
        "{}",
        stdout(&pull)
    );
    assert_eq!(fs::read_to_string(&memory_b).unwrap(), "hub push fact\n");

    let run = run_tipple(&c, &["sync"]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(
        stdout(&run).contains("pulled settings/memory.md"),
        "{}",
        stdout(&run)
    );
    assert_eq!(fs::read_to_string(&memory_c).unwrap(), "hub push fact\n");

    let _ = fs::remove_dir_all(&hub_root);
    let _ = fs::remove_dir_all(&a);
    let _ = fs::remove_dir_all(&b);
    let _ = fs::remove_dir_all(&c);
}

#[test]
fn plugin_update_json_failure_keeps_nonzero_exit_code() {
    let root = temp_root("marketplace-update-json");
    if !command_available(&root, &["plugins", "update"]) {
        eprintln!("skipping plugin update test: `tipple plugins update` is not on main yet");
        return;
    }
    let packages = root.join("packages");
    let plugin_src = packages.join("rust-review");
    fs::create_dir_all(&plugin_src).unwrap();
    fs::write(
        plugin_src.join(".tipple-plugin.toml"),
        "name = \"rust-review\"\nversion = \"1.0.0\"\ndescription = \"Review Rust diffs\"\n",
    )
    .unwrap();
    let archive = root.join("rust-review-1.0.0.tar.gz");
    pack_plugin(&plugin_src, &archive);
    let digest = sha256_file(&archive);
    let index = root.join("index.json");
    let write_index = |plugin_source: &Path, version: &str, sha: &str| {
        let body = serde_json::json!({
            "version": 1,
            "plugins": [{
                "name": "rust-review",
                "kind": "plugin",
                "version": version,
                "description": "Review Rust diffs",
                "author": "every-lemon",
                "source": format!("file://{}", plugin_source.display()),
                "sha256": sha,
                "tags": ["rust"]
            }]
        });
        fs::write(&index, serde_json::to_string_pretty(&body).unwrap()).unwrap();
    };
    write_index(&archive, "1.0.0", &digest);
    write_config(
        &root,
        &format!("[marketplace]\nindex = \"{}\"\n", index.display()),
    );
    let install = run_tipple(&root, &["plugins", "install", "rust-review"]);
    assert!(install.status.success(), "{}", stderr(&install));

    let next_src = packages.join("rust-review-next");
    fs::create_dir_all(&next_src).unwrap();
    fs::write(
        next_src.join(".tipple-plugin.toml"),
        "name = \"rust-review\"\nversion = \"1.2.0\"\ndescription = \"Review Rust diffs\"\n",
    )
    .unwrap();
    let next_archive = root.join("rust-review-1.2.0.tar.gz");
    pack_plugin(&next_src, &next_archive);
    write_index(&next_archive, "1.2.0", &"f".repeat(64));

    let update = run_tipple(&root, &["plugins", "update", "--json"]);
    assert_eq!(
        update.status.code(),
        Some(1),
        "stdout: {}\nstderr: {}",
        stdout(&update),
        stderr(&update)
    );
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&update)).expect("update JSON");
    let outcomes = parsed.as_array().expect("outcome array");
    assert_eq!(outcomes.len(), 1);
    assert_eq!(outcomes[0]["name"], "rust-review");
    assert_eq!(outcomes[0]["status"], "failed");
    assert!(
        outcomes[0]["error"]
            .as_str()
            .unwrap_or_default()
            .contains("sha256 mismatch"),
        "{parsed}"
    );
    let list = run_tipple(&root, &["plugins", "list"]);
    assert!(stdout(&list).contains("v1.0.0"), "{}", stdout(&list));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plugin_update_accepts_case_insensitive_name() {
    let root = temp_root("marketplace-update-case");
    if !command_available(&root, &["plugins", "update"]) {
        eprintln!("skipping plugin update case test: `tipple plugins update` is not on main yet");
        return;
    }
    let packages = root.join("packages");
    let plugin_src = packages.join("rust-review");
    fs::create_dir_all(&plugin_src).unwrap();
    fs::write(
        plugin_src.join(".tipple-plugin.toml"),
        "name = \"Rust-Review\"\nversion = \"1.0.0\"\ndescription = \"Review Rust diffs\"\n",
    )
    .unwrap();
    let first_archive = root.join("rust-review-1.0.0.tar.gz");
    pack_plugin(&plugin_src, &first_archive);
    let index = root.join("index.json");
    let write_index = |archive: &Path, version: &str, digest: &str| {
        let body = serde_json::json!({
            "version": 1,
            "plugins": [{
                "name": "Rust-Review",
                "kind": "plugin",
                "version": version,
                "description": "Review Rust diffs",
                "source": format!("file://{}", archive.display()),
                "sha256": digest
            }]
        });
        fs::write(&index, serde_json::to_string_pretty(&body).unwrap()).unwrap();
    };
    write_index(&first_archive, "1.0.0", &sha256_file(&first_archive));
    write_config(
        &root,
        &format!("[marketplace]\nindex = \"{}\"\n", index.display()),
    );
    let install = run_tipple(&root, &["plugins", "install", "rust-review"]);
    assert!(install.status.success(), "{}", stderr(&install));

    let next_src = packages.join("rust-review-next");
    fs::create_dir_all(&next_src).unwrap();
    fs::write(
        next_src.join(".tipple-plugin.toml"),
        "name = \"Rust-Review\"\nversion = \"1.2.0\"\ndescription = \"Review Rust diffs\"\n",
    )
    .unwrap();
    let next_archive = root.join("rust-review-1.2.0.tar.gz");
    pack_plugin(&next_src, &next_archive);
    write_index(&next_archive, "1.2.0", &sha256_file(&next_archive));

    let update = run_tipple(&root, &["plugins", "update", "rust-review", "--json"]);
    assert!(update.status.success(), "{}", stderr(&update));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&update)).expect("update JSON");
    assert_eq!(parsed[0]["status"], "updated");
    let list = run_tipple(&root, &["plugins", "list"]);
    assert!(stdout(&list).contains("v1.2.0"), "{}", stdout(&list));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plugin_install_accepts_an_archive_with_dot_slash_entries() {
    let root = temp_root("dotslash");
    if !command_available(&root, &["plugins", "install"]) {
        eprintln!("skipping dot-slash archive test: `tipple plugins install` is not available");
        return;
    }

    let plugin_src = root.join("packages").join("dotted");
    fs::create_dir_all(&plugin_src).unwrap();
    fs::write(
        plugin_src.join(".tipple-plugin.toml"),
        "name = \"dotted\"\nversion = \"1.0.0\"\ndescription = \"Dotted archive\"\n",
    )
    .unwrap();
    let archive = root.join("dotted-1.0.0.tar.gz");
    let status = Command::new("tar")
        .arg("-czf")
        .arg(&archive)
        .arg("-C")
        .arg(&plugin_src)
        .arg(".")
        .status()
        .expect("tar");
    assert!(
        status.success(),
        "tar failed creating {}",
        archive.display()
    );
    let digest = sha256_file(&archive);

    let index = root.join("index.json");
    let index_body = serde_json::json!({
        "version": 1,
        "plugins": [
            {
                "name": "dotted",
                "kind": "plugin",
                "version": "1.0.0",
                "description": "Dotted archive",
                "author": "every-lemon",
                "source": format!("file://{}", archive.display()),
                "sha256": digest
            }
        ]
    });
    fs::write(&index, serde_json::to_string_pretty(&index_body).unwrap()).unwrap();
    write_config(
        &root,
        &format!("[marketplace]\nindex = \"{}\"\n", index.display()),
    );

    let install = run_tipple(&root, &["plugins", "install", "dotted"]);
    assert!(install.status.success(), "{}", stderr(&install));
    assert!(
        root.join("config")
            .join("tippletree")
            .join("plugins")
            .join("dotted")
            .join(".tipple-plugin.toml")
            .is_file(),
        "plugin was not installed from the dot-slash archive"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plugins_list_and_remove_report_a_corrupt_registry() {
    let root = temp_root("corrupt-registry");
    if !command_available(&root, &["plugins", "list"]) {
        eprintln!("skipping corrupt registry test: `tipple plugins list` is not available");
        return;
    }
    let config_dir = root.join("config").join("tippletree");
    let plugin_dir = config_dir.join("plugins").join("kit");
    fs::create_dir_all(&plugin_dir).unwrap();
    fs::write(config_dir.join("installed.json"), "{\"plugins\": {").unwrap();

    let listed = run_tipple(&root, &["plugins", "list"]);
    assert!(!listed.status.success(), "{}", stdout(&listed));
    let message = stderr(&listed);
    assert!(message.contains("cannot parse"), "{message}");

    let removed = run_tipple(&root, &["plugins", "remove", "kit"]);
    assert!(!removed.status.success(), "{}", stdout(&removed));
    let message = stderr(&removed);
    assert!(message.contains("cannot parse"), "{message}");
    assert!(
        plugin_dir.is_dir(),
        "plugin directory was removed despite the unreadable registry"
    );
    let _ = fs::remove_dir_all(&root);
}
