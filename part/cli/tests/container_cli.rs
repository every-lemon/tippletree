use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_root(label: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "tipple-container-cli-{label}-{}-{}",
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

fn write_script(root: &Path, name: &str, body: &str) {
    let path = root.join("bin").join(name);
    fs::write(&path, body).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn fake_docker(root: &Path) {
    write_script(
        root,
        "docker",
        "#!/bin/sh\nprintf 'docker %s\\n' \"$*\" >> \"$FAKE_CONTAINER_LOG\"\ncase \"$1\" in\n  info) exit 0;;\n  image) exit 1;;\n  build) echo built; exit 0;;\n  run) echo container-id; exit 0;;\n  exec) shift 7; echo \"fake-container-output: $*\"; exit 0;;\n  rm) exit 0;;\nesac\nexit 0\n",
    );
}

fn write_environment(work: &Path, text: &str) {
    fs::create_dir_all(work.join(".tippletree")).unwrap();
    fs::write(work.join(".tippletree").join("environment.toml"), text).unwrap();
}

fn run_tipple(root: &Path, args: &[&str], path_prefix: Option<&Path>) -> std::process::Output {
    let path = match path_prefix {
        Some(dir) => format!(
            "{}:{}",
            dir.display(),
            std::env::var("PATH").unwrap_or_default()
        ),
        None => format!(
            "{}:{}",
            root.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        ),
    };
    Command::new(env!("CARGO_BIN_EXE_tipple"))
        .args(args)
        .current_dir(root.join("work"))
        .env("HOME", root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("TIPPLETREE_KEYCHAIN", "off")
        .env("PATH", path)
        .env("FAKE_CONTAINER_LOG", root.join("container.log"))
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
    fs::read_to_string(root.join("container.log")).unwrap_or_default()
}

#[test]
fn container_status_and_run_use_repository_environment() {
    let root = temp_root("run");
    fake_docker(&root);
    let work = root.join("work");
    write_environment(
        &work,
        "image = \"alpine:3.20\"\nworkdir = \"/src\"\nnetwork = \"none\"\n\n[env]\nRUST_BACKTRACE = \"1\"\n",
    );

    let status = run_tipple(&root, &["container", "status"], None);
    assert!(status.status.success(), "{}", stderr(&status));
    let report = stdout(&status);
    assert!(report.contains("environment:"), "{report}");
    assert!(report.contains("kind: image"), "{report}");
    assert!(report.contains("image: alpine:3.20"), "{report}");
    assert!(report.contains("workdir: /src"), "{report}");
    assert!(report.contains("daemon: reachable"), "{report}");

    let status_json = run_tipple(&root, &["container", "status", "--json"], None);
    assert!(status_json.status.success(), "{}", stderr(&status_json));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&status_json)).unwrap();
    assert_eq!(parsed["kind"], "image");
    assert_eq!(parsed["image"], "alpine:3.20");
    assert_eq!(parsed["daemon"], true);

    let run = run_tipple(&root, &["container", "run", "echo", "hi"], None);
    assert!(run.status.success(), "{}", stderr(&run));
    assert!(
        stdout(&run).contains("fake-container-output: echo hi"),
        "{}",
        stdout(&run)
    );
    let recorded = log(&root);
    assert!(
        recorded.contains("run -d --rm --name tippletree-sandbox-"),
        "{recorded}"
    );
    assert!(recorded.contains(":/src -w /src"), "{recorded}");
    assert!(recorded.contains("-e RUST_BACKTRACE=1"), "{recorded}");
    assert!(
        recorded.contains("--network none alpine:3.20 sleep infinity"),
        "{recorded}"
    );
    assert!(recorded.contains("exec -i -w /src"), "{recorded}");
    assert!(recorded.contains("sh -lc echo hi"), "{recorded}");
    assert!(recorded.contains("rm -f tippletree-sandbox-"), "{recorded}");
}

#[test]
fn container_run_without_environment_errors_cleanly() {
    let root = temp_root("no-env");
    fake_docker(&root);
    let run = run_tipple(&root, &["container", "run", "echo", "hi"], None);
    assert!(!run.status.success());
    assert!(
        stderr(&run)
            .contains("no container environment found (create .tippletree/environment.toml)"),
        "{}",
        stderr(&run)
    );
    let status = run_tipple(&root, &["container", "status"], None);
    assert!(status.status.success(), "{}", stderr(&status));
    assert!(
        stdout(&status).contains("environment: none"),
        "{}",
        stdout(&status)
    );
}

#[test]
fn container_without_runtime_reports_clean_error() {
    let root = temp_root("no-runtime");
    let empty = root.join("empty-bin");
    fs::create_dir_all(&empty).unwrap();
    let work = root.join("work");
    write_environment(&work, "image = \"alpine:3.20\"\n");

    let status = run_tipple(&root, &["container", "status"], Some(&empty));
    assert!(status.status.success(), "{}", stderr(&status));
    let report = stdout(&status);
    assert!(report.contains("docker: not found"), "{report}");
    assert!(report.contains("daemon: unavailable"), "{report}");
    assert!(report.contains("docker was not found on PATH"), "{report}");

    let run = run_tipple(&root, &["container", "run", "echo", "hi"], Some(&empty));
    assert!(!run.status.success());
    let message = stderr(&run);
    assert!(
        message.contains("container sandbox: docker was not found on PATH"),
        "{message}"
    );
}

#[test]
fn container_invalid_environment_reports_file_and_issue() {
    let root = temp_root("invalid");
    fake_docker(&root);
    let work = root.join("work");
    write_environment(&work, "imagee = \"alpine:3.20\"\n");
    let status = run_tipple(&root, &["container", "status"], None);
    assert!(!status.status.success());
    let message = stderr(&status);
    assert!(message.contains("environment.toml"), "{message}");
    assert!(message.contains("unknown field"), "{message}");
}

#[test]
fn container_real_exec_when_docker_daemon_is_present() {
    let available = Command::new("docker")
        .arg("info")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if !available {
        eprintln!("skipping real container exec: docker daemon is not available");
        return;
    }
    let image = std::env::var("TIPPLETREE_DOCKER_TEST_IMAGE")
        .unwrap_or_else(|_| "busybox:1.36".to_string());
    let image_ok = Command::new("docker")
        .args(["image", "inspect", &image])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if !image_ok {
        eprintln!("skipping real container exec: local image {image} is not present");
        return;
    }
    let root = temp_root("real");
    let work = root.join("work");
    write_environment(&work, &format!("image = \"{image}\"\n"));
    let run = run_tipple(
        &root,
        &["container", "run", "--json", "echo", "hello-from-container"],
        None,
    );
    assert!(run.status.success(), "{}", stderr(&run));
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&run)).unwrap();
    assert_eq!(parsed["exit_code"], 0, "{parsed}");
    assert!(
        parsed["output"]
            .as_str()
            .unwrap_or_default()
            .contains("hello-from-container"),
        "{parsed}"
    );
    assert_eq!(parsed["timed_out"], false, "{parsed}");
}
