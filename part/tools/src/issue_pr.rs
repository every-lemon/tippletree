use std::path::Path;
use std::process::Command;

use serde::{Deserialize, Serialize};
use tipple_config::IssuePrConfig;

use crate::issues::{IssueDetail, IssueSummary};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuePrOptions {
    pub plan: bool,
    pub test_command: Option<String>,
    pub draft: bool,
    pub labels: Vec<String>,
    pub branch_prefix: String,
    pub issue_ref: Option<String>,
}

impl Default for IssuePrOptions {
    fn default() -> Self {
        Self {
            plan: true,
            test_command: None,
            draft: false,
            labels: Vec::new(),
            branch_prefix: "tipple/".to_string(),
            issue_ref: None,
        }
    }
}

impl IssuePrOptions {
    pub fn from_config(config: &IssuePrConfig) -> Self {
        Self {
            plan: config.plan,
            test_command: config.test_command.clone(),
            draft: config.draft,
            labels: config.labels.clone(),
            branch_prefix: config.branch_prefix.clone(),
            issue_ref: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestOutcome {
    pub command: String,
    pub success: bool,
    pub code: Option<i32>,
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuePlan {
    pub issue: String,
    pub title: String,
    pub summary: String,
    pub steps: Vec<String>,
}

pub fn issue_reference(issue: &IssueSummary) -> String {
    match (&issue.number, issue.provider.as_str()) {
        (Some(number), "linear") => format!("#{number}"),
        (Some(number), _) => format!("#{number}"),
        (None, _) => issue.id.clone(),
    }
}

pub fn choose_issue<'a>(
    issues: &'a [IssueSummary],
    label: Option<&str>,
) -> Option<&'a IssueSummary> {
    let wanted = label.map(|value| value.trim().to_lowercase());
    issues
        .iter()
        .filter(|issue| match &wanted {
            Some(label) if !label.is_empty() => issue
                .labels
                .iter()
                .any(|item| item.to_lowercase() == *label),
            _ => true,
        })
        .min_by_key(|issue| (issue.number.unwrap_or(u64::MAX), issue.title.clone()))
}

pub fn build_plan_prompt(issue: &IssueDetail) -> String {
    let mut prompt = String::new();
    prompt.push_str("Plan an implementation for this issue. Do not edit files yet.\n\n");
    prompt.push_str(&format!(
        "Issue {}: {}\n",
        issue_reference(&issue.issue),
        issue.issue.title
    ));
    if !issue.issue.labels.is_empty() {
        prompt.push_str(&format!("Labels: {}\n", issue.issue.labels.join(", ")));
    }
    if let Some(url) = &issue.issue.url {
        prompt.push_str(&format!("URL: {url}\n"));
    }
    prompt.push_str("\nDescription:\n");
    let body = issue.body.trim();
    if body.is_empty() {
        prompt.push_str("(no description)\n");
    } else {
        prompt.push_str(body);
        prompt.push('\n');
    }
    if !issue.comments.is_empty() {
        prompt.push_str("\nComments:\n");
        for comment in issue.comments.iter().take(10) {
            let author = comment.author.as_deref().unwrap_or("someone");
            prompt.push_str(&format!("- {author}: {}\n", comment.body.trim()));
        }
    }
    prompt.push_str(
        "\nRead the relevant code, then reply with:\n1. a one-paragraph summary of the change,\n2. numbered implementation steps naming files,\n3. the tests or checks that should pass.\n",
    );
    prompt
}

pub fn build_implementation_prompt(issue: &IssueDetail, plan: &str) -> String {
    let mut prompt = String::new();
    prompt.push_str(&format!(
        "Implement issue {}: {}\n\n",
        issue_reference(&issue.issue),
        issue.issue.title
    ));
    let body = issue.body.trim();
    if !body.is_empty() {
        prompt.push_str("Issue description:\n");
        prompt.push_str(body);
        prompt.push_str("\n\n");
    }
    let plan = plan.trim();
    if !plan.is_empty() {
        prompt.push_str("Plan:\n");
        prompt.push_str(plan);
        prompt.push_str("\n\n");
    }
    prompt.push_str(
        "Make the smallest change that resolves the issue, keep to the repository's conventions, and leave the workspace ready for a pull request.\n",
    );
    prompt
}

pub fn parse_plan(issue: &IssueDetail, plan_text: &str) -> IssuePlan {
    let trimmed = plan_text.trim();
    let mut summary = String::new();
    let mut steps = Vec::new();
    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match step_text(line) {
            Some(step) => steps.push(step.to_string()),
            None if summary.is_empty() => summary.push_str(line),
            None => {}
        }
    }
    IssuePlan {
        issue: issue_reference(&issue.issue),
        title: issue.issue.title.clone(),
        summary,
        steps,
    }
}

fn step_text(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed
        .strip_prefix("- ")
        .or_else(|| trimmed.strip_prefix("* "))
    {
        let rest = rest.trim();
        return if rest.is_empty() { None } else { Some(rest) };
    }
    let digits = trimmed.chars().take_while(|ch| ch.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let rest = &trimmed[digits..];
    let rest = rest
        .strip_prefix(". ")
        .or_else(|| rest.strip_prefix(") "))
        .or_else(|| rest.strip_prefix('.'))?;
    let rest = rest.trim();
    if rest.is_empty() {
        None
    } else {
        Some(rest)
    }
}

pub fn build_pr_title(issue: &IssueSummary) -> String {
    let reference = issue_reference(issue);
    let title = issue.title.trim();
    let title: String = if title.is_empty() {
        format!("Resolve {reference}")
    } else {
        title.to_string()
    };
    format!("{title} ({reference})")
}

pub fn build_pr_body(issue: &IssueDetail, plan: &IssuePlan, test: Option<&TestOutcome>) -> String {
    let reference = issue_reference(&issue.issue);
    let mut body = String::new();
    body.push_str("## Summary\n\n");
    if !plan.summary.is_empty() {
        body.push_str(&plan.summary);
        body.push_str("\n\n");
    } else {
        body.push_str(&format!("Resolves {reference}: {}\n\n", issue.issue.title));
    }
    if !plan.steps.is_empty() {
        body.push_str("## Changes\n\n");
        for step in &plan.steps {
            body.push_str(&format!("- {step}\n"));
        }
        body.push('\n');
    }
    body.push_str("## Verification\n\n");
    match test {
        Some(test) if test.success => {
            body.push_str(&format!("- `{}` passed\n", test.command));
        }
        Some(test) => {
            body.push_str(&format!(
                "- `{}` failed (exit {})\n",
                test.command,
                test.code.unwrap_or(-1)
            ));
        }
        None => body.push_str("- not run\n"),
    }
    body.push('\n');
    body.push_str(&format!("Closes {reference}\n"));
    body
}

pub fn run_test_command(dir: &Path, command: &str) -> TestOutcome {
    let output = Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(dir)
        .output();
    match output {
        Ok(output) => {
            let mut combined = String::from_utf8_lossy(&output.stdout).into_owned();
            combined.push_str(&String::from_utf8_lossy(&output.stderr));
            TestOutcome {
                command: command.to_string(),
                success: output.status.success(),
                code: output.status.code(),
                output: tail_lines(&combined, 40),
            }
        }
        Err(err) => TestOutcome {
            command: command.to_string(),
            success: false,
            code: None,
            output: format!("failed to run `{command}`: {err}"),
        },
    }
}

fn tail_lines(text: &str, limit: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() <= limit {
        return text.trim_end().to_string();
    }
    lines[lines.len() - limit..].join("\n")
}

pub fn format_test_outcome(test: &TestOutcome) -> String {
    format!(
        "tests `{}`: {} (exit {})\n{}",
        test.command,
        if test.success { "passed" } else { "failed" },
        test.code.unwrap_or(-1),
        test.output
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issues::IssueComment;

    fn issue(number: u64, title: &str, labels: &[&str]) -> IssueSummary {
        IssueSummary {
            id: number.to_string(),
            number: Some(number),
            title: title.to_string(),
            state: "open".to_string(),
            author: Some("ada".to_string()),
            labels: labels.iter().map(|label| label.to_string()).collect(),
            assignees: Vec::new(),
            url: Some(format!(
                "https://github.com/tipplelabs/tippleagent/issues/{number}"
            )),
            updated_at: None,
            provider: "github".to_string(),
        }
    }

    fn detail(number: u64, title: &str) -> IssueDetail {
        IssueDetail {
            issue: issue(number, title, &["bug"]),
            body: "Parser crashes on empty input.".to_string(),
            comments: vec![IssueComment {
                author: Some("grace".to_string()),
                body: "Reproduces with `tipple run \"\"`.".to_string(),
                created_at: None,
            }],
        }
    }

    #[test]
    fn picks_the_lowest_numbered_issue_and_filters_by_label() {
        let issues = vec![
            issue(7, "Second", &["bug"]),
            issue(3, "First", &["enhancement"]),
            issue(5, "Third", &["bug", "help wanted"]),
        ];
        let picked = choose_issue(&issues, None).unwrap();
        assert_eq!(picked.number, Some(3));
        let filtered = choose_issue(&issues, Some("Bug")).unwrap();
        assert_eq!(filtered.number, Some(5));
        assert!(choose_issue(&issues, Some("docs")).is_none());
    }

    #[test]
    fn plan_prompt_includes_issue_body_and_comments() {
        let prompt = build_plan_prompt(&detail(42, "Crash on empty input"));
        assert!(prompt.contains("Issue #42: Crash on empty input"));
        assert!(prompt.contains("Parser crashes on empty input."));
        assert!(prompt.contains("- grace: Reproduces with `tipple run \"\"`."));
        assert!(prompt.contains("Do not edit files yet"));
    }

    #[test]
    fn parses_numbered_steps_from_agent_plan() {
        let plan = parse_plan(
            &detail(42, "Crash on empty input"),
            "Guard the parser entry point.\n1. Add an empty-input check in part/core/src/parser.rs.\n2. Add a regression test.\n3. Run cargo test.\n",
        );
        assert_eq!(plan.issue, "#42");
        assert_eq!(plan.summary, "Guard the parser entry point.");
        assert_eq!(plan.steps.len(), 3);
        assert_eq!(
            plan.steps[0],
            "Add an empty-input check in part/core/src/parser.rs."
        );
        let bullet = parse_plan(
            &detail(42, "Crash on empty input"),
            "Summary line\n- step one\n* step two\n",
        );
        assert_eq!(
            bullet.steps,
            vec!["step one".to_string(), "step two".to_string()]
        );
    }

    #[test]
    fn implementation_prompt_carries_plan_and_description() {
        let prompt = build_implementation_prompt(
            &detail(42, "Crash on empty input"),
            "1. Add a guard in parser.rs",
        );
        assert!(prompt.contains("Implement issue #42: Crash on empty input"));
        assert!(prompt.contains("Parser crashes on empty input."));
        assert!(prompt.contains("1. Add a guard in parser.rs"));
    }

    #[test]
    fn pr_title_and_body_reference_the_issue() {
        let detail = detail(42, "Crash on empty input");
        let plan = parse_plan(&detail, "Guard the parser.\n1. Add a guard\n");
        let title = build_pr_title(&detail.issue);
        assert_eq!(title, "Crash on empty input (#42)");
        let test = TestOutcome {
            command: "cargo test -p tipple-core".to_string(),
            success: true,
            code: Some(0),
            output: String::new(),
        };
        let body = build_pr_body(&detail, &plan, Some(&test));
        assert!(body.contains("## Summary\n\nGuard the parser."));
        assert!(body.contains("## Changes\n\n- Add a guard"));
        assert!(body.contains("- `cargo test -p tipple-core` passed"));
        assert!(body.contains("Closes #42"));
        let skipped = build_pr_body(&detail, &plan, None);
        assert!(skipped.contains("- not run"));
    }

    #[test]
    fn runs_test_commands_and_captures_the_tail() {
        let dir = std::env::temp_dir().join(format!("tipple-issue-pr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let ok = run_test_command(&dir, "echo smoke && exit 0");
        assert!(ok.success);
        assert_eq!(ok.code, Some(0));
        assert!(ok.output.contains("smoke"));
        let failed = run_test_command(&dir, "echo boom >&2 && exit 3");
        assert!(!failed.success);
        assert_eq!(failed.code, Some(3));
        assert!(failed.output.contains("boom"));
        assert!(format_test_outcome(&failed).contains("failed (exit 3)"));
    }
}
