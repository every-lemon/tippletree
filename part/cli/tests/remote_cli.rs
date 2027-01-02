use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-remote-cli-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir_all(root.join("config")).unwrap();
    fs::create_dir_all(root.join("state")).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    fs::create_dir_all(root.join("bin")).unwrap();
    root
}

fn write_config(root: &Path, text: &str) {
    fs::create_dir_all(root.join("config").join("tippletree")).unwrap();
    fs::write(
        root.join("config").join("tippletree").join("config.toml"),
        text,
    )
    .unwrap();
}

fn write_script(root: &Path, name: &str, body: &str) {
    let path = root.join("bin").join(name);
    fs::write(&path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn fake_programs(root: &Path) {
    write_script(
        root,
        "docker",
        "#!/bin/sh\nprintf 'docker %s\\n' \"$*\" >> \"$FAKE_REMOTE_LOG\"\ncase \"$1\" in\n  image) exit 1;;\n  build) echo \"built devcontainer\"; exit 0;;\n  run|exec) echo \"fake-docker-output: $*\"; exit 0;;\nesac\nexit 0\n",
    );
    write_script(
        root,
        "ssh",
        "#!/bin/sh\nprintf 'ssh %s\\n' \"$*\" >> \"$FAKE_REMOTE_LOG\"\ncat >> \"$FAKE_REMOTE_LOG.stdin\"\necho \"fake-ssh-output: $*\"\nexit 0\n",
    );
    write_script(
        root,
        "rsync",
        "#!/bin/sh\nprintf 'rsync %s\\n' \"$*\" >> \"$FAKE_REMOTE_LOG\"\necho \"sent 1 file\"\nexit 0\n",
    );
    write_script(
        root,
        "scp",
        "#!/bin/sh\nprintf 'scp %s\\n' \"$*\" >> \"$FAKE_REMOTE_LOG\"\necho \"copied files\"\nexit 0\n",
    );
}

fn run_tipple(root: &Path, args: &[&str]) -> std::process::Output {
    let path = format!(
        "{}:{}",
        root.join("bin").display(),
        std::env::var("PATH").unwrap_or_default()
    );
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env("PATH", path)
        .env("FAKE_REMOTE_LOG", root.join("remote.log"))
        .env_remove("TIPPLETREE_PROFILE")
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .output()
        .unwrap()
}

fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn log(root: &Path) -> String {
    fs::read_to_string(root.join("remote.log")).unwrap_or_default()
}

#[test]
fn remote_status_and_docker_run_use_fake_docker() {
    let root = temp_root("docker");
    fake_programs(&root);
    write_config(
        &root,
        "[remote]\ntarget = \"docker\"\n\n[remote.docker]\nimage = \"ubuntu:24.04\"\nworkdir = \"/workspace\"\nnetwork = \"none\"\n",
    );
    let status = run_tipple(&root, &["remote", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let report = stdout(&status);
    assert!(report.contains("target: docker"), "{report}");
    assert!(report.contains("docker: available"), "{report}");
    assert!(report.contains("docker.image: ubuntu:24.04"), "{report}");

    let run = run_tipple(&root, &["remote", "run", "echo", "hi"]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(
        stdout(&run).contains("fake-docker-output"),
        "{}",
        stdout(&run)
    );
    let recorded = log(&root);
    assert!(recorded.contains("run --rm -i -v"), "{recorded}");
    assert!(recorded.contains(":/workspace -w /workspace"), "{recorded}");
    assert!(
        recorded.contains("--network none ubuntu:24.04 bash -lc echo hi"),
        "{recorded}"
    );

    let local = run_tipple(
        &root,
        &["remote", "run", "--target", "local", "echo", "local-ok"],
    );
    assert!(local.status.success(), "{}", stderr(&local));
    assert!(stdout(&local).contains("local-ok"), "{}", stdout(&local));
}

#[test]
fn remote_devcontainer_builds_image_and_honours_workspace_folder() {
    let root = temp_root("devcontainer");
    fake_programs(&root);
    let work = root.join("work");
    fs::create_dir_all(work.join(".devcontainer")).unwrap();
    fs::write(
        work.join(".devcontainer").join("devcontainer.json"),
        "{\n  // local build\n  \"build\": {\"dockerfile\": \"Dockerfile\", \"context\": \"..\"},\n  \"workspaceFolder\": \"/src\",\n  \"remoteEnv\": {\"RUST_LOG\": \"info\"},\n}\n",
    )
    .unwrap();
    fs::write(work.join("Dockerfile"), "FROM scratch\n").unwrap();
    write_config(&root, "[remote]\ntarget = \"devcontainer\"\n");

    let status = run_tipple(&root, &["remote", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    assert!(
        stdout(&status).contains("devcontainer:"),
        "{}",
        stdout(&status)
    );

    let run = run_tipple(&root, &["remote", "run", "cargo", "test"]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(
        stdout(&run).contains("fake-docker-output"),
        "{}",
        stdout(&run)
    );
    let recorded = log(&root);
    assert!(
        recorded.contains("image inspect tippletree-devcontainer-"),
        "{recorded}"
    );
    assert!(
        recorded.contains("build -t tippletree-devcontainer-"),
        "{recorded}"
    );
    assert!(recorded.contains("-w /src"), "{recorded}");
    assert!(recorded.contains("-e RUST_LOG=info"), "{recorded}");
}

#[test]
fn remote_ssh_run_sends_command_on_stdin_and_sync_uses_rsync() {
    let root = temp_root("ssh");
    fake_programs(&root);
    write_config(
        &root,
        "[remote]\ntarget = \"ssh\"\n\n[remote.ssh]\nhost = \"dev.example\"\nuser = \"ci\"\nport = 2222\nidentity = \"/tmp/key\"\nremote_root = \"/srv/app\"\n",
    );
    let run = run_tipple(&root, &["remote", "run", "ls", "-la"]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(stdout(&run).contains("fake-ssh-output"), "{}", stdout(&run));
    let recorded = log(&root);
    assert!(
        recorded.contains(
            "ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new -p 2222 -i /tmp/key ci@dev.example cd '/srv/app' && bash -s"
        ),
        "{recorded}"
    );
    let stdin_log = fs::read_to_string(root.join("remote.log.stdin")).unwrap_or_default();
    assert!(stdin_log.contains("ls -la"), "{stdin_log}");

    let sync = run_tipple(&root, &["remote", "sync"]);
    assert!(sync.status.success(), "{}", stderr(&sync));
    assert!(stdout(&sync).contains("synced"), "{}", stdout(&sync));
    let recorded = log(&root);
    assert!(
        recorded.contains(
            "rsync -az --delete -e ssh -o BatchMode=yes -o StrictHostKeyChecking=accept-new -p 2222 -i /tmp/key"
        ),
        "{recorded}"
    );
    assert!(recorded.contains("ci@dev.example:/srv/app/"), "{recorded}");
}

#[test]
fn remote_config_errors_and_validation_are_clear() {
    let root = temp_root("errors");
    fake_programs(&root);
    write_config(&root, "[remote]\ntarget = \"docker\"\n");
    let run = run_tipple(&root, &["remote", "run", "echo", "hi"]);
    assert!(!run.status.success());
    assert!(
        stderr(&run).contains("remote.docker.image"),
        "{}",
        stderr(&run)
    );

    write_config(&root, "[remote]\ntarget = \"ssh\"\n");
    let validate = run_tipple(&root, &["config", "validate"]);
    assert!(!validate.status.success());
    assert!(
        stdout(&validate).contains("remote.ssh.host"),
        "{}",
        stdout(&validate)
    );

    write_config(&root, "[remote]\ntarget = \"mystery\"\n");
    let run = run_tipple(&root, &["remote", "run", "echo", "hi"]);
    assert!(!run.status.success());
    assert!(stderr(&run).contains("unknown target"), "{}", stderr(&run));

    let empty = run_tipple(&root, &["remote", "run"]);
    assert!(!empty.status.success());
    assert!(
        stderr(&empty).contains("must not be empty"),
        "{}",
        stderr(&empty)
    );
}

#[test]
fn remote_cli_json_outputs_and_failure_paths() {
    let root = temp_root("json");
    fake_programs(&root);
    write_config(
        &root,
        "[remote]\ntarget = \"docker\"\n\n[remote.docker]\nimage = \"ubuntu:24.04\"\n",
    );
    let status = run_tipple(&root, &["remote", "status", "--json"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&status)).unwrap();
    assert_eq!(parsed["target"], "docker");
    assert_eq!(parsed["docker_image"], "ubuntu:24.04");
    assert!(parsed["docker"].as_str().is_some(), "{parsed}");
    assert!(parsed["workspace"].as_str().is_some(), "{parsed}");

    let run = run_tipple(&root, &["remote", "run", "--json", "echo", "hi"]);
    assert!(run.status.success(), "{}", stderr(&run));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&run)).unwrap();
    assert_eq!(parsed["target"], "docker");
    assert_eq!(parsed["exit_code"], 0);
    assert_eq!(parsed["timed_out"], false);
    assert!(
        parsed["output"]
            .as_str()
            .unwrap_or_default()
            .contains("fake-docker-output"),
        "{parsed}"
    );

    let bad_target = run_tipple(
        &root,
        &["remote", "run", "--json", "--target", "bogus", "echo", "hi"],
    );
    assert!(!bad_target.status.success());
    assert!(
        stderr(&bad_target).contains("unknown target"),
        "{}",
        stderr(&bad_target)
    );
    assert!(stdout(&bad_target).is_empty());

    let empty = run_tipple(&root, &["remote", "run", "--json"]);
    assert!(!empty.status.success());
    assert!(
        stderr(&empty).contains("must not be empty"),
        "{}",
        stderr(&empty)
    );
}

#[test]
fn remote_json_errors_emit_a_json_error_object() {
    let root = temp_root("json-error");
    write_config(&root, "[remote]\ntarget = \"ssh\"\n");
    let output = run_tipple(&root, &["remote", "run", "--json", "echo", "hi"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).is_empty(), "stderr: {}", stderr(&output));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert!(
        parsed["error"]
            .as_str()
            .unwrap_or_default()
            .contains("remote.ssh.host"),
        "{parsed}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remote_ssh_profile_drives_run_copy_and_reports_missing_profiles() {
    let root = temp_root("ssh-profile");
    fake_programs(&root);
    write_config(
        &root,
        "[remote]\ntarget = \"ssh\"\nssh_profile = \"proxmox\"\n\n[remote.ssh_profiles.proxmox]\nhost = \"ct.example\"\nuser = \"root\"\nport = 2200\nremote_root = \"/opt/app\"\n\n[remote.ssh_profiles.laptop]\nhost = \"laptop.local\"\n",
    );
    let status = run_tipple(&root, &["remote", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    let report = stdout(&status);
    assert!(report.contains("ssh.profile: proxmox"), "{report}");
    assert!(
        report.contains("ssh.destination: root@ct.example"),
        "{report}"
    );

    let run = run_tipple(&root, &["remote", "run", "echo", "hello"]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(stdout(&run).contains("fake-ssh-output"), "{}", stdout(&run));
    let recorded = log(&root);
    assert!(
        recorded.contains("-p 2200 root@ct.example cd '/opt/app' && bash -s"),
        "{recorded}"
    );

    fs::write(root.join("work").join("local.txt"), "hello\n").unwrap();
    let upload = run_tipple(&root, &["remote", "copy", "local.txt", "nested/file.txt"]);
    assert!(upload.status.success(), "{}", stderr(&upload));
    let recorded = log(&root);
    assert!(
        recorded.contains("scp -o BatchMode=yes -o StrictHostKeyChecking=accept-new -P 2200 -r"),
        "{recorded}"
    );
    assert!(
        recorded.contains("local.txt root@ct.example:/opt/app/nested/file.txt"),
        "{recorded}"
    );

    let download = run_tipple(
        &root,
        &[
            "remote",
            "copy",
            "--from",
            "nested/file.txt",
            "out/downloaded.txt",
        ],
    );
    assert!(download.status.success(), "{}", stderr(&download));
    let recorded = log(&root);
    assert!(
        recorded.contains("root@ct.example:/opt/app/nested/file.txt"),
        "{recorded}"
    );
    assert!(recorded.contains("out/downloaded.txt"), "{recorded}");

    let json = run_tipple(&root, &["remote", "status", "--json"]);
    assert!(json.status.success(), "{}", stderr(&json));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(parsed["ssh_profile"], "proxmox");
    assert_eq!(parsed["ssh_destination"], "root@ct.example");

    write_config(
        &root,
        "[remote]\ntarget = \"ssh\"\nssh_profile = \"missing\"\n\n[remote.ssh_profiles.proxmox]\nhost = \"ct.example\"\n",
    );
    let validate = run_tipple(&root, &["config", "validate"]);
    assert!(!validate.status.success());
    assert!(
        stdout(&validate).contains("remote.ssh_profile"),
        "{}",
        stdout(&validate)
    );
    assert!(
        stdout(&validate).contains("available: proxmox"),
        "{}",
        stdout(&validate)
    );
    let run = run_tipple(&root, &["remote", "run", "echo", "hi"]);
    assert!(!run.status.success());
    assert!(
        stderr(&run).contains("remote.ssh_profile `missing` is not defined"),
        "{}",
        stderr(&run)
    );
    let status = run_tipple(&root, &["remote", "status"]);
    assert!(status.status.success(), "{}", stderr(&status));
    assert!(
        stdout(&status).contains("ssh.error: remote.ssh_profile `missing` is not defined"),
        "{}",
        stdout(&status)
    );
}

#[test]
fn remote_ssh_user_supplied_host_key_options_win() {
    let root = temp_root("ssh-options");
    fake_programs(&root);
    write_config(
        &root,
        "[remote]\ntarget = \"ssh\"\n\n[remote.ssh]\nhost = \"dev.example\"\noptions = [\"-o\", \"StrictHostKeyChecking=no\", \"-o\", \"BatchMode=no\"]\n",
    );
    let run = run_tipple(&root, &["remote", "run", "echo", "hi"]);
    assert!(run.status.success(), "{}", stderr(&run));
    let recorded = log(&root);
    assert!(
        recorded.contains("-o StrictHostKeyChecking=no"),
        "{recorded}"
    );
    assert!(
        !recorded.contains("StrictHostKeyChecking=accept-new"),
        "{recorded}"
    );
    assert!(!recorded.contains("BatchMode=yes"), "{recorded}");
}

#[test]
fn remote_copy_missing_local_path_fails_cleanly() {
    let root = temp_root("copy-missing");
    fake_programs(&root);
    write_config(
        &root,
        "[remote]\ntarget = \"ssh\"\n\n[remote.ssh]\nhost = \"dev.example\"\n",
    );
    let copy = run_tipple(
        &root,
        &["remote", "copy", "does-not-exist.txt", "remote.txt"],
    );
    assert!(!copy.status.success());
    assert!(
        stderr(&copy).contains("does-not-exist.txt` does not exist"),
        "{}",
        stderr(&copy)
    );
}

#[test]
fn remote_ssh_local_sshd_roundtrip_when_available() {
    let reachable = Command::new("ssh")
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "StrictHostKeyChecking=accept-new",
            "-o",
            "ConnectTimeout=1",
            "127.0.0.1",
            "true",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if !reachable {
        eprintln!("skipping local sshd roundtrip: no passwordless sshd on 127.0.0.1");
        return;
    }
    let root = temp_root("ssh-sshd");
    write_config(
        &root,
        "[remote]\ntarget = \"ssh\"\n\n[remote.ssh]\nhost = \"127.0.0.1\"\nuser = \"root\"\n",
    );
    let run = run_tipple(&root, &["remote", "run", "echo", "local-sshd-ok"]);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(stdout(&run).contains("local-sshd-ok"), "{}", stdout(&run));
}
