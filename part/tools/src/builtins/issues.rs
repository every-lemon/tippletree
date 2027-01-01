use std::path::PathBuf;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::issues::{
    assign_issue, close_issue, comment_issue, create_issue, format_issue_detail, format_issue_list,
    get_issue, label_issue, list_issues, IssueTrackerOptions,
};
use crate::registry::Tool;
use crate::triage::{format_triage_report, triage_issues};
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn options(input: &Value) -> IssueTrackerOptions {
    let config = tipple_config::load().unwrap_or_default();
    let mut options = IssueTrackerOptions::from_config(&config.issues);
    if let Some(provider) = input.get("provider").and_then(Value::as_str) {
        options.provider = provider.to_string();
    }
    if let Some(repo) = input.get("repo").and_then(Value::as_str) {
        options.repo = Some(repo.to_string());
    }
    options
}

fn workspace(ctx: &ToolContext) -> PathBuf {
    ctx.sandbox
        .as_ref()
        .map(|sandbox| sandbox.workspace_root().to_path_buf())
        .unwrap_or_else(|| ctx.cwd.clone())
}

fn string_list(input: &Value, key: &str) -> Vec<String> {
    input
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn required_str(input: &Value, key: &str) -> Result<String, ToolError> {
    input
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| ToolError::InvalidArgs(format!("{key} is required")))
}

pub struct IssueListTool;
pub struct IssueShowTool;
pub struct IssueCreateTool;
pub struct IssueCommentTool;
pub struct IssueCloseTool;
pub struct IssueLabelTool;
pub struct IssueAssignTool;

#[async_trait]
impl Tool for IssueListTool {
    fn name(&self) -> &str {
        "issue_list"
    }

    fn description(&self) -> &str {
        "List or search issues from GitHub Issues or Linear"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "query": {"type": "string", "description": "Search text"},
                "state": {"type": "string", "description": "open, closed, or all"},
                "provider": {"type": "string", "description": "github or linear"},
                "repo": {"type": "string", "description": "owner/name for GitHub"}
            }
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "issue_list",
                "offline mode: network access is disabled",
            ));
        }
        let cwd = workspace(ctx);
        let options = options(&input);
        let query = input
            .get("query")
            .and_then(Value::as_str)
            .map(str::to_string);
        match list_issues(&cwd, query.as_deref(), &options).await {
            Ok(issues) => Ok(ToolOutput::new(
                crate::injection::annotate_untrusted(&format_issue_list(&issues), "issue_list"),
                ToolDisplay::new(
                    ToolKind::Other,
                    format!("issue_list · {} issue(s)", issues.len()),
                ),
            )),
            Err(error) => Ok(ToolOutput::error(ToolKind::Other, "issue_list", error)),
        }
    }
}

#[async_trait]
impl Tool for IssueShowTool {
    fn name(&self) -> &str {
        "issue_show"
    }

    fn description(&self) -> &str {
        "Read one issue with its comments from GitHub Issues or Linear"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string", "description": "Issue number or identifier"},
                "provider": {"type": "string"},
                "repo": {"type": "string"}
            },
            "required": ["id"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "issue_show",
                "offline mode: network access is disabled",
            ));
        }
        let cwd = workspace(ctx);
        let id = required_str(&input, "id")?;
        let options = options(&input);
        match get_issue(&cwd, &id, &options).await {
            Ok(detail) => Ok(ToolOutput::new(
                crate::injection::annotate_untrusted(
                    &format_issue_detail(&detail),
                    &format!("issue_show #{id}"),
                ),
                ToolDisplay::new(ToolKind::Other, format!("issue_show · #{id}")),
            )),
            Err(error) => Ok(ToolOutput::error(ToolKind::Other, "issue_show", error)),
        }
    }
}

#[async_trait]
impl Tool for IssueCreateTool {
    fn name(&self) -> &str {
        "issue_create"
    }

