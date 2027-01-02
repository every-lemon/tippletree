use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

const DEFAULT_TIMEOUT_MS: u64 = 600_000;
const MAX_OUTPUT_CHARS: usize = 4_000;

#[derive(Debug, Clone, Serialize)]
pub struct ToolchainStatus {
    pub runtime: String,
    pub label: String,
    pub present: bool,
    pub found: Vec<String>,
    pub missing: Vec<String>,
    pub install_command: String,
    pub notes: String,
}

struct ToolchainSpec {
    runtime: &'static str,
    label: &'static str,
    binaries: &'static [&'static str],
    install_command: &'static str,
    notes: &'static str,
}

const TOOLCHAINS: [ToolchainSpec; 4] = [
    ToolchainSpec {
        runtime: "rust",
        label: "Rust (rustc, cargo)",
        binaries: &["cargo", "rustc"],
        install_command: "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal",
        notes: "Installs rustup and the stable toolchain into ~/.cargo and ~/.rustup",
    },
    ToolchainSpec {
        runtime: "node",
        label: "Node.js (node, npm)",
        binaries: &["node", "npm"],
        install_command: "curl -o- https://raw.githubusercontent.com/nvm-sh/nvm/v0.40.1/install.sh | bash && . \"$HOME/.nvm/nvm.sh\" && nvm install --lts",
        notes: "Installs nvm and the current LTS Node.js; runtime_detect picks the installed version up",
    },
    ToolchainSpec {
        runtime: "python",
        label: "Python (uv)",
        binaries: &["python3", "uv"],
        install_command: "curl -LsSf https://astral.sh/uv/install.sh | sh && \"$HOME/.local/bin/uv\" python install 3.12",
        notes: "Installs uv and a managed CPython 3.12 that runtime_detect resolves without touching the system Python",
    },
    ToolchainSpec {
        runtime: "go",
        label: "Go (go)",
        binaries: &["go"],
        install_command: "mkdir -p \"$HOME/.local\" && curl -L https://go.dev/dl/go1.22.4.linux-amd64.tar.gz | tar -C \"$HOME/.local\" -xz",
        notes: "Unpacks the Go 1.22.4 toolchain into ~/.local/go; add ~/.local/go/bin to PATH",
    },
];

fn find_binary(path_env: &str, name: &str) -> Option<PathBuf> {
    for dir in std::env::split_paths(path_env) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

pub fn toolchain_status(path_env: &str) -> Vec<ToolchainStatus> {
    TOOLCHAINS
        .iter()
        .map(|spec| {
            let mut found = Vec::new();
            let mut missing = Vec::new();
            for binary in spec.binaries {
                if find_binary(path_env, binary).is_some() {
                    found.push(binary.to_string());
                } else {
                    missing.push(binary.to_string());
                }
            }
            ToolchainStatus {
                runtime: spec.runtime.to_string(),
                label: spec.label.to_string(),
                present: missing.is_empty(),
                found,
                missing,
                install_command: spec.install_command.to_string(),
                notes: spec.notes.to_string(),
            }
        })
        .collect()
}

pub fn missing_toolchains(path_env: &str) -> Vec<String> {
    toolchain_status(path_env)
        .into_iter()
        .filter(|status| !status.present)
        .map(|status| status.runtime)
        .collect()
}

fn select<'a>(
    statuses: &'a [ToolchainStatus],
    requested: Option<&str>,
) -> Result<Vec<&'a ToolchainStatus>, String> {
    match requested.map(str::trim).filter(|value| !value.is_empty()) {
        None | Some("all") | Some("missing") => {
            Ok(statuses.iter().filter(|status| !status.present).collect())
        }
        Some("any") => Ok(statuses.iter().collect()),
        Some(name) => {
            let normalized = name.to_ascii_lowercase();
            let matched: Vec<&ToolchainStatus> = statuses
                .iter()
                .filter(|status| status.runtime == normalized)
                .collect();
            if matched.is_empty() {
                Err(format!(
                    "unknown runtime `{name}`; use rust, node, python, go, missing, or all"
                ))
            } else {
                Ok(matched)
            }
        }
    }
}

fn tail(output: &str, max_chars: usize) -> String {
    let chars: Vec<char> = output.chars().collect();
    if chars.len() <= max_chars {
        return output.to_string();
    }
    chars[chars.len() - max_chars..].iter().collect()
}

