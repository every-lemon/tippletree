use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use regex::Regex;
use serde_json::Value;
use tipple_config::{RemoteConfig, SshRemoteConfig};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub const TARGETS: &[&str] = &["local", "docker", "devcontainer", "ssh"];

#[derive(Debug)]
pub enum RemoteError {
    Invalid(String),
    MissingProgram(String),
    Spawn { program: String, message: String },
    Io(String),
    CommandFailed { program: String, message: String },
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => write!(f, "remote execution: {message}"),
            Self::MissingProgram(message) => write!(f, "remote execution: {message}"),
            Self::Spawn { program, message } => {
                write!(
                    f,
                    "remote execution: failed to start `{program}`: {message}"
                )
            }
            Self::Io(message) => write!(f, "remote execution io error: {message}"),
            Self::CommandFailed { program, message } => {
                write!(f, "`{program}` failed: {message}")
            }
        }
    }
}

impl std::error::Error for RemoteError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteRun {
    pub target: String,
    pub output: String,
    pub exit_code: i32,
    pub timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteStatus {
    pub target: String,
    pub docker_program: Option<String>,
    pub ssh_program: Option<String>,
    pub rsync_program: Option<String>,
    pub devcontainer_config: Option<PathBuf>,
    pub devcontainer_image: Option<String>,
    pub docker_image: Option<String>,
    pub docker_container: Option<String>,
    pub ssh_profile: Option<String>,
    pub ssh_destination: Option<String>,
    pub ssh_error: Option<String>,
    pub workspace: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevcontainerSpec {
    pub config_path: PathBuf,
    pub image: Option<String>,
    pub dockerfile: Option<PathBuf>,
    pub build_context: PathBuf,
    pub workspace_folder: String,
    pub env: BTreeMap<String, String>,
    pub mounts: Vec<String>,
}

pub(crate) fn find_in_path(program: &str) -> Option<PathBuf> {
    if program.contains('/') {
        let path = PathBuf::from(program);
        return path.is_file().then_some(path);
    }
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(program))
        .find(|candidate| candidate.is_file())
}

fn program_label(program: &str) -> Option<String> {
    find_in_path(program).map(|path| path.display().to_string())
}

pub fn normalize_target(target: &str) -> String {
    target.trim().to_ascii_lowercase()
}

fn validate_target(target: &str) -> Result<String, RemoteError> {
    let normalized = normalize_target(target);
    if normalized.is_empty() {
        return Ok("local".to_string());
    }
    if !TARGETS.contains(&normalized.as_str()) {
        return Err(RemoteError::Invalid(format!(
            "unknown target `{target}` (expected local, docker, devcontainer, or ssh)"
        )));
    }
    Ok(normalized)
}

pub fn find_devcontainer_config(workspace: &Path) -> Option<PathBuf> {
    let nested = workspace.join(".devcontainer").join("devcontainer.json");
    if nested.is_file() {
        return Some(nested);
    }
    let root = workspace.join(".devcontainer.json");
    if root.is_file() {
        return Some(root);
    }
    None
}

fn strip_jsonc(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    let mut line_comment = false;
    let mut block_comment = false;
    while let Some(ch) = chars.next() {
        if line_comment {
            if ch == '\n' {
                line_comment = false;
                out.push('\n');
            }
            continue;
        }
        if block_comment {
            if ch == '*' && chars.peek() == Some(&'/') {
                chars.next();
                block_comment = false;
            }
            continue;
        }
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'/') {
            chars.next();
            line_comment = true;
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            block_comment = true;
            continue;
        }
        out.push(ch);
    }
    match Regex::new(r",(\s*[}\]])") {
        Ok(pattern) => pattern.replace_all(&out, "$1").into_owned(),
        Err(_) => out,
    }
}

fn env_map(value: Option<&Value>) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(object) = value.and_then(Value::as_object) else {
        return map;
    };
    for (key, item) in object {
        if let Some(text) = item.as_str() {
            map.insert(key.clone(), text.to_string());
        }
    }
    map
}

