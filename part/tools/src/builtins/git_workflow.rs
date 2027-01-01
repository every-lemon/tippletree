use std::path::Path;

use serde_json::{json, Value};
use tipple_config::Permission;

use crate::git_workflow::{
    cherry_pick, stack_create, stack_list, stack_restack, stack_submit, StackSubmitOptions,
};
use crate::registry::Tool;
use crate::types::{ToolContext, ToolDisplay, ToolError, ToolKind, ToolOutput};

fn workspace_root(ctx: &ToolContext) -> &Path {
    match &ctx.sandbox {
        Some(sandbox) => sandbox.workspace_root(),
        None => ctx.cwd.as_path(),
    }
}

fn json_result(name: &str, value: Value) -> ToolOutput {
    let content = serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string());
    ToolOutput::new(
        content,
        ToolDisplay::new(ToolKind::Other, name).with_preview(name.to_string()),
    )
}

pub struct GitStackTool;

#[async_trait::async_trait]
impl Tool for GitStackTool {
    fn name(&self) -> &str {
        "git_stack"
    }

    fn description(&self) -> &str {
        "Manage a stack of dependent branches: create a branch from a parent, restack it onto an updated parent, submit the whole chain as pull requests, or list stacks"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": ["create", "restack", "submit", "list"],
                    "description": "Stack operation to run (default list)"
                },
                "branch": {
                    "type": "string",
                    "description": "Branch to create or the top of the stack to restack/submit (defaults to the current branch)"
                },
                "base": {
                    "type": "string",
                    "description": "Parent branch for create (defaults to the current branch)"
                },
                "draft": {
                    "type": "boolean",
                    "description": "Open submitted pull requests as drafts"
                },
                "dry_run": {
                    "type": "boolean",
                    "description": "Plan a submit without pushing or calling gh"
                },
                "title": {
                    "type": "string",
                    "description": "Pull request title for submit (defaults to the branch name)"
                }
            }
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let root = workspace_root(ctx);
        let action = input
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("list");
        let branch = input
            .get("branch")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let result = match action {
            "list" => stack_list(root),
            "create" => {
                let Some(branch) = branch else {
                    return Err(ToolError::InvalidArgs(
                        "branch is required for create".to_string(),
                    ));
                };
                let base = input
                    .get("base")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty());
                stack_create(root, branch, base)
            }
            "restack" => stack_restack(root, branch),
            "submit" => {
                let options = StackSubmitOptions {
                    draft: input.get("draft").and_then(Value::as_bool).unwrap_or(false),
                    dry_run: input
                        .get("dry_run")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    title: input
                        .get("title")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                };
                stack_submit(root, branch, &options)
            }
            other => Err(format!(
                "unknown stack action `{other}` (use create, restack, submit, or list)"
            )),
        };
        match result {
            Ok(value) => Ok(json_result("git stack", value)),
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "git_stack", message)),
        }
    }
}

pub struct GitCherryPickTool;

#[async_trait::async_trait]
impl Tool for GitCherryPickTool {
    fn name(&self) -> &str {
        "git_cherry_pick"
    }

    fn description(&self) -> &str {
        "Cherry-pick one or more commits onto the current branch; on conflicts the cherry-pick is aborted and the conflicted files are returned"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "commits": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Commit SHAs or revisions to cherry-pick in order"
                }
            },
            "required": ["commits"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let commits: Vec<String> = input
            .get("commits")
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_str)
                    .map(|value| value.trim().to_string())
                    .filter(|value| !value.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        if commits.is_empty() {
            return Err(ToolError::InvalidArgs(
                "commits is required (one or more revisions)".to_string(),
            ));
        }
        match cherry_pick(workspace_root(ctx), &commits) {
            Ok(value) => Ok(json_result("git cherry-pick", value)),
            Err(message) => Ok(ToolOutput::error(
                ToolKind::Other,
                "git_cherry_pick",
                message,
            )),
        }
    }
}

pub struct PrReviewTool;

#[async_trait::async_trait]
impl Tool for PrReviewTool {
    fn name(&self) -> &str {
        "pr_review"
    }

    fn description(&self) -> &str {
        "Round-trip a pull request review: read comments, optionally apply suggested fixes, reply in-thread, resolve threads, and re-request review"
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "number": {"type": "integer", "description": "Pull request number"},
                "apply": {"type": "boolean", "description": "Apply suggested fixes, reply, resolve, and push"},
                "max_comments": {"type": "integer", "description": "Maximum comments to address (default 10)"},
                "repo": {"type": "string", "description": "GitHub repository owner/name (defaults to origin)"}
            },
            "required": ["number"]
        })
    }

    fn default_permission(&self) -> Option<Permission> {
        Some(Permission::Ask)
    }

    async fn execute(&self, input: Value, ctx: &ToolContext) -> Result<ToolOutput, ToolError> {
        let number = input
            .get("number")
            .and_then(Value::as_u64)
            .ok_or_else(|| ToolError::InvalidArgs("number is required".to_string()))?;
        let mut options = crate::pr_review::PrReviewOptions::default();
        options.auto_apply = input.get("apply").and_then(Value::as_bool).unwrap_or(false);
        if let Some(max_comments) = input.get("max_comments").and_then(Value::as_u64) {
            options.max_comments = max_comments as usize;
        }
        options.repo = input
            .get("repo")
            .and_then(Value::as_str)
            .map(str::to_string);
        match crate::pr_review::review_pr(workspace_root(ctx), number, &options) {
            Ok(report) => {
                let value = serde_json::to_value(&report).unwrap_or_else(|_| json!({}));
                Ok(json_result("pr review", value))
            }
            Err(message) => Ok(ToolOutput::error(ToolKind::Other, "pr_review", message)),
        }
    }
}