    fn description(&self) -> &str {
        "Create a new issue on GitHub Issues or Linear"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "title": {"type": "string"},
                "body": {"type": "string"},
                "labels": {"type": "array", "items": {"type": "string"}},
                "provider": {"type": "string"},
                "repo": {"type": "string"}
            },
            "required": ["title"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "issue_create",
                "offline mode: network access is disabled",
            ));
        }
        let cwd = workspace(ctx);
        let title = required_str(&input, "title")?;
        let body = input
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let labels = string_list(&input, "labels");
        let options = options(&input);
        match create_issue(&cwd, &title, &body, &labels, &options).await {
            Ok(issue) => Ok(ToolOutput::new(
                format!(
                    "created issue {} {}\n",
                    issue
                        .number
                        .map(|number| format!("#{number}"))
                        .unwrap_or_else(|| issue.id.clone()),
                    issue.url.clone().unwrap_or_default()
                ),
                ToolDisplay::new(ToolKind::Other, format!("issue_create · {title}")),
            )),
            Err(error) => Ok(ToolOutput::error(ToolKind::Other, "issue_create", error)),
        }
    }
}

#[async_trait]
impl Tool for IssueCommentTool {
    fn name(&self) -> &str {
        "issue_comment"
    }

    fn description(&self) -> &str {
        "Add a comment to an issue on GitHub Issues or Linear"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "body": {"type": "string"},
                "provider": {"type": "string"},
                "repo": {"type": "string"}
            },
            "required": ["id", "body"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "issue_comment",
                "offline mode: network access is disabled",
            ));
        }
        let cwd = workspace(ctx);
        let id = required_str(&input, "id")?;
        let body = required_str(&input, "body")?;
        let options = options(&input);
        match comment_issue(&cwd, &id, &body, &options).await {
            Ok(message) => Ok(ToolOutput::new(
                format!("{message}\n"),
                ToolDisplay::new(ToolKind::Other, format!("issue_comment · #{id}")),
            )),
            Err(error) => Ok(ToolOutput::error(ToolKind::Other, "issue_comment", error)),
        }
    }
}

#[async_trait]
impl Tool for IssueCloseTool {
    fn name(&self) -> &str {
        "issue_close"
    }

    fn description(&self) -> &str {
        "Close an issue on GitHub Issues or Linear"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "provider": {"type": "string"},
                "repo": {"type": "string"}
            },
            "required": ["id"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "issue_close",
                "offline mode: network access is disabled",
            ));
        }
        let cwd = workspace(ctx);
        let id = required_str(&input, "id")?;
        let options = options(&input);
        match close_issue(&cwd, &id, &options).await {
            Ok(message) => Ok(ToolOutput::new(
                format!("{message}\n"),
                ToolDisplay::new(ToolKind::Other, format!("issue_close · #{id}")),
            )),
            Err(error) => Ok(ToolOutput::error(ToolKind::Other, "issue_close", error)),
        }
    }
}

#[async_trait]
impl Tool for IssueLabelTool {
    fn name(&self) -> &str {
        "issue_label"
    }

    fn description(&self) -> &str {
        "Add labels to a GitHub issue"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "labels": {"type": "array", "items": {"type": "string"}},
                "repo": {"type": "string"}
            },
            "required": ["id", "labels"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "issue_label",
                "offline mode: network access is disabled",
            ));
        }
        let cwd = workspace(ctx);
        let id = required_str(&input, "id")?;
        let labels = string_list(&input, "labels");
        let options = options(&input);
        match label_issue(&cwd, &id, &labels, &options).await {
            Ok(message) => Ok(ToolOutput::new(
                format!("{message}\n"),
                ToolDisplay::new(ToolKind::Other, format!("issue_label · #{id}")),
            )),
            Err(error) => Ok(ToolOutput::error(ToolKind::Other, "issue_label", error)),
        }
    }
}

#[async_trait]
impl Tool for IssueAssignTool {
    fn name(&self) -> &str {
        "issue_assign"
    }