pub fn parse_devcontainer(
    workspace: &Path,
    config_path: &Path,
) -> Result<DevcontainerSpec, RemoteError> {
    let raw = fs::read_to_string(config_path).map_err(|err| {
        RemoteError::Invalid(format!("cannot read {}: {err}", config_path.display()))
    })?;
    let cleaned = strip_jsonc(&raw);
    let value: Value = serde_json::from_str(&cleaned).map_err(|err| {
        RemoteError::Invalid(format!("cannot parse {}: {err}", config_path.display()))
    })?;
    let base_dir = config_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| workspace.to_path_buf());
    let image = value
        .get("image")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|image| !image.is_empty())
        .map(str::to_string);
    let mut dockerfile = None;
    let mut build_context = base_dir.clone();
    if let Some(build) = value.get("build") {
        let dockerfile_text = if let Some(build_obj) = build.as_object() {
            build_obj
                .get("dockerfile")
                .and_then(Value::as_str)
                .unwrap_or("Dockerfile")
                .to_string()
        } else if build.is_string() {
            "Dockerfile".to_string()
        } else {
            return Err(RemoteError::Invalid(
                "devcontainer build must be an object with dockerfile or a context path"
                    .to_string(),
            ));
        };
        if let Some(build_obj) = build.as_object() {
            if let Some(context) = build_obj.get("context").and_then(Value::as_str) {
                let context_path = PathBuf::from(context);
                let resolved = if context_path.is_absolute() {
                    context_path
                } else {
                    base_dir.join(context_path)
                };
                build_context = fs::canonicalize(&resolved).unwrap_or(resolved);
            }
        } else if let Some(context) = build.as_str() {
            let context_path = PathBuf::from(context);
            let resolved = if context_path.is_absolute() {
                context_path
            } else {
                base_dir.join(context_path)
            };
            build_context = fs::canonicalize(&resolved).unwrap_or(resolved);
        }
        let dockerfile_path = PathBuf::from(dockerfile_text);
        let resolved = if dockerfile_path.is_absolute() {
            dockerfile_path
        } else {
            build_context.join(dockerfile_path)
        };
        dockerfile = Some(fs::canonicalize(&resolved).unwrap_or(resolved));
    }
    if image.is_none() && dockerfile.is_none() {
        return Err(RemoteError::Invalid(format!(
            "{} has neither an image nor a build.dockerfile",
            config_path.display()
        )));
    }
    if let Some(path) = &dockerfile {
        if !path.is_file() {
            return Err(RemoteError::Invalid(format!(
                "devcontainer Dockerfile not found at {}",
                path.display()
            )));
        }
    }
    let workspace_folder = value
        .get("workspaceFolder")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
        .unwrap_or("/workspace")
        .to_string();
    let mut env = env_map(value.get("containerEnv"));
    env.extend(env_map(value.get("remoteEnv")));
    let mounts: Vec<String> = value
        .get("mounts")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(DevcontainerSpec {
        config_path: config_path.to_path_buf(),
        image,
        dockerfile,
        build_context,
        workspace_folder,
        env,
        mounts,
    })
}

pub fn status(config: &RemoteConfig, workspace: &Path) -> RemoteStatus {
    let target = normalize_target(&config.target);
    let devcontainer_config = find_devcontainer_config(workspace);
    let devcontainer_image = devcontainer_config
        .as_deref()
        .and_then(|path| parse_devcontainer(workspace, path).ok())
        .and_then(|spec| spec.image);
    let (ssh_destination, ssh_error) = match config.active_ssh() {
        Ok(ssh) => (destination_for(&ssh).ok(), None),
        Err(message) => (None, Some(message)),
    };
    RemoteStatus {
        target,
        docker_program: program_label("docker"),
        ssh_program: program_label("ssh"),
        rsync_program: program_label("rsync"),
        devcontainer_config,
        devcontainer_image,
        docker_image: config.docker.image.clone(),
        docker_container: config.docker.container.clone(),
        ssh_profile: config
            .ssh_profile
            .as_deref()
            .map(str::trim)
            .filter(|profile| !profile.is_empty())
            .map(str::to_string),
        ssh_destination,
        ssh_error,
        workspace: workspace.to_path_buf(),
    }
}

