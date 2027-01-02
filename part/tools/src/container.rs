use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tipple_config::{discover_environment, EnvironmentFile, EnvironmentSpec};
use tokio::process::Command;

use crate::remote::{
    canonical, combined_output, find_in_path, fnv1a, join_posix_absolute, relative_cwd,
};

pub const DEFAULT_SHELL: &str = "sh";
const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

static TASK_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug)]
pub enum ContainerError {
    NoRuntime(String),
    Config(String),
    Io(String),
    CommandFailed { program: String, message: String },
}

impl fmt::Display for ContainerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoRuntime(message) => write!(f, "container sandbox: {message}"),
            Self::Config(message) => write!(f, "container sandbox: {message}"),
            Self::Io(message) => write!(f, "container sandbox: io error: {message}"),
            Self::CommandFailed { program, message } => {
                write!(f, "container sandbox: `{program}` failed: {message}")
            }
        }
    }
}

impl std::error::Error for ContainerError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerRun {
    pub container: String,
    pub output: String,
    pub exit_code: i32,
    pub timed_out: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerStatus {
    pub workspace: PathBuf,
    pub environment: Option<PathBuf>,
    pub kind: Option<String>,
    pub image: Option<String>,
    pub dockerfile: Option<String>,
    pub compose: Option<String>,
    pub service: Option<String>,
    pub container: Option<String>,
    pub workdir: String,
    pub timeout_ms: u64,
    pub docker: Option<String>,
    pub daemon: bool,
    pub runtime_error: Option<String>,
}

fn scrub_env(command: &mut Command) {
    command.env_clear();
    for (key, value) in std::env::vars() {
        if tipple_sandbox::Sandbox::env_allowed(&key) {
            command.env(key, value);
        }
    }
}

fn scrub_std_env(command: &mut std::process::Command) {
    command.env_clear();
    for (key, value) in std::env::vars() {
        if tipple_sandbox::Sandbox::env_allowed(&key) {
            command.env(key, value);
        }
    }
}

fn no_runtime_message() -> String {
    "docker was not found on PATH; install Docker or set container to an existing container"
        .to_string()
}

pub async fn probe_runtime() -> Result<String, ContainerError> {
    let program =
        find_in_path("docker").ok_or_else(|| ContainerError::NoRuntime(no_runtime_message()))?;
    let mut command = Command::new(&program);
    scrub_env(&mut command);
    command
        .arg("info")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = command
        .spawn()
        .map_err(|err| ContainerError::Io(err.to_string()))?;
    let output = match tokio::time::timeout(PROBE_TIMEOUT, child.wait_with_output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(ContainerError::Io(err.to_string())),
        Err(_) => {
            return Err(ContainerError::NoRuntime(
                "`docker info` timed out; is the Docker daemon running?".to_string(),
            ))
        }
    };
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("daemon not reachable");
        return Err(ContainerError::NoRuntime(format!(
            "Docker daemon is not reachable ({detail}); start Docker to use a container environment"
        )));
    }
    Ok(program.display().to_string())
}

pub async fn status(cwd: &Path) -> Result<ContainerStatus, ContainerError> {
    let environment = discover_environment(cwd).map_err(ContainerError::Config)?;
    let program = find_in_path("docker").map(|path| path.display().to_string());
    let mut daemon = false;
    let mut runtime_error = None;
    match probe_runtime().await {
        Ok(_) => daemon = true,
        Err(err) => runtime_error = Some(err.to_string()),
    }
    let mut status = ContainerStatus {
        workspace: cwd.to_path_buf(),
        environment: None,
        kind: None,
        image: None,
        dockerfile: None,
        compose: None,
        service: None,
        container: None,
        workdir: tipple_config::DEFAULT_WORKDIR.to_string(),
        timeout_ms: tipple_config::DEFAULT_TIMEOUT_MS,
        docker: program,
        daemon,
        runtime_error,
    };
    if let Some(file) = environment {
        status.environment = Some(file.path);
        status.kind = Some(file.spec.kind().to_string());
        status.image = file.spec.image_name().map(str::to_string);
        status.dockerfile = file.spec.dockerfile_path().map(str::to_string);
        status.compose = file.spec.compose_path().map(str::to_string);
        status.service = file.spec.service_name().map(str::to_string);
        status.container = file.spec.existing_container().map(str::to_string);
        status.workdir = file.spec.workdir_path().to_string();
        status.timeout_ms = file.spec.timeout_ms;
    }
    Ok(status)
}

