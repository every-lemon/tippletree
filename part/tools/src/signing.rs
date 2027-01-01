use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::git_ops;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SigningStatus {
    pub format: String,
    pub signing_key: Option<String>,
    pub sign_commits: bool,
    pub sign_tags: bool,
    pub gpg_program: Option<String>,
    pub tool_available: bool,
    pub allowed_signers: Option<String>,
    pub ready: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtectionStatus {
    pub repo: String,
    pub branch: String,
    pub protected: bool,
    pub required_checks: Vec<String>,
    pub required_reviews: usize,
    pub enforce_admins: bool,
    pub linear_history: bool,
    pub force_pushes_allowed: bool,
    pub deletions_allowed: bool,
    pub notes: Vec<String>,
}

fn git_value(cwd: &Path, key: &str) -> Option<String> {
    git_ops::run_git(cwd, &["config", "--get", key])
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn git_flag(cwd: &Path, key: &str) -> bool {
    git_value(cwd, key)
        .map(|value| {
            matches!(
                value.to_ascii_lowercase().as_str(),
                "true" | "yes" | "1" | "on"
            )
        })
        .unwrap_or(false)
}

fn git_set(cwd: &Path, key: &str, value: &str) -> Result<(), String> {
    git_ops::run_git(cwd, &["config", key, value]).map(|_| ())
}

fn program_available(program: &str) -> bool {
    Command::new(program)
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

fn gh_program() -> String {
    std::env::var("TIPPLETREE_GH_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "gh".to_string())
}

fn gh_api(cwd: &Path, path: &str) -> Result<Value, String> {
    let program = gh_program();
    let output = Command::new(&program)
        .args(["api", path])
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("{program} failed to start: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if output.status.success() {
        serde_json::from_str::<Value>(&stdout)
            .map_err(|err| format!("invalid JSON from gh api {path}: {err}"))
    } else {
        Err(if stderr.is_empty() { stdout } else { stderr })
    }
}

pub fn signing_status(cwd: &Path) -> Result<SigningStatus, String> {
    let repo = git_ops::discover_repo(cwd)
        .ok_or_else(|| format!("no git repository in {}", cwd.display()))?;
    let format = git_value(&repo, "gpg.format").unwrap_or_else(|| "openpgp".to_string());
    let signing_key = git_value(&repo, "user.signingkey");
    let sign_commits = git_flag(&repo, "commit.gpgsign");
    let sign_tags = git_flag(&repo, "tag.gpgsign");
    let gpg_program =
        git_value(&repo, "gpg.program").or_else(|| git_value(&repo, "gpg.ssh.program"));
    let allowed_signers = git_value(&repo, "gpg.ssh.allowedSignersFile");
    let tool_available = match format.as_str() {
        "ssh" => {
            let program = gpg_program
                .clone()
                .unwrap_or_else(|| "ssh-keygen".to_string());
            program_available(&program)
        }
        _ => {
            let program = gpg_program.clone().unwrap_or_else(|| "gpg".to_string());
            program_available(&program)
        }
    };
    let mut notes: Vec<String> = Vec::new();
    if signing_key.is_none() {
        notes.push("user.signingkey is not set".to_string());
    }
    if !sign_commits {
        notes.push("commit.gpgsign is off: commits are not signed by default".to_string());
    }
    if !tool_available {
        notes.push(format!("signing tool for {format} was not found on PATH"));
    }
    if format == "ssh" && allowed_signers.is_none() {
        notes.push(
            "gpg.ssh.allowedSignersFile is not set: signature verification needs it".to_string(),
        );
    }
    let ready = signing_key.is_some() && sign_commits && tool_available;
    Ok(SigningStatus {
        format,
        signing_key,
        sign_commits,
        sign_tags,
        gpg_program,
        tool_available,
        allowed_signers,
        ready,
        notes,
    })
}

pub fn format_signing_status(status: &SigningStatus) -> String {
    let mut out = String::new();
    out.push_str(&format!("format: {}\n", status.format));
    out.push_str(&format!(
        "signing key: {}\n",
        status.signing_key.as_deref().unwrap_or("(unset)")
    ));
    out.push_str(&format!(
        "sign commits: {} (tags: {})\n",
        if status.sign_commits { "yes" } else { "no" },
        if status.sign_tags { "yes" } else { "no" }
    ));
    out.push_str(&format!(
        "signing tool: {}\n",
        if status.tool_available {
            "available"
        } else {
            "missing"
        }
    ));
    if let Some(allowed) = &status.allowed_signers {
        out.push_str(&format!("allowed signers: {allowed}\n"));
    }
    out.push_str(&format!(
        "ready: {}\n",
        if status.ready { "yes" } else { "no" }
    ));
    for note in &status.notes {
        out.push_str(&format!("  - {note}\n"));
    }
    out
}

pub fn setup_ssh_signing(
    cwd: &Path,
    key: Option<&str>,
    email: Option<&str>,
) -> Result<SigningStatus, String> {
    let repo = git_ops::discover_repo(cwd)
        .ok_or_else(|| format!("no git repository in {}", cwd.display()))?;
    let key_path: PathBuf = match key {
        Some(path) if !path.trim().is_empty() => PathBuf::from(path),
        _ => {
            let home = std::env::var("HOME").map_err(|_| "HOME is not set".to_string())?;
            PathBuf::from(home).join(".config/tippletree/signing/id_ed25519")
        }
    };
    if let Some(parent) = key_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
    }
    let public_path = PathBuf::from(format!("{}.pub", key_path.display()));
    if !key_path.exists() {
        let comment = email
            .map(str::to_string)
            .or_else(|| git_value(&repo, "user.email"))
            .unwrap_or_else(|| "tipple@localhost".to_string());
        let output = Command::new("ssh-keygen")
            .args(["-t", "ed25519", "-C", &comment, "-f"])
            .arg(&key_path)
            .args(["-N", ""])
            .output()
            .map_err(|err| format!("ssh-keygen failed to start: {err}"))?;
        if !output.status.success() {
            return Err(format!(
                "ssh-keygen failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
    }
    let public_key = std::fs::read_to_string(&public_path)
        .map_err(|err| format!("cannot read {}: {err}", public_path.display()))?
        .trim()
        .to_string();
    let allowed_path = key_path
        .parent()
        .map(|parent| parent.join("allowed_signers"))
        .unwrap_or_else(|| PathBuf::from("allowed_signers"));
    let signer_email = email
        .map(str::to_string)
        .or_else(|| git_value(&repo, "user.email"))
        .unwrap_or_else(|| "tipple@localhost".to_string());
    let existing = std::fs::read_to_string(&allowed_path).unwrap_or_default();
    let entry = format!("{signer_email} namespaces=\"git\" {public_key}\n");
    if !existing.contains(&public_key) {
        let mut combined = existing;
        combined.push_str(&entry);
        std::fs::write(&allowed_path, combined)
            .map_err(|err| format!("cannot write {}: {err}", allowed_path.display()))?;
    }
    git_set(&repo, "gpg.format", "ssh")?;
    git_set(&repo, "user.signingkey", &public_path.to_string_lossy())?;
    git_set(&repo, "commit.gpgsign", "true")?;
    git_set(
        &repo,
        "gpg.ssh.allowedSignersFile",
        &allowed_path.to_string_lossy(),
    )?;
    signing_status(&repo)
}

pub fn setup_gpg_signing(cwd: &Path, key: &str) -> Result<SigningStatus, String> {
    let repo = git_ops::discover_repo(cwd)
        .ok_or_else(|| format!("no git repository in {}", cwd.display()))?;
    let key = key.trim();
    if key.is_empty() {
        return Err("a GPG key id is required".to_string());
    }
    git_set(&repo, "gpg.format", "openpgp")?;
    git_set(&repo, "user.signingkey", key)?;
    git_set(&repo, "commit.gpgsign", "true")?;
    signing_status(&repo)
}

fn repo_slug(cwd: &Path, repo: Option<&str>) -> Result<String, String> {
    if let Some(repo) = repo.map(str::trim).filter(|value| !value.is_empty()) {
        return Ok(repo.to_string());
    }
    let url = git_ops::run_git(cwd, &["remote", "get-url", "origin"])
        .map_err(|_| "no origin remote: pass --repo owner/name".to_string())?;
    let url = url.trim();
    let slug = url
        .trim_end_matches(".git")
        .rsplit_once("github.com")
        .map(|(_, rest)| rest.trim_start_matches([':', '/']).to_string())
        .unwrap_or_default();
    if slug.is_empty() || !slug.contains('/') {
        return Err(format!(
            "cannot derive owner/name from origin url `{url}`: pass --repo"
        ));
    }
    Ok(slug)
}

pub fn branch_protection(
    cwd: &Path,
    branch: Option<&str>,
    repo: Option<&str>,
) -> Result<ProtectionStatus, String> {
    let root = git_ops::discover_repo(cwd)
        .ok_or_else(|| format!("no git repository in {}", cwd.display()))?;
    let repo = repo_slug(&root, repo)?;
    let branch = branch
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .or_else(|| git_ops::current_branch(&root))
        .ok_or_else(|| "cannot determine the current branch: pass one explicitly".to_string())?;
    let path = format!("repos/{repo}/branches/{branch}/protection");
    let mut status = ProtectionStatus {
        repo: repo.clone(),
        branch: branch.clone(),
        protected: false,
        required_checks: Vec::new(),
        required_reviews: 0,
        enforce_admins: false,
        linear_history: false,
        force_pushes_allowed: true,
        deletions_allowed: true,
        notes: Vec::new(),
    };
    match gh_api(&root, &path) {
        Ok(value) => {
            status.protected = true;
            status.deletions_allowed = value
                .get("allow_deletions")
                .and_then(|entry| entry.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            status.force_pushes_allowed = value
                .get("allow_force_pushes")
                .and_then(|entry| entry.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            status.enforce_admins = value
                .get("enforce_admins")
                .and_then(|entry| entry.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            status.linear_history = value
                .get("required_linear_history")
                .and_then(|entry| entry.get("enabled"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(checks) = value.get("required_status_checks") {
                if !checks.is_null() {
                    status.required_checks = checks
                        .get("contexts")
                        .and_then(Value::as_array)
                        .or_else(|| checks.get("checks").and_then(Value::as_array))
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|item| {
                                    item.as_str().map(str::to_string).or_else(|| {
                                        item.get("context")
                                            .and_then(Value::as_str)
                                            .map(str::to_string)
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                }
            }
            status.required_reviews = value
                .get("required_pull_request_reviews")
                .and_then(|reviews| reviews.get("required_approving_review_count"))
                .and_then(Value::as_u64)
                .unwrap_or(0) as usize;
            if status.required_reviews > 0 {
                status.notes.push(format!(
                    "{} approving review(s) required before merge",
                    status.required_reviews
                ));
            }
            if !status.required_checks.is_empty() {
                status.notes.push(format!(
                    "required checks: {}",
                    status.required_checks.join(", ")
                ));
            }
            if !status.force_pushes_allowed {
                status.notes.push("force pushes are blocked".to_string());
            }
        }
        Err(message) => {
            let lower = message.to_lowercase();
            if lower.contains("not found") || lower.contains("404") {
                status
                    .notes
                    .push("branch is not protected on GitHub (no protection rule)".to_string());
            } else if lower.contains("401") || lower.contains("403") || lower.contains("auth") {
                return Err(format!("gh api {path}: {message}"));
            } else {
                status
                    .notes
                    .push(format!("could not read protection rule: {message}"));
            }
        }
    }
    Ok(status)
}

pub fn format_protection(status: &ProtectionStatus) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "{}/{}: {}\n",
        status.repo,
        status.branch,
        if status.protected {
            "protected"
        } else {
            "not protected"
        }
    ));
    if !status.required_checks.is_empty() {
        out.push_str(&format!(
            "required checks: {}\n",
            status.required_checks.join(", ")
        ));
    }
    if status.required_reviews > 0 {
        out.push_str(&format!("required reviews: {}\n", status.required_reviews));
    }
    out.push_str(&format!(
        "admin enforcement: {}\n",
        if status.enforce_admins { "on" } else { "off" }
    ));
    out.push_str(&format!(
        "force pushes: {}\n",
        if status.force_pushes_allowed {
            "allowed"
        } else {
            "blocked"
        }
    ));
    out.push_str(&format!(
        "deletions: {}\n",
        if status.deletions_allowed {
            "allowed"
        } else {
            "blocked"
        }
    ));
    for note in &status.notes {
        out.push_str(&format!("  - {note}\n"));
    }
    out
}

pub fn protection_summary(status: &ProtectionStatus) -> Option<String> {
    if !status.protected {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    if !status.required_checks.is_empty() {
        parts.push(format!("checks: {}", status.required_checks.join(", ")));
    }
    if status.required_reviews > 0 {
        parts.push(format!("{} review(s)", status.required_reviews));
    }
    if parts.is_empty() {
        Some(format!("{} is protected on GitHub", status.branch))
    } else {
        Some(format!(
            "{} is protected on GitHub (merge needs {})",
            status.branch,
            parts.join(" and ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("tipple-signing-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn init_repo(dir: &Path) {
        git(dir, &["init", "-q"]);
        git(dir, &["config", "user.email", "test@example.com"]);
        git(dir, &["config", "user.name", "Test"]);
        git(
            dir,
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/demo.git",
            ],
        );
    }

    #[test]
    fn reports_unconfigured_signing_state() {
        let dir = temp_dir("status");
        init_repo(&dir);
        let status = signing_status(&dir).unwrap();
        assert_eq!(status.format, "openpgp");
        assert!(!status.sign_commits);
        assert!(!status.ready);
        assert!(status.signing_key.is_none());
        let text = format_signing_status(&status);
        assert!(text.contains("signing key: (unset)"));
        assert!(text.contains("ready: no"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn configures_gpg_signing() {
        let dir = temp_dir("gpg");
        init_repo(&dir);
        let status = setup_gpg_signing(&dir, "ABCD1234").unwrap();
        assert_eq!(status.signing_key.as_deref(), Some("ABCD1234"));
        assert!(status.sign_commits);
        assert_eq!(status.format, "openpgp");
        let status = signing_status(&dir).unwrap();
        assert_eq!(status.signing_key.as_deref(), Some("ABCD1234"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_branch_protection_from_fake_gh() {
        let dir = temp_dir("protect");
        init_repo(&dir);
        git(&dir, &["checkout", "-q", "-b", "main"]);
        let fake = dir.join("gh");
        std::fs::write(
            &fake,
            "#!/bin/sh\ncat <<'JSON'\n{\"enforce_admins\":{\"enabled\":true},\"required_status_checks\":{\"contexts\":[\"fmt, clippy, test, hardening\"]},\"required_pull_request_reviews\":{\"required_approving_review_count\":1},\"required_linear_history\":{\"enabled\":true},\"allow_force_pushes\":{\"enabled\":false},\"allow_deletions\":{\"enabled\":false}}\nJSON\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755));
        }
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        std::env::set_var("TIPPLETREE_GH_BIN", fake.to_str().unwrap());
        let status = branch_protection(&dir, Some("main"), None).unwrap();
        std::env::remove_var("TIPPLETREE_GH_BIN");
        assert_eq!(status.repo, "acme/demo");
        assert_eq!(status.branch, "main");
        assert!(status.protected);
        assert_eq!(status.required_reviews, 1);
        assert_eq!(
            status.required_checks,
            vec!["fmt, clippy, test, hardening".to_string()]
        );
        assert!(status.enforce_admins);
        assert!(status.linear_history);
        assert!(!status.force_pushes_allowed);
        assert!(!status.deletions_allowed);
        let summary = protection_summary(&status).unwrap();
        assert!(summary.contains("fmt, clippy, test, hardening"));
        let text = format_protection(&status);
        assert!(text.contains("acme/demo/main: protected"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn treats_missing_protection_as_unprotected() {
        let dir = temp_dir("unprotected");
        init_repo(&dir);
        let fake = dir.join("gh");
        std::fs::write(&fake, "#!/bin/sh\necho 'HTTP 404: Not Found' >&2\nexit 1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755));
        }
        let _guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        std::env::set_var("TIPPLETREE_GH_BIN", fake.to_str().unwrap());
        let status = branch_protection(&dir, Some("main"), Some("acme/demo")).unwrap();
        std::env::remove_var("TIPPLETREE_GH_BIN");
        assert!(!status.protected);
        assert!(protection_summary(&status).is_none());
        assert!(status
            .notes
            .iter()
            .any(|note| note.contains("not protected")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
