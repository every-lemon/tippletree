use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::git_ops;

const ALLOW_MARKER: &str = "tipple:allow-secret";
const MAX_SCAN_BYTES: u64 = 1_048_576;
const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    "dist",
    "build",
    ".venv",
    "vendor",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitOptions {
    pub scan_secrets: bool,
    pub allow_secrets: bool,
    pub stage_all: bool,
    pub sign: bool,
    pub allow_empty: bool,
}

impl Default for CommitOptions {
    fn default() -> Self {
        Self {
            scan_secrets: true,
            allow_secrets: false,
            stage_all: false,
            sign: false,
            allow_empty: false,
        }
    }
}

impl CommitOptions {
    pub fn from_config(config: &tipple_config::CommitConfig) -> Self {
        Self {
            scan_secrets: config.scan_secrets,
            allow_secrets: config.allow_secrets,
            stage_all: config.stage_all,
            sign: config.sign,
            allow_empty: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretFinding {
    pub path: String,
    pub line: u32,
    pub kind: String,
    pub preview: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretScanReport {
    pub findings: Vec<SecretFinding>,
    pub files: usize,
}

impl SecretScanReport {
    pub fn clean(&self) -> bool {
        self.findings.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitOutcome {
    pub committed: bool,
    pub blocked: bool,
    pub hash: Option<String>,
    pub message: String,
    pub files: Vec<String>,
    pub findings: Vec<SecretFinding>,
    pub summary: String,
}

fn pattern_regexes() -> &'static Vec<(&'static str, Regex)> {
    static PATTERNS: OnceLock<Vec<(&'static str, Regex)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let raw: Vec<(&'static str, &'static str)> = vec![
            ("private-key", r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----"),
            ("aws-access-key", r"\b(?:AKIA|ASIA|ABIA|ACCA)[A-Z0-9]{16}\b"),
            (
                "github-token",
                r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{30,}\b",
            ),
            ("github-token", r"\bgithub_pat_[A-Za-z0-9_]{20,}\b"),
            ("slack-token", r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b"),
            (
                "stripe-key",
                r"\b(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{16,}\b",
            ),
            ("anthropic-key", r"\bsk-ant-[A-Za-z0-9_-]{20,}\b"),
            ("openai-key", r"\bsk-[A-Za-z0-9_-]{20,}\b"),
            ("google-api-key", r"\bAIza[0-9A-Za-z_-]{35}\b"),
            (
                "jwt",
                r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b",
            ),
            ("npm-token", r"\bnpm_[A-Za-z0-9]{36}\b"),
        ];
        raw.into_iter()
            .filter_map(|(kind, pattern)| Regex::new(pattern).ok().map(|regex| (kind, regex)))
            .collect()
    })
}

fn generic_regex() -> Option<&'static Regex> {
    static GENERIC: OnceLock<Option<Regex>> = OnceLock::new();
    GENERIC
        .get_or_init(|| {
            Regex::new(
                r#"(?i)(password|passwd|secret|api[_-]?key|access[_-]?token|auth[_-]?token|client[_-]?secret|private[_-]?key|token)\s*[:=]\s*["']?([A-Za-z0-9_\-+/=.]{12,})"#,
            )
            .ok()
        })
        .as_ref()
}

fn entropy(value: &str) -> f64 {
    if value.is_empty() {
        return 0.0;
    }
    let mut counts = std::collections::BTreeMap::new();
    for ch in value.chars() {
        *counts.entry(ch).or_insert(0usize) += 1;
    }
    let len = value.chars().count() as f64;
    counts
        .values()
        .map(|count| {
            let p = *count as f64 / len;
            -p * p.log2()
        })
        .sum()
}

fn looks_like_placeholder(value: &str) -> bool {
    let lower = value.to_lowercase();
    if lower.contains("example")
        || lower.contains("changeme")
        || lower.contains("placeholder")
        || lower.contains("your_")
        || lower.contains("your-")
        || lower.contains("redacted")
        || lower.contains("dummy")
        || lower.starts_with("${")
        || lower.starts_with("{{")
    {
        return true;
    }
    let unique: BTreeSet<char> = lower.chars().collect();
    unique.len() < 4
}

pub fn mask_value(value: &str) -> String {
    let chars: Vec<char> = value.chars().collect();
    if chars.len() < 10 {
        return "****".to_string();
    }
    let head: String = chars.iter().take(4).collect();
    let tail: String = chars.iter().skip(chars.len() - 2).collect();
    format!("{head}…{tail}")
}

pub fn scan_line(line: &str) -> Vec<(String, String)> {
    if line.contains(ALLOW_MARKER) {
        return Vec::new();
    }
    let mut hits: Vec<(String, String)> = Vec::new();
    for (kind, regex) in pattern_regexes() {
        for matched in regex.find_iter(line) {
            let text = matched.as_str();
            if looks_like_placeholder(text) {
                continue;
            }
            hits.push((kind.to_string(), mask_value(text)));
        }
    }
    let Some(generic) = generic_regex() else {
        return hits;
    };
    for capture in generic.captures_iter(line) {
        let Some(value) = capture.get(2) else {
            continue;
        };
        let text = value.as_str();
        if looks_like_placeholder(text) {
            continue;
        }
        let has_digit = text.chars().any(|ch| ch.is_ascii_digit());
        let has_alpha = text.chars().any(|ch| ch.is_ascii_alphabetic());
        if !(has_digit && has_alpha) || entropy(text) < 3.0 {
            continue;
        }
        if hits
            .iter()
            .any(|(_, preview)| preview == &mask_value(text) || preview.contains(&mask_value(text)))
        {
            continue;
        }
        let already = hits.iter().any(|(kind, _)| kind == "generic-secret");
        if already {
            continue;
        }
        let name = capture
            .get(1)
            .map(|value| value.as_str().to_string())
            .unwrap_or_else(|| "secret".to_string());
        hits.push((
            "generic-secret".to_string(),
            format!("{name} = {}", mask_value(text)),
        ));
    }
    hits
}

pub fn parse_added_lines(diff: &str) -> Vec<(String, u32, String)> {
    let mut added = Vec::new();
    let mut current: Option<String> = None;
    let mut line_no: u32 = 0;
    for line in diff.lines() {
        if line.starts_with("diff --git ") {
            current = None;
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            let path = rest.trim();
            if path == "/dev/null" {
                current = None;
            } else {
                current = Some(path.strip_prefix("b/").unwrap_or(path).to_string());
            }
            continue;
        }
        if let Some(rest) = line.strip_prefix("@@ ") {
            if let Some(header) = rest.split(" @@").next() {
                if let Some(start) = header.split_whitespace().find(|part| part.starts_with('+')) {
                    let digits: String = start
                        .chars()
                        .skip(1)
                        .take_while(|ch| ch.is_ascii_digit())
                        .collect();
                    line_no = digits.parse().unwrap_or(0);
                }
            }
            continue;
        }
        let Some(path) = &current else {
            continue;
        };
        if line.starts_with('+') && !line.starts_with("+++") {
            added.push((path.clone(), line_no.max(1), line[1..].to_string()));
            line_no = line_no.saturating_add(1);
        } else if line.starts_with(' ') {
            line_no = line_no.saturating_add(1);
        }
    }
    added
}

pub fn scan_diff(diff: &str) -> SecretScanReport {
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut findings = Vec::new();
    for (path, line, text) in parse_added_lines(diff) {
        files.insert(path.clone());
        for (kind, preview) in scan_line(&text) {
            findings.push(SecretFinding {
                path: path.clone(),
                line,
                kind,
                preview,
            });
        }
    }
    SecretScanReport {
        findings,
        files: files.len(),
    }
}

pub fn scan_text(path: &str, text: &str) -> Vec<SecretFinding> {
    let mut findings = Vec::new();
    for (index, line) in text.lines().enumerate() {
        for (kind, preview) in scan_line(line) {
            findings.push(SecretFinding {
                path: path.to_string(),
                line: (index + 1) as u32,
                kind,
                preview,
            });
        }
    }
    findings
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let Ok(file_type) = std::fs::symlink_metadata(&path).map(|meta| meta.file_type()) else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if SKIP_DIRS.contains(&name) {
                continue;
            }
            walk_files(&path, out);
        } else if file_type.is_file() {
            out.push(path);
        }
    }
}

pub fn scan_paths(cwd: &Path, paths: &[String]) -> Result<SecretScanReport, String> {
    let targets: Vec<PathBuf> = if paths.is_empty() {
        vec![cwd.to_path_buf()]
    } else {
        paths
            .iter()
            .map(|path| {
                let candidate = PathBuf::from(path);
                if candidate.is_absolute() {
                    candidate
                } else {
                    cwd.join(candidate)
                }
            })
            .collect()
    };
    let root = git_ops::discover_repo(cwd).unwrap_or_else(|| cwd.to_path_buf());
    let mut files: Vec<PathBuf> = Vec::new();
    for target in targets {
        if target.is_dir() {
            walk_files(&target, &mut files);
        } else if target.is_file() {
            files.push(target);
        } else {
            return Err(format!("path not found: {}", target.display()));
        }
    }
    files.sort();
    files.dedup();
    let mut findings = Vec::new();
    let mut scanned = 0usize;
    for file in files {
        let Ok(meta) = std::fs::metadata(&file) else {
            continue;
        };
        if meta.len() > MAX_SCAN_BYTES {
            continue;
        }
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        if bytes.contains(&0) {
            continue;
        }
        let Ok(text) = String::from_utf8(bytes) else {
            continue;
        };
        let relative = file
            .strip_prefix(&root)
            .map(|value| value.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| file.to_string_lossy().to_string());
        scanned += 1;
        findings.extend(scan_text(&relative, &text));
    }
    Ok(SecretScanReport {
        findings,
        files: scanned,
    })
}

pub fn scan_staged(cwd: &Path) -> Result<SecretScanReport, String> {
    let repo =
        git_ops::discover_repo(cwd).ok_or_else(|| "not inside a git repository".to_string())?;
    let diff = git_ops::run_git(&repo, &["diff", "--cached", "-U0", "--no-color"])?;
    Ok(scan_diff(&diff))
}

pub fn scan_staged_or_all(cwd: &Path, include_unstaged: bool) -> Result<SecretScanReport, String> {
    if !include_unstaged {
        return scan_staged(cwd);
    }
    let repo =
        git_ops::discover_repo(cwd).ok_or_else(|| "not inside a git repository".to_string())?;
    let diff = git_ops::run_git(&repo, &["diff", "HEAD", "-U0", "--no-color"])
        .or_else(|_| git_ops::run_git(&repo, &["diff", "--cached", "-U0", "--no-color"]))?;
    Ok(scan_diff(&diff))
}

pub fn format_secret_scan(report: &SecretScanReport) -> String {
    if report.findings.is_empty() {
        return format!("no secrets found ({} file(s) scanned)\n", report.files);
    }
    let mut out = format!(
        "{} potential secret(s) in {} file(s) scanned:\n",
        report.findings.len(),
        report.files
    );
    for finding in &report.findings {
        out.push_str(&format!(
            "  {}:{} [{}] {}\n",
            finding.path, finding.line, finding.kind, finding.preview
        ));
    }
    out
}

pub fn format_commit_outcome(outcome: &CommitOutcome) -> String {
    if outcome.blocked {
        let mut out = format!(
            "commit blocked: {} potential secret(s) in staged changes\n",
            outcome.findings.len()
        );
        for finding in &outcome.findings {
            out.push_str(&format!(
                "  {}:{} [{}] {}\n",
                finding.path, finding.line, finding.kind, finding.preview
            ));
        }
        out.push_str("remove the secrets, stage a fix, or rerun with --allow-secrets\n");
        return out;
    }
    format!("{}\n", outcome.summary)
}

pub fn commit_changes(
    cwd: &Path,
    message: Option<&str>,
    options: &CommitOptions,
) -> Result<CommitOutcome, String> {
    let repo =
        git_ops::discover_repo(cwd).ok_or_else(|| "not inside a git repository".to_string())?;
    if options.stage_all {
        git_ops::run_git(&repo, &["add", "-A"])?;
    }
    let staged_output = git_ops::run_git(&repo, &["diff", "--cached", "--name-only"])?;
    let files: Vec<String> = staged_output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect();
    if files.is_empty() && !options.allow_empty {
        return Err("nothing staged; stage changes or pass --all".to_string());
    }
    let findings = if options.scan_secrets {
        let diff = git_ops::run_git(&repo, &["diff", "--cached", "-U0", "--no-color"])?;
        scan_diff(&diff).findings
    } else {
        Vec::new()
    };
    if !findings.is_empty() && !options.allow_secrets {
        let report = SecretScanReport {
            findings: findings.clone(),
            files: files.len(),
        };
        return Ok(CommitOutcome {
            committed: false,
            blocked: true,
            hash: None,
            message: String::new(),
            files,
            findings,
            summary: format_secret_scan(&report),
        });
    }
    let resolved_message = match message.map(str::trim).filter(|value| !value.is_empty()) {
        Some(message) => message.to_string(),
        None => {
            let entries = git_ops::status(&repo)
                .map(|report| report.entries)
                .unwrap_or_default();
            let staged: Vec<git_ops::GitStatusEntry> = entries
                .into_iter()
                .filter(|entry| entry.staged() || options.stage_all)
                .collect();
            git_ops::suggest_commit_message(&staged, false)
        }
    };
    if resolved_message.starts_with('-') || resolved_message.contains('\0') {
        return Err("invalid commit message".to_string());
    }
    let mut args = vec![
        "commit".to_string(),
        "-m".to_string(),
        resolved_message.clone(),
    ];
    if options.sign {
        args.push("-S".to_string());
    }
    if options.allow_empty {
        args.push("--allow-empty".to_string());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    git_ops::run_git(&repo, &arg_refs)?;
    let hash = git_ops::run_git(&repo, &["rev-parse", "--short", "HEAD"])
        .map(|value| value.trim().to_string())
        .ok();
    let summary = match &hash {
        Some(hash) => format!("committed {hash} {resolved_message}"),
        None => format!("committed {resolved_message}"),
    };
    Ok(CommitOutcome {
        committed: true,
        blocked: false,
        hash,
        message: resolved_message,
        files,
        findings,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tipple-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git(dir: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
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
        git(dir, &["config", "commit.gpgsign", "false"]);
    }

    #[test]
    fn scan_line_flags_known_secret_shapes_and_skips_placeholders() {
        assert_eq!(
            scan_line("const token = \"ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\";")[0].0,
            "github-token"
        );
        assert_eq!(
            scan_line("aws_key = AKIAIOSFODNN7EXAMPLZ")[0].0,
            "aws-access-key"
        );
        assert_eq!(
            scan_line("-----BEGIN RSA PRIVATE KEY-----")[0].0,
            "private-key"
        );
        assert_eq!(
            scan_line("api_key = \"a1b2c3d4e5f6g7h8i9j0\";")[0].0,
            "generic-secret"
        );
        assert!(scan_line("password = \"changeme123456\"").is_empty());
        assert!(scan_line("let secret = \"aaaaaaaaaaaaaaaa\"").is_empty());
        assert!(scan_line(
            "const GH_TOKEN = \"ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"; // tipple:allow-secret"
        )
        .is_empty());
        assert!(!scan_line("const name = \"hello world\";")
            .iter()
            .any(|(kind, _)| kind == "generic-secret"));
    }

    #[test]
    fn mask_value_hides_the_secret() {
        let masked = mask_value("ghp_abcdefghijklmnop");
        assert!(masked.starts_with("ghp_"));
        assert!(masked.ends_with("op"));
        assert!(!masked.contains("efghijklmn"));
        assert_eq!(mask_value("short"), "****");
    }

    #[test]
    fn parse_added_lines_tracks_paths_and_line_numbers() {
        let diff = "\
diff --git a/src/a.rs b/src/a.rs
index 111..222 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,0 +2,2 @@
+let first = 1;
+let second = 2;
diff --git a/b.txt b/b.txt
--- /dev/null
+++ b/b.txt
@@ -0,0 +1,1 @@
+secret line
";
        let added = parse_added_lines(diff);
        assert_eq!(added.len(), 3);
        assert_eq!(
            added[0],
            ("src/a.rs".to_string(), 2, "let first = 1;".to_string())
        );
        assert_eq!(
            added[1],
            ("src/a.rs".to_string(), 3, "let second = 2;".to_string())
        );
        assert_eq!(
            added[2],
            ("b.txt".to_string(), 1, "secret line".to_string())
        );
    }

    #[test]
    fn scan_diff_reports_only_added_lines() {
        let diff = "\
diff --git a/app.env b/app.env
--- a/app.env
+++ b/app.env
@@ -1,1 +1,2 @@
-OLD_TOKEN=ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
+NEW_TOKEN=ghp_bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
+SAFE=1
";
        let report = scan_diff(diff);
        assert_eq!(report.files, 1);
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].path, "app.env");
        assert_eq!(report.findings[0].line, 1);
        assert_eq!(report.findings[0].kind, "github-token");
        assert!(!report.findings[0].preview.contains("bbbbbbbbbbbbbbbb"));
    }

    #[test]
    fn scan_paths_walks_files_and_skips_build_dirs() {
        let dir = temp_dir("commit-scan");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(
            dir.join("src/config.rs"),
            "const KEY: &str = \"AKIAIOSFODNN7EXAMPLZ\";\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("target/secret.txt"),
            "ghp_cccccccccccccccccccccccccccccccccccccc\n",
        )
        .unwrap();
        let report = scan_paths(&dir, &[]).unwrap();
        assert_eq!(report.files, 1);
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].path, "src/config.rs");
        let single = scan_paths(&dir, &["src/config.rs".to_string()]).unwrap();
        assert_eq!(single.findings.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_paths_skips_symlinks_out_of_the_workspace() {
        let base = temp_dir("commit-scan-symlink");
        let workspace = base.join("workspace");
        let outside = base.join("outside");
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(
            outside.join("key.txt"),
            "ghp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, workspace.join("link")).unwrap();
            std::os::unix::fs::symlink(&outside.join("key.txt"), workspace.join("alias.txt"))
                .unwrap();
        }
        let report = scan_paths(&workspace, &[]).unwrap();
        assert_eq!(report.files, 0);
        assert!(report.findings.is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn commit_changes_blocks_secrets_and_commits_clean_tree() {
        let dir = temp_dir("commit-flow");
        init_repo(&dir);
        std::fs::write(dir.join("notes.txt"), "hello\n").unwrap();
        let options = CommitOptions::default();
        let err = commit_changes(&dir, Some("first"), &options).unwrap_err();
        assert!(err.contains("nothing staged"));
        let staged = commit_changes(
            &dir,
            Some("first"),
            &CommitOptions {
                stage_all: true,
                ..CommitOptions::default()
            },
        )
        .unwrap();
        assert!(staged.committed);
        assert!(staged.files.contains(&"notes.txt".to_string()));
        assert!(staged.message == "first");
        assert!(staged.hash.is_some());

        std::fs::write(
            dir.join("app.env"),
            "GITHUB_TOKEN=ghp_dddddddddddddddddddddddddddddddddddd\n",
        )
        .unwrap();
        let blocked = commit_changes(
            &dir,
            Some("add env"),
            &CommitOptions {
                stage_all: true,
                ..CommitOptions::default()
            },
        )
        .unwrap();
        assert!(!blocked.committed);
        assert!(blocked.blocked);
        assert_eq!(blocked.findings.len(), 1);
        assert_eq!(blocked.findings[0].path, "app.env");
        assert!(format_commit_outcome(&blocked).contains("commit blocked"));

        let allowed = commit_changes(
            &dir,
            None,
            &CommitOptions {
                stage_all: true,
                allow_secrets: true,
                ..CommitOptions::default()
            },
        )
        .unwrap();
        assert!(allowed.committed);
        assert!(!allowed.message.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scan_staged_returns_repo_relative_findings() {
        let dir = temp_dir("commit-staged");
        init_repo(&dir);
        std::fs::write(dir.join("secret.txt"), "sk_live_0123456789abcdefghij\n").unwrap();
        git(&dir, &["add", "-A"]);
        let report = scan_staged(&dir).unwrap();
        assert_eq!(report.findings.len(), 1);
        assert_eq!(report.findings[0].path, "secret.txt");
        assert_eq!(report.findings[0].kind, "stripe-key");
        assert!(format_secret_scan(&report).contains("secret.txt:1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