pub fn format_status(status: &ContainerStatus) -> String {
    let mut out = String::new();
    out.push_str(&format!("workspace: {}\n", status.workspace.display()));
    match &status.environment {
        Some(path) => out.push_str(&format!("environment: {}\n", path.display())),
        None => out.push_str("environment: none (create .tippletree/environment.toml)\n"),
    }
    if let Some(kind) = &status.kind {
        out.push_str(&format!("kind: {kind}\n"));
    }
    if let Some(image) = &status.image {
        out.push_str(&format!("image: {image}\n"));
    }
    if let Some(dockerfile) = &status.dockerfile {
        out.push_str(&format!("dockerfile: {dockerfile}\n"));
    }
    if let Some(compose) = &status.compose {
        out.push_str(&format!(
            "compose: {} (service: {})\n",
            compose,
            status.service.as_deref().unwrap_or("(unset)")
        ));
    }
    if let Some(container) = &status.container {
        out.push_str(&format!("container: {container}\n"));
    }
    out.push_str(&format!("workdir: {}\n", status.workdir));
    out.push_str(&format!("timeout_ms: {}\n", status.timeout_ms));
    match &status.docker {
        Some(program) => out.push_str(&format!("docker: {program}\n")),
        None => out.push_str("docker: not found\n"),
    }
    if status.daemon {
        out.push_str("daemon: reachable\n");
    } else {
        out.push_str(&format!(
            "daemon: unavailable ({})\n",
            status.runtime_error.as_deref().unwrap_or("unknown error")
        ));
    }
    out
}

fn task_name(workspace: &Path, task_id: &str) -> String {
    let mut seed = workspace.to_string_lossy().as_bytes().to_vec();
    seed.extend_from_slice(task_id.as_bytes());
    seed.extend_from_slice(std::process::id().to_string().as_bytes());
    seed.extend_from_slice(
        TASK_COUNTER
            .fetch_add(1, Ordering::SeqCst)
            .to_string()
            .as_bytes(),
    );
    let hash = fnv1a(&seed);
    format!("tippletree-sandbox-{:016x}", hash)
}

fn resolve_in_workspace(workspace: &Path, path: &str) -> PathBuf {
    let candidate = PathBuf::from(path);
    if candidate.is_absolute() {
        candidate
    } else {
        workspace.join(candidate)
    }
}

fn first_lines_of(output: &str) -> String {
    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(4)
        .collect::<Vec<_>>()
        .join("; ")
}

async fn run_command(
    program: &str,
    args: &[String],
    cwd: &Path,
    timeout_ms: u64,
    label: &str,
) -> Result<ContainerRun, ContainerError> {
    let mut command = Command::new(program);
    scrub_env(&mut command);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    tipple_sandbox::isolate_process_group(&mut command);
    let child = command
        .spawn()
        .map_err(|err| ContainerError::Io(err.to_string()))?;
    let pid = child.id();
    match tokio::time::timeout(
        Duration::from_millis(timeout_ms.max(100)),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(output)) => Ok(ContainerRun {
            container: label.to_string(),
            output: combined_output(&output.stdout, &output.stderr),
            exit_code: output.status.code().unwrap_or(1),
            timed_out: false,
        }),
        Ok(Err(err)) => Err(ContainerError::Io(err.to_string())),
        Err(_) => {
            if let Some(pid) = pid {
                tipple_sandbox::kill_process_group(pid);
            }
            Ok(ContainerRun {
                container: label.to_string(),
                output: format!("command timed out after {timeout_ms} ms in container {label}"),
                exit_code: 124,
                timed_out: true,
            })
        }
    }
}

async fn ensure_built_image(
    program: &str,
    workspace: &Path,
    dockerfile: &Path,
    timeout_ms: u64,
) -> Result<String, ContainerError> {
    if !dockerfile.is_file() {
        return Err(ContainerError::Config(format!(
            "dockerfile `{}` was not found",
            dockerfile.display()
        )));
    }
    let contents = fs::read(dockerfile).unwrap_or_default();
    let mut seed = dockerfile.to_string_lossy().as_bytes().to_vec();
    seed.extend_from_slice(&contents);
    seed.extend_from_slice(workspace.to_string_lossy().as_bytes());
    let tag = format!("tippletree-env-{:08x}", fnv1a(&seed) as u32);
    let inspect = run_command(
        program,
        &["image".to_string(), "inspect".to_string(), tag.clone()],
        workspace,
        timeout_ms,
        "inspect",
    )
    .await?;
    if inspect.exit_code == 0 {
        return Ok(tag);
    }
    let build = run_command(
        program,
        &[
            "build".to_string(),
            "-t".to_string(),
            tag.clone(),
            "-f".to_string(),
            dockerfile.display().to_string(),
            workspace.display().to_string(),
        ],
        workspace,
        timeout_ms,
        "build",
    )
    .await?;
    if build.timed_out || build.exit_code != 0 {
        return Err(ContainerError::CommandFailed {
            program: program.to_string(),
            message: format!(
                "image build failed: {}",
                first_lines_of(&build.output)
                    .chars()
                    .take(400)
                    .collect::<String>()
            ),
        });
    }
    Ok(tag)
}