pub fn format_status(status: &RemoteStatus) -> String {
    let availability = |program: &Option<String>, name: &str| match program {
        Some(path) => format!("available ({path})"),
        None => format!("unavailable ({name} not found on PATH)"),
    };
    let mut out = String::new();
    out.push_str(&format!("target: {}\n", status.target));
    out.push_str(&format!("workspace: {}\n", status.workspace.display()));
    out.push_str(&format!(
        "docker: {}\n",
        availability(&status.docker_program, "docker")
    ));
    out.push_str(&format!(
        "docker.image: {}\n",
        status.docker_image.as_deref().unwrap_or("(unset)")
    ));
    out.push_str(&format!(
        "docker.container: {}\n",
        status.docker_container.as_deref().unwrap_or("(unset)")
    ));
    out.push_str(&format!(
        "ssh: {}\n",
        availability(&status.ssh_program, "ssh")
    ));
    if let Some(profile) = &status.ssh_profile {
        out.push_str(&format!("ssh.profile: {profile}\n"));
    }
    if let Some(error) = &status.ssh_error {
        out.push_str(&format!("ssh.error: {error}\n"));
    }
    out.push_str(&format!(
        "ssh.destination: {}\n",
        status.ssh_destination.as_deref().unwrap_or("(unset)")
    ));
    out.push_str(&format!(
        "rsync: {}\n",
        availability(&status.rsync_program, "rsync")
    ));
    match &status.devcontainer_config {
        Some(path) => out.push_str(&format!(
            "devcontainer: {} (image: {})\n",
            path.display(),
            status
                .devcontainer_image
                .as_deref()
                .unwrap_or("(built from Dockerfile)")
        )),
        None => out.push_str("devcontainer: not found\n"),
    }
    out
}

fn is_safe_transport_arg(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(ch, '/' | '-' | '_' | '.' | ':' | '=' | ',' | '@')
        })
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(crate) fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub(crate) fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

pub(crate) fn relative_cwd(workspace: &Path, cwd: &Path) -> String {
    let workspace_canonical = canonical(workspace);
    let cwd_canonical = canonical(cwd);
    match cwd_canonical.strip_prefix(&workspace_canonical) {
        Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
        Err(_) => String::new(),
    }
}

fn join_posix(root: &str, relative: &str) -> String {
    let root = root.trim();
    let base = if root.is_empty() {
        "."
    } else {
        root.trim_end_matches('/')
    };
    if relative.is_empty() {
        base.to_string()
    } else if base == "." {
        relative.to_string()
    } else {
        format!("{base}/{relative}")
    }
}

pub(crate) fn join_posix_absolute(root: &str, relative: &str) -> String {
    let base = root.trim();
    let base = if base.is_empty() {
        "/workspace"
    } else {
        base.trim_end_matches('/')
    };
    if relative.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{relative}")
    }
}

pub(crate) fn combined_output(stdout: &[u8], stderr: &[u8]) -> String {
    let mut output = String::from_utf8_lossy(stdout).into_owned();
    let errors = String::from_utf8_lossy(stderr);
    if !errors.trim().is_empty() {
        if !output.is_empty() && !output.ends_with('\n') {
            output.push('\n');
        }
        output.push_str(&errors);
    }
    output
}

async fn finish_child(
    mut child: tokio::process::Child,
    target: &str,
    timeout_ms: u64,
    stdin_data: Option<&str>,
) -> Result<RemoteRun, RemoteError> {
    if let Some(data) = stdin_data {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(data.as_bytes()).await;
            drop(stdin);
        }
    }
    let pid = child.id();
    match tokio::time::timeout(
        Duration::from_millis(timeout_ms.max(100)),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(output)) => Ok(RemoteRun {
            target: target.to_string(),
            output: combined_output(&output.stdout, &output.stderr),
            exit_code: output.status.code().unwrap_or(1),
            timed_out: false,
        }),
        Ok(Err(err)) => Err(RemoteError::Io(err.to_string())),
        Err(_) => {
            if let Some(pid) = pid {
                tipple_sandbox::kill_process_group(pid);
            }
            Ok(RemoteRun {
                target: target.to_string(),
                output: format!("command timed out after {timeout_ms} ms on {target}"),
                exit_code: 124,
                timed_out: true,
            })
        }
    }
}

fn spawn_error(program: &str, err: std::io::Error) -> RemoteError {
    if err.kind() == std::io::ErrorKind::NotFound {
        RemoteError::MissingProgram(format!("`{program}` was not found on PATH"))
    } else {
        RemoteError::Spawn {
            program: program.to_string(),
            message: err.to_string(),
        }
    }
}

