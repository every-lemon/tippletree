pub mod apply_patch;
pub mod ast;
pub mod bisect;
pub mod bootstrap;
pub mod browser;
pub mod build_fix;
pub mod capability;
pub mod code_search;
pub mod commit;
pub mod csv;
pub mod db_query;
pub mod debug;
pub mod diagnostics;
pub mod docs_lookup;
pub mod edit;
pub mod failure_triage;
pub mod git;
pub mod git_workflow;
pub mod glob;
pub mod grep;
pub mod health;
pub mod hotspots;
pub mod http_request;
pub mod issues;
pub mod jobs;
pub mod kernel;
pub mod knowledge;
pub mod lsp;
pub mod memory;
pub mod notebook;
pub mod packages;
pub mod patch;
pub mod plan;
pub mod quality;
pub mod read;
pub mod read_image;
pub mod repo_map;
pub mod runtimes;
pub mod rust;
pub mod screenshot_compare;
pub mod semantic_search;
pub mod shell;
pub mod snapshot;
pub mod sql;
pub mod swarm;
pub mod test_impact;
pub mod testing;
pub mod todo;
pub mod tool_output;
pub mod web_fetch;
pub mod web_search;
pub mod write;

use std::sync::Arc;

use crate::registry::Tool;
use todo::TodoList;

pub fn all_builtin_tools() -> Vec<Arc<dyn Tool>> {
    let todo_list = TodoList::new();
    all_builtin_tools_with_todo(&todo_list)
}

