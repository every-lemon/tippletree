use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::git_ops;

pub const DEFAULT_GITHUB_API: &str = "https://api.github.com";
pub const DEFAULT_LINEAR_ENDPOINT: &str = "https://api.linear.app/graphql";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueSummary {
    pub id: String,
    pub number: Option<u64>,
    pub title: String,
    pub state: String,
    pub author: Option<String>,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub url: Option<String>,
    pub updated_at: Option<String>,
    pub provider: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueComment {
    pub author: Option<String>,
    pub body: String,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueDetail {
    pub issue: IssueSummary,
    pub body: String,
    pub comments: Vec<IssueComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IssueTrackerOptions {
    pub provider: String,
    pub repo: Option<String>,
    pub github_token: Option<String>,
    pub github_api: Option<String>,
    pub linear_api_key: Option<String>,
    pub linear_team_id: Option<String>,
    pub linear_endpoint: Option<String>,
    pub labels: Vec<String>,
    pub state: Option<String>,
}

impl Default for IssueTrackerOptions {
    fn default() -> Self {
        Self {
            provider: "github".to_string(),
            repo: None,
            github_token: None,
            github_api: None,
            linear_api_key: None,
            linear_team_id: None,
            linear_endpoint: None,
            labels: Vec::new(),
            state: None,
        }
    }
}

impl IssueTrackerOptions {
    pub fn from_config(config: &tipple_config::IssuesConfig) -> Self {
        Self {
            provider: config.provider.clone(),
            repo: config.repo.clone(),
            github_token: config.github_token.clone(),
            github_api: config.github_api.clone(),
            linear_api_key: config.linear_api_key.clone(),
            linear_team_id: config.linear_team_id.clone(),
            linear_endpoint: config.linear_endpoint.clone(),
            labels: config.labels.clone(),
            state: None,
        }
    }
}

fn env_first(names: &[&str]) -> Option<String> {
    for name in names {
        if let Ok(value) = std::env::var(name) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn github_token(options: &IssueTrackerOptions) -> Option<String> {
    options
        .github_token
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| env_first(&["GITHUB_TOKEN", "GH_TOKEN"]))
}

fn linear_key(options: &IssueTrackerOptions) -> Option<String> {
    options
        .linear_api_key
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| env_first(&["LINEAR_API_KEY"]))
}

fn github_api(options: &IssueTrackerOptions) -> String {
    options
        .github_api
        .clone()
        .or_else(|| env_first(&["GITHUB_API_URL", "TIPPLETREE_GITHUB_API"]))
        .unwrap_or_else(|| DEFAULT_GITHUB_API.to_string())
        .trim_end_matches('/')
        .to_string()
}

fn linear_endpoint(options: &IssueTrackerOptions) -> String {
    options
        .linear_endpoint
        .clone()
        .or_else(|| env_first(&["LINEAR_ENDPOINT", "TIPPLETREE_LINEAR_ENDPOINT"]))
        .unwrap_or_else(|| DEFAULT_LINEAR_ENDPOINT.to_string())
}

fn repo_from_remote(cwd: &Path) -> Option<String> {
    let remote = git_ops::run_git(cwd, &["remote", "get-url", "origin"]).ok()?;
    let url = remote.trim();
    let rest = if let Some(rest) = url.strip_prefix("git@github.com:") {
        rest
    } else if let Some(rest) = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("http://github.com/"))
    {
        rest
    } else {
        return None;
    };
    let repo = rest.trim_end_matches(".git").trim_end_matches('/');
    (repo.matches('/').count() == 1 && !repo.starts_with('/')).then(|| repo.to_string())
}

fn resolve_repo(cwd: &Path, options: &IssueTrackerOptions) -> Result<String, String> {
    options
        .repo
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| repo_from_remote(cwd))
        .ok_or_else(|| {
            "no GitHub repository configured: pass --repo owner/name or add a GitHub origin remote"
                .to_string()
        })
}

fn gh_program() -> String {
    std::env::var("TIPPLETREE_GH_BIN")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "gh".to_string())
}

fn gh(cwd: &Path, args: &[&str]) -> Result<(bool, String, String), String> {
    let program = gh_program();
    let output = Command::new(&program)
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|err| format!("{program} failed to start: {err}"))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).trim().to_string(),
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
}

fn gh_authenticated(cwd: &Path) -> bool {
    matches!(gh(cwd, &["auth", "status"]), Ok((true, _, _)))
}

fn gh_ok(cwd: &Path, args: &[&str]) -> Result<String, String> {
    match gh(cwd, args)? {
        (true, stdout, _) => Ok(stdout),
        (false, stdout, stderr) => Err(if stderr.is_empty() { stdout } else { stderr }),
    }
}

async fn http_request(
    method: reqwest::Method,
    url: &str,
    headers: Vec<(&str, String)>,
    body: Option<Value>,
) -> Result<Value, String> {
    let client = reqwest::Client::new();
    let mut builder = client.request(method, url).timeout(Duration::from_secs(20));
    for (name, value) in headers {
        builder = builder.header(name, value);
    }
    if let Some(body) = body {
        builder = builder.json(&body);
    }
    let response = tokio::time::timeout(Duration::from_secs(25), builder.send())
        .await
        .map_err(|_| "request timed out".to_string())?
        .map_err(|err| format!("request failed: {err}"))?;
    let status = response.status();
    let text = response
        .text()
        .await
        .map_err(|err| format!("cannot read response: {err}"))?;
    if !status.is_success() {
        return Err(format!(
            "request failed with status {}: {}",
            status.as_u16(),
            text.trim()
        ));
    }
    if text.trim().is_empty() {
        Ok(json!({}))
    } else {
        serde_json::from_str(&text).map_err(|err| format!("invalid json response: {err}"))
    }
}