trait ProcessGroupExt {
    fn set_process_group(&mut self) -> &mut Self;
}

impl ProcessGroupExt for Command {
    fn set_process_group(&mut self) -> &mut Self {
        tipple_sandbox::isolate_process_group(self);
        self
    }
}

fn scrub_env(process: &mut Command) {
    process.env_clear();
    for (key, value) in std::env::vars() {
        if tipple_sandbox::Sandbox::env_allowed(&key) {
            process.env(key, value);
        }
    }
}

async fn run_local(cwd: &Path, command: &str, timeout_ms: u64) -> Result<RemoteRun, RemoteError> {
    let mut process = Command::new("bash");
    scrub_env(&mut process);
    process
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .set_process_group();
    let child = process.spawn().map_err(|err| spawn_error("bash", err))?;
    finish_child(child, "local", timeout_ms, None).await
}

async fn build_devcontainer_image(
    program: &str,
    workspace: &Path,
    spec: &DevcontainerSpec,
    timeout_ms: u64,
) -> Result<String, RemoteError> {
    let dockerfile = match &spec.dockerfile {
        Some(path) => path.clone(),
        None => {
            return Err(RemoteError::Invalid(
                "devcontainer has no Dockerfile to build".to_string(),
            ));
        }
    };
    let contents = fs::read(&dockerfile).unwrap_or_default();
    let mut seed = dockerfile.to_string_lossy().as_bytes().to_vec();
    seed.extend_from_slice(&contents);
    seed.extend_from_slice(spec.build_context.to_string_lossy().as_bytes());
    let tag = format!("tippletree-devcontainer-{:08x}", fnv1a(&seed) as u32);
    let mut inspect = Command::new(program);
    scrub_env(&mut inspect);
    inspect
        .args(["image", "inspect", &tag])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .set_process_group();
    if let Ok(status) = inspect.status().await {
        if status.success() {
            return Ok(tag);
        }
    }
    let mut build = Command::new(program);
    scrub_env(&mut build);
    build
        .arg("build")
        .arg("-t")
        .arg(&tag)
        .arg("-f")
        .arg(&dockerfile)
        .arg(&spec.build_context)
        .current_dir(workspace)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .set_process_group();
    let child = build.spawn().map_err(|err| spawn_error(program, err))?;
    let run = finish_child(child, "docker", timeout_ms, None).await?;
    if run.timed_out || run.exit_code != 0 {
        return Err(RemoteError::CommandFailed {
            program: program.to_string(),
            message: format!("devcontainer build failed: {}", run.output.trim()),
        });
    }
    Ok(tag)
}

