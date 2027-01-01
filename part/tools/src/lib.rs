pub mod approval_telemetry;
pub mod ast;
pub mod audit;
pub mod auto_pr;
pub mod bisect;
pub mod bootstrap;
pub mod builtins;
pub mod capability;
pub mod changelog;
pub mod checkpoint;
pub mod ci_watch;
pub mod code_index;
pub mod commit;
pub mod commit_style;
pub mod conflicts;
pub mod container;
pub mod conventions;
pub mod custom;
pub mod dap;
pub mod db;
pub mod failure_log;
pub mod failure_triage;
pub mod fix_loop;
pub mod git_ops;
pub mod git_workflow;
pub mod health;
pub mod hotspots;
pub mod http_client;
pub mod http_mock;
pub mod injection;
pub mod issue_pr;
pub mod issues;
pub mod last_error;
pub mod lsp_support;
pub mod mcp;
pub mod mcp_registry;
pub mod net;
pub mod output;
pub mod packages;
pub mod perf;
pub mod pr_narrative;
pub mod pr_review;
pub mod preview;
pub mod quality;
pub mod registry;
pub mod release;
pub mod remote;
pub mod repo_map;
pub mod repo_overview;
pub mod review;
pub mod runtimes;
pub mod rust_support;
pub mod semantic;
pub mod semver;
pub mod shell_session;
pub mod signing;
pub mod snapshot;
pub mod test_impact;
pub mod test_loop;
pub mod test_runner;
pub mod test_selection;
pub mod triage;
pub mod types;
pub mod undo_tree;
pub mod upgrades;
pub mod util;
pub mod validation;
pub mod wasm_plugin;