fn github_headers(token: &str) -> Vec<(&'static str, String)> {
    vec![
        ("Authorization", format!("Bearer {token}")),
        ("Accept", "application/vnd.github+json".to_string()),
        ("User-Agent", "tippletree".to_string()),
    ]
}

fn github_summary_from_json(value: &Value) -> Option<IssueSummary> {
    let number = value.get("number").and_then(Value::as_u64);
    let id = number
        .map(|n| n.to_string())
        .or_else(|| value.get("id").and_then(Value::as_str).map(str::to_string))?;
    let labels = value
        .get("labels")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|label| {
                    label
                        .get("name")
                        .and_then(Value::as_str)
                        .or_else(|| label.as_str())
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let assignees = value
        .get("assignees")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|user| {
                    user.get("login")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let author = value
        .pointer("/user/login")
        .or_else(|| value.pointer("/author/login"))
        .and_then(Value::as_str)
        .map(str::to_string);
    Some(IssueSummary {
        id,
        number,
        title: value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        state: value
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("open")
            .to_string(),
        author,
        labels,
        assignees,
        url: value
            .get("html_url")
            .or_else(|| value.get("url"))
            .and_then(Value::as_str)
            .map(str::to_string),
        updated_at: value
            .get("updated_at")
            .or_else(|| value.get("updatedAt"))
            .and_then(Value::as_str)
            .map(str::to_string),
        provider: "github".to_string(),
    })
}

fn github_summary_from_gh(value: &Value) -> Option<IssueSummary> {
    let number = value.get("number").and_then(Value::as_u64);
    let labels = value
        .get("labels")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|label| {
                    label
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let assignees = value
        .get("assignees")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|user| {
                    user.get("login")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let author = value
        .pointer("/author/login")
        .and_then(Value::as_str)
        .map(str::to_string);
    Some(IssueSummary {
        id: number.map(|n| n.to_string()).unwrap_or_default(),
        number,
        title: value
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        state: value
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or("OPEN")
            .to_ascii_lowercase(),
        author,
        labels,
        assignees,
        url: value.get("url").and_then(Value::as_str).map(str::to_string),
        updated_at: value
            .get("updatedAt")
            .and_then(Value::as_str)
            .map(str::to_string),
        provider: "github".to_string(),
    })
}

fn normalized_state(options: &IssueTrackerOptions) -> String {
    options
        .state
        .clone()
        .map(|value| value.trim().to_ascii_lowercase())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "open".to_string())
}

fn normalize_issue_id(id: &str) -> String {
    id.trim().trim_start_matches('#').to_string()
}

fn github_number(id: &str) -> Result<String, String> {
    let number = normalize_issue_id(id);
    if number.is_empty() || !number.chars().all(|ch| ch.is_ascii_digit()) {
        return Err(format!("invalid GitHub issue number `{id}`"));
    }
    Ok(number)
}

pub fn format_issue_list(issues: &[IssueSummary]) -> String {
    if issues.is_empty() {
        return "no issues found\n".to_string();
    }
    let mut out = String::new();
    for issue in issues {
        let id = issue
            .number
            .map(|n| format!("#{n}"))
            .unwrap_or_else(|| issue.id.clone());
        let labels = if issue.labels.is_empty() {
            String::new()
        } else {
            format!(" [{}]", issue.labels.join(", "))
        };
        out.push_str(&format!(
            "{id} {} ({}){labels} {}\n",
            issue.title,
            issue.state,
            issue.url.clone().unwrap_or_default()
        ));
    }
    out
}

pub fn format_issue_detail(detail: &IssueDetail) -> String {
    let issue = &detail.issue;
    let id = issue
        .number
        .map(|n| format!("#{n}"))
        .unwrap_or_else(|| issue.id.clone());
    let mut out = String::new();
    out.push_str(&format!("{id} {}\n", issue.title));
    out.push_str(&format!("state: {}\n", issue.state));
    if let Some(author) = &issue.author {
        out.push_str(&format!("author: {author}\n"));
    }
    if !issue.labels.is_empty() {
        out.push_str(&format!("labels: {}\n", issue.labels.join(", ")));
    }
    if !issue.assignees.is_empty() {
        out.push_str(&format!("assignees: {}\n", issue.assignees.join(", ")));
    }
    if let Some(url) = &issue.url {
        out.push_str(&format!("url: {url}\n"));
    }
    if !detail.body.trim().is_empty() {
        out.push_str(&format!("\n{}\n", detail.body.trim()));
    }
    if !detail.comments.is_empty() {
        out.push_str("\ncomments:\n");
        for comment in &detail.comments {
            let author = comment
                .author
                .clone()
                .unwrap_or_else(|| "ghost".to_string());
            out.push_str(&format!("- {author}: {}\n", comment.body.trim()));
        }
    }
    out
}

fn require_provider(options: &IssueTrackerOptions) -> String {
    let provider = options.provider.trim().to_ascii_lowercase();
    if provider.is_empty() {
        "github".to_string()
    } else {
        provider
    }
}

pub async fn list_issues(
    cwd: &Path,
    query: Option<&str>,
    options: &IssueTrackerOptions,
) -> Result<Vec<IssueSummary>, String> {
    match require_provider(options).as_str() {
        "linear" => linear_list(query, options).await,
        "github" => github_list(cwd, query, options).await,
        other => Err(format!("unknown issue tracker provider: {other}")),
    }
}

async fn github_list(
    cwd: &Path,
    query: Option<&str>,
    options: &IssueTrackerOptions,
) -> Result<Vec<IssueSummary>, String> {
    let repo = resolve_repo(cwd, options)?;
    let state = normalized_state(options);
    let query = query.map(str::trim).filter(|value| !value.is_empty());
    if gh_authenticated(cwd) {
        let mut args = vec![
            "issue".to_string(),
            "list".to_string(),
            "--repo".to_string(),
            repo.clone(),
            "--state".to_string(),
            state,
            "--limit".to_string(),
            "30".to_string(),
            "--json".to_string(),
            "number,title,state,author,labels,assignees,url,updatedAt".to_string(),
        ];
        if let Some(query) = query {
            args.push("--search".to_string());
            args.push(query.to_string());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let output = gh_ok(cwd, &refs)?;
        let value: Value =
            serde_json::from_str(&output).map_err(|err| format!("invalid gh json: {err}"))?;
        return Ok(value
            .as_array()
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|item| github_summary_from_gh(&item))
            .collect());
    }
    let Some(token) = github_token(options) else {
        return Err(missing_github_auth());
    };
    let api = github_api(options);
    let headers = github_headers(&token);
    let value = match query {
        Some(query) => {
            let q = format!("repo:{repo} is:issue {query}");
            let url = format!("{api}/search/issues?q={}", encode_query(&q));
            http_request(reqwest::Method::GET, &url, headers, None).await?
        }
        None => {
            let url = format!("{api}/repos/{repo}/issues?state={state}&per_page=30");
            http_request(reqwest::Method::GET, &url, headers, None).await?
        }
    };
    let items = value
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .or_else(|| value.as_array().cloned())
        .unwrap_or_default();
    Ok(items
        .into_iter()
        .filter(|item| item.get("pull_request").is_none())
        .filter_map(|item| github_summary_from_json(&item))
        .collect())
}

fn encode_query(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn missing_github_auth() -> String {
    "GitHub is not authenticated: run `gh auth login`, or set GITHUB_TOKEN (or `[issues] github_token`) for REST API access".to_string()
}

pub async fn get_issue(
    cwd: &Path,
    id: &str,
    options: &IssueTrackerOptions,
) -> Result<IssueDetail, String> {
    match require_provider(options).as_str() {
        "linear" => linear_show(id, options).await,
        "github" => github_show(cwd, id, options).await,
        other => Err(format!("unknown issue tracker provider: {other}")),
    }
}

async fn github_show(
    cwd: &Path,
    id: &str,
    options: &IssueTrackerOptions,
) -> Result<IssueDetail, String> {
    let repo = resolve_repo(cwd, options)?;
    let number = github_number(id)?;
    if gh_authenticated(cwd) {
        let output = gh_ok(
            cwd,
            &[
                "issue",
                "view",
                &number,
                "--repo",
                &repo,
                "--json",
                "number,title,body,state,author,labels,assignees,url,updatedAt,comments",
            ],
        )?;
        let value: Value =
            serde_json::from_str(&output).map_err(|err| format!("invalid gh json: {err}"))?;
        let summary = github_summary_from_gh(&value)
            .ok_or_else(|| "gh returned an issue without a number".to_string())?;
        let comments = value
            .get("comments")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|comment| IssueComment {
                        author: comment
                            .pointer("/author/login")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                        body: comment
                            .get("body")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                        created_at: comment
                            .get("createdAt")
                            .and_then(Value::as_str)
                            .map(str::to_string),
                    })
                    .collect()
            })
            .unwrap_or_default();
        return Ok(IssueDetail {
            issue: summary,
            body: value
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            comments,
        });
    }
    let Some(token) = github_token(options) else {
        return Err(missing_github_auth());
    };
    let api = github_api(options);
    let issue = http_request(
        reqwest::Method::GET,
        &format!("{api}/repos/{repo}/issues/{number}"),
        github_headers(&token),
        None,
    )
    .await?;
    let comments_value = http_request(
        reqwest::Method::GET,
        &format!("{api}/repos/{repo}/issues/{number}/comments?per_page=100"),
        github_headers(&token),
        None,
    )
    .await
    .unwrap_or_else(|_| json!([]));
    let summary = github_summary_from_json(&issue)
        .ok_or_else(|| "GitHub returned an issue without a number".to_string())?;
    let comments = comments_value
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|comment| IssueComment {
            author: comment
                .pointer("/user/login")
                .and_then(Value::as_str)
                .map(str::to_string),
            body: comment
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            created_at: comment
                .get("created_at")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
        .collect();
    Ok(IssueDetail {
        issue: summary,
        body: issue
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        comments,
    })
}

pub async fn create_issue(
    cwd: &Path,
    title: &str,
    body: &str,
    labels: &[String],
    options: &IssueTrackerOptions,
) -> Result<IssueSummary, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("issue title must not be empty".to_string());
    }
    match require_provider(options).as_str() {
        "linear" => linear_create(title, body, options).await,
        "github" => github_create(cwd, title, body, labels, options).await,
        other => Err(format!("unknown issue tracker provider: {other}")),
    }
}