async fn run_docker(
    config: &RemoteConfig,
    devcontainer: bool,
    workspace: &Path,
    cwd: &Path,
    command: &str,
    timeout_ms: Option<u64>,
) -> Result<RemoteRun, RemoteError> {
    let program = "docker";
    let workspace = canonical(workspace);
    let relative = relative_cwd(&workspace, cwd);
    let timeout = timeout_ms.unwrap_or(config.docker.timeout_ms);
    let container = config
        .docker
        .container
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty());
    if let Some(container) = container {
        let workdir = join_posix_absolute(&config.docker.workdir, &relative);
        let mut process = Command::new(program);
        scrub_env(&mut process);
        process
            .args([
                "exec", "-i", "-w", &workdir, container, "bash", "-lc", command,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .set_process_group();
        let child = process.spawn().map_err(|err| spawn_error(program, err))?;
        return finish_child(child, "docker", timeout, None).await;
    }
    let mut env: BTreeMap<String, String> = config.docker.env.clone();
    let mut mounts: Vec<String> = Vec::new();
    let (image, workspace_folder) = if devcontainer {
        let spec_path = find_devcontainer_config(&workspace).ok_or_else(|| {
            RemoteError::Invalid(format!(
                "no devcontainer config found under {} (.devcontainer/devcontainer.json or .devcontainer.json)",
                workspace.display()
            ))
        })?;
        let spec = parse_devcontainer(&workspace, &spec_path)?;
        for (key, value) in &spec.env {
            env.entry(key.clone()).or_insert_with(|| value.clone());
        }
        mounts.extend(spec.mounts.clone());
        let image = match &spec.image {
            Some(image) => image.clone(),
            None => build_devcontainer_image(program, &workspace, &spec, timeout).await?,
        };
        (image, spec.workspace_folder)
    } else {
        let image = config
            .docker
            .image
            .as_deref()
            .map(str::trim)
            .filter(|image| !image.is_empty())
            .ok_or_else(|| {
                RemoteError::Invalid(
                    "remote.docker.image is not set (set an image or remote.docker.container)"
                        .to_string(),
                )
            })?;
        (image.to_string(), config.docker.workdir.clone())
    };
    let workdir = join_posix_absolute(&workspace_folder, &relative);
    let mount_spec = format!("{}:{}", workspace.display(), workspace_folder);
    let mut args: Vec<String> = vec!["run".to_string(), "--rm".to_string(), "-i".to_string()];
    args.push("-v".to_string());
    args.push(mount_spec);
    args.push("-w".to_string());
    args.push(workdir);
    for (key, value) in &env {
        args.push("-e".to_string());
        args.push(format!("{key}={value}"));
    }
    for mount in &mounts {
        args.push("-v".to_string());
        args.push(mount.clone());
    }
    if let Some(network) = config
        .docker
        .network
        .as_deref()
        .map(str::trim)
        .filter(|network| !network.is_empty())
    {
        args.push("--network".to_string());
        args.push(network.to_string());
    }
    for extra in &config.docker.extra_args {
        args.push(extra.clone());
    }
    args.push(image);
    args.push("bash".to_string());
    args.push("-lc".to_string());
    args.push(command.to_string());
    let mut process = Command::new(program);
    scrub_env(&mut process);
    process
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .set_process_group();
    let child = process.spawn().map_err(|err| spawn_error(program, err))?;
    let target = if devcontainer {
        "devcontainer"
    } else {
        "docker"
    };
    finish_child(child, target, timeout, None).await
}

fn destination_for(ssh: &SshRemoteConfig) -> Result<String, RemoteError> {
    let host = ssh
        .host
        .as_deref()
        .map(str::trim)
        .filter(|host| !host.is_empty())
        .ok_or_else(|| RemoteError::Invalid("remote.ssh.host is not configured".to_string()))?;
    let user = ssh
        .user
        .as_deref()
        .map(str::trim)
        .filter(|user| !user.is_empty());
    Ok(match user {
        Some(user) => format!("{user}@{host}"),
        None => host.to_string(),
    })
}

fn ssh_base_args(ssh: &SshRemoteConfig, port_flag: &str) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    for option in &ssh.options {
        args.push(option.clone());
    }
    let supplied = ssh.options.join(" ");
    if !supplied.contains("BatchMode") {
        args.push("-o".to_string());
        args.push("BatchMode=yes".to_string());
    }
    if !supplied.contains("StrictHostKeyChecking") {
        args.push("-o".to_string());
        args.push("StrictHostKeyChecking=accept-new".to_string());
    }
    if let Some(port) = ssh.port {
        args.push(port_flag.to_string());
        args.push(port.to_string());
    }
    if let Some(identity) = ssh
        .identity
        .as_deref()
        .map(str::trim)
        .filter(|identity| !identity.is_empty())
    {
        args.push("-i".to_string());
        args.push(identity.to_string());
    }
    args
}

fn resolve_remote_path(ssh: &SshRemoteConfig, path: &str) -> String {
    let path = path.trim();
    if path.starts_with('/') {
        return path.to_string();
    }
    let root = ssh.remote_root.trim();
    let root = if root.is_empty() || root == "." {
        return path.to_string();
    } else {
        root.trim_end_matches('/')
    };
    format!("{root}/{path}")
}

fn remote_spec(destination: &str, path: &str) -> String {
    let needs_quote = path
        .chars()
        .any(|ch| ch.is_whitespace() || matches!(ch, '\'' | '"' | '$' | '`' | '\\'));
    if needs_quote {
        format!("{destination}:{}", shell_quote(path))
    } else {
        format!("{destination}:{path}")
    }
}

fn scp_base_args(ssh: &SshRemoteConfig) -> Vec<String> {
    ssh_base_args(ssh, "-P")
}

async fn run_scp(
    ssh: &SshRemoteConfig,
    source: &str,
    target: &str,
    timeout_ms: Option<u64>,
) -> Result<RemoteRun, RemoteError> {
    let timeout = timeout_ms.unwrap_or(ssh.timeout_ms);
    let mut process = Command::new("scp");
    process
        .args(scp_base_args(ssh))
        .arg("-r")
        .arg(source)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = process.spawn().map_err(|err| spawn_error("scp", err))?;
    finish_child(child, "ssh", timeout, None).await
}