pub use auto_pr::{
    create_auto_pr, default_base, format_report, read_conventions, slugify, AutoPrOptions,
    AutoPrReport, PrConventions,
};
pub use builtins::plan::PlanTool;
pub use builtins::todo::{
    blocked_by, dependency_order, format_plan, ordered_items, ready_items, validate_dependencies,
    TodoItem, TodoList, TodoStatus,
};
pub use builtins::web_search::{WebSearchResult, WebSearchTool};
pub use builtins::{all_builtin_tools, all_builtin_tools_with_todo};
pub use changelog::{
    build_changelog, classify_subject, collect_commits, insert_section, render_section,
    write_changelog, ChangeKind, ChangelogCommit, ChangelogOptions, ChangelogSection,
};
pub use checkpoint::{CheckpointError, CheckpointRecord, CheckpointStore};
pub use ci_watch::{
    format_ci_report, watch_loop, watch_once, CiCheck, CiWatchOptions, CiWatchReport,
    FailureMapping,
};
pub use commit::{
    commit_changes, format_commit_outcome, format_secret_scan, mask_value, scan_diff, scan_paths,
    scan_staged, scan_staged_or_all, scan_text, CommitOptions, CommitOutcome, SecretFinding,
    SecretScanReport,
};
pub use commit_style::{
    analyze_subjects, format_style, learn_from_repo, suggest_subject, write_convention, CommitStyle,
};
pub use conventions::{
    discover_conventions, format_conventions_report, render_conventions, write_conventions,
    DiscoveredConventions,
};
pub use git_ops::{
    blame, branches, conflict_report, current_branch, discover_repo, parse_porcelain, remotes,
    run_git, stash_list, status, suggest_commit_message, worktrees, GitBlameLine, GitBranchInfo,
    GitConflictReport, GitRemoteInfo, GitStashEntry, GitStatusEntry, GitStatusReport,
    GitWorktreeInfo,
};
pub use hotspots::{analyze_hotspots, Hotspot, HotspotReport};
pub use issue_pr::{
    build_implementation_prompt, build_plan_prompt, build_pr_body, build_pr_title, choose_issue,
    format_test_outcome, issue_reference, parse_plan, run_test_command, IssuePlan, IssuePrOptions,
    TestOutcome,
};
pub use issues::{
    assign_issue, close_issue, comment_issue, create_issue, format_issue_detail, format_issue_list,
    get_issue, label_issue, list_issues, IssueComment, IssueDetail, IssueSummary,
    IssueTrackerOptions,
};
pub use lsp_support::{
    detect_server, diagnostics_for_files, language_for_path, missing_server_for_path,
    resolve_server_for_path, server_spec_for_path, Language, LspClient, ServerSpec,
};
pub use mcp::{
    load_mcp_servers, McpCallResult, McpClient, McpError, McpPrompt, McpPromptArgument,
    McpPromptCommand, McpPromptResult, McpReport, McpResource, McpResourceContent, McpResourceTool,
    McpTool, McpToolDefinition,
};
pub use mcp_registry::{
    find_mcp_registry_entry, format_mcp_registry, mcp_registry, placeholders, search_mcp_registry,
    McpRegistryEntry, MCP_REGISTRY,
};
pub use net::{fetch_bytes, fetch_text};
pub use output::{compress_output, CompressConfig, OutputStore, StoredOutput};
pub use perf::{
    build_run, compare_runs, format_comparison, format_hot_functions, format_hot_symbols,
    format_run, list_baselines, load_baseline, parse_perf_report, percent_delta, rank_hot,
    run_workloads, save_baseline, BenchSample, ComparisonRow, Delta, HotFunction, HotSymbol,
    PerfComparison, PerfRun, DEFAULT_ITERATIONS, DEFAULT_THRESHOLD_PCT,
};
pub use pr_narrative::{
    build_narrative, format_narrative, issue_code_from_branch, ChangeGroup, ChangedFile,
    NarrativeOptions, PrNarrative,
};
pub use pr_review::{
    format_review_report, review_pr, PrReviewOptions, PrReviewReport, ReviewGroup, ReviewItem,
};
pub use registry::{permission_for_config, Execution, McpConnection, Tool, ToolRegistry};
pub use release::{
    apply_release, bump_version, plan_release, read_version, render_release_notes, ReleaseOptions,
    ReleaseOutcome, ReleasePlan, VersionBump,
};
pub use repo_map::{build_repo_map, MapFile, MapSymbol, RepoMap};
pub use review::{
    apply_choices, diff_hunks, preview_change, AutoApproveReviewer, ChangeReviewer, HunkChoice,
    PendingChange, PendingHunk, ReviewResponse, ReviewTool,
};
pub use rust_support::{
    detect_project, diagnostics_json, lsp_action, parse_cargo_messages, run_cargo, RustDiagnostic,
    RustProjectInfo,
};
pub use semver::{
    compare_refs, parse_public_items, suggest_bump, ApiChange, ApiItem, ChangeClass, SemverOptions,
    SemverReport,
};
pub use signing::{
    branch_protection, format_protection, format_signing_status, protection_summary,
    setup_gpg_signing, setup_ssh_signing, signing_status, ProtectionStatus, SigningStatus,
};
pub use snapshot::{is_risky_command, RestoreReport, SnapshotLimits, SnapshotMeta, SnapshotStore};
pub use test_impact::{
    changed_files_from_git, impacted_tests, ChangedFileImpact, ImpactItem, ImpactReport,
};
pub use test_loop::{next_step, LoopMeasurement, LoopOptions, LoopStep, LoopStop, UncoveredGap};
pub use test_selection::{
    changed_files, discover_packages, repo_files, select_targets, CargoPackage, TargetKind,
    TestSelection, TestTarget,
};
pub use triage::{
    build_plan, choose_assignee, classify_labels, duplicate_score, format_triage_report, tokenize,
    triage_issues, DuplicateMatch, TriageDecision, TriageReport,
};
pub use types::{
    ToolContext, ToolDefinition, ToolDisplay, ToolError, ToolKind, ToolOutput, ToolSource,
};
pub use undo_tree::{
    ChangeStatus, FileChange, RestoreConflict, TurnFile, TurnRestoreReport, TurnSnapshot, UndoTree,
    UndoTreeError,
};

#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