fn mount_and_env_args(spec: &EnvironmentSpec, workspace: &Path, workdir: &str) -> Vec<String> {
    let mut args = Vec::new();
    args.push("-v".to_string());
    args.push(format!("{}:{}", workspace.display(), workdir));
    args.push("-w".to_string());
    args.push(workdir.to_string());
    for (key, value) in &spec.env {
        args.push("-e".to_string());
        args.push(format!("{key}={value}"));
    }
    for mount in &spec.mounts {
        args.push("-v".to_string());
        args.push(mount.clone());
    }
    args
}

#[derive(Debug)]
pub struct TaskContainer {
    program: String,
    name: String,
    workspace: PathBuf,
    workdir: String,
    timeout_ms: u64,
    cleanup: bool,
}

impl TaskContainer {
    pub async fn start(
        file: &EnvironmentFile,
        cwd: &Path,
        task_id: &str,
    ) -> Result<Self, ContainerError> {
        let program = probe_runtime().await?;
        Self::start_with_program(&program, file, cwd, task_id).await
    }

    pub(crate) async fn start_with_program(
        program: &str,
        file: &EnvironmentFile,
        cwd: &Path,
        task_id: &str,
    ) -> Result<Self, ContainerError> {
        let workspace = canonical(&file.root);
        let spec = &file.spec;
        let workdir = spec.workdir_path().to_string();
        let timeout_ms = spec.timeout_ms;
        if let Some(container) = spec.existing_container() {
            return Ok(Self {
                program: program.to_string(),
                name: container.to_string(),
                workspace,
                workdir,
                timeout_ms,
                cleanup: false,
            });
        }
        let name = task_name(&workspace, task_id);
        let mut args: Vec<String> = Vec::new();
        if let Some(compose) = spec.compose_path() {
            let compose_path = resolve_in_workspace(&workspace, compose);
            if !compose_path.is_file() {
                return Err(ContainerError::Config(format!(
                    "compose file `{}` was not found",
                    compose_path.display()
                )));
            }
            let service = spec
                .service_name()
                .ok_or_else(|| ContainerError::Config("compose requires service".to_string()))?;
            args.push("compose".to_string());
            args.push("-f".to_string());
            args.push(compose_path.display().to_string());
            args.push("run".to_string());
            args.push("--no-deps".to_string());
            args.push("-d".to_string());
            args.push("--name".to_string());
            args.push(name.clone());
            args.extend(mount_and_env_args(spec, &workspace, &workdir));
            for extra in &spec.extra_args {
                args.push(extra.clone());
            }
            args.push(service.to_string());
            args.push("sleep".to_string());
            args.push("infinity".to_string());
        } else {
            let image = if let Some(dockerfile) = spec.dockerfile_path() {
                let dockerfile_path = resolve_in_workspace(&workspace, dockerfile);
                ensure_built_image(program, &workspace, &dockerfile_path, timeout_ms).await?
            } else {
                spec.image_name()
                    .ok_or_else(|| {
                        ContainerError::Config(
                            "one of image, dockerfile, compose, or container must be set"
                                .to_string(),
                        )
                    })?
                    .to_string()
            };
            args.push("run".to_string());
            args.push("-d".to_string());
            args.push("--rm".to_string());
            args.push("--name".to_string());
            args.push(name.clone());
            args.extend(mount_and_env_args(spec, &workspace, &workdir));
            if let Some(network) = spec
                .network
                .as_deref()
                .map(str::trim)
                .filter(|network| !network.is_empty())
            {
                args.push("--network".to_string());
                args.push(network.to_string());
            }
            for extra in &spec.extra_args {
                args.push(extra.clone());
            }
            args.push(image);
            args.push("sleep".to_string());
            args.push("infinity".to_string());
        }
        let started = run_command(program, &args, &workspace, timeout_ms, &name).await?;
        if started.timed_out || started.exit_code != 0 {
            let detail: String = first_lines_of(&started.output).chars().take(400).collect();
            let _ = run_command(
                program,
                &["rm".to_string(), "-f".to_string(), name.clone()],
                &workspace,
                timeout_ms,
                &name,
            )
            .await;
            return Err(ContainerError::CommandFailed {
                program: program.to_string(),
                message: format!("could not start task container: {detail}"),
            });
        }
        Ok(Self {
            program: program.to_string(),
            name,
            workspace,
            workdir,
            timeout_ms,
            cleanup: true,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn workspace(&self) -> &Path {
        &self.workspace
    }

    pub async fn exec(
        &self,
        command: &str,
        cwd: Option<&Path>,
        timeout_ms: Option<u64>,
    ) -> Result<ContainerRun, ContainerError> {
        let relative = cwd
            .map(|cwd| relative_cwd(&self.workspace, cwd))
            .unwrap_or_default();
        let workdir = join_posix_absolute(&self.workdir, &relative);
        let timeout = timeout_ms.unwrap_or(self.timeout_ms);
        run_command(
            &self.program,
            &[
                "exec".to_string(),
                "-i".to_string(),
                "-w".to_string(),
                workdir,
                self.name.clone(),
                DEFAULT_SHELL.to_string(),
                "-lc".to_string(),
                command.to_string(),
            ],
            &self.workspace,
            timeout,
            &self.name,
        )
        .await
    }

    pub fn cleanup(&self) {
        if !self.cleanup {
            return;
        }
        let mut command = std::process::Command::new(&self.program);
        scrub_std_env(&mut command);
        let _ = command
            .arg("rm")
            .arg("-f")
            .arg(&self.name)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

impl Drop for TaskContainer {
    fn drop(&mut self) {
        self.cleanup();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(label: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "tipple-container-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn fake_docker(root: &Path) -> (PathBuf, PathBuf) {
        let log = root.join("docker.log");
        let script = root.join("docker");
        let body = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"{}\"\ncase \"$1\" in\n  image) exit 1;;\n  build) echo built; exit 0;;\n  run) echo container-id; exit 0;;\n  exec) echo \"fake-container-output: $*\"; exit 0;;\n  rm) exit 0;;\nesac\nexit 0\n",
            log.display()
        );
        fs::write(&script, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        (script, log)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timed_out_command_kills_child_processes() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("timeout-children");
        let pid_file = root.join("child.pid");
        let script = root.join("docker");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nsleep 30 &\necho $! > '{}'\nsleep 30\n",
                pid_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let program = script.display().to_string();
        let run = run_command(
            &program,
            &["exec".to_string()],
            &root,
            300,
            "fake-container",
        )
        .await
        .unwrap();
        assert!(run.timed_out);
        let pid: i32 = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let mut alive = true;
        for _ in 0..50 {
            let status = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("kill -0 {pid} 2>/dev/null"))
                .status()
                .unwrap();
            if !status.success() {
                alive = false;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(!alive, "child process {pid} survived the timeout");
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn docker_commands_do_not_inherit_blocked_environment_variables() {
        let root = scratch("env-scrub");
        let dump = root.join("env.log");
        let script = root.join("docker");
        fs::write(
            &script,
            format!("#!/bin/sh\nenv > \"{}\"\nexit 0\n", dump.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::env::set_var("TIPPLE_CONTAINER_TEST_API_KEY", "sk-should-not-leak");
        std::env::set_var("TIPPLE_CONTAINER_TEST_PLAIN", "visible-value");
        let program = script.display().to_string();
        let run = run_command(
            &program,
            &["info".to_string()],
            &root,
            5000,
            "fake-container",
        )
        .await
        .unwrap();
        assert_eq!(run.exit_code, 0, "{}", run.output);
        let dumped = fs::read_to_string(&dump).unwrap();
        assert!(
            !dumped.contains("sk-should-not-leak"),
            "blocked variable leaked: {dumped}"
        );
        assert!(
            !dumped.contains("TIPPLE_CONTAINER_TEST_API_KEY"),
            "{dumped}"
        );
        assert!(
            dumped.contains("TIPPLE_CONTAINER_TEST_PLAIN=visible-value"),
            "{dumped}"
        );
        std::env::remove_var("TIPPLE_CONTAINER_TEST_API_KEY");
        std::env::remove_var("TIPPLE_CONTAINER_TEST_PLAIN");
    }

    fn file_for(root: &Path, spec_text: &str) -> EnvironmentFile {
        fs::create_dir_all(root.join(".tippletree")).unwrap();
        let path = root.join(".tippletree").join("environment.toml");
        fs::write(&path, spec_text).unwrap();
        let spec = tipple_config::parse_environment(spec_text).unwrap();
        EnvironmentFile {
            path,
            root: root.to_path_buf(),
            spec,
        }
    }

    #[tokio::test]
    async fn fake_docker_runs_commands_and_cleans_up() {
        let root = scratch("fake");
        let (script, log) = fake_docker(&root);
        let file = file_for(
            &root,
            "image = \"alpine:3.20\"\nnetwork = \"none\"\n\n[env]\nRUST_BACKTRACE = \"1\"\n",
        );
        let container = TaskContainer::start_with_program(
            script.to_string_lossy().as_ref(),
            &file,
            &root,
            "unit",
        )
        .await
        .unwrap();
        assert!(container.name().starts_with("tippletree-sandbox-"));
        let run = container.exec("echo hi", None, Some(5_000)).await.unwrap();
        assert_eq!(run.exit_code, 0);
        assert!(run
            .output
            .contains("fake-container-output: exec -i -w /workspace"));
        drop(container);
        let recorded = fs::read_to_string(&log).unwrap();
        assert!(
            recorded.contains("run -d --rm --name tippletree-sandbox-"),
            "{recorded}"
        );
        assert!(recorded.contains("-e RUST_BACKTRACE=1"), "{recorded}");
        assert!(
            recorded.contains("--network none alpine:3.20 sleep infinity"),
            "{recorded}"
        );
        assert!(recorded.contains("exec -i -w /workspace"), "{recorded}");
        assert!(recorded.contains("sh -lc echo hi"), "{recorded}");
        assert!(recorded.contains("rm -f tippletree-sandbox-"), "{recorded}");
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn existing_container_is_not_removed_on_drop() {
        let root = scratch("existing");
        let (script, log) = fake_docker(&root);
        let file = file_for(&root, "container = \"devbox\"\n");
        let container = TaskContainer::start_with_program(
            script.to_string_lossy().as_ref(),
            &file,
            &root,
            "unit",
        )
        .await
        .unwrap();
        assert_eq!(container.name(), "devbox");
        drop(container);
        let recorded = fs::read_to_string(&log).unwrap_or_default();
        assert!(!recorded.contains("rm -f"), "{recorded}");
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn start_failure_reports_docker_output_without_env_secrets() {
        let root = scratch("fail");
        let script = root.join("docker");
        fs::write(
            &script,
            "#!/bin/sh\ncase \"$1\" in\n  run) echo \"no such image\" >&2; exit 125;;\n  rm) exit 0;;\nesac\nexit 0\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let file = file_for(
            &root,
            "image = \"missing:image\"\n\n[env]\nSECRET_TOKEN = \"hunter2\"\n",
        );
        let err = TaskContainer::start_with_program(
            script.to_string_lossy().as_ref(),
            &file,
            &root,
            "unit",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("could not start task container"), "{err}");
        assert!(err.contains("no such image"), "{err}");
        assert!(!err.contains("hunter2"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn missing_dockerfile_and_compose_are_clean_errors() {
        let root = scratch("missing");
        let (script, _log) = fake_docker(&root);
        let dockerfile = file_for(&root, "dockerfile = \"Dockerfile.dev\"\n");
        let err = TaskContainer::start_with_program(
            script.to_string_lossy().as_ref(),
            &dockerfile,
            &root,
            "unit",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("dockerfile"), "{err}");
        assert!(err.contains("was not found"), "{err}");
        let compose = file_for(
            &root,
            "compose = \"docker-compose.yml\"\nservice = \"app\"\n",
        );
        let err = TaskContainer::start_with_program(
            script.to_string_lossy().as_ref(),
            &compose,
            &root,
            "unit",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("compose file"), "{err}");
        let _ = fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn compose_environment_starts_a_service_container() {
        let root = scratch("compose");
        let (script, log) = fake_docker(&root);
        fs::write(
            root.join("docker-compose.yml"),
            "services:\n  app:\n    image: busybox\n",
        )
        .unwrap();
        let file = file_for(
            &root,
            "compose = \"docker-compose.yml\"\nservice = \"app\"\nworkdir = \"/src\"\n",
        );
        let container = TaskContainer::start_with_program(
            script.to_string_lossy().as_ref(),
            &file,
            &root,
            "unit",
        )
        .await
        .unwrap();
        drop(container);
        let recorded = fs::read_to_string(&log).unwrap();
        assert!(recorded.contains("compose -f"), "{recorded}");
        assert!(
            recorded.contains("run --no-deps -d --name tippletree-sandbox-"),
            "{recorded}"
        );
        assert!(recorded.contains("-w /src"), "{recorded}");
        assert!(recorded.contains("app sleep infinity"), "{recorded}");
        let _ = fs::remove_dir_all(&root);
    }
}