pub async fn copy_to_remote(
    config: &RemoteConfig,
    local: &Path,
    remote: &str,
    timeout_ms: Option<u64>,
) -> Result<RemoteRun, RemoteError> {
    let ssh = config.active_ssh().map_err(RemoteError::Invalid)?;
    let destination = destination_for(&ssh)?;
    if !local.exists() {
        return Err(RemoteError::Invalid(format!(
            "local path `{}` does not exist",
            local.display()
        )));
    }
    let remote_path = resolve_remote_path(&ssh, remote);
    let target = remote_spec(&destination, &remote_path);
    run_scp(&ssh, &local.display().to_string(), &target, timeout_ms).await
}

pub async fn copy_from_remote(
    config: &RemoteConfig,
    remote: &str,
    local: &Path,
    timeout_ms: Option<u64>,
) -> Result<RemoteRun, RemoteError> {
    let ssh = config.active_ssh().map_err(RemoteError::Invalid)?;
    let destination = destination_for(&ssh)?;
    if let Some(parent) = local.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|err| RemoteError::Io(err.to_string()))?;
        }
    }
    let remote_path = resolve_remote_path(&ssh, remote);
    let source = remote_spec(&destination, &remote_path);
    run_scp(&ssh, &source, &local.display().to_string(), timeout_ms).await
}

pub async fn sync_workspace(
    config: &RemoteConfig,
    workspace: &Path,
    timeout_ms: Option<u64>,
) -> Result<String, RemoteError> {
    let ssh = config.active_ssh().map_err(RemoteError::Invalid)?;
    let destination = destination_for(&ssh)?;
    let remote_root = {
        let root = ssh.remote_root.trim();
        if root.is_empty() {
            "."
        } else {
            root
        }
    };
    let workspace = canonical(workspace);
    let source = format!("{}/", workspace.display());
    let remote_path = format!(
        "{}:{}/",
        destination,
        if remote_root == "." {
            ".".to_string()
        } else {
            remote_root.trim_end_matches('/').to_string()
        }
    );
    let transport = {
        let mut command = String::from("ssh");
        for arg in ssh_base_args(&ssh, "-p") {
            command.push(' ');
            if is_safe_transport_arg(&arg) {
                command.push_str(&arg);
            } else {
                command.push_str(&shell_quote(&arg));
            }
        }
        command
    };
    let timeout = timeout_ms.unwrap_or(ssh.timeout_ms);
    let mut process = Command::new("rsync");
    scrub_env(&mut process);
    process
        .args(["-az", "--delete", "-e", &transport, &source, &remote_path])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .set_process_group();
    let child = process.spawn().map_err(|err| spawn_error("rsync", err))?;
    let run = finish_child(child, "ssh", timeout, None).await?;
    if run.timed_out || run.exit_code != 0 {
        return Err(RemoteError::CommandFailed {
            program: "rsync".to_string(),
            message: run.output.trim().to_string(),
        });
    }
    Ok(format!(
        "synced {} to {remote_path}\n{}",
        workspace.display(),
        run.output.trim()
    ))
}

async fn run_ssh(
    config: &RemoteConfig,
    workspace: &Path,
    cwd: &Path,
    command: &str,
    timeout_ms: Option<u64>,
) -> Result<RemoteRun, RemoteError> {
    let ssh = config.active_ssh().map_err(RemoteError::Invalid)?;
    let destination = destination_for(&ssh)?;
    let timeout = timeout_ms.unwrap_or(ssh.timeout_ms);
    if ssh.sync {
        sync_workspace(config, workspace, Some(timeout)).await?;
    }
    let workspace = canonical(workspace);
    let relative = relative_cwd(&workspace, cwd);
    let remote_root = {
        let root = ssh.remote_root.trim();
        if root.is_empty() {
            "."
        } else {
            root
        }
    };
    let remote_dir = join_posix(remote_root, &relative);
    let remote_command = format!("cd {} && bash -s", shell_quote(&remote_dir));
    let mut process = Command::new("ssh");
    scrub_env(&mut process);
    process
        .args(ssh_base_args(&ssh, "-p"))
        .arg(&destination)
        .arg(&remote_command)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .set_process_group();
    let child = process.spawn().map_err(|err| spawn_error("ssh", err))?;
    finish_child(child, "ssh", timeout, Some(command)).await
}

