use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FailureCategory {
    Timeout,
    Permission,
    MissingDependency,
    Network,
    Provider,
    Build,
    Test,
    Lint,
    NotFound,
    Runtime,
    Unknown,
}

impl FailureCategory {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Permission => "permission",
            Self::MissingDependency => "missing-dependency",
            Self::Network => "network",
            Self::Provider => "provider",
            Self::Build => "build",
            Self::Test => "test",
            Self::Lint => "lint",
            Self::NotFound => "not-found",
            Self::Runtime => "runtime",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureTriage {
    pub category: FailureCategory,
    pub summary: String,
    pub hints: Vec<String>,
    pub command: Option<String>,
    pub exit_code: Option<i32>,
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

fn first_matching_line(text: &str, needles: &[&str]) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && contains_any(&line.to_ascii_lowercase(), needles))
        .map(|line| line.chars().take(240).collect())
}

fn classify(text: &str) -> (FailureCategory, Option<String>, Vec<String>) {
    let lower = text.to_ascii_lowercase();
    if contains_any(
        &lower,
        &[
            "timed out",
            "timeout",
            "deadline exceeded",
            "operation was canceled",
        ],
    ) {
        return (
            FailureCategory::Timeout,
            first_matching_line(
                text,
                &["timed out", "timeout", "deadline exceeded", "canceled"],
            ),
            vec![
                "raise the command timeout (timeout_ms) or split the command into smaller steps"
                    .to_string(),
                "check for a hung process waiting on input or the network".to_string(),
            ],
        );
    }
    if contains_any(
        &lower,
        &[
            "permission denied",
            "access denied",
            "operation not permitted",
            "eacces",
            "requires sudo",
            "must be run as root",
        ],
    ) {
        return (
            FailureCategory::Permission,
            first_matching_line(
                text,
                &[
                    "permission denied",
                    "access denied",
                    "operation not permitted",
                    "eacces",
                    "requires sudo",
                ],
            ),
            vec![
                "check file or directory permissions and ownership".to_string(),
                "run the operation in a permitted directory or adjust the sandbox mode".to_string(),
            ],
        );
    }
    if contains_any(
        &lower,
        &[
            "command not found",
            "is not recognized as an internal or external command",
            "no module named",
            "module not found",
            "cannot find crate",
            "could not find package",
            "unresolved import",
            "missing dependency",
            "failed to load plugin",
            "cannot find module",
        ],
    ) {
        return (
            FailureCategory::MissingDependency,
            first_matching_line(
                text,
                &[
                    "command not found",
                    "no module named",
                    "module not found",
                    "cannot find crate",
                    "could not find package",
                    "unresolved import",
                    "missing dependency",
                    "cannot find module",
                ],
            ),
            vec![
                "install the missing tool, package, or dependency".to_string(),
                "check the package manifest and lockfile for the dependency".to_string(),
            ],
        );
    }
    if contains_any(
        &lower,
        &[
            "could not resolve host",
            "connection refused",
            "connection reset",
            "network is unreachable",
            "dns lookup",
            "tls handshake",
            "certificate verify failed",
            "failed to connect",
            "http 429",
            "too many requests",
            "http 502",
            "http 503",
            "http 504",
        ],
    ) {
        return (
            FailureCategory::Network,
            first_matching_line(
                text,
                &[
                    "could not resolve host",
                    "connection refused",
                    "connection reset",
                    "network is unreachable",
                    "dns lookup",
                    "tls handshake",
                    "certificate verify failed",
                    "failed to connect",
                    "too many requests",
                    "http 502",
                    "http 503",
                    "http 504",
                ],
            ),
            vec![
                "check network connectivity, proxy settings, and credentials".to_string(),
                "retry after a short backoff for rate limits or transient server errors"
                    .to_string(),
            ],
        );
    }
    if contains_any(
        &lower,
        &[
            "rate limit",
            "rate_limit",
            "overloaded",
            "context length",
            "context_length_exceeded",
            "context window",
            "prompt is too long",
            "provider error",
            "stream error",
            "upstream error",
            "invalid api key",
            "model not found",
        ],
    ) {
        return (
            FailureCategory::Provider,
            first_matching_line(
                text,
                &[
                    "rate limit",
                    "rate_limit",
                    "overloaded",
                    "context length",
                    "context window",
                    "prompt is too long",
                    "provider error",
                    "stream error",
                    "upstream error",
                    "invalid api key",
                    "model not found",
                ],
            ),
            vec![
                "retry once with the fallback provider or model route".to_string(),
                "reduce the request size or compaction window for context errors".to_string(),
            ],
        );
    }
    if contains_any(
        &lower,
        &[
            "error: could not compile",
            "error[e",
            "syntax error",
            "type error",
            "undefined reference",
            "linker command failed",
            "failed to build",
            "compilation failed",
            "ts2",
            "ts7",
            "parse error",
        ],
    ) {
        return (
            FailureCategory::Build,
            first_matching_line(
                text,
                &[
                    "error: could not compile",
                    "error[e",
                    "syntax error",
                    "type error",
                    "undefined reference",
                    "linker command failed",
                    "failed to build",
                    "compilation failed",
                    "parse error",
                ],
            ),
            vec![
                "fix the reported compiler or type errors before rerunning".to_string(),
                "run the smallest build or check for the failing crate or package".to_string(),
            ],
        );
    }
    if contains_any(
        &lower,
        &[
            "test result: failed",
            "failures:",
            "assertion failed",
            "assertion `left",
            "panicked at",
            "tests failed",
            "test failed",
            "\nfailed\n",
        ],
    ) {
        return (
            FailureCategory::Test,
            first_matching_line(
                text,
                &[
                    "test result: failed",
                    "failures:",
                    "assertion failed",
                    "assertion `left",
                    "panicked at",
                    "tests failed",
                    "test failed",
                ],
            ),
            vec![
                "read the failing assertion and reproduce with the single test".to_string(),
                "fix the implementation or the test expectation, then rerun the suite".to_string(),
            ],
        );
    }
    if contains_any(
        &lower,
        &[
            "clippy::",
            "would reformat",
            "eslint",
            "no-unused-vars",
            "flake8",
            "golangci-lint",
            "golint",
            "pylint",
            "ruff check",
            "lint error",
            "lint failed",
        ],
    ) {
        return (
            FailureCategory::Lint,
            first_matching_line(
                text,
                &[
                    "clippy::",
                    "would reformat",
                    "eslint",
                    "no-unused-vars",
                    "flake8",
                    "golangci-lint",
                    "golint",
                    "pylint",
                    "ruff check",
                    "lint error",
                    "lint failed",
                ],
            ),
            vec![
                "run the project's formatter or linter fixer first".to_string(),
                "resolve the remaining lint warnings before rerunning".to_string(),
            ],
        );
    }
    if contains_any(
        &lower,
        &[
            "no such file or directory",
            "file not found",
            "404 not found",
            "path does not exist",
            "cannot find path",
        ],
    ) {
        return (
            FailureCategory::NotFound,
            first_matching_line(
                text,
                &[
                    "no such file or directory",
                    "file not found",
                    "404 not found",
                    "path does not exist",
                    "cannot find path",
                ],
            ),
            vec![
                "confirm the path exists and is relative to the working directory".to_string(),
                "list the parent directory to correct a typo or stale path".to_string(),
            ],
        );
    }
    if contains_any(
        &lower,
        &[
            "segmentation fault",
            "core dumped",
            "unhandled exception",
            "traceback (most recent call last)",
            "panic:",
            "fatal error",
        ],
    ) {
        return (
            FailureCategory::Runtime,
            first_matching_line(
                text,
                &[
                    "segmentation fault",
                    "core dumped",
                    "unhandled exception",
                    "traceback (most recent call last)",
                    "panic:",
                    "fatal error",
                ],
            ),
            vec![
                "inspect the stack trace or crash output for the failing input".to_string(),
                "rerun with more verbose logging to narrow down the runtime failure".to_string(),
            ],
        );
    }
    (FailureCategory::Unknown, None, vec![])
}