async fn run_install(command: &str, cwd: &Path, timeout_ms: u64) -> Result<(i32, String), String> {
    let mut process = tokio::process::Command::new("sh");
    process
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    process.env_clear();
    for (key, value) in tipple_sandbox::scrubbed_env() {
        process.env(key, value);
    }
    let child = process
        .spawn()
        .map_err(|err| format!("could not start installer: {err}"))?;
    let timeout = if timeout_ms == 0 {
        DEFAULT_TIMEOUT_MS
    } else {
        timeout_ms
    };
    let output = match tokio::time::timeout(
        Duration::from_millis(timeout),
        child.wait_with_output(),
    )
    .await
    {
        Ok(Ok(output)) => output,
        Ok(Err(err)) => return Err(format!("installer failed to run: {err}")),
        Err(_) => return Err(format!("installer timed out after {timeout} ms")),
    };
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.trim().is_empty() {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    Ok((output.status.code().unwrap_or(-1), text))
}

pub async fn plan_bootstrap(
    cwd: &Path,
    path_env: &str,
    requested: Option<&str>,
    dry_run: bool,
    confirm: bool,
    timeout_ms: u64,
) -> Result<Value, String> {
    let statuses = toolchain_status(path_env);
    let selected = select(&statuses, requested)?;
    let plan: Vec<Value> = selected
        .iter()
        .map(|status| {
            json!({
                "runtime": status.runtime,
                "label": status.label,
                "present": status.present,
                "missing": status.missing,
                "command": status.install_command,
                "notes": status.notes,
            })
        })
        .collect();
    if dry_run || !confirm {
        return Ok(json!({
            "dry_run": dry_run || !confirm,
            "needs_confirmation": !confirm,
            "plan": plan,
            "present": statuses.iter().filter(|status| status.present).map(|status| status.runtime.clone()).collect::<Vec<_>>(),
            "missing": statuses.iter().filter(|status| !status.present).map(|status| status.runtime.clone()).collect::<Vec<_>>(),
        }));
    }
    let mut results: Vec<Value> = Vec::new();
    for status in &selected {
        if status.present {
            results.push(json!({
                "runtime": status.runtime,
                "skipped": true,
                "reason": "already installed",
            }));
            continue;
        }
        match run_install(&status.install_command, cwd, timeout_ms).await {
            Ok((exit_code, output)) => results.push(json!({
                "runtime": status.runtime,
                "command": status.install_command,
                "exit_code": exit_code,
                "ok": exit_code == 0,
                "output": tail(&output, MAX_OUTPUT_CHARS),
            })),
            Err(message) => results.push(json!({
                "runtime": status.runtime,
                "command": status.install_command,
                "ok": false,
                "error": message,
            })),
        }
    }
    let after = toolchain_status(path_env);
    Ok(json!({
        "dry_run": false,
        "needs_confirmation": false,
        "results": results,
        "installed_now": after.iter().filter(|status| status.present).map(|status| status.runtime.clone()).collect::<Vec<_>>(),
        "still_missing": after.iter().filter(|status| !status.present).map(|status| status.runtime.clone()).collect::<Vec<_>>(),
        "note": "open a new shell or re-run runtime_detect after installers add new directories to PATH",
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tipple-bootstrap-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_bin(dir: &Path, name: &str) {
        let path = dir.join(name);
        std::fs::write(&path, "#!/bin/sh\necho ok\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn reports_missing_and_present_toolchains() {
        let bin = temp_dir("bin");
        fake_bin(&bin, "cargo");
        fake_bin(&bin, "rustc");
        fake_bin(&bin, "node");
        let path_env = bin.to_string_lossy().to_string();
        let statuses = toolchain_status(&path_env);
        let rust = statuses
            .iter()
            .find(|status| status.runtime == "rust")
            .unwrap();
        assert!(rust.present);
        let node = statuses
            .iter()
            .find(|status| status.runtime == "node")
            .unwrap();
        assert!(!node.present);
        assert_eq!(node.missing, vec!["npm".to_string()]);
        let missing = missing_toolchains(&path_env);
        assert!(missing.contains(&"node".to_string()));
        assert!(missing.contains(&"python".to_string()));
        assert!(missing.contains(&"go".to_string()));
        assert!(!missing.contains(&"rust".to_string()));
        let _ = std::fs::remove_dir_all(&bin);
    }

    #[test]
    fn selects_requested_runtimes_and_rejects_unknown_ones() {
        let bin = temp_dir("select");
        let statuses = toolchain_status(&bin.to_string_lossy());
        assert_eq!(select(&statuses, None).unwrap().len(), 4);
        assert_eq!(select(&statuses, Some("rust")).unwrap().len(), 1);
        assert!(select(&statuses, Some("java")).is_err());
        let _ = std::fs::remove_dir_all(&bin);
    }

    #[tokio::test]
    async fn dry_run_returns_a_plan_without_running_installers() {
        let root = temp_dir("dry");
        let report = plan_bootstrap(&root, "/nonexistent-path", Some("rust"), true, false, 1000)
            .await
            .unwrap();
        assert_eq!(report["needs_confirmation"], json!(true));
        assert_eq!(report["plan"][0]["runtime"], json!("rust"));
        assert!(report["plan"][0]["command"]
            .as_str()
            .unwrap_or("")
            .contains("sh.rustup.rs"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn unconfirmed_calls_do_not_execute_the_plan() {
        let root = temp_dir("unconfirmed");
        let report = plan_bootstrap(&root, "/nonexistent-path", Some("node"), false, false, 1000)
            .await
            .unwrap();
        assert_eq!(report["needs_confirmation"], json!(true));
        assert!(report.get("results").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn installers_do_not_see_scrubbed_environment_variables() {
        let root = temp_dir("env");
        std::env::set_var("TIPPLE_TEST_BOOTSTRAP_TOKEN", "super-secret-value");
        let (_, output) = run_install(
            "echo token=[$TIPPLE_TEST_BOOTSTRAP_TOKEN] path=[${PATH:+set}]",
            &root,
            10_000,
        )
        .await
        .unwrap();
        std::env::remove_var("TIPPLE_TEST_BOOTSTRAP_TOKEN");
        assert!(!output.contains("super-secret-value"), "{output}");
        assert!(output.contains("token=[]"), "{output}");
        assert!(output.contains("path=[set]"), "{output}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn reports_unknown_runtime_request() {
        let root = temp_dir("unknown");
        let error = plan_bootstrap(&root, "/nonexistent-path", Some("java"), true, false, 1000)
            .await
            .unwrap_err();
        assert!(error.contains("unknown runtime"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