async fn github_create(
    cwd: &Path,
    title: &str,
    body: &str,
    labels: &[String],
    options: &IssueTrackerOptions,
) -> Result<IssueSummary, String> {
    let repo = resolve_repo(cwd, options)?;
    let mut all_labels: Vec<String> = options.labels.clone();
    for label in labels {
        let label = label.trim().to_string();
        if !label.is_empty() && !all_labels.contains(&label) {
            all_labels.push(label);
        }
    }
    if gh_authenticated(cwd) {
        let mut args: Vec<String> = vec![
            "issue".to_string(),
            "create".to_string(),
            "--repo".to_string(),
            repo.clone(),
            "--title".to_string(),
            title.to_string(),
            "--body".to_string(),
            body.to_string(),
        ];
        for label in &all_labels {
            args.push("--label".to_string());
            args.push(label.clone());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let url = gh_ok(cwd, &refs)?;
        let number = url
            .trim()
            .rsplit('/')
            .next()
            .and_then(|tail| tail.parse::<u64>().ok());
        return Ok(IssueSummary {
            id: number.map(|n| n.to_string()).unwrap_or_default(),
            number,
            title: title.to_string(),
            state: "open".to_string(),
            author: None,
            labels: all_labels,
            assignees: Vec::new(),
            url: Some(url.trim().to_string()),
            updated_at: None,
            provider: "github".to_string(),
        });
    }
    let Some(token) = github_token(options) else {
        return Err(missing_github_auth());
    };
    let api = github_api(options);
    let value = http_request(
        reqwest::Method::POST,
        &format!("{api}/repos/{repo}/issues"),
        github_headers(&token),
        Some(json!({"title": title, "body": body, "labels": all_labels})),
    )
    .await?;
    github_summary_from_json(&value)
        .ok_or_else(|| "GitHub returned an issue without a number".to_string())
}

pub async fn comment_issue(
    cwd: &Path,
    id: &str,
    body: &str,
    options: &IssueTrackerOptions,
) -> Result<String, String> {
    let body = body.trim();
    if body.is_empty() {
        return Err("comment body must not be empty".to_string());
    }
    match require_provider(options).as_str() {
        "linear" => linear_comment(id, body, options).await,
        "github" => github_comment(cwd, id, body, options).await,
        other => Err(format!("unknown issue tracker provider: {other}")),
    }
}

async fn github_comment(
    cwd: &Path,
    id: &str,
    body: &str,
    options: &IssueTrackerOptions,
) -> Result<String, String> {
    let repo = resolve_repo(cwd, options)?;
    let number = github_number(id)?;
    if gh_authenticated(cwd) {
        gh_ok(
            cwd,
            &["issue", "comment", &number, "--repo", &repo, "--body", body],
        )?;
        return Ok(format!("commented on issue #{number}"));
    }
    let Some(token) = github_token(options) else {
        return Err(missing_github_auth());
    };
    let api = github_api(options);
    http_request(
        reqwest::Method::POST,
        &format!("{api}/repos/{repo}/issues/{number}/comments"),
        github_headers(&token),
        Some(json!({"body": body})),
    )
    .await?;
    Ok(format!("commented on issue #{number}"))
}

pub async fn close_issue(
    cwd: &Path,
    id: &str,
    options: &IssueTrackerOptions,
) -> Result<String, String> {
    match require_provider(options).as_str() {
        "linear" => linear_close(id, options).await,
        "github" => github_close(cwd, id, options).await,
        other => Err(format!("unknown issue tracker provider: {other}")),
    }
}

async fn github_close(
    cwd: &Path,
    id: &str,
    options: &IssueTrackerOptions,
) -> Result<String, String> {
    let repo = resolve_repo(cwd, options)?;
    let number = github_number(id)?;
    if gh_authenticated(cwd) {
        gh_ok(cwd, &["issue", "close", &number, "--repo", &repo])?;
        return Ok(format!("closed issue #{number}"));
    }
    let Some(token) = github_token(options) else {
        return Err(missing_github_auth());
    };
    let api = github_api(options);
    http_request(
        reqwest::Method::PATCH,
        &format!("{api}/repos/{repo}/issues/{number}"),
        github_headers(&token),
        Some(json!({"state": "closed"})),
    )
    .await?;
    Ok(format!("closed issue #{number}"))
}

pub async fn label_issue(
    cwd: &Path,
    id: &str,
    labels: &[String],
    options: &IssueTrackerOptions,
) -> Result<String, String> {
    if require_provider(options) == "linear" {
        return Err("labels for Linear issues are managed in Linear's workflows".to_string());
    }
    let repo = resolve_repo(cwd, options)?;
    let number = github_number(id)?;
    let labels: Vec<String> = labels
        .iter()
        .map(|label| label.trim().to_string())
        .filter(|label| !label.is_empty())
        .collect();
    if labels.is_empty() {
        return Err("at least one label is required".to_string());
    }
    if gh_authenticated(cwd) {
        let mut args: Vec<String> = vec![
            "issue".to_string(),
            "edit".to_string(),
            number.clone(),
            "--repo".to_string(),
            repo,
        ];
        for label in &labels {
            args.push("--add-label".to_string());
            args.push(label.clone());
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        gh_ok(cwd, &refs)?;
        return Ok(format!("added labels to issue #{number}"));
    }
    let Some(token) = github_token(options) else {
        return Err(missing_github_auth());
    };
    let api = github_api(options);
    http_request(
        reqwest::Method::POST,
        &format!("{api}/repos/{repo}/issues/{number}/labels"),
        github_headers(&token),
        Some(json!({"labels": labels})),
    )
    .await?;
    Ok(format!("added labels to issue #{number}"))
}

pub async fn assign_issue(
    cwd: &Path,
    id: &str,
    assignee: &str,
    options: &IssueTrackerOptions,
) -> Result<String, String> {
    if require_provider(options) == "linear" {
        return Err("assignees for Linear issues are managed in Linear's UI".to_string());
    }
    let repo = resolve_repo(cwd, options)?;
    let number = github_number(id)?;
    let assignee = assignee.trim().trim_start_matches('@');
    if assignee.is_empty() {
        return Err("assignee is required".to_string());
    }
    if gh_authenticated(cwd) {
        gh_ok(
            cwd,
            &[
                "issue",
                "edit",
                &number,
                "--repo",
                &repo,
                "--add-assignee",
                assignee,
            ],
        )?;
        return Ok(format!("assigned issue #{number} to {assignee}"));
    }
    let Some(token) = github_token(options) else {
        return Err(missing_github_auth());
    };
    let api = github_api(options);
    http_request(
        reqwest::Method::POST,
        &format!("{api}/repos/{repo}/issues/{number}/assignees"),
        github_headers(&token),
        Some(json!({"assignees": [assignee]})),
    )
    .await?;
    Ok(format!("assigned issue #{number} to {assignee}"))
}

async fn linear_graphql(
    query: &str,
    variables: Value,
    options: &IssueTrackerOptions,
) -> Result<Value, String> {
    let Some(key) = linear_key(options) else {
        return Err(
            "Linear is not authenticated: set LINEAR_API_KEY or `[issues] linear_api_key`"
                .to_string(),
        );
    };
    let endpoint = linear_endpoint(options);
    let value = http_request(
        reqwest::Method::POST,
        &endpoint,
        vec![
            ("Authorization", key),
            ("Content-Type", "application/json".to_string()),
        ],
        Some(json!({"query": query, "variables": variables})),
    )
    .await?;
    if let Some(errors) = value.get("errors").and_then(Value::as_array) {
        if let Some(first) = errors.first() {
            let message = first
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Linear API error");
            return Err(format!("Linear API error: {message}"));
        }
    }
    Ok(value)
}

fn linear_summary(node: &Value) -> IssueSummary {
    let labels = node
        .pointer("/labels/nodes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|label| {
                    label
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    let assignees = node
        .pointer("/assignee/name")
        .and_then(Value::as_str)
        .map(|name| vec![name.to_string()])
        .unwrap_or_default();
    let identifier = node
        .get("identifier")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    IssueSummary {
        id: identifier.clone(),
        number: None,
        title: node
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        state: node
            .pointer("/state/name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        author: node
            .pointer("/creator/name")
            .and_then(Value::as_str)
            .map(str::to_string),
        labels,
        assignees,
        url: node.get("url").and_then(Value::as_str).map(str::to_string),
        updated_at: node
            .get("updatedAt")
            .and_then(Value::as_str)
            .map(str::to_string),
        provider: "linear".to_string(),
    }
}

async fn linear_list(
    query: Option<&str>,
    options: &IssueTrackerOptions,
) -> Result<Vec<IssueSummary>, String> {
    let gql = "query Issues { issues(first: 30) { nodes { id identifier title description state { name } creator { name } assignee { name } labels { nodes { name } } url updatedAt } } }";
    let value = linear_graphql(gql, json!({}), options).await?;
    let nodes = value
        .pointer("/data/issues/nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let needle = query.map(|value| value.trim().to_ascii_lowercase());
    Ok(nodes
        .into_iter()
        .filter(|node| match &needle {
            Some(needle) if !needle.is_empty() => {
                let title = node
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let description = node
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                title.contains(needle) || description.contains(needle)
            }
            _ => true,
        })
        .map(|node| linear_summary(&node))
        .collect())
}

async fn linear_show(id: &str, options: &IssueTrackerOptions) -> Result<IssueDetail, String> {
    let id = id.trim();
    if id.is_empty() {
        return Err("issue identifier is required".to_string());
    }
    let gql = "query Issue($id: String!) { issue(id: $id) { id identifier title description state { name } creator { name } assignee { name } labels { nodes { name } } url updatedAt comments { nodes { body user { name } createdAt } } } }";
    let value = linear_graphql(gql, json!({"id": id}), options).await?;
    let node = value
        .pointer("/data/issue")
        .cloned()
        .ok_or_else(|| format!("Linear issue `{id}` was not found"))?;
    let issue = linear_summary(&node);
    let comments = node
        .pointer("/comments/nodes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|comment| IssueComment {
                    author: comment
                        .pointer("/user/name")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                    body: comment
                        .get("body")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    created_at: comment
                        .get("createdAt")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(IssueDetail {
        issue,
        body: node
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        comments,
    })
}

async fn linear_create(
    title: &str,
    body: &str,
    options: &IssueTrackerOptions,
) -> Result<IssueSummary, String> {
    let Some(team) = options
        .linear_team_id
        .clone()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    else {
        return Err("Linear team is required: set `[issues] linear_team_id`".to_string());
    };
    let gql = "mutation IssueCreate($team: String!, $title: String!, $description: String!) { issueCreate(input: { teamId: $team, title: $title, description: $description }) { success issue { id identifier title state { name } url updatedAt } } }";
    let value = linear_graphql(
        gql,
        json!({"team": team, "title": title, "description": body}),
        options,
    )
    .await?;
    let node = value
        .pointer("/data/issueCreate/issue")
        .cloned()
        .ok_or_else(|| "Linear did not return the created issue".to_string())?;
    Ok(linear_summary(&node))
}

async fn linear_comment(
    id: &str,
    body: &str,
    options: &IssueTrackerOptions,
) -> Result<String, String> {
    let detail = linear_show(id, options).await?;
    let issue_uuid = linear_lookup_uuid(id, options).await?;
    let gql = "mutation CommentCreate($issueId: String!, $body: String!) { commentCreate(input: { issueId: $issueId, body: $body }) { success comment { id } } }";
    let value = linear_graphql(gql, json!({"issueId": issue_uuid, "body": body}), options).await?;
    let success = value
        .pointer("/data/commentCreate/success")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !success {
        return Err("Linear did not confirm the comment".to_string());
    }
    Ok(format!("commented on {}", detail.issue.id))
}

async fn linear_lookup_uuid(id: &str, options: &IssueTrackerOptions) -> Result<String, String> {
    let gql = "query IssueId($id: String!) { issue(id: $id) { id } }";
    let value = linear_graphql(gql, json!({"id": id.trim()}), options).await?;
    value
        .pointer("/data/issue/id")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("Linear issue `{id}` was not found"))
}

async fn linear_close(id: &str, options: &IssueTrackerOptions) -> Result<String, String> {
    let gql = "query IssueTeam($id: String!) { issue(id: $id) { id identifier team { id states { nodes { id name type } } } } }";
    let value = linear_graphql(gql, json!({"id": id.trim()}), options).await?;
    let issue = value
        .pointer("/data/issue")
        .cloned()
        .ok_or_else(|| format!("Linear issue `{id}` was not found"))?;
    let uuid = issue
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let identifier = issue
        .get("identifier")
        .and_then(Value::as_str)
        .unwrap_or(id)
        .to_string();
    let states = issue
        .pointer("/team/states/nodes")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let completed = states
        .iter()
        .find(|state| state.get("type").and_then(Value::as_str) == Some("completed"))
        .and_then(|state| state.get("id").and_then(Value::as_str).map(str::to_string))
        .ok_or_else(|| "Linear team has no completed workflow state".to_string())?;
    let mutation = "mutation IssueUpdate($id: String!, $stateId: String!) { issueUpdate(id: $id, input: { stateId: $stateId }) { success issue { id identifier state { name } } } }";
    let updated =
        linear_graphql(mutation, json!({"id": uuid, "stateId": completed}), options).await?;
    let success = updated
        .pointer("/data/issueUpdate/success")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !success {
        return Err("Linear did not confirm the issue update".to_string());
    }
    Ok(format!("closed issue {identifier}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    static DIRS: AtomicUsize = AtomicUsize::new(0);

    #[test]
    fn github_issue_numbers_must_be_digits() {
        assert_eq!(github_number("42").unwrap(), "42");
        assert_eq!(github_number("#42").unwrap(), "42");
        assert!(github_number("").is_err());
        assert!(github_number("#").is_err());
        assert!(github_number("-1").is_err());
        assert!(github_number("12abc").is_err());
        assert!(github_number("1/comments").is_err());
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
    }

    struct Fixture {
        root: PathBuf,
        repo: PathBuf,
        log: PathBuf,
        fixtures: PathBuf,
    }

    impl Fixture {
        fn new(auth: bool) -> Self {
            let id = DIRS.fetch_add(1, Ordering::SeqCst);
            let root =
                std::env::temp_dir().join(format!("tipple-issues-{}-{id}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let repo = root.join("repo");
            let fixtures = root.join("fixtures");
            std::fs::create_dir_all(&repo).unwrap();
            std::fs::create_dir_all(&fixtures).unwrap();
            let log = root.join("gh.log");
            let auth_exit = if auth { 0 } else { 1 };
            let script = root.join("gh");
            std::fs::write(
                &script,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$@\" >> \"$TIPPLETREE_GH_LOG\"\nif [ \"$1\" = \"auth\" ]; then exit {auth_exit}; fi\nargs=\"$*\"\ncase \"$args\" in\n  *\"issue list\"*) cat \"$TIPPLETREE_ISSUE_FIXTURES/list.json\" ;;\n  *\"issue view\"*) cat \"$TIPPLETREE_ISSUE_FIXTURES/view.json\" ;;\n  *\"issue create\"*) echo \"https://github.com/acme/demo/issues/42\" ;;\n  *\"issue comment\"*|*\"issue close\"*|*\"issue edit\"*) exit 0 ;;\n  *) echo \"unsupported gh call: $args\" >&2; exit 1 ;;\nesac\n"
                ),
            )
            .unwrap();
            let status = Command::new("chmod")
                .arg("+x")
                .arg(&script)
                .status()
                .unwrap();
            assert!(status.success());
            std::fs::write(
                fixtures.join("list.json"),
                r#"[{"number":7,"title":"Fix parser","state":"OPEN","author":{"login":"alice"},"labels":[{"name":"bug"}],"assignees":[],"url":"https://github.com/acme/demo/issues/7","updatedAt":"2027-01-01T00:00:00Z"}]"#,
            )
            .unwrap();
            std::fs::write(
                fixtures.join("view.json"),
                r#"{"number":7,"title":"Fix parser","body":"Parser crashes","state":"OPEN","author":{"login":"alice"},"labels":[{"name":"bug"}],"assignees":[],"url":"https://github.com/acme/demo/issues/7","updatedAt":"2027-01-01T00:00:00Z","comments":[{"author":{"login":"bob"},"body":"Looking","createdAt":"2027-01-01T01:00:00Z"}]}"#,
            )
            .unwrap();
            Self {
                root,
                repo,
                log,
                fixtures,
            }
        }

        fn options(&self) -> IssueTrackerOptions {
            IssueTrackerOptions {
                provider: "github".to_string(),
                repo: Some("acme/demo".to_string()),
                ..IssueTrackerOptions::default()
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn lock_env(fixture: &Fixture) -> std::sync::MutexGuard<'static, ()> {
        let guard = crate::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        std::env::set_var("TIPPLETREE_GH_BIN", fixture.root.join("gh"));
        std::env::set_var("TIPPLETREE_GH_LOG", &fixture.log);
        std::env::set_var("TIPPLETREE_ISSUE_FIXTURES", &fixture.fixtures);
        guard
    }

    struct FakeServer {
        endpoint: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl FakeServer {
        fn start(handler: Box<dyn Fn(&str) -> Value + Send + 'static>) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = listener.local_addr().unwrap();
            let requests = Arc::new(Mutex::new(Vec::new()));
            let recorded = requests.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { break };
                    let mut buffer = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let mut expected_length: Option<usize> = None;
                    loop {
                        let read = match stream.read(&mut chunk) {
                            Ok(0) => break,
                            Ok(read) => read,
                            Err(_) => break,
                        };
                        buffer.extend_from_slice(&chunk[..read]);
                        let text = String::from_utf8_lossy(&buffer).to_string();
                        if expected_length.is_none() {
                            if let Some(header_end) = text.find("\r\n\r\n") {
                                let headers = &text[..header_end];
                                let length = headers
                                    .lines()
                                    .find_map(|line| {
                                        line.to_ascii_lowercase()
                                            .strip_prefix("content-length:")
                                            .and_then(|value| value.trim().parse::<usize>().ok())
                                    })
                                    .unwrap_or(0);
                                expected_length = Some(header_end + 4 + length);
                            }
                        }
                        if let Some(expected) = expected_length {
                            if buffer.len() >= expected {
                                break;
                            }
                        }
                    }
                    let text = String::from_utf8_lossy(&buffer).to_string();
                    let body = text
                        .find("\r\n\r\n")
                        .map(|index| text[index + 4..].to_string())
                        .unwrap_or_default();
                    recorded
                        .lock()
                        .unwrap_or_else(|err| err.into_inner())
                        .push(body.clone());
                    let response = handler(&body);
                    let payload = response.to_string();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        payload.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(payload.as_bytes());
                    let _ = stream.flush();
                }
            });
            Self {
                endpoint: format!("http://{addr}"),
                requests,
            }
        }
    }

    #[test]
    fn github_gh_path_lists_shows_creates_comments_and_closes() {
        let fixture = Fixture::new(true);
        let _guard = lock_env(&fixture);
        let rt = runtime();
        let options = fixture.options();
        rt.block_on(async {
            let list = list_issues(&fixture.repo, None, &options).await.unwrap();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].number, Some(7));
            assert_eq!(list[0].labels, vec!["bug".to_string()]);
            let detail = get_issue(&fixture.repo, "7", &options).await.unwrap();
            assert_eq!(detail.body, "Parser crashes");
            assert_eq!(detail.comments.len(), 1);
            assert_eq!(detail.comments[0].author.as_deref(), Some("bob"));
            let created = create_issue(
                &fixture.repo,
                "New issue",
                "Body",
                &["enhancement".to_string()],
                &options,
            )
            .await
            .unwrap();
            assert_eq!(created.number, Some(42));
            assert_eq!(
                created.url.as_deref(),
                Some("https://github.com/acme/demo/issues/42")
            );
            let commented = comment_issue(&fixture.repo, "42", "hello", &options)
                .await
                .unwrap();
            assert!(commented.contains("#42"));
            let closed = close_issue(&fixture.repo, "42", &options).await.unwrap();
            assert!(closed.contains("closed issue #42"));
            let labelled = label_issue(&fixture.repo, "42", &["bug".to_string()], &options)
                .await
                .unwrap();
            assert!(labelled.contains("labels"));
            let assigned = assign_issue(&fixture.repo, "42", "alice", &options)
                .await
                .unwrap();
            assert!(assigned.contains("alice"));
        });
        let log = std::fs::read_to_string(&fixture.log).unwrap();
        assert!(log.contains("issue\nlist"));
        assert!(log.contains("issue\nview"));
        assert!(log.contains("issue\ncreate"));
        assert!(log.contains("issue\ncomment"));
        assert!(log.contains("issue\nclose"));
        assert!(log.contains("--add-label\nbug"));
        assert!(log.contains("--add-assignee\nalice"));
    }

    #[test]
    fn missing_auth_returns_friendly_error_for_github_and_linear() {
        let fixture = Fixture::new(false);
        let _guard = lock_env(&fixture);
        let rt = runtime();
        let options = fixture.options();
        rt.block_on(async {
            let error = list_issues(&fixture.repo, None, &options)
                .await
                .unwrap_err();
            assert!(error.contains("GitHub is not authenticated"));
            assert!(error.contains("gh auth login"));
            let linear = IssueTrackerOptions {
                provider: "linear".to_string(),
                ..IssueTrackerOptions::default()
            };
            let error = list_issues(&fixture.repo, None, &linear).await.unwrap_err();
            assert!(error.contains("Linear is not authenticated"));
            assert!(error.contains("LINEAR_API_KEY"));
        });
    }

    #[test]
    fn github_rest_api_is_used_when_gh_is_not_authenticated() {
        let fixture = Fixture::new(false);
        let _guard = lock_env(&fixture);
        let server = FakeServer::start(Box::new(|body| {
            if body.contains("\"title\"") {
                json!({"number": 9, "title": "REST issue", "state": "open", "html_url": "https://github.com/acme/demo/issues/9", "labels": [], "assignees": [], "user": {"login": "tester"}})
            } else {
                json!([{"number": 8, "title": "From REST", "state": "open", "html_url": "https://github.com/acme/demo/issues/8", "labels": [{"name": "bug"}], "assignees": [], "user": {"login": "tester"}}])
            }
        }));
        let rt = runtime();
        let options = IssueTrackerOptions {
            provider: "github".to_string(),
            repo: Some("acme/demo".to_string()),
            github_token: Some("test-token".to_string()),
            github_api: Some(server.endpoint.clone()),
            ..IssueTrackerOptions::default()
        };
        rt.block_on(async {
            let list = list_issues(&fixture.repo, None, &options).await.unwrap();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].number, Some(8));
            let created = create_issue(&fixture.repo, "REST issue", "Body", &[], &options)
                .await
                .unwrap();
            assert_eq!(created.number, Some(9));
        });
        let requests = server.requests.lock().unwrap();
        assert!(requests
            .iter()
            .any(|body| body.contains("\"title\":\"REST issue\"")));
    }

    #[test]
    fn linear_graphql_lists_shows_creates_comments_and_closes() {
        let fixture = Fixture::new(false);
        let _guard = lock_env(&fixture);
        let server = FakeServer::start(Box::new(|body| {
            if body.contains("commentCreate") {
                json!({"data": {"commentCreate": {"success": true, "comment": {"id": "c1"}}}})
            } else if body.contains("issueCreate") {
                json!({"data": {"issueCreate": {"success": true, "issue": {"id": "u9", "identifier": "ENG-9", "title": "New linear issue", "state": {"name": "Todo"}, "url": "https://linear.app/acme/issue/ENG-9", "updatedAt": "2027-01-01T00:00:00Z", "labels": {"nodes": []}, "assignee": null}}}})
            } else if body.contains("issueUpdate") {
                json!({"data": {"issueUpdate": {"success": true, "issue": {"id": "u1", "identifier": "ENG-1", "state": {"name": "Done"}}}}})
            } else if body.contains("states") {
                json!({"data": {"issue": {"id": "u1", "identifier": "ENG-1", "team": {"id": "t1", "states": {"nodes": [{"id": "s2", "name": "Done", "type": "completed"}, {"id": "s1", "name": "Todo", "type": "unstarted"}]}}}}})
            } else if body.contains("comments") {
                json!({"data": {"issue": {"id": "u1", "identifier": "ENG-1", "title": "Linear issue", "description": "Details", "state": {"name": "Todo"}, "creator": {"name": "alice"}, "assignee": {"name": "bob"}, "labels": {"nodes": [{"name": "bug"}]}, "url": "https://linear.app/acme/issue/ENG-1", "updatedAt": "2027-01-01T00:00:00Z", "comments": {"nodes": [{"body": "first comment", "user": {"name": "carol"}, "createdAt": "2027-01-01T01:00:00Z"}]}}}})
            } else if body.contains("IssueId") {
                json!({"data": {"issue": {"id": "u1"}}})
            } else {
                json!({"data": {"issues": {"nodes": [{"id": "u1", "identifier": "ENG-1", "title": "Linear issue", "description": "Details", "state": {"name": "Todo"}, "creator": {"name": "alice"}, "assignee": {"name": "bob"}, "labels": {"nodes": [{"name": "bug"}]}, "url": "https://linear.app/acme/issue/ENG-1", "updatedAt": "2027-01-01T00:00:00Z"}]}}})
            }
        }));
        let rt = runtime();
        let options = IssueTrackerOptions {
            provider: "linear".to_string(),
            linear_api_key: Some("lin-test".to_string()),
            linear_team_id: Some("t1".to_string()),
            linear_endpoint: Some(format!("{}/graphql", server.endpoint)),
            ..IssueTrackerOptions::default()
        };
        rt.block_on(async {
            let list = list_issues(&fixture.repo, None, &options).await.unwrap();
            assert_eq!(list.len(), 1);
            assert_eq!(list[0].id, "ENG-1");
            assert_eq!(list[0].labels, vec!["bug".to_string()]);
            let detail = get_issue(&fixture.repo, "ENG-1", &options).await.unwrap();
            assert_eq!(detail.body, "Details");
            assert_eq!(detail.comments.len(), 1);
            let created = create_issue(&fixture.repo, "New linear issue", "Body", &[], &options)
                .await
                .unwrap();
            assert_eq!(created.id, "ENG-9");
            let commented = comment_issue(&fixture.repo, "ENG-1", "hello", &options)
                .await
                .unwrap();
            assert!(commented.contains("ENG-1"));
            let closed = close_issue(&fixture.repo, "ENG-1", &options).await.unwrap();
            assert!(closed.contains("closed issue ENG-1"));
        });
    }
}