    fn description(&self) -> &str {
        "Assign a GitHub issue to a user"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "id": {"type": "string"},
                "assignee": {"type": "string"},
                "repo": {"type": "string"}
            },
            "required": ["id", "assignee"]
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        if ctx.offline {
            return Ok(ToolOutput::error(
                ToolKind::Other,
                "issue_assign",
                "offline mode: network access is disabled",
            ));
        }
        let cwd = workspace(ctx);
        let id = required_str(&input, "id")?;
        let assignee = required_str(&input, "assignee")?;
        let options = options(&input);
        match assign_issue(&cwd, &id, &assignee, &options).await {
            Ok(message) => Ok(ToolOutput::new(
                format!("{message}\n"),
                ToolDisplay::new(ToolKind::Other, format!("issue_assign · #{id}")),
            )),
            Err(error) => Ok(ToolOutput::error(ToolKind::Other, "issue_assign", error)),
        }
    }
}

pub struct IssueTriageTool;

#[async_trait]
impl Tool for IssueTriageTool {
    fn name(&self) -> &str {
        "issue_triage"
    }

    fn description(&self) -> &str {
        "Triage open issues: suggest labels, duplicates, an assignee, and a plan; dry run unless apply is true"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "ids": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Issue numbers or identifiers to triage (default: all open)"
                },
                "apply": {
                    "type": "boolean",
                    "description": "Apply labels, assignee, and the plan comment"
                },
                "limit": {
                    "type": "number",
                    "description": "Maximum issues to triage"
                },
                "provider": {"type": "string"},
                "repo": {"type": "string"}
            }
        })
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let cwd = workspace(ctx);
        let options = options(&input);
        let config = tipple_config::load().unwrap_or_default();
        let apply = input.get("apply").and_then(Value::as_bool).unwrap_or(false);
        let limit = input
            .get("limit")
            .and_then(Value::as_u64)
            .map(|value| value as usize);
        let ids = string_list(&input, "ids");
        match triage_issues(&cwd, &options, &config.issues.triage, apply, &ids, limit).await {
            Ok(report) => Ok(ToolOutput::new(
                format_triage_report(&report),
                ToolDisplay::new(
                    ToolKind::Other,
                    format!("issue_triage · {} issue(s)", report.decisions.len()),
                ),
            )),
            Err(error) => Ok(ToolOutput::error(ToolKind::Other, "issue_triage", error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> ToolContext {
        let root = std::env::temp_dir().join(format!("tipple-issues-tool-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&root);
        ToolContext::new(&root)
    }

    #[tokio::test]
    async fn offline_mode_refuses_network_calls_before_any_validation() {
        let ctx = ctx().with_offline(true);
        for (tool, input, name) in [
            (
                &IssueCreateTool as &dyn Tool,
                json!({"title": "thing"}),
                "issue_create",
            ),
            (
                &IssueCommentTool,
                json!({"id": "1", "body": "hi"}),
                "issue_comment",
            ),
            (&IssueListTool, json!({}), "issue_list"),
        ] {
            let output = tool.execute(input, &ctx).await.unwrap();
            assert!(output.is_error, "{name} should fail offline");
            assert!(
                output.content.contains("offline mode"),
                "{name}: {}",
                output.content
            );
        }
    }

    #[tokio::test]
    async fn required_fields_are_validated_and_trimmed() {
        let ctx = ctx();
        let error = IssueCreateTool
            .execute(json!({"title": "   "}), &ctx)
            .await
            .err()
            .unwrap();
        assert!(matches!(error, ToolError::InvalidArgs(_)));
        assert!(error.to_string().contains("title is required"));

        let missing_id = IssueCommentTool
            .execute(json!({"body": "hello"}), &ctx)
            .await
            .err()
            .unwrap();
        assert!(missing_id.to_string().contains("id is required"));

        let missing_body = IssueCommentTool
            .execute(json!({"id": "42", "body": ""}), &ctx)
            .await
            .err()
            .unwrap();
        assert!(missing_body.to_string().contains("body is required"));
    }

    #[test]
    fn string_list_keeps_only_string_entries() {
        let input = json!({"labels": ["bug", 7, "needs triage"]});
        assert_eq!(string_list(&input, "labels"), vec!["bug", "needs triage"]);
        assert!(string_list(&json!({}), "labels").is_empty());
        assert!(string_list(&json!({"labels": "bug"}), "labels").is_empty());
    }
}