pub fn classify_failure(
    text: &str,
    command: Option<&str>,
    exit_code: Option<i32>,
) -> FailureTriage {
    let (category, matched, hints) = classify(text);
    let summary = matched
        .or_else(|| {
            text.lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(|line| line.chars().take(240).collect())
        })
        .unwrap_or_else(|| format!("command failed with status {}", exit_code.unwrap_or(-1)));
    FailureTriage {
        category,
        summary,
        hints,
        command: command.map(str::to_string),
        exit_code,
    }
}

pub fn triage_line(triage: &FailureTriage) -> String {
    format!(
        "[failure triage] {}: {}",
        triage.category.as_str(),
        triage.summary
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_common_command_failures() {
        let build = classify_failure(
            "error[E0425]: cannot find value `x`\nerror: could not compile `demo`",
            Some("cargo check"),
            Some(101),
        );
        assert_eq!(build.category, FailureCategory::Build);
        assert!(build.summary.contains("E0425"));

        let test = classify_failure(
            "test result: FAILED. 1 passed; 2 failed\nfailures:\n  adds_numbers",
            Some("cargo test"),
            Some(101),
        );
        assert_eq!(test.category, FailureCategory::Test);
        assert!(test.summary.contains("test result: FAILED"));

        let missing = classify_failure("bash: cargo: command not found", None, Some(127));
        assert_eq!(missing.category, FailureCategory::MissingDependency);

        let timeout = classify_failure("command timed out after 1000 ms", None, Some(-1));
        assert_eq!(timeout.category, FailureCategory::Timeout);

        let unknown = classify_failure("something odd happened", None, Some(1));
        assert_eq!(unknown.category, FailureCategory::Unknown);
        assert_eq!(unknown.summary, "something odd happened");
    }

    #[test]
    fn classifies_lint_and_provider_failures() {
        let lint = classify_failure(
            "warning: unused variable: `x`\n  --> src/lib.rs:1:9\n  = note: `#[warn(unused_variables)]`\nhelp: if this is intentional, prefix it with an underscore\nerror: could not compile `demo`",
            Some("cargo clippy -- -D warnings"),
            Some(101),
        );
        assert_eq!(lint.category, FailureCategory::Build);
        let clippy = classify_failure(
            "error: `clippy::needless_return` was triggered by this lint\nwould reformat src/main.rs",
            Some("cargo clippy -- -D warnings"),
            Some(101),
        );
        assert_eq!(clippy.category, FailureCategory::Lint);
        assert!(clippy.summary.contains("clippy::needless_return"));
        let fmt = classify_failure(
            "Diff in src/main.rs:1:\nwould reformat src/main.rs",
            Some("cargo fmt --all -- --check"),
            Some(1),
        );
        assert_eq!(fmt.category, FailureCategory::Lint);
        assert!(fmt.summary.contains("would reformat"));
        let eslint = classify_failure(
            "src/app.ts\n  1:1  error  no-unused-vars  'x' is defined but never used",
            Some("npx eslint src"),
            Some(1),
        );
        assert_eq!(eslint.category, FailureCategory::Lint);
        assert_eq!(eslint.category.as_str(), "lint");

        let provider = classify_failure(
            "provider error: 429 rate_limit_error: rate limit exceeded, retry after 60s",
            None,
            None,
        );
        assert_eq!(provider.category, FailureCategory::Provider);
        assert_eq!(provider.category.as_str(), "provider");
        assert!(provider.summary.contains("rate limit"));
        let context = classify_failure(
            "prompt is too long: 210000 tokens > 200000 maximum context length",
            None,
            None,
        );
        assert_eq!(context.category, FailureCategory::Provider);
        let overloaded =
            classify_failure("overloaded_error: upstream service overloaded", None, None);
        assert_eq!(overloaded.category, FailureCategory::Provider);
    }

    #[test]
    fn triage_line_formats_category_and_summary() {
        let triage = classify_failure("permission denied: /root", None, Some(1));
        assert!(triage_line(&triage).starts_with("[failure triage] permission:"));
    }
}