pub fn all_builtin_tools_with_todo(todo_list: &TodoList) -> Vec<Arc<dyn Tool>> {
    let debug_manager = Arc::new(tokio::sync::Mutex::new(crate::dap::DebugManager::new()));
    vec![
        Arc::new(shell::ShellTool::new()),
        Arc::new(read::ReadTool),
        Arc::new(read_image::ReadImageTool),
        Arc::new(screenshot_compare::ScreenshotCompareTool),
        Arc::new(write::WriteTool),
        Arc::new(edit::EditTool),
        Arc::new(glob::GlobTool),
        Arc::new(grep::GrepTool),
        Arc::new(semantic_search::SemanticSearchTool),
        Arc::new(apply_patch::ApplyPatchTool),
        Arc::new(todo::TodoTool::new(todo_list.clone())),
        Arc::new(plan::PlanTool::new(todo_list.clone())),
        Arc::new(patch::PatchTool),
        Arc::new(web_fetch::WebFetchTool),
        Arc::new(web_search::WebSearchTool::new(Default::default())),
        Arc::new(git::GitStatusTool),
        Arc::new(git::GitDiffTool),
        Arc::new(git::GitLogTool),
        Arc::new(git::GitBlameTool),
        Arc::new(git::GitBranchTool),
        Arc::new(git::GitStageTool),
        Arc::new(git::GitCommitTool),
        Arc::new(commit::SecretScanTool),
        Arc::new(capability::ProbeCapabilitiesTool),
        Arc::new(git::GitStashTool),
        Arc::new(git::GitResetTool),
        Arc::new(git::GitTagTool),
        Arc::new(git::GitRemoteTool),
        Arc::new(git::GitSyncTool),
        Arc::new(git::GitMergeTool),
        Arc::new(git::GitRebaseTool),
        Arc::new(git::GitWorktreeTool),
        Arc::new(git::GitPrTool),
        Arc::new(jobs::BackgroundJobsTool::new()),
        Arc::new(kernel::KernelTool::new()),
        Arc::new(swarm::SwarmBoardTool::new()),
        Arc::new(swarm::SwarmQueueTool::new()),
        Arc::new(rust::RustProjectTool),
        Arc::new(rust::RustCheckTool),
        Arc::new(rust::CargoTaskTool),
        Arc::new(rust::RustFixTool),
        Arc::new(rust::RustLspTool),
        Arc::new(lsp::LspTool),
        Arc::new(snapshot::SnapshotTool::default()),
        Arc::new(tool_output::ToolOutputTool::default()),
        Arc::new(test_impact::TestImpactTool),
        Arc::new(hotspots::HotspotsTool),
        Arc::new(http_request::HttpRequestTool),
        Arc::new(quality::LintTool),
        Arc::new(quality::CoverageTool),
        Arc::new(quality::DependencyAuditTool),
        Arc::new(health::RepoHealthTool),
        Arc::new(testing::TestRunTool),
        Arc::new(runtimes::RuntimeDetectTool),
        Arc::new(bootstrap::ToolchainBootstrapTool),
        Arc::new(build_fix::FixBuildTool),
        Arc::new(packages::PackageProjectsTool),
        Arc::new(packages::PackageAddTool),
        Arc::new(packages::PackageRemoveTool),
        Arc::new(ast::AstSearchTool),
        Arc::new(repo_map::RepoMapTool),
        Arc::new(ast::AstEditTool),
        Arc::new(code_search::CodeSearchTool),
        Arc::new(browser::BrowserTool::new()),
        Arc::new(docs_lookup::DocsLookupTool),
        Arc::new(csv::CsvTool),
        Arc::new(sql::SqlTool),
        Arc::new(db_query::DbQueryTool),
        Arc::new(notebook::NotebookTool),
        Arc::new(failure_triage::TriageFailureTool),
        Arc::new(issues::IssueListTool),
        Arc::new(issues::IssueShowTool),
        Arc::new(issues::IssueCreateTool),
        Arc::new(issues::IssueCommentTool),
        Arc::new(issues::IssueCloseTool),
        Arc::new(issues::IssueLabelTool),
        Arc::new(issues::IssueAssignTool),
        Arc::new(issues::IssueTriageTool),
        Arc::new(debug::DebugLaunchTool::new(debug_manager.clone())),
        Arc::new(debug::DebugBreakpointTool::new(debug_manager.clone())),
        Arc::new(debug::DebugStepTool::new(debug_manager.clone())),
        Arc::new(debug::DebugInspectTool::new(debug_manager.clone())),
        Arc::new(debug::DebugStopTool::new(debug_manager)),
        Arc::new(bisect::BisectTool),
        Arc::new(git_workflow::GitStackTool),
        Arc::new(git_workflow::GitCherryPickTool),
        Arc::new(git_workflow::PrReviewTool),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_builtin_tool_declares_a_usable_schema() {
        let tools = all_builtin_tools();
        let mut names: Vec<String> = Vec::new();
        for tool in &tools {
            let name = tool.name().to_string();
            assert!(!name.trim().is_empty(), "a builtin tool has an empty name");
            assert!(
                !names.contains(&name),
                "duplicate builtin tool name `{name}`"
            );
            names.push(name.clone());
            assert!(
                !tool.description().trim().is_empty(),
                "`{name}` has no description"
            );
            let schema = tool.input_schema();
            let object = schema
                .as_object()
                .unwrap_or_else(|| panic!("`{name}` schema is not an object"));
            assert_eq!(
                object.get("type").and_then(|value| value.as_str()),
                Some("object"),
                "`{name}` schema must have type object"
            );
            let properties = object
                .get("properties")
                .and_then(|value| value.as_object())
                .unwrap_or_else(|| panic!("`{name}` schema has no properties object"));
            if let Some(required) = object.get("required") {
                for key in required
                    .as_array()
                    .unwrap_or_else(|| panic!("`{name}` required is not an array"))
                {
                    let key = key
                        .as_str()
                        .unwrap_or_else(|| panic!("`{name}` required entry is not a string"));
                    assert!(
                        properties.contains_key(key),
                        "`{name}` requires `{key}` but has no such property"
                    );
                }
            }
        }
        assert!(names.iter().any(|name| name == "read"));
    }
}