pub async fn run_command(
    config: &RemoteConfig,
    target_override: Option<&str>,
    workspace: &Path,
    cwd: &Path,
    command: &str,
    timeout_ms: Option<u64>,
) -> Result<RemoteRun, RemoteError> {
    let target = validate_target(target_override.unwrap_or(&config.target))?;
    if command.trim().is_empty() {
        return Err(RemoteError::Invalid(
            "command must not be empty".to_string(),
        ));
    }
    match target.as_str() {
        "local" => {
            let timeout = timeout_ms.unwrap_or(config.docker.timeout_ms);
            run_local(cwd, command, timeout).await
        }
        "docker" => run_docker(config, false, workspace, cwd, command, timeout_ms).await,
        "devcontainer" => run_docker(config, true, workspace, cwd, command, timeout_ms).await,
        "ssh" => run_ssh(config, workspace, cwd, command, timeout_ms).await,
        other => Err(RemoteError::Invalid(format!("unknown target `{other}`"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    fn temp_root(label: &str) -> PathBuf {
        let id = COUNTER.fetch_add(1, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("tipple-remote-{label}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn strips_jsonc_comments_and_trailing_commas() {
        let cleaned = strip_jsonc(
            "{\n  // line comment\n  \"image\": \"mcr.microsoft.com/devcontainers/rust:1\", /* block */\n  \"remoteEnv\": {\"A\": \"b\"},\n}\n",
        );
        let value: Value = serde_json::from_str(&cleaned).unwrap();
        assert_eq!(value["image"], "mcr.microsoft.com/devcontainers/rust:1");
        assert_eq!(value["remoteEnv"]["A"], "b");
    }

    #[test]
    fn parses_devcontainer_image_build_env_and_mounts() {
        let root = temp_root("devcontainer");
        let config_dir = root.join(".devcontainer");
        fs::create_dir_all(&config_dir).unwrap();
        let config_path = config_dir.join("devcontainer.json");
        fs::write(
            &config_path,
            "{\n  // comment\n  \"image\": \"rust:1.80\",\n  \"workspaceFolder\": \"/src\",\n  \"remoteEnv\": {\"RUST_LOG\": \"debug\"},\n  \"mounts\": [\"source=cache,target=/cache,type=volume\"],\n}\n",
        )
        .unwrap();
        let spec = parse_devcontainer(&root, &config_path).unwrap();
        assert_eq!(spec.image.as_deref(), Some("rust:1.80"));
        assert_eq!(spec.workspace_folder, "/src");
        assert_eq!(spec.env.get("RUST_LOG").map(String::as_str), Some("debug"));
        assert_eq!(spec.mounts.len(), 1);
        assert_eq!(
            find_devcontainer_config(&root).as_deref(),
            Some(config_path.as_path())
        );

        let build_path = config_dir.join("devcontainer.json");
        fs::write(
            &build_path,
            "{\n  \"build\": {\"dockerfile\": \"Dockerfile\", \"context\": \"..\"},\n  \"containerEnv\": {\"MODE\": \"test\"},\n}\n",
        )
        .unwrap();
        fs::write(root.join("Dockerfile"), "FROM scratch\n").unwrap();
        let built = parse_devcontainer(&root, &build_path).unwrap();
        assert_eq!(built.image, None);
        assert_eq!(
            built.dockerfile.as_deref(),
            Some(root.join("Dockerfile").as_path())
        );
        assert_eq!(built.workspace_folder, "/workspace");
        assert_eq!(built.env.get("MODE").map(String::as_str), Some("test"));
    }

    #[tokio::test]
    async fn stdin_write_failure_keeps_child_output_and_exit_code() {
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg("exec 0<&-; echo 'Permission denied (publickey).' >&2; exit 255")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let child = command.spawn().unwrap();
        let data = "echo hi\n".repeat(100_000);
        let run = finish_child(child, "ssh", 5_000, Some(&data))
            .await
            .unwrap();
        assert_eq!(run.exit_code, 255);
        assert!(!run.timed_out);
        assert!(
            run.output.contains("Permission denied (publickey)."),
            "{}",
            run.output
        );
    }

    #[test]
    fn quotes_shell_paths_and_builds_remote_dirs() {
        assert_eq!(shell_quote("/tmp/it's here"), "'/tmp/it'\\''s here'");
        assert_eq!(join_posix(".", "src"), "src");
        assert_eq!(join_posix("/srv/repo", "src"), "/srv/repo/src");
        assert_eq!(join_posix_absolute("/workspace", "src"), "/workspace/src");
        assert_eq!(join_posix_absolute("", ""), "/workspace");
    }

    #[test]
    fn status_reports_target_programs_and_sources() {
        let root = temp_root("status");
        fs::create_dir_all(root.join(".devcontainer")).unwrap();
        fs::write(
            root.join(".devcontainer").join("devcontainer.json"),
            "{\"image\": \"rust:1.80\"}",
        )
        .unwrap();
        let config = RemoteConfig {
            target: "devcontainer".to_string(),
            docker: tipple_config::DockerRemoteConfig {
                image: Some("ubuntu:24.04".to_string()),
                container: Some("dev".to_string()),
                ..Default::default()
            },
            ssh: tipple_config::SshRemoteConfig {
                host: Some("build.example".to_string()),
                user: Some("ci".to_string()),
                ..Default::default()
            },
            ..Default::default()
        };
        let report = status(&config, &root);
        assert_eq!(report.target, "devcontainer");
        assert_eq!(report.docker_image.as_deref(), Some("ubuntu:24.04"));
        assert_eq!(report.ssh_destination.as_deref(), Some("ci@build.example"));
        assert_eq!(report.devcontainer_image.as_deref(), Some("rust:1.80"));
        let text = format_status(&report);
        assert!(text.contains("target: devcontainer"));
        assert!(text.contains("devcontainer:"));
        assert!(text.contains("ci@build.example"));
    }

    #[tokio::test]
    async fn local_target_runs_commands_and_reports_exit_code() {
        let root = temp_root("local");
        let config = RemoteConfig::default();
        let run = run_command(
            &config,
            Some("local"),
            &root,
            &root,
            "echo hello-remote",
            Some(5000),
        )
        .await
        .unwrap();
        assert!(!run.timed_out);
        assert_eq!(run.exit_code, 0);
        assert!(run.output.contains("hello-remote"), "{}", run.output);
        let failed = run_command(&config, Some("local"), &root, &root, "exit 3", Some(5000))
            .await
            .unwrap();
        assert_eq!(failed.exit_code, 3);
        let err = run_command(&config, Some("mystery"), &root, &root, "true", Some(5000))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("unknown target"));
    }

    #[tokio::test]
    async fn local_commands_do_not_inherit_blocked_environment_variables() {
        let root = temp_root("env-scrub");
        std::env::set_var("TIPPLE_REMOTE_TEST_API_KEY", "sk-should-not-leak");
        std::env::set_var("TIPPLE_REMOTE_TEST_PLAIN", "visible-value");
        let run = run_command(
            &RemoteConfig::default(),
            Some("local"),
            &root,
            &root,
            "env",
            Some(5000),
        )
        .await
        .unwrap();
        assert!(!run.output.contains("sk-should-not-leak"), "{}", run.output);
        assert!(
            !run.output.contains("TIPPLE_REMOTE_TEST_API_KEY"),
            "{}",
            run.output
        );
        assert!(
            run.output
                .contains("TIPPLE_REMOTE_TEST_PLAIN=visible-value"),
            "{}",
            run.output
        );
        std::env::remove_var("TIPPLE_REMOTE_TEST_API_KEY");
        std::env::remove_var("TIPPLE_REMOTE_TEST_PLAIN");
    }

    #[tokio::test]
    async fn docker_requires_image_or_container() {
        let root = temp_root("docker-missing");
        let config = RemoteConfig {
            target: "docker".to_string(),
            ..Default::default()
        };
        let err = run_command(&config, None, &root, &root, "echo hi", Some(5000))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("remote.docker.image"), "{err}");
        let ssh = RemoteConfig {
            target: "ssh".to_string(),
            ..Default::default()
        };
        let err = run_command(&ssh, None, &root, &root, "echo hi", Some(5000))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("remote.ssh.host"), "{err}");
    }
}
